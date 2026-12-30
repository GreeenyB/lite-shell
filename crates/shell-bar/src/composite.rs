//! Actual alpha composition used by the Windows dual-DIB renderer, with portable tests.
use shell_platform::pixels::{over, recover_icon, rounded_coverage};
pub(crate) fn clip_pixel(pixel: u32, coverage: u8) -> u32 {
    let mul = |n: u32| (n * u32::from(coverage) + 127) / 255;
    mul(pixel & 255)
        | (mul((pixel >> 8) & 255) << 8)
        | (mul((pixel >> 16) & 255) << 16)
        | (mul(pixel >> 24) << 24)
}
#[derive(Clone, Copy)]
pub(crate) struct Surface {
    pub w: i32,
    pub h: i32,
    pub radius: i32,
    pub panel: u32,
    pub edge: u32,
}
impl Surface {
    pub fn pixel(self, x: i32, y: i32, layer: u32, black: u32, white: u32) -> u32 {
        let coverage = rounded_coverage(x, y, self.w, self.h, self.radius);
        if coverage == 0 {
            return 0;
        }
        let inside = if self.w > 2 && self.h > 2 {
            rounded_coverage(
                x - 1,
                y - 1,
                self.w - 2,
                self.h - 2,
                (self.radius - 1).max(0),
            )
        } else {
            0
        };
        let base = over(over(self.panel, clip_pixel(self.edge, 255 - inside)), layer);
        clip_pixel(over(base, recover_icon(black, white)), coverage)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use shell_platform::pixels::premultiply;
    fn valid(p: u32) -> bool {
        let a = p >> 24;
        [p & 255, (p >> 8) & 255, (p >> 16) & 255]
            .into_iter()
            .all(|v| v <= a)
    }
    #[test]
    fn actual_surface_corners_zero_and_border_thin_at_common_dpi() {
        for dpi in [96, 120, 144, 192] {
            let w = 320 * dpi / 96;
            let h = 48 * dpi / 96;
            let radius = 20 * dpi / 96;
            let s = Surface {
                w,
                h,
                radius,
                panel: premultiply(18, 22, 30, 0xa5),
                edge: premultiply(255, 255, 255, 41),
            };
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                // Even opaque GDI data outside rounded coverage is discarded.
                assert_eq!(s.pixel(x, y, 0, 0xffffff, 0xffffff), 0);
            }
            let middle = s.pixel(w / 2, h / 2, 0, 0, 0xffffff);
            assert_eq!(middle, s.panel);
            let edge = s.pixel(w / 2, 0, 0, 0, 0xffffff);
            assert!(edge >> 24 > middle >> 24 && edge >> 24 < 255);
            for y in 0..h {
                for x in 0..w {
                    assert!(valid(s.pixel(x, y, 0, 0x00334455, 0x00aabbcc)));
                }
            }
        }
    }
    #[test]
    fn active_layer_translucent_but_content_remains_visible() {
        let s = Surface {
            w: 100,
            h: 48,
            radius: 20,
            panel: premultiply(18, 22, 30, 0xa5),
            edge: premultiply(255, 255, 255, 41),
        };
        let center = s.pixel(50, 24, 0, 0, 0xffffff);
        let active = s.pixel(50, 24, premultiply(255, 255, 255, 31), 0, 0xffffff);
        let hovered = s.pixel(50, 24, premultiply(255, 255, 255, 20), 0, 0xffffff);
        assert!(center >> 24 < hovered >> 24 && hovered >> 24 < active >> 24 && active >> 24 < 255);
        assert_eq!(s.pixel(50, 24, 0, 0x0060cdff, 0x0060cdff), 0xff60cdff);
        assert!(valid(active) && valid(hovered));
    }
}
