//! Text on the screen, read by Windows itself (offline, no download).
//! Reads the languages installed in Windows; others come back empty or garbled.

use anyhow::{bail, Context, Result};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode, SoftwareBitmap,
};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

/// Lines of text in reading order. Blocking; call off the async threads.
pub fn read_lines(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<String>> {
    if w == 0 || h == 0 || rgba.len() != w as usize * h as usize * 4 {
        bail!("bad image size");
    }
    let max = OcrEngine::MaxImageDimension().unwrap_or(2600);
    if w > max || h > max {
        bail!("image is larger than Windows OCR accepts ({max} px)");
    }
    let mut bgra = rgba.to_vec();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
    )?;
    recognise(&bitmap)
}

/// Text in a picture file (PNG, JPEG, BMP, GIF, TIFF, WebP). Blocking; call off the async threads.
pub fn read_image(data: &[u8]) -> Result<Vec<String>> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(data)?;
    writer.StoreAsync()?.get()?;
    writer.FlushAsync()?.get()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?
        .get()
        .context("Windows cannot open this kind of picture")?;
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let most = OcrEngine::MaxImageDimension().unwrap_or(2600);
    // Small print is read better enlarged; a picture that is too large is refused.
    let long = w.max(h).max(1);
    let scale = if long > most {
        f64::from(most) / f64::from(long)
    } else if long < 1_000 {
        2.0
    } else {
        1.0
    };
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(((f64::from(w) * scale) as u32).max(1))?;
    transform.SetScaledHeight(((f64::from(h) * scale) as u32).max(1))?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let bitmap = decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .get()?;
    recognise(&bitmap)
}

fn recognise(bitmap: &SoftwareBitmap) -> Result<Vec<String>> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .context("Windows has no text recognition language installed")?;
    let result = engine.RecognizeAsync(bitmap)?.get()?;
    let mut lines: Vec<(i32, i32, String)> = Vec::new();
    for line in result.Lines()? {
        let text = line.Text()?.to_string();
        if text.trim().is_empty() {
            continue;
        }
        // Windows returns text blocks one after another; put them in screen order.
        let (mut x, mut y) = (f32::MAX, f32::MAX);
        for word in line.Words()? {
            let r = word.BoundingRect()?;
            x = x.min(r.X);
            y = y.min(r.Y);
        }
        lines.push(((y / 14.0) as i32, x as i32, text));
    }
    lines.sort();
    Ok(lines.into_iter().map(|(_, _, t)| t).collect())
}

/// The recognition language Windows will use, if any.
pub fn language() -> Option<String> {
    Some(
        OcrEngine::TryCreateFromUserProfileLanguages()
            .ok()?
            .RecognizerLanguage()
            .ok()?
            .LanguageTag()
            .ok()?
            .to_string(),
    )
}
