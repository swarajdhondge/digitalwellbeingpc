//! The icon of a program (door `apps.icon`, 2.x `AppIconService`: the icon of the program file). The helper runs as the user,
//! knows the program path of the front app, and reads the icon once for each app: `PrivateExtractIconsW` at 48 by 48, then
//! the large icon of `ExtractIconExW`, then the icon of the shell (which has a plain icon for a program with none of its own).
//! The icon bitmap is read with `GetDIBits` into RGBA and written as a PNG. The answer holds the image only, never the path.

use super::process::wide;
use pulse_sys::icon::png_from_rgba;
use pulse_sys::AppIcon;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows_sys::Win32::UI::Shell::{ExtractIconExW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO};

/// The width and height asked for. The icon of a program that has no 48 pixel picture is scaled by Windows.
const SIZE: i32 = 48;

/// The icon of the program at `path` as a PNG, or `None` when Windows gives none.
pub fn app_icon(path: &str) -> Option<AppIcon> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let w = wide(path);
    // SAFETY: `w` is a zero ended UTF-16 text that lives through the calls; each call gets room for one icon handle; a handle
    // that a call gave is destroyed once, after it was read.
    unsafe {
        let mut icon: HICON = null_mut();
        let got = PrivateExtractIconsW(w.as_ptr(), 0, SIZE, SIZE, &mut icon, null_mut(), 1, 0);
        if got == 0 || got == u32::MAX || icon.is_null() {
            icon = null_mut();
            if ExtractIconExW(w.as_ptr(), 0, &mut icon, null_mut(), 1) == 0 || icon.is_null() {
                icon = null_mut();
                let mut info: SHFILEINFOW = zeroed();
                if SHGetFileInfoW(w.as_ptr(), 0, &mut info, size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON) != 0 {
                    icon = info.hIcon;
                }
            }
        }
        if icon.is_null() {
            return None;
        }
        let png = icon_to_png(icon);
        DestroyIcon(icon);
        png.map(|data| AppIcon { mime: "image/png", data })
    }
}

/// One bitmap of an icon as top-down 32 bit B, G, R, A pixels.
fn read_bgra(hdc: HDC, bitmap: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
    // SAFETY: an all zero BITMAPINFO is a valid start value; `buf` has room for `w * h` 32 bit pixels, the size that the header says.
    unsafe {
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // A negative height asks for the rows from the top.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(hdc, bitmap, 0, h as u32, buf.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
        if lines == 0 {
            None
        } else {
            Some(buf)
        }
    }
}

fn icon_to_png(icon: HICON) -> Option<Vec<u8>> {
    // SAFETY: `info` is filled by GetIconInfo; the two bitmaps that it made are ours and are deleted once, after they were read.
    let (rgba, color, mask) = unsafe {
        let mut info: ICONINFO = zeroed();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        (read_rgba(info.hbmColor, info.hbmMask), info.hbmColor, info.hbmMask)
    };
    // SAFETY: see above; a null handle is skipped.
    unsafe {
        if !color.is_null() {
            DeleteObject(color);
        }
        if !mask.is_null() {
            DeleteObject(mask);
        }
    }
    let (w, h, pixels) = rgba?;
    png_from_rgba(w, h, &pixels)
}

fn read_rgba(color: HBITMAP, mask: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    // A black and white icon has no colour bitmap: it is skipped (the letter shows instead).
    if color.is_null() {
        return None;
    }
    // SAFETY: `bm` is filled by GetObjectW for the colour bitmap; the screen DC is released before the end.
    let (w, h, hdc) = unsafe {
        let mut bm: BITMAP = zeroed();
        if GetObjectW(color, size_of::<BITMAP>() as i32, (&mut bm as *mut BITMAP).cast()) == 0 {
            return None;
        }
        (bm.bmWidth, bm.bmHeight, GetDC(null_mut()))
    };
    if w <= 0 || h <= 0 || w > 256 || h > 256 || hdc.is_null() {
        if !hdc.is_null() {
            // SAFETY: made by GetDC above, released once.
            unsafe { ReleaseDC(null_mut(), hdc) };
        }
        return None;
    }
    let mut px = read_bgra(hdc, color, w, h);
    // An old icon has no alpha channel: the mask says which pixels are drawn (black in the mask) and which are not.
    if px.as_ref().is_some_and(|p| p.chunks_exact(4).all(|c| c[3] == 0)) && !mask.is_null() {
        if let (Some(p), Some(m)) = (px.as_mut(), read_bgra(hdc, mask, w, h)) {
            for (c, mc) in p.chunks_exact_mut(4).zip(m.chunks_exact(4)) {
                c[3] = if mc[0] == 0 { 255 } else { 0 };
            }
        }
    }
    // SAFETY: made by GetDC above, released once.
    unsafe { ReleaseDC(null_mut(), hdc) };
    let mut px = px?;
    for c in px.chunks_exact_mut(4) {
        c.swap(0, 2);
    }
    Some((w as u32, h as u32, px))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_types::icon::is_image;

    #[test]
    fn explorer_has_an_icon() {
        let icon = app_icon(r"C:\Windows\explorer.exe").expect("an icon for explorer.exe");
        assert_eq!(icon.mime, "image/png");
        assert!(is_image(icon.mime, &icon.data));
        // The pixels are stored, so the file is at least as long as one 16 by 16 picture.
        assert!(icon.data.len() > 16 * 16 * 4);
    }

    #[test]
    fn a_missing_file_gives_a_plain_answer() {
        // Windows may give the plain icon of the shell for a path that does not exist, or none; either is fine, never a crash.
        let _ = app_icon(r"C:\no\such\program.exe");
        assert!(app_icon("").is_none());
    }
}
