//! WASAPI audio capture – 16 kHz mono Float32, sent to Gemini as WAV for speech to text.
//!
//! The audio module runs on its own background thread. When started it fills a
//! shared ring buffer; when stopped it drains the buffer and returns the samples.

use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tao::event_loop::EventLoopProxy;
use windows::Win32::Foundation::{CloseHandle, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
    WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::AppEvent;

const TARGET_SAMPLE_RATE: u32 = 16_000;
const TARGET_CHANNELS: u16 = 1;

/// Global capture state shared across start/stop calls.
struct CaptureState {
    running: AtomicBool,
    /// True while the capture thread is alive (it drains its last buffer before clearing it).
    active: AtomicBool,
    samples: Mutex<Vec<f32>>,
    /// Why the last capture could not start (no device, access denied…).
    error: Mutex<Option<String>>,
}

static STATE: Mutex<Option<Arc<CaptureState>>> = Mutex::new(None);

fn begin_capture(slot: &Mutex<Option<Arc<CaptureState>>>) -> Option<Arc<CaptureState>> {
    let mut current = slot.lock().unwrap();
    if current
        .as_ref()
        .is_some_and(|s| s.running.load(Ordering::SeqCst))
    {
        return None;
    }
    let state = Arc::new(CaptureState {
        running: AtomicBool::new(true),
        active: AtomicBool::new(true),
        samples: Mutex::new(Vec::new()),
        error: Mutex::new(None),
    });
    *current = Some(state.clone());
    Some(state)
}

/// Returns immediately; the thread stops when `stop_capture()` is called.
pub fn start_capture(proxy: EventLoopProxy<AppEvent>) {
    let Some(state) = begin_capture(&STATE) else {
        return;
    };
    let worker = state.clone();
    let spawned = std::thread::Builder::new()
        .name("ghost-audio".into())
        .spawn(move || {
            if let Err(e) = unsafe { capture_loop(proxy, worker.clone()) } {
                tracing::error!("audio capture error: {e:#}");
                *worker.error.lock().unwrap() = Some(format!("{e}"));
            }
            worker.running.store(false, Ordering::SeqCst);
            worker.active.store(false, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        tracing::error!("audio thread spawn: {e}");
        *state.error.lock().unwrap() = Some(e.to_string());
        state.running.store(false, Ordering::SeqCst);
        state.active.store(false, Ordering::SeqCst);
    }
}

/// Wait briefly for this recording to drain, independently of any later recording.
pub fn stop_capture() -> (Vec<f32>, Option<String>) {
    let Some(state) = STATE.lock().unwrap().clone() else {
        return (Vec::new(), None);
    };
    state.running.store(false, Ordering::SeqCst);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
    while state.active.load(Ordering::SeqCst) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let samples = std::mem::take(&mut *state.samples.lock().unwrap());
    let error = state.error.lock().unwrap().take();
    (samples, error)
}

// ── Which microphone ─────────────────────────────────────────────────────────
//
// Windows keeps two default microphones: one for general use (Console) and one
// for calls (Communications). A headset is usually the second, while a built-in
// or jack microphone is the first, so "automatic" listens on the Communications
// default (the one people talk into) and falls back to the Console default.
// A device id from Settings pins one microphone.

static PREFERRED_MIC: Mutex<String> = Mutex::new(String::new());

/// "automatic" (or empty) or a device id from `list_microphones`.
pub fn set_microphone(choice: &str) {
    *PREFERRED_MIC.lock().unwrap() = choice.trim().to_owned();
}

/// Friendly name of a capture device, from the MMDevices registry ("Headset (Rockerz 480)").
fn device_name(id: &str) -> String {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let guid = id.rsplit("}.").next().unwrap_or(id);
    let key = HSTRING::from(format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Capture\\{guid}\\Properties"));
    let read = |value: &str| -> Option<String> {
        let value = HSTRING::from(value);
        let mut buf = vec![0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut len),
            )
        };
        if ok.is_err() {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n])).filter(|s| !s.is_empty())
    };
    match (
        read("{a45c254e-df1c-4efd-8020-67d146a850e0},2"),
        read("{b3f8fa53-0004-438e-9003-51a46e139bfc},6"),
    ) {
        (Some(n), Some(d)) => format!("{n} ({d})"),
        (Some(n), None) => n,
        _ => "Microphone".into(),
    }
}

unsafe fn device_id(d: &windows::Win32::Media::Audio::IMMDevice) -> String {
    match d.GetId() {
        Ok(p) => {
            let s = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            s
        }
        Err(_) => String::new(),
    }
}

/// The microphone Ghost records from right now: (id, name).
unsafe fn pick_device(
    enumerator: &IMMDeviceEnumerator,
) -> Result<(windows::Win32::Media::Audio::IMMDevice, String)> {
    use windows::Win32::Media::Audio::eCommunications;
    let choice = PREFERRED_MIC.lock().unwrap().clone();
    if !choice.is_empty() && choice != "automatic" {
        match enumerator.GetDevice(&windows::core::HSTRING::from(choice.as_str())) {
            Ok(d) => return Ok((d, device_name(&choice))),
            Err(_) => tracing::warn!(
                "audio: the chosen microphone is not connected; using the automatic one"
            ),
        }
    }
    let d = enumerator
        .GetDefaultAudioEndpoint(eCapture, eCommunications)
        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))
        .map_err(|_| anyhow::anyhow!("no microphone is set up in Windows"))?;
    let name = device_name(&device_id(&d));
    Ok((d, name))
}

/// Active microphones: (id, name), plus the ids of the two Windows defaults.
pub fn list_microphones() -> Result<serde_json::Value> {
    use windows::Win32::Media::Audio::{eCommunications, DEVICE_STATE_ACTIVE};
    unsafe {
        let _com = CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map(|_| scopeguard::guard((), |_| CoUninitialize()));
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let col = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut mics = Vec::new();
        for i in 0..col.GetCount()? {
            let d = col.Item(i)?;
            let id = device_id(&d);
            mics.push(serde_json::json!({ "id": id, "name": device_name(&id) }));
        }
        let comm = enumerator
            .GetDefaultAudioEndpoint(eCapture, eCommunications)
            .map(|d| device_id(&d))
            .unwrap_or_default();
        let console = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map(|d| device_id(&d))
            .unwrap_or_default();
        let using = pick_device(&enumerator)
            .map(|(_, name)| name)
            .unwrap_or_default();
        Ok(
            serde_json::json!({ "mics": mics, "communications": comm, "console": console,
            "choice": PREFERRED_MIC.lock().unwrap().clone(), "using": using }),
        )
    }
}

/// Doctor check: which microphone Ghost will use, and that it opens.
pub fn default_mic_name() -> Result<String> {
    unsafe {
        let _com = CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map(|_| scopeguard::guard((), |_| CoUninitialize()));
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let (device, name) = pick_device(&enumerator)?;
        let _client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| {
            anyhow::anyhow!("{name} can't be opened ({e}); check Privacy → Microphone")
        })?;
        Ok(format!("listening on {name}"))
    }
}

/// Returns true if currently capturing.
pub fn is_capturing() -> bool {
    STATE
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|s| s.running.load(Ordering::SeqCst))
}

unsafe fn capture_loop(_proxy: EventLoopProxy<AppEvent>, state: Arc<CaptureState>) -> Result<()> {
    // COM must be initialised on this thread
    let _com = CoInitializeEx(None, COINIT_MULTITHREADED)
        .ok()
        .map(|_| scopeguard::guard((), |_| CoUninitialize()));

    // ── Enumerate and open the default capture device ─────────────────────────
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

    let (device, mic_name) = pick_device(&enumerator)?;
    tracing::info!("audio: recording from {mic_name}");

    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

    // ── Desired format: 16 kHz, mono, 32-bit float ────────────────────────────
    // WASAPI shared mode may not support float32 at 16 kHz on all hardware;
    // request 16-bit PCM and convert, or use AUTOCONVERTPCM flag.
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: TARGET_CHANNELS,
        nSamplesPerSec: TARGET_SAMPLE_RATE,
        wBitsPerSample: 16,
        nBlockAlign: TARGET_CHANNELS * 2,
        nAvgBytesPerSec: TARGET_SAMPLE_RATE * (TARGET_CHANNELS as u32) * 2,
        cbSize: 0,
    };

    // Buffer duration: 100 ms in 100-ns units
    let buf_duration: i64 = 100 * 10_000;

    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        buf_duration,
        0,
        &format,
        None,
    )?;

    let event = CreateEventW(None, false, false, None)?;
    let _close_event = scopeguard::guard(event, |handle| {
        let _ = CloseHandle(handle);
    });
    client.SetEventHandle(event)?;

    let capture: IAudioCaptureClient = client.GetService()?;

    client.Start()?;
    tracing::debug!("audio capture started");

    // ── Capture loop ──────────────────────────────────────────────────────────
    let mut draining = false;
    loop {
        if !state.running.load(Ordering::Relaxed) {
            if draining {
                break;
            }
            draining = true; // one more pass to collect the last packet
        }
        let status = WaitForSingleObject(event, if draining { 0 } else { 50 });
        if status == WAIT_FAILED {
            return Err(windows::core::Error::from_win32().into());
        }
        if status != WAIT_OBJECT_0 && !draining {
            continue;
        }

        while let Some(packet) = read_packet(&capture)? {
            state
                .samples
                .lock()
                .unwrap()
                .extend(packet.into_iter().map(|s| s as f32 / 32768.0));
        }
    }

    client.Stop()?;
    tracing::debug!("audio capture stopped");
    Ok(())
}

// ── Gemini Live: streaming mic capture ───────────────────────────────────────

unsafe fn packet_samples(data: *const u8, frames: u32, flags: u32) -> Result<Vec<i16>> {
    let count = frames as usize * TARGET_CHANNELS as usize;
    if count == 0 || flags & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0
    {
        return Ok(vec![0; count]);
    }
    anyhow::ensure!(
        !data.is_null(),
        "Audio device returned a missing PCM buffer"
    );
    Ok(std::slice::from_raw_parts(data.cast::<i16>(), count).to_vec())
}

unsafe fn read_packet(capture: &IAudioCaptureClient) -> Result<Option<Vec<i16>>> {
    if capture.GetNextPacketSize()? == 0 {
        return Ok(None);
    }
    let mut data = std::ptr::null_mut();
    let mut frames = 0;
    let mut flags = 0;
    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
    let packet = packet_samples(data, frames, flags);
    capture.ReleaseBuffer(frames)?;
    packet.map(Some)
}

/// Encode samples as a 16 kHz mono 16-bit WAV in memory (for speech to text).
pub fn to_wav(samples: &[f32]) -> Vec<u8> {
    use std::io::Cursor;
    let mut buf = Vec::new();
    {
        let mut writer = hound::WavWriter::new(
            Cursor::new(&mut buf),
            hound::WavSpec {
                channels: TARGET_CHANNELS,
                sample_rate: TARGET_SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .expect("wav writer");

        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
            writer.write_sample(v).ok();
        }
        writer.finalize().ok();
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_capture_cleanup_cannot_touch_replacement_recording() {
        let slot = Mutex::new(None);
        let first = begin_capture(&slot).unwrap();
        assert!(begin_capture(&slot).is_none());
        first.running.store(false, Ordering::SeqCst);
        let next = begin_capture(&slot).unwrap();
        first.samples.lock().unwrap().push(1.0);
        first.active.store(false, Ordering::SeqCst);
        assert!(next.running.load(Ordering::SeqCst));
        assert!(next.active.load(Ordering::SeqCst));
        assert!(next.samples.lock().unwrap().is_empty());
    }

    #[test]
    fn silent_audio_packets_preserve_duration_without_reading_device_memory() {
        use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT;
        let pcm = [100i16, -42];
        unsafe {
            assert_eq!(
                packet_samples(std::ptr::null(), 320, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap(),
                vec![0; 320]
            );
            assert!(packet_samples(std::ptr::null(), 2, 0).is_err());
            assert_eq!(packet_samples(pcm.as_ptr().cast(), 2, 0).unwrap(), pcm);
        }
    }
}
