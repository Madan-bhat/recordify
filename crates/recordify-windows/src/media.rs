use std::path::Path;

use recordify_core::CaptureError;

/// Duration in seconds of a local MP4, or `None` if it can't be read from the `mvhd` box.
pub fn duration(path: &Path) -> Option<f64> {
    let data = std::fs::read(path).ok()?;
    find_mvhd_duration(&data)
}

fn find_mvhd_duration(data: &[u8]) -> Option<f64> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        if size < 8 || pos + size > data.len() {
            break;
        }
        if &data[pos + 4..pos + 8] == b"moov" {
            return walk_mvhd(&data[pos + 8..pos + size]);
        }
        pos += size;
    }
    None
}

fn walk_mvhd(data: &[u8]) -> Option<f64> {
    let mut pos = 0usize;
    while pos + 8 <= data.len() {
        let size = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        if size < 8 || pos + size > data.len() {
            break;
        }
        let typ = &data[pos + 4..pos + 8];
        if typ == b"mvhd" && size >= 28 {
            let body = &data[pos + 8..pos + size];
            let version = *body.first()?;
            if version == 0 && body.len() >= 20 {
                let timescale = u32::from_be_bytes(body[12..16].try_into().ok()?);
                let duration = u32::from_be_bytes(body[16..20].try_into().ok()?);
                if timescale > 0 {
                    return Some(f64::from(duration) / f64::from(timescale));
                }
            } else if version == 1 && body.len() >= 32 {
                // v1: creation/modification are 64-bit, then timescale (32) + duration (64).
                let timescale = u32::from_be_bytes(body[20..24].try_into().ok()?);
                let duration = u64::from_be_bytes(body[24..32].try_into().ok()?);
                if timescale > 0 {
                    return Some(duration as f64 / f64::from(timescale));
                }
            }
        } else if matches!(typ, b"trak" | b"mdia" | b"minf" | b"stbl") {
            if let Some(d) = walk_mvhd(&data[pos + 8..pos + size]) {
                return Some(d);
            }
        }
        pos += size;
    }
    None
}

/// Writes a JPEG poster frame (≈0.5 s in, else first frame) no wider than `max_width`.
pub fn write_thumbnail(video: &Path, output: &Path, max_width: f64) -> Result<(), CaptureError> {
    #[cfg(windows)]
    {
        return write_thumbnail_mf(video, output, max_width);
    }
    #[cfg(not(windows))]
    {
        let _ = (video, output, max_width);
        Err(CaptureError::new("Thumbnails aren't available on this platform yet."))
    }
}

#[cfg(windows)]
fn write_thumbnail_mf(video: &Path, output: &Path, max_width: f64) -> Result<(), CaptureError> {
    use std::io::Cursor;

    use image::imageops::FilterType;
    use image::{DynamicImage, ImageFormat, RgbaImage};
    use windows::core::{GUID, HSTRING, PROPVARIANT};
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
        MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
        MFSTARTUP_FULL, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    let max_w = max_width.max(64.0) as u32;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)
            .map_err(|e| CaptureError::new(format!("Media Foundation startup failed: {e}")))?;

        let result = (|| -> Result<(), CaptureError> {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2)
                .map_err(|e| CaptureError::new(format!("MFCreateAttributes: {e}")))?;
            let attrs = attrs.ok_or_else(|| CaptureError::new("MFCreateAttributes returned null"))?;
            attrs
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .map_err(|e| CaptureError::new(format!("Enable video processing: {e}")))?;

            let path = HSTRING::from(video.as_os_str());
            let reader: IMFSourceReader = MFCreateSourceReaderFromURL(&path, &attrs)
                .map_err(|e| CaptureError::new(format!("Couldn't open clip for thumbnail: {e}")))?;

            let media_type = MFCreateMediaType()
                .map_err(|e| CaptureError::new(format!("MFCreateMediaType: {e}")))?;
            media_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| CaptureError::new(format!("SetGUID major: {e}")))?;
            media_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(|e| CaptureError::new(format!("SetGUID subtype: {e}")))?;

            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            reader
                .SetCurrentMediaType(stream, None, &media_type)
                .map_err(|e| CaptureError::new(format!("SetCurrentMediaType: {e}")))?;

            // Prefer ~0.5 s in (matches echoclip / macOS); fall back to the first frame.
            let mut rgba = None;
            for seconds in [0.5_f64, 0.0] {
                let pos_hns = (seconds * 10_000_000.0) as i64;
                let var = PROPVARIANT::from(pos_hns);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &var);
                match read_rgb32_frame(&reader, stream) {
                    Ok(frame) => {
                        rgba = Some(frame);
                        break;
                    }
                    Err(e) => log::debug!("thumbnail seek {seconds}s failed: {e}"),
                }
            }
            let (width, height, pixels) =
                rgba.ok_or_else(|| CaptureError::new("Couldn't read a frame from the clip."))?;

            let image = RgbaImage::from_raw(width, height, pixels)
                .ok_or_else(|| CaptureError::new("Couldn't assemble the thumbnail frame."))?;
            let dyn_img = DynamicImage::ImageRgba8(image);
            let resized = if width > max_w {
                let h = ((f64::from(height) * f64::from(max_w)) / f64::from(width)).round().max(1.0) as u32;
                dyn_img.resize_exact(max_w, h, FilterType::Triangle)
            } else {
                dyn_img
            };

            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| CaptureError::new(format!("Couldn't create thumbnails folder: {e}")))?;
            }
            let tmp = output.with_extension("jpg.tmp");
            let mut buf = Cursor::new(Vec::new());
            resized
                .write_to(&mut buf, ImageFormat::Jpeg)
                .map_err(|e| CaptureError::new(format!("Couldn't encode the thumbnail: {e}")))?;
            std::fs::write(&tmp, buf.into_inner())
                .map_err(|e| CaptureError::new(format!("Couldn't write the thumbnail: {e}")))?;
            std::fs::rename(&tmp, output).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                CaptureError::new(format!("Couldn't finalize the thumbnail: {e}"))
            })?;
            Ok(())
        })();

        let _ = MFShutdown();
        CoUninitialize();
        result
    }
}

#[cfg(windows)]
unsafe fn read_rgb32_frame(
    reader: &windows::Win32::Media::MediaFoundation::IMFSourceReader,
    stream: u32,
) -> Result<(u32, u32, Vec<u8>), CaptureError> {
    use windows::Win32::Media::MediaFoundation::{IMFMediaType, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE};

    let mut flags = 0u32;
    let mut sample: Option<windows::Win32::Media::MediaFoundation::IMFSample> = None;
    reader
        .ReadSample(
            stream,
            0,
            None,
            Some(&mut flags),
            None,
            Some(&mut sample),
        )
        .map_err(|e| CaptureError::new(format!("ReadSample: {e}")))?;
    let sample = sample.ok_or_else(|| CaptureError::new("ReadSample returned no frame."))?;

    let current: IMFMediaType = reader
        .GetCurrentMediaType(stream)
        .map_err(|e| CaptureError::new(format!("GetCurrentMediaType: {e}")))?;
    let frame_size = current
        .GetUINT64(&MF_MT_FRAME_SIZE)
        .map_err(|e| CaptureError::new(format!("MF_MT_FRAME_SIZE: {e}")))?;
    let width = (frame_size >> 32) as u32;
    let height = (frame_size & 0xFFFF_FFFF) as u32;
    if width == 0 || height == 0 {
        return Err(CaptureError::new("Thumbnail frame had empty dimensions."));
    }

    let stride = current
        .GetUINT32(&MF_MT_DEFAULT_STRIDE)
        .map(|s| s as i32)
        .unwrap_or((width as i32) * 4);
    let abs_stride = stride.unsigned_abs() as usize;
    let row_bytes = (width as usize).saturating_mul(4);

    let buffer = sample
        .ConvertToContiguousBuffer()
        .map_err(|e| CaptureError::new(format!("ConvertToContiguousBuffer: {e}")))?;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len = 0u32;
    buffer
        .Lock(&mut ptr, None, Some(&mut len))
        .map_err(|e| CaptureError::new(format!("Lock buffer: {e}")))?;
    if ptr.is_null() || len == 0 {
        let _ = buffer.Unlock();
        return Err(CaptureError::new("Thumbnail buffer was empty."));
    }

    let src = std::slice::from_raw_parts(ptr, len as usize);
    let mut rgba = vec![0u8; row_bytes.saturating_mul(height as usize)];
    for y in 0..height as usize {
        let src_y = if stride >= 0 {
            y
        } else {
            // Bottom-up DIB: first row in buffer is the bottom of the image.
            height as usize - 1 - y
        };
        let src_off = src_y.saturating_mul(abs_stride);
        if src_off + row_bytes > src.len() {
            break;
        }
        let dst_off = y.saturating_mul(row_bytes);
        // MF RGB32 is BGRA; convert to RGBA for the `image` crate.
        for x in 0..width as usize {
            let s = src_off + x * 4;
            let d = dst_off + x * 4;
            rgba[d] = src[s + 2];
            rgba[d + 1] = src[s + 1];
            rgba[d + 2] = src[s];
            rgba[d + 3] = 255;
        }
    }
    let _ = buffer.Unlock();
    Ok((width, height, rgba))
}

pub fn move_to_trash(path: &Path) -> Result<(), CaptureError> {
    // Recycle-bin integration can be added later; delete so the library stays consistent.
    std::fs::remove_file(path).map_err(|e| CaptureError::new(format!("Couldn't delete the clip: {e}.")))
}

pub fn main_display_pixel_size() -> (f64, f64) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) } as f64;
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) } as f64;
        (w.max(1.0), h.max(1.0))
    }
    #[cfg(not(windows))]
    {
        (1920.0, 1080.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mvhd_v0_duration() {
        // Minimal moov/mvhd v0: timescale=1000, duration=2500 → 2.5 s
        let mut mvhd = vec![0u8; 28];
        mvhd[0] = 0; // version
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&2500u32.to_be_bytes());
        let mut box_bytes = Vec::new();
        let size = (8 + mvhd.len()) as u32;
        box_bytes.extend_from_slice(&size.to_be_bytes());
        box_bytes.extend_from_slice(b"mvhd");
        box_bytes.extend_from_slice(&mvhd);

        let mut moov = Vec::new();
        let moov_size = (8 + box_bytes.len()) as u32;
        moov.extend_from_slice(&moov_size.to_be_bytes());
        moov.extend_from_slice(b"moov");
        moov.extend_from_slice(&box_bytes);

        let d = find_mvhd_duration(&moov).unwrap();
        assert!((d - 2.5).abs() < 1e-9);
    }
}
