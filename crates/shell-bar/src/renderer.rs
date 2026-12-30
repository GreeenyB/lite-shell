//! Bounded redirected-alpha renderer. GDI text and icons are drawn into black
//! and white scratch DIBs, so RGB coverage can be recovered without treating
//! GDI's undefined alpha bytes as opacity. Neither surface is layered.
use super::{draw_contents, Frame, TipCandidate};
use shell_platform::pixels::{
    checked_pixel_len, over, premultiply, recover_icon, rounded_coverage,
};
use std::{
    cell::RefCell,
    io,
    mem::{size_of, zeroed},
    ptr::null_mut,
    slice,
};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

const MAX_PIXELS: usize = 1_048_576; // per surface, two surfaces <= 8 MiB of bits
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    len: usize,
}
impl Dib {
    unsafe fn new(w: i32, h: i32) -> io::Result<Self> {
        let len = checked_pixel_len(w, h, MAX_PIXELS)
            .ok_or_else(|| io::Error::other("dock alpha surface exceeds bounds"))?;
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp as HGDIOBJ);
            }
            DeleteDC(dc);
            return Err(io::Error::last_os_error());
        }
        let old = SelectObject(dc, bmp as HGDIOBJ);
        if old.is_null() || old as isize == -1 {
            DeleteObject(bmp as HGDIOBJ);
            DeleteDC(dc);
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            dc,
            bmp,
            old,
            bits: bits.cast(),
            len,
        })
    }
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            GdiFlush();
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
            DeleteObject(self.bmp as HGDIOBJ);
        }
    }
}
struct Pair {
    w: i32,
    h: i32,
    black: Dib,
    white: Dib,
}
impl Pair {
    unsafe fn new(w: i32, h: i32) -> io::Result<Self> {
        let black = Dib::new(w, h)?;
        let white = Dib::new(w, h)?;
        Ok(Self { w, h, black, white })
    }
}
thread_local! {static BUFFERS:RefCell<Option<Pair>>=const{RefCell::new(None)};}
pub fn clear() {
    BUFFERS.set(None);
}
fn clip_pixel(pixel: u32, coverage: u8) -> u32 {
    let mul = |n: u32| (n * u32::from(coverage) + 127) / 255;
    mul(pixel & 255)
        | (mul((pixel >> 8) & 255) << 8)
        | (mul((pixel >> 16) & 255) << 16)
        | (mul(pixel >> 24) << 24)
}
unsafe fn solid(dc: HDC, w: i32, h: i32, color: u32) -> io::Result<()> {
    let brush = GetStockObject(DC_BRUSH) as HBRUSH;
    SetDCBrushColor(dc, color);
    let r = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    if FillRect(dc, &r, brush) == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
pub unsafe fn glass(target: HDC, w: i32, h: i32, frame: &Frame) -> io::Result<Vec<TipCandidate>> {
    BUFFERS.with(|b| {
        let mut bufs = b.borrow_mut();
        if bufs.as_ref().is_none_or(|p| p.w != w || p.h != h) {
            // Free old selected surfaces before allocating replacements.
            *bufs = None;
            *bufs = Some(Pair::new(w, h)?);
        }
        let pair = bufs.as_mut().expect("created bounds");
        solid(pair.black.dc, w, h, 0)?;
        let clipped = draw_contents(pair.black.dc, frame, true);
        solid(pair.white.dc, w, h, 0xffffff)?;
        draw_contents(pair.white.dc, frame, false);
        if GdiFlush() == 0 {
            return Err(io::Error::other("GDI flush failed"));
        }
        // Safety: both DIBs are independent native allocations of exactly
        // len top-down BGRA pixels, selected only into our own memory DCs.
        // All queued GDI access is flushed before reading or writing them.
        let black = slice::from_raw_parts_mut(pair.black.bits, pair.black.len);
        let white = slice::from_raw_parts(pair.white.bits, pair.white.len);
        let color = frame.palette.bg;
        let (r, g, b) = (
            (color & 255) as u8,
            ((color >> 8) & 255) as u8,
            ((color >> 16) & 255) as u8,
        );
        let panel = premultiply(r, g, b, 210);
        let edge = if frame.dark {
            premultiply(240, 246, 255, 45)
        } else {
            premultiply(40, 55, 75, 30)
        };
        let radius = frame.radius;
        for (i, (black, white)) in black.iter_mut().zip(white.iter()).enumerate() {
            let x = (i % (w as usize)) as i32;
            let y = (i / (w as usize)) as i32;
            let coverage = rounded_coverage(x, y, w, h, radius);
            if coverage == 0 {
                *black = 0;
                continue;
            }
            let inside = if w > 2 && h > 2 {
                rounded_coverage(x - 1, y - 1, w - 2, h - 2, (radius - 1).max(0))
            } else {
                0
            };
            let base = over(panel, clip_pixel(edge, 255 - inside));
            let content = recover_icon(*black, *white);
            *black = clip_pixel(over(base, content), coverage);
        }
        if BitBlt(target, 0, 0, w, h, pair.black.dc, 0, 0, SRCCOPY) == 0 {
            return Err(io::Error::last_os_error());
        }
        if GdiFlush() == 0 {
            return Err(io::Error::other("GDI presentation flush failed"));
        }
        Ok(clipped)
    })
}
#[cfg(test)]
mod tests {
    use super::clip_pixel;
    #[test]
    fn coverage_zeroes_and_preserves_complete_pixels() {
        assert_eq!(clip_pixel(0xff804020, 0), 0);
        assert_eq!(clip_pixel(0xff804020, 255), 0xff804020);
        assert_eq!(clip_pixel(0xff804020, 128), 0x80402010);
    }
}
