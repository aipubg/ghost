//! Looking at the screen: a screenshot for the model, remembered with the screen rectangle it
//! shows and the size the model saw, so a point read off that picture lands on the same physical
//! pixel on any DPI, scale or monitor layout (desktop action='click_at', hands.rs).
//!
//! Acting is not done here: Ghost works apps through their controls (hands.rs).

use anyhow::{bail, Context, Result};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::ghost_gui;
use super::provider::Image;

/// A screenshot as the model saw it: the physical rectangle and the image size.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub img_w: u32,
    pub img_h: u32,
    pub at: Instant,
    /// The whole desktop (x, y, w, h) when it was taken: a resolution, scaling or monitor
    /// change since then moves everything, so its pixels no longer point anywhere.
    pub layout: (i32, i32, i32, i32),
}

static LAST: Mutex<Option<Shot>> = Mutex::new(None);
const SHOT_TTL: Duration = Duration::from_secs(15 * 60);
/// Longest image edge sent to a model.
const MAX_EDGE: u32 = 1568;

pub fn remember_shot(x: i32, y: i32, w: u32, h: u32, img_w: u32, img_h: u32) {
    *LAST.lock().unwrap_or_else(|p| p.into_inner()) = Some(Shot {
        x,
        y,
        w: w.max(1),
        h: h.max(1),
        img_w: img_w.max(1),
        img_h: img_h.max(1),
        at: Instant::now(),
        layout: crate::screen::virtual_screen_rect(),
    });
}

/// Pixels of a screenshot taken under another desktop layout point at the wrong place.
/// (Stale observations are refused in DeskDive and open-skydive too.)
fn check_layout(shot: &Shot, now: (i32, i32, i32, i32)) -> Result<()> {
    if shot.layout != now {
        bail!(
            "the screen changed since the last screenshot (resolution, scaling or a monitor: {}x{} then, {}x{} now), \
             so its pixel positions no longer match. Nothing was done; take a new screenshot first.",
            shot.layout.2, shot.layout.3, now.2, now.3
        );
    }
    Ok(())
}

pub fn last_shot() -> Option<Shot> {
    LAST.lock()
        .unwrap_or_else(|p| p.into_inner())
        .filter(|s| s.at.elapsed() < SHOT_TTL)
}

/// Map a point to physical desktop pixels.
/// - `image` (default): pixels of the last screenshot (or Live frame) the model saw
/// - `normalized`: 0..1000 across the whole virtual desktop
/// - `screen`: physical pixels as they are
pub fn to_screen(x: f64, y: f64, space: Option<&str>) -> Result<(i32, i32)> {
    let space = space.unwrap_or("").trim().to_ascii_lowercase();
    match space.as_str() {
        "screen" | "physical" => Ok(ghost_gui::resolve_screen_coords(
            x,
            y,
            Some("screen"),
            None,
            None,
        )),
        "normalized" | "norm" | "0_1000" => Ok(ghost_gui::resolve_screen_coords(
            x,
            y,
            Some("normalized"),
            None,
            None,
        )),
        "" | "image" => {
            let s = last_shot().context("take a screenshot first: coordinates are read from it")?;
            check_layout(&s, crate::screen::virtual_screen_rect())?;
            let fx = (x / s.img_w as f64).clamp(0.0, 1.0);
            let fy = (y / s.img_h as f64).clamp(0.0, 1.0);
            Ok((
                s.x + (fx * (s.w - 1) as f64).round() as i32,
                s.y + (fy * (s.h - 1) as f64).round() as i32,
            ))
        }
        other => bail!("unknown coord_space {other:?}; use image, normalized or screen"),
    }
}

/// The physical point back to pixels of the last screenshot (for reporting).
fn to_image(px: i32, py: i32) -> Option<(i32, i32)> {
    let s = last_shot()?;
    let fx = (px - s.x) as f64 / (s.w - 1).max(1) as f64;
    let fy = (py - s.y) as f64 / (s.h - 1).max(1) as f64;
    if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
        return None;
    }
    Some((
        (fx * s.img_w as f64).round() as i32,
        (fy * s.img_h as f64).round() as i32,
    ))
}

/// Capture the desktop (or a physical region), shrink it to the size the model sees, draw the
/// pointer on that copy (never on the real screen), remember it and encode it.
pub fn screenshot(region: Option<[i32; 4]>) -> Result<(Image, String)> {
    let (vx, vy, vw, vh) = crate::screen::virtual_screen_rect();
    let rect = match region {
        Some([x, y, w, h]) => {
            let x0 = x.clamp(vx, vx + vw - 1);
            let y0 = y.clamp(vy, vy + vh - 1);
            let x1 = (x + w).clamp(x0 + 1, vx + vw);
            let y1 = (y + h).clamp(y0 + 1, vy + vh);
            [x0, y0, x1 - x0, y1 - y0]
        }
        None => [vx, vy, vw, vh],
    };
    let (w, h, rgba) = crate::screen::capture_rgba(Some(rect))?;
    let (iw, ih, mut px) = super::grid::shrink(&rgba, w, h, 4, MAX_EDGE);
    let (cx, cy) = ghost_gui::get_cursor_pos();
    {
        let mut canvas = super::grid::Canvas {
            px: &mut px,
            w: iw,
            h: ih,
            bpp: 4,
        };
        super::grid::draw_pointer(
            &mut canvas,
            (cx - rect[0]) as i64 * iw as i64 / w.max(1) as i64,
            (cy - rect[1]) as i64 * ih as i64 / h.max(1) as i64,
        );
    }
    let (image, ew, eh) = super::tools::encode_for_model(iw, ih, &px)?;
    remember_shot(rect[0], rect[1], w, h, ew, eh);
    let pointer = match to_image(cx, cy) {
        Some((ix, iy)) => format!("pointer at ({ix},{iy}) (red ring)"),
        None => "pointer outside this view".to_owned(),
    };
    let what = if region.is_some() {
        "Part of the screen"
    } else {
        "Screen"
    };
    Ok((
        image,
        format!(
            "{what} {ew}x{eh} px; {pointer}. To act on an app, read it with desktop action='read'."
        ),
    ))
}
