//! Bounded native DIB pixel math. Packed u32 is little-endian BGRA in memory.
//! Every pixel we produce has color channels <= alpha; alpha zero means RGB
//! zero. Rasterizers may provide black/white composites with undefined alpha.
pub type Premul = u32;

#[inline]
fn mul255(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

#[inline]
fn pack(r: u8, g: u8, b: u8, a: u8) -> Premul {
    (u32::from(a) << 24)
        | (u32::from(r.min(a)) << 16)
        | (u32::from(g.min(a)) << 8)
        | u32::from(b.min(a))
}

#[inline]
fn channels(p: u32) -> (u8, u8, u8, u8) {
    ((p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8)
}

#[inline]
pub fn premultiply(r: u8, g: u8, b: u8, a: u8) -> Premul {
    pack(mul255(r, a), mul255(g, a), mul255(b, a), a)
}

/// Source-over: place src over dst. A raw malformed input cannot produce
/// channels outside the valid premultiplied range.
#[inline]
pub fn over(dst: Premul, src: Premul) -> Premul {
    let (dr, dg, db, da) = channels(dst);
    let (sr, sg, sb, sa) = channels(src);
    let inv = 255 - sa;
    let a = sa.saturating_add(mul255(da, inv));
    let mix = |d: u8, s: u8| s.min(sa).saturating_add(mul255(d.min(da), inv));
    pack(mix(dr, sr), mix(dg, sg), mix(db, sb), a)
}

#[inline]
pub fn blend_coverage(dst: Premul, r: u8, g: u8, b: u8, coverage: u8) -> Premul {
    over(dst, premultiply(r, g, b, coverage))
}

/// Coverage from a white-on-black monochrome/antialiased GDI mask.
/// Ignore the unspecified high byte of the DIB.
#[inline]
pub fn mask_coverage(mask: u32) -> u8 {
    let (r, g, b, _) = channels(mask);
    r.max(g).max(b)
}

/// Recover a source from matching black/white GDI composites.
/// For source-over onto black Cb = Cpremul; onto white Cw = Cpremul+1-A.
/// Channel disagreement from rounding/legacy icons is bounded and clamped;
/// the result is always valid premultiplied BGRA, never undefined alpha.
#[inline]
pub fn recover_icon(black: u32, white: u32) -> Premul {
    let (br, bg, bb, _) = channels(black);
    let (wr, wg, wb, _) = channels(white);
    let difference = (u16::from(wr.saturating_sub(br))
        + u16::from(wg.saturating_sub(bg))
        + u16::from(wb.saturating_sub(bb))
        + 1)
        / 3;
    let a = (255 - difference as u8).max(br).max(bg).max(bb);
    pack(br, bg, bb, a)
}

/// Pixel-center 2x2 coverage in a rounded rectangle. Coordinates are local
/// to the DIB. Invalid geometry or any pixel outside the rect is transparent.
/// The interior fast path avoids sampling every pixel of a large panel.
pub fn rounded_coverage(x: i32, y: i32, width: i32, height: i32, radius: i32) -> u8 {
    if width <= 0 || height <= 0 || x < 0 || y < 0 || x >= width || y >= height {
        return 0;
    }
    let r = radius.max(0).min(width / 2).min(height / 2);
    if r == 0 || (x >= r && x < width - r) || (y >= r && y < height - r) {
        return 255;
    }
    // Max i32 input times four fits i64, but the squared distance can
    // exceed i64. Wide intermediates keep this helper safe even for bad input.
    let r = i128::from(r) * 4;
    let w = i128::from(width) * 4;
    let h = i128::from(height) * 4;
    let x = i128::from(x) * 4;
    let y = i128::from(y) * 4;
    let mut hits = 0u16;
    for dy in [1, 3] {
        for dx in [1, 3] {
            let sx = x + dx;
            let sy = y + dy;
            let ax = sx - sx.clamp(r, w - r);
            let ay = sy - sy.clamp(r, h - r);
            if ax * ax + ay * ay <= r * r {
                hits += 1;
            }
        }
    }
    ((hits * 255 + 2) / 4) as u8
}

/// Validate element count before allocating a 32-bit DIB or slice.
pub fn checked_pixel_len(width: i32, height: i32, max_pixels: usize) -> Option<usize> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let n = (width as usize).checked_mul(height as usize)?;
    (n <= max_pixels && n <= isize::MAX as usize / 4).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid(p: Premul) -> bool {
        let (r, g, b, a) = channels(p);
        r <= a && g <= a && b <= a
    }
    #[test]
    fn premultiplies_and_transparent_is_zero() {
        assert_eq!(premultiply(255, 120, 1, 0), 0);
        assert_eq!(premultiply(255, 0, 100, 128), 0x80800032);
        assert_eq!(premultiply(12, 34, 56, 255), 0xff0c2238);
        for a in 0..=255 {
            assert!(valid(premultiply(255, 193, 29, a)));
        }
    }
    #[test]
    fn source_over_keeps_rgba_bounds() {
        let d = premultiply(0, 0, 255, 128);
        let s = premultiply(255, 0, 0, 128);
        assert_eq!(over(d, s), 0xc0800040);
        assert_eq!(over(d, 0), d);
        assert_eq!(over(0, s), s);
        assert_eq!(blend_coverage(0, 255, 255, 255, 0), 0);
        for da in 0..=255 {
            for sa in 0..=255 {
                assert!(valid(over(
                    premultiply(255, 0, 155, da),
                    premultiply(0, 255, 200, sa)
                )));
            }
        }
    }
    #[test]
    fn recover_black_white_composites() {
        assert_eq!(recover_icon(0, 0x00ffffff), 0);
        assert_eq!(recover_icon(0x00123456, 0x00123456), 0xff123456);
        assert_eq!(recover_icon(0x00800000, 0x00ff7f7f), 0x80800000);
        assert!(valid(recover_icon(0xffa01177, 0x0000ffff)));
        assert_eq!(mask_coverage(0x00204020), 64);
    }
    #[test]
    fn rounded_edges_and_bad_geometry() {
        assert_eq!(rounded_coverage(0, 0, 100, 40, 12), 0);
        assert_eq!(rounded_coverage(50, 20, 100, 40, 12), 255);
        assert_eq!(rounded_coverage(99, 39, 100, 40, 12), 0);
        assert_eq!(rounded_coverage(-1, 0, 100, 40, 12), 0);
        assert_eq!(rounded_coverage(100, 0, 100, 40, 12), 0);
        assert_eq!(rounded_coverage(0, 0, 0, 1, 1), 0);
        assert_eq!(rounded_coverage(0, 0, 1, 1, 1), 255);
        for y in 0..20 {
            for x in 0..20 {
                let a = rounded_coverage(x, y, 20, 20, 9);
                assert_eq!(a, rounded_coverage(19 - x, y, 20, 20, 9));
                assert!(valid(premultiply(200, 40, 100, a)));
            }
        }
        let _ = rounded_coverage(0, 0, i32::MAX, i32::MAX, i32::MAX);
    }
    #[test]
    fn pixel_count_is_bounded() {
        assert_eq!(checked_pixel_len(1920, 64, 1920 * 64), Some(1920 * 64));
        assert_eq!(checked_pixel_len(-1, 2, 9999), None);
        assert_eq!(checked_pixel_len(0, 1, 9999), None);
        assert_eq!(checked_pixel_len(100, 100, 9999), None);
        assert_eq!(checked_pixel_len(i32::MAX, i32::MAX, usize::MAX), None);
    }
}
