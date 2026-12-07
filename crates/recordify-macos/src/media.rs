use std::path::Path;
use std::ptr;

use objc2::AllocAnyThread;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID};
use objc2_core_media::CMTime;
use objc2_foundation::{NSDictionary, NSFileManager, NSString, NSURL};

use recordify_core::CaptureError;

use crate::error;

fn file_url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Duration in seconds of a local media file, or `None` if it can't be read.
pub fn duration(path: &Path) -> Option<f64> {
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&file_url(path), None) };
    #[allow(deprecated)]
    let seconds = unsafe { asset.duration().seconds() };
    (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

/// Writes a JPEG poster frame (taken 0.5 s in, or the first frame) no wider than `max_width`.
pub fn write_thumbnail(video: &Path, output: &Path, max_width: f64) -> Result<(), CaptureError> {
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&file_url(video), None) };
    let generator = unsafe { AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset) };
    unsafe {
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize { width: max_width, height: max_width });
    }
    let image = [0.5, 0.0].iter().find_map(|&t| {
        #[allow(deprecated)]
        unsafe { generator.copyCGImageAtTime_actualTime_error(CMTime::with_seconds(t, 600), ptr::null_mut()) }.ok()
    });
    let image = image.ok_or_else(|| CaptureError::new("Couldn't read a frame from the clip."))?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &NSDictionary::new()) }
        .ok_or_else(|| CaptureError::new("Couldn't encode the thumbnail."))?;
    if !data.writeToFile_atomically(&NSString::from_str(&output.to_string_lossy()), true) {
        return Err(CaptureError::new("Couldn't write the thumbnail."));
    }
    Ok(())
}

/// Moves a file to the Trash so deletions can be undone from Finder.
pub fn move_to_trash(path: &Path) -> Result<(), CaptureError> {
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&file_url(path), None)
        .map_err(|e| error::from_ns(&e))
}

/// Pixel size of the main display's current mode.
pub fn main_display_pixel_size() -> (f64, f64) {
    let mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
    let mode = mode.as_deref();
    let size = (CGDisplayMode::pixel_width(mode) as f64, CGDisplayMode::pixel_height(mode) as f64);
    if size.0 > 0.0 { size } else { (1920.0, 1080.0) }
}
