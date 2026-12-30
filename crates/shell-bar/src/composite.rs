//! Actual alpha composition used by the Windows dual-DIB renderer, with portable tests.
use shell_platform::pixels::{over, premultiply, recover_icon, rounded_coverage};
pub(crate) fn clip_pixel(pixel: u32, coverage: u8) -> u32 {
    let mul = |n: u32| (n * u32::from(coverage) + 127) / 255;
    mul(pixel & 255)
        | (mul((pixel >> 8) & 255) << 8)
        | (mul((pixel >> 16) & 255) << 16)
        | (mul(pixel >> 24) << 24)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Band {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
/// Region scan bands match all nonzero CPU coverage exactly.  Since the
/// dock's height is limited, the list is bounded by at most one band per row.
pub(crate) fn mask_bands(w: i32, h: i32, radius: i32) -> Vec<Band> {
    if w <= 0 || !(1..=232).contains(&h) {
        return Vec::new();
    }
    let radius = radius.clamp(0, w / 2).min(h / 2);
    let mut bands: Vec<Band> = Vec::new();
    for y in 0..h {
        // Interior and the first nonzero rounded edge define a symmetric span.
        let left = (0..=radius)
            .find(|&x| rounded_coverage(x, y, w, h, radius) > 0)
            .unwrap_or(w);
        let right = w - left;
        if right <= left {
            continue;
        }
        if let Some(b) = bands
            .last_mut()
            .filter(|b| b.left == left && b.right == right && b.bottom == y)
        {
            b.bottom = y + 1;
        } else {
            bands.push(Band {
                left,
                top: y,
                right,
                bottom: y + 1,
            });
        }
    }
    bands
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
    pub(crate) fn for_row(w: i32, h: i32, radius: i32, color: u32, dark: bool, y: i32) -> Self {
        let (r, g, b) = (color as u8, (color >> 8) as u8, (color >> 16) as u8);
        let panel = premultiply(r, g, b, super::dock::panel_alpha(dark, y, h));
        let a = super::dock::rim_alpha(y, h);
        let edge = if dark {
            premultiply(240, 246, 255, a)
        } else {
            premultiply(40, 55, 75, a)
        };
        Self {
            w,
            h,
            radius,
            panel,
            edge,
        }
    }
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
    fn valid(p: u32) -> bool {
        let a = p >> 24;
        [p & 255, (p >> 8) & 255, (p >> 16) & 255]
            .into_iter()
            .all(|v| v <= a)
    }
    #[test]
    fn actual_surface_corners_and_region_match_100_through_200_percent() {
        for dpi in [96, 120, 144, 192] {
            let w = 320 * dpi / 96;
            let h = 48 * dpi / 96;
            let radius = 14 * dpi / 96;
            let bands = mask_bands(w, h, radius);
            assert!(bands.len() <= h as usize && !bands.is_empty());
            let color = crate::dock::panel_color(true);
            for y in 0..h {
                let s = Surface::for_row(w, h, radius, color, true, y);
                for x in 0..w {
                    let in_region = bands
                        .iter()
                        .any(|b| x >= b.left && x < b.right && y >= b.top && y < b.bottom);
                    let cov = rounded_coverage(x, y, w, h, radius);
                    assert_eq!(in_region, cov > 0, "region mismatch at {x},{y} DPI {dpi}");
                    let p = s.pixel(x, y, 0, 0x00334455, 0x00aabbcc);
                    assert!(valid(p));
                    if !in_region {
                        assert_eq!(p, 0);
                    }
                }
            }
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                let s = Surface::for_row(w, h, radius, color, true, y);
                assert_eq!(s.pixel(x, y, 0, 0xffffff, 0xffffff), 0);
            }
            let mid = Surface::for_row(w, h, radius, color, true, h / 2);
            assert_eq!(mid.pixel(w / 2, h / 2, 0, 0, 0xffffff), mid.panel);
            let top = Surface::for_row(w, h, radius, color, true, 0);
            let edge = top.pixel(w / 2, 0, 0, 0, 0xffffff);
            assert!(edge >> 24 > top.panel >> 24 && edge >> 24 < 255);
            let bottom = Surface::for_row(w, h, radius, color, true, h - 1);
            assert_eq!(top.edge >> 24, 36);
            assert_eq!(bottom.edge >> 24, 13);
            assert!(bottom.panel >> 24 > top.panel >> 24);
        }
        assert!(mask_bands(100, 0, 20).is_empty());
        assert!(mask_bands(100, 233, 20).is_empty());
    }
    #[test]
    fn active_layer_translucent_but_content_remains_visible() {
        let s = Surface::for_row(100, 48, 14, crate::dock::panel_color(true), true, 24);
        let center = s.pixel(50, 24, 0, 0, 0xffffff);
        let active = s.pixel(50, 24, premultiply(255, 255, 255, 31), 0, 0xffffff);
        let hovered = s.pixel(50, 24, premultiply(255, 255, 255, 20), 0, 0xffffff);
        assert!(center >> 24 < hovered >> 24 && hovered >> 24 < active >> 24 && active >> 24 < 255);
        assert_eq!(s.pixel(50, 24, 0, 0x0060cdff, 0x0060cdff), 0xff60cdff);
        assert!(valid(active) && valid(hovered));
    }
}
