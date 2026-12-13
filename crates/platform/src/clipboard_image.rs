//! Cross-platform clipboard image reader returning PNG bytes for note attachments.

/// Reads an image from the OS clipboard and encodes it as PNG bytes.
/// Returns `None` when the clipboard does not contain an image (e.g. plain text).
pub fn read_clipboard_image_png() -> Option<Vec<u8>> {
    #[cfg(target_os = "windows")]
    {
        read_clipboard_image_windows()
    }
    #[cfg(target_os = "macos")]
    {
        read_clipboard_image_macos()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

#[cfg(target_os = "windows")]
fn read_clipboard_image_windows() -> Option<Vec<u8>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardFormatNameW, OpenClipboard,
    };

    const CF_DIB: u32 = 8;
    const CF_DIBV5: u32 = 17;
    const MAX_CLIPBOARD_IMG_BYTES: usize = 32 * 1024 * 1024;

    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }

        let mut png_fmt: u32 = 0;
        let mut has_dib = false;
        let mut has_dibv5 = false;
        let mut fmt = EnumClipboardFormats(0);
        let mut name_buf = [0u16; 64];
        while fmt != 0 {
            if fmt == CF_DIB {
                has_dib = true;
            } else if fmt == CF_DIBV5 {
                has_dibv5 = true;
            } else {
                let len = GetClipboardFormatNameW(fmt, name_buf.as_mut_ptr(), name_buf.len() as i32);
                if len > 0 {
                    let name = String::from_utf16_lossy(&name_buf[..len as usize]);
                    if name.eq_ignore_ascii_case("PNG") || name.eq_ignore_ascii_case("image/png") {
                        png_fmt = fmt;
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }

        // 1. Prefer native PNG format if present (zero re-encoding, preserves exact alpha)
        if png_fmt != 0 {
            if let Some(raw) = copy_clipboard_bytes(png_fmt, MAX_CLIPBOARD_IMG_BYTES) {
                if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
                    CloseClipboard();
                    return Some(raw);
                }
            }
        }

        // 2. Fallback to CF_DIBV5 or CF_DIB (Windows Snipping Tool, PrintScreen, browsers)
        let dib_bytes = if has_dibv5 {
            copy_clipboard_bytes(CF_DIBV5, MAX_CLIPBOARD_IMG_BYTES)
        } else {
            None
        }
        .or_else(|| {
            if has_dib {
                copy_clipboard_bytes(CF_DIB, MAX_CLIPBOARD_IMG_BYTES)
            } else {
                None
            }
        });

        CloseClipboard();
        let dib = dib_bytes?;
        encode_dib_to_png(&dib)
    }
}

#[cfg(target_os = "windows")]
unsafe fn copy_clipboard_bytes(format: u32, max_bytes: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::DataExchange::GetClipboardData;
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    let handle = GetClipboardData(format);
    if handle.is_null() {
        return None;
    }
    let size = GlobalSize(handle);
    if size == 0 || size > max_bytes {
        return None;
    }
    let ptr = GlobalLock(handle) as *const u8;
    if ptr.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(ptr, size);
    let out = slice.to_vec();
    GlobalUnlock(handle);
    Some(out)
}

#[cfg(target_os = "windows")]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[cfg(target_os = "windows")]
fn read_i32_le(buf: &[u8], off: usize) -> Option<i32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(bytes))
}

#[cfg(target_os = "windows")]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

/// Converts a Windows BITMAPINFOHEADER / BITMAPV5HEADER DIB buffer (24/32bpp) into PNG bytes.
#[cfg(target_os = "windows")]
fn encode_dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;

    if dib.len() < 40 {
        return None;
    }
    let header_size = read_u32_le(dib, 0)? as usize;
    if header_size < 40 || header_size > dib.len() {
        return None;
    }
    let width_i = read_i32_le(dib, 4)?;
    let height_i = read_i32_le(dib, 8)?;
    let bit_count = read_u16_le(dib, 14)?;
    let compression = read_u32_le(dib, 16)?;
    let clr_used = read_u32_le(dib, 32)? as usize;

    if width_i <= 0 || height_i == 0 || width_i > 12_000 || height_i.abs() > 12_000 {
        return None;
    }
    let width = width_i as u32;
    let height = height_i.unsigned_abs();
    let top_down = height_i < 0;

    if bit_count != 24 && bit_count != 32 {
        return None;
    }
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return None;
    }

    let extra_masks = if compression == BI_BITFIELDS && header_size == 40 {
        12usize
    } else {
        0usize
    };
    let palette_bytes = clr_used.saturating_mul(4);
    let pixel_offset = header_size.checked_add(extra_masks)?.checked_add(palette_bytes)?;
    let pixels = dib.get(pixel_offset..)?;

    let bytes_per_px = (bit_count / 8) as usize;
    let stride = ((width as usize * bytes_per_px) + 3) & !3;
    let needed = stride.checked_mul(height as usize)?;
    if pixels.len() < needed {
        return None;
    }

    // Detect if 32bpp DIB actually carries non-zero alpha (Snipping Tool often sets alpha=0)
    let mut has_nonzero_alpha = false;
    if bit_count == 32 {
        'scan: for y in 0..height as usize {
            let row = &pixels[y * stride..y * stride + width as usize * 4];
            for px in row.chunks_exact(4) {
                if px[3] != 0 {
                    has_nonzero_alpha = true;
                    break 'scan;
                }
            }
        }
    }

    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height as usize {
        let src_y = if top_down { y } else { (height as usize - 1) - y };
        let src_row = &pixels[src_y * stride..src_y * stride + width as usize * bytes_per_px];
        let dst_row = &mut rgba[y * width as usize * 4..(y + 1) * width as usize * 4];
        for x in 0..width as usize {
            let s = x * bytes_per_px;
            let d = x * 4;
            dst_row[d] = src_row[s + 2];     // R
            dst_row[d + 1] = src_row[s + 1]; // G
            dst_row[d + 2] = src_row[s];     // B
            dst_row[d + 3] = if bit_count == 32 && has_nonzero_alpha {
                src_row[s + 3]
            } else {
                255
            };
        }
    }

    let img = image::RgbaImage::from_raw(width, height, rgba)?;
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .ok()?;
    Some(cursor.into_inner())
}

#[cfg(target_os = "macos")]
fn read_clipboard_image_macos() -> Option<Vec<u8>> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("asrq_clip_{ts}.png"));
    let path_str = tmp.to_string_lossy().replace('"', "\\\"");
    let script = format!(
        "try\nset d to the clipboard as «class PNGf»\nset f to open for access POSIX file \"{path_str}\" with write permission\nwrite d to f\nclose access f\non error\nreturn \"ERR\"\nend try"
    );
    let out = std::process::Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .output()
        .ok()?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() == "ERR" {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let bytes = std::fs::read(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    bytes.filter(|b| b.starts_with(&[0x89, b'P', b'N', b'G']))
}
