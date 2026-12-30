//! Bounded redirected-alpha renderer. GDI text and icons are drawn into black
//! and white scratch DIBs, so RGB coverage can be recovered without treating
//! GDI's undefined alpha bytes as opacity. Neither surface is layered.
use super::{draw_contents, glass_layers, Frame, TipCandidate};
use crate::composite::Surface;
use shell_platform::pixels::{checked_pixel_len, premultiply, rounded_coverage};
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
        let clipped = draw_contents(pair.black.dc, frame, true, true);
        solid(pair.white.dc, w, h, 0xffffff)?;
        draw_contents(pair.white.dc, frame, false, true);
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
        let panel = premultiply(r, g, b, super::dock::panel_alpha(frame.dark));
        let edge = if frame.dark {
            premultiply(240, 246, 255, 41)
        } else {
            premultiply(40, 55, 75, 41)
        };
        let surface = Surface {
            w,
            h,
            radius: frame.radius,
            panel,
            edge,
        };
        let layers = glass_layers(frame);
        let mut layer_index = 0usize;
        for (i, (black, white)) in black.iter_mut().zip(white.iter()).enumerate() {
            let x = (i % (w as usize)) as i32;
            let y = (i / (w as usize)) as i32;
            if x == 0 {
                layer_index = 0;
            }
            while layer_index < layers.len() && x >= layers[layer_index].right {
                layer_index += 1;
            }
            let mut layer_pixel = 0;
            if let Some(layer) = layers
                .get(layer_index)
                .filter(|l| x >= l.left && x < l.right && y >= l.top && y < l.bottom)
            {
                let cov = rounded_coverage(
                    x - layer.left,
                    y - layer.top,
                    layer.right - layer.left,
                    layer.bottom - layer.top,
                    layer.radius,
                );
                let alpha = ((u16::from(layer.alpha) * u16::from(cov) + 127) / 255) as u8;
                let rgb = layer.color;
                layer_pixel = premultiply(rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8, alpha);
            }
            *black = surface.pixel(x, y, layer_pixel, *black, *white);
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
