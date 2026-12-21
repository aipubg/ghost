//! Pictures for models: making a screen capture small enough to send, and marking the pointer on
//! that copy (never on the real screen).
//!
//! There used to be a labelled click grid here (cells "C7", zoomed boxes "C7:27"). Ghost no longer
//! clicks by reading positions off pictures: it works an app through its controls (hands.rs).

/// Pixels as RGB (3) or RGBA (4) bytes per pixel.
pub struct Canvas<'a> {
    pub px: &'a mut [u8],
    pub w: u32,
    pub h: u32,
    pub bpp: usize,
}

impl Canvas<'_> {
    pub fn blend(&mut self, x: i64, y: i64, col: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            return;
        }
        let i = (y as usize * self.w as usize + x as usize) * self.bpp;
        if i + 2 >= self.px.len() {
            return;
        }
        for c in 0..3 {
            self.px[i + c] = (self.px[i + c] as f32 * (1.0 - a) + col[c] as f32 * a) as u8;
        }
    }
}

/// Mark the pointer with a red ring.
pub fn draw_pointer(c: &mut Canvas, cx: i64, cy: i64) {
    let r_out = ((c.w.max(c.h) as f64) / 110.0).clamp(7.0, 22.0);
    let r_in = r_out - (r_out / 5.0).max(2.0);
    let r = r_out.ceil() as i64;
    for dy in -r..=r {
        for dx in -r..=r {
            let d = ((dx * dx + dy * dy) as f64).sqrt();
            if d <= r_out && d >= r_in {
                c.blend(cx + dx, cy + dy, [255, 40, 40], 1.0);
            }
        }
    }
}

/// Box-filter shrink so the longer side is at most `max_edge` (text stays legible).
pub fn shrink(src: &[u8], sw: u32, sh: u32, bpp: usize, max_edge: u32) -> (u32, u32, Vec<u8>) {
    let scale = (max_edge as f64 / sw.max(sh).max(1) as f64).min(1.0);
    if scale >= 1.0 {
        return (sw, sh, src.to_vec());
    }
    let (dw, dh) = (
        ((sw as f64 * scale).round() as u32).max(1),
        ((sh as f64 * scale).round() as u32).max(1),
    );
    let mut out = vec![0u8; dw as usize * dh as usize * bpp];
    for y in 0..dh {
        let y0 = (y as u64 * sh as u64 / dh as u64) as u32;
        let y1 = (((y + 1) as u64 * sh as u64 / dh as u64) as u32)
            .max(y0 + 1)
            .min(sh);
        for x in 0..dw {
            let x0 = (x as u64 * sw as u64 / dw as u64) as u32;
            let x1 = (((x + 1) as u64 * sw as u64 / dw as u64) as u32)
                .max(x0 + 1)
                .min(sw);
            let mut acc = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = (sy as usize * sw as usize + sx as usize) * bpp;
                    for c in 0..bpp {
                        acc[c] += src[p + c] as u64;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            let o = (y as usize * dw as usize + x as usize) * bpp;
            for c in 0..bpp {
                out[o + c] = (acc[c] / n) as u8;
            }
        }
    }
    (dw, dh, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_and_pointer_stay_inside_the_buffer() {
        let (w, h) = (3000u32, 2000u32);
        let src = vec![128u8; (w * h * 3) as usize];
        let (sw, sh, mut px) = shrink(&src, w, h, 3, 300);
        assert_eq!((sw, sh), (300, 200));
        draw_pointer(
            &mut Canvas {
                px: &mut px,
                w: sw,
                h: sh,
                bpp: 3,
            },
            299,
            199,
        );
        draw_pointer(
            &mut Canvas {
                px: &mut px,
                w: sw,
                h: sh,
                bpp: 3,
            },
            -50,
            5000,
        );
        assert!(px.iter().any(|v| *v != 128));
    }
}
