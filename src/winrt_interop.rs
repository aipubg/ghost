//! Modern Windows App SDK & WinRT Interop for Ghost.
//!
//! Provides deep OS integration:
//! - Native DWM Backdrop (Acrylic, Mica, Mica Alt) and Windows 11 rounded corners.
//! - WinRT Toast Notifications via `Windows.UI.Notifications`.
//! - Native WinRT Speech Synthesis via `Windows.Media.SpeechSynthesis` and `Windows.Media.Playback`.
//! - Modern System URI and file launching via `Windows.System.Launcher`.
//! - Windows Shell COM File Operation (`IFileOperation`) replacing deprecated `SHFileOperation`.

use anyhow::{bail, Context, Result};
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;

// ── Native UI Interop: DWM Backdrop & Windows 11 Styling ────────────────────

/// System backdrop type for Windows 11 (build 22621+).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropType {
    Auto = 0,
    None = 1,
    Mica = 2,
    Acrylic = 3,
    MicaAlt = 4,
}

/// Apply modern Windows 11 / DWM visual styles to an HWND.
/// Configures rounded corners, immersive dark mode, and acrylic/mica backdrop.
pub fn apply_modern_window_styles(hwnd_val: isize, backdrop: BackdropType, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::Graphics::Dwm::{
            DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        };
        use windows::Win32::UI::Controls::MARGINS;

        let hwnd = HWND(hwnd_val);

        // 1. Immersive dark mode (DWMWA_USE_IMMERSIVE_DARK_MODE = 20)
        let dark: i32 = if dark_mode { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        // 2. Windows 11 rounded corners (DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2)
        let corner_pref = DWMWCP_ROUND.0 as i32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        // 3. System Backdrop (DWMWA_SYSTEMBACKDROP_TYPE = 38)
        let backdrop_val = backdrop as i32;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        // 4. Extend frame into client area for seamless backdrop rendering
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

// ── WinRT Toast Notifications ───────────────────────────────────────────────

/// Send a native Windows 10/11 Action Center toast notification using WinRT.
pub fn show_toast_notification(title: &str, body: &str) -> Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    let xml = format!(
        r#"<toast>
            <visual>
                <binding template="ToastGeneric">
                    <text>{}</text>
                    <text>{}</text>
                </binding>
            </visual>
        </toast>"#,
        quick_xml_escape(title),
        quick_xml_escape(body),
    );

    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;

    let toast = ToastNotification::CreateToastNotification(&doc)?;

    // Use app identifier or fall back to system notifier
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("Ghost.Assistant"))
            .or_else(|_| ToastNotificationManager::CreateToastNotifier())?;

    notifier.Show(&toast)?;
    Ok(())
}

fn quick_xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ── WinRT Speech Synthesis (TTS) ────────────────────────────────────────────

/// Synthesize and play speech natively via WinRT `Windows.Media.SpeechSynthesis`.
/// Returns Ok(()) if speech playback succeeded without spawning external processes.
pub fn speak_winrt(text: &str, rate_multiplier: f64) -> Result<()> {
    use windows::Media::Core::MediaSource;
    use windows::Media::Playback::MediaPlayer;
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;

    let synth = SpeechSynthesizer::new()?;

    // Configure speaking rate (WinRT SpeechSynthesizer Options accepts rate from 0.5 to 6.0)
    if let Ok(options) = synth.Options() {
        let rate = rate_multiplier.clamp(0.5, 6.0);
        let _ = options.SetSpeakingRate(rate);
    }

    // Synthesize text to an asynchronous stream
    let stream_op = synth.SynthesizeTextToStreamAsync(&HSTRING::from(text))?;
    let stream = stream_op.get()?;

    // Play stream using WinRT MediaPlayer
    let player = MediaPlayer::new()?;
    let source = MediaSource::CreateFromStream(&stream, &stream.ContentType()?)?;
    player.SetSource(&source)?;
    player.Play()?;

    // Wait until playback completes or times out based on text length
    let est_duration_secs =
        (text.split_whitespace().count() as f64 / 2.5).max(1.0) / rate_multiplier.max(0.5);
    let wait_ms = ((est_duration_secs + 1.0) * 1000.0) as u64;
    std::thread::sleep(std::time::Duration::from_millis(wait_ms));

    Ok(())
}

// ── Modern WinRT Launcher ───────────────────────────────────────────────────

/// Launch a URI or URL using modern WinRT `Windows.System.Launcher`.
pub fn launch_uri(uri_str: &str) -> Result<()> {
    use windows::Foundation::Uri;
    use windows::System::Launcher;

    let uri = Uri::CreateUri(&HSTRING::from(uri_str))?;
    let async_op = Launcher::LaunchUriAsync(&uri)?;
    let success = async_op.get()?;
    if !success {
        bail!("Launcher::LaunchUriAsync returned false for {uri_str}");
    }
    Ok(())
}

// ── Modern COM IFileOperation (replacing deprecated SHFileOperationW) ───────

/// Recycle a file or folder using modern Windows Shell `IFileOperation`.
pub fn recycle_item(path: &Path) -> Result<()> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOF_ALLOWUNDO,
        FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    };

    unsafe {
        // Ensure COM is initialized on this thread
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .context("failed to instantiate IFileOperation")?;

        let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u32;
        op.SetOperationFlags(windows::Win32::UI::Shell::FILEOPERATION_FLAGS(flags))
            .context("IFileOperation::SetOperationFlags failed")?;

        // canonicalize() returns a verbatim path (\\?\C:\… or \\?\UNC\…), which the
        // Shell parser rejects with E_INVALIDARG; hand it the normal form.
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let s = canonical.to_string_lossy();
        let plain = if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
        };
        let path_hstring = HSTRING::from(plain.as_str());

        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path_hstring.as_ptr()), None)
            .context("SHCreateItemFromParsingName failed")?;

        op.DeleteItem(&item, None)
            .context("IFileOperation::DeleteItem failed")?;

        op.PerformOperations()
            .context("IFileOperation::PerformOperations failed")?;

        if let Ok(aborted) = op.GetAnyOperationsAborted() {
            if aborted.as_bool() {
                bail!("Recycle operation was aborted by Windows");
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quick_xml_escape() {
        let raw = "<hello & \"world\" 'test'>";
        let escaped = quick_xml_escape(raw);
        assert_eq!(
            escaped,
            "&lt;hello &amp; &quot;world&quot; &apos;test&apos;&gt;"
        );
    }

    #[test]
    fn test_backdrop_type_values() {
        assert_eq!(BackdropType::Auto as i32, 0);
        assert_eq!(BackdropType::None as i32, 1);
        assert_eq!(BackdropType::Mica as i32, 2);
        assert_eq!(BackdropType::Acrylic as i32, 3);
        assert_eq!(BackdropType::MicaAlt as i32, 4);
    }
}
