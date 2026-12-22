//! Screen capture for Ghost.
//!
//! Captures the primary (or specified) display as a PNG/JPEG using GDI BitBlt.
//! Optionally captures only the region the user drew (circled area).

use anyhow::{bail, Result};
use std::path::PathBuf;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Capture the full primary display and save to a temp PNG file.
/// Returns the path to the saved file.
pub fn capture_screen() -> Result<PathBuf> {
    capture_region(None)
}

/// Capture a specific region [x, y, w, h] in logical pixels.
pub fn capture_region(region: Option<[i32; 4]>) -> Result<PathBuf> {
    let (w, h, pixels) = capture_rgba(region)?;
    let out_path = std::env::temp_dir().join(format!(
        "ghost_screen_{}.png",
        uuid::Uuid::new_v4().simple()
    ));
    encode_png(&pixels, w, h, &out_path)?;
    Ok(out_path)
}

/// Capture the screen (or a region) as tightly packed RGBA8 pixels.
pub fn capture_rgba(region: Option<[i32; 4]>) -> Result<(u32, u32, Vec<u8>)> {
    unsafe { capture_rgba_unsafe(region) }
}

unsafe fn capture_rgba_unsafe(region: Option<[i32; 4]>) -> Result<(u32, u32, Vec<u8>)> {
    let screen_dc = GetDC(HWND(0));
    if screen_dc.is_invalid() {
        bail!("GetDC failed");
    }
    let _guard_screen_dc = scopeguard::guard((), |_| unsafe {
        ReleaseDC(HWND(0), screen_dc);
    });

    let (x, y, w, h) = match region {
        Some([rx, ry, rw, rh]) => (rx, ry, rw, rh),
        None => {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw > 0 && vh > 0 {
                (vx, vy, vw, vh)
            } else {
                (
                    0,
                    0,
                    GetSystemMetrics(SM_CXSCREEN),
                    GetSystemMetrics(SM_CYSCREEN),
                )
            }
        }
    };

    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        bail!("CreateCompatibleDC failed");
    }
    let _guard_mem_dc = scopeguard::guard((), |_| unsafe {
        DeleteDC(mem_dc);
    });

    let bmp = CreateCompatibleBitmap(screen_dc, w, h);
    if bmp.is_invalid() {
        bail!("CreateCompatibleBitmap failed");
    }

    let _bitmap = scopeguard::guard(bmp, |bitmap| unsafe {
        DeleteObject(bitmap);
    });
    {
        let old = SelectObject(mem_dc, bmp);
        if old.is_invalid() {
            bail!("SelectObject failed for capture bitmap");
        }
        let _selection = scopeguard::guard(old, |previous| unsafe {
            SelectObject(mem_dc, previous);
        });
        BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY)?;
    }

    // Extract pixels via GetDIBits
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let row_bytes = ((w * 4 + 3) & !3) as usize;
    let mut pixels = vec![0u8; row_bytes * h as usize];
    let rows = GetDIBits(
        mem_dc,
        bmp,
        0,
        h as u32,
        Some(pixels.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    if rows != h {
        bail!("Screen capture returned {rows} of {h} rows");
    }

    // BGRA → RGBA, opaque alpha (GDI leaves alpha undefined)
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }

    Ok((w as u32, h as u32, pixels))
}

/// Return the physical virtual screen rectangle `(x, y, width, height)` in pixels.
pub fn virtual_screen_rect() -> (i32, i32, i32, i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            (vx, vy, vw, vh)
        } else {
            (
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        }
    }
}

/// One frame of the screen for the live voice: the whole desktop made small, as RGB, with a red
/// ring at the pointer. Returns the frame size and the desktop rectangle it shows, so a point the
/// model reads off the frame maps back to the screen (desktop action='click_at').
pub fn capture_live_frame_rgb(max_width: u32) -> Result<(u32, u32, Vec<u8>, [i32; 4])> {
    use crate::agent::grid;
    let (cx, cy) = crate::agent::ghost_gui::get_cursor_pos();
    let (vx, vy, vw, vh) = virtual_screen_rect();
    let (src_w, src_h, rgba) = capture_rgba(Some([vx, vy, vw, vh]))?;
    if src_w == 0 || src_h == 0 {
        bail!("empty screen frame");
    }
    let (dst_w, dst_h, small) = grid::shrink(&rgba, src_w, src_h, 4, max_width.max(160));
    let mut rgb = Vec::with_capacity(small.len() / 4 * 3);
    for px in small.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut canvas = grid::Canvas {
        px: &mut rgb,
        w: dst_w,
        h: dst_h,
        bpp: 3,
    };
    grid::draw_pointer(
        &mut canvas,
        (cx - vx) as i64 * dst_w as i64 / vw.max(1) as i64,
        (cy - vy) as i64 * dst_h as i64 / vh.max(1) as i64,
    );
    Ok((dst_w, dst_h, rgb, [vx, vy, vw, vh]))
}

fn encode_png(rgba: &[u8], w: u32, h: u32, path: &PathBuf) -> Result<()> {
    use std::io::BufWriter;

    let file = std::fs::File::create(path)?;
    let ref mut bw = BufWriter::new(file);

    let mut encoder = png::Encoder::new(bw, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}
