use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2_av_foundation::{
    AVAssetExportPresetHighestQuality, AVAssetExportPresetPassthrough, AVAssetExportSession,
    AVAssetExportSessionStatus, AVFileTypeMPEG4, AVURLAsset, AVVideoComposition,
};
use objc2_core_media::{CMTime, CMTimeRange};
use objc2_foundation::{NSString, NSURL};
use recordify_core::partial_path;
use serde::Deserialize;

use crate::error::CaptureError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrimMode {
    /// Copies samples without re-encoding, near-instant. Playback is exact in players that honor
    /// MP4 edit lists; others may show up to 1 s of extra footage before the start.
    Fast,
    /// Re-encodes for frame-accurate cuts. Slower.
    Precise,
}

fn file_url(path: &Path) -> objc2::rc::Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Exports `[start, end)` seconds of `source` to `destination` (MP4). Blocks until done.
pub fn trim(source: &Path, destination: &Path, start: f64, end: f64, mode: TrimMode) -> Result<(), CaptureError> {
    if !(end > start && start >= 0.0) {
        return Err(CaptureError::new("Choose a trim range longer than zero."));
    }
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&file_url(source), None) };
    let preset = unsafe {
        match mode {
            TrimMode::Fast => AVAssetExportPresetPassthrough,
            TrimMode::Precise => AVAssetExportPresetHighestQuality,
        }
    };
    let session = unsafe { AVAssetExportSession::exportSessionWithAsset_presetName(&asset, preset) }
        .ok_or_else(|| CaptureError::new("This clip can't be exported."))?;

    let partial = partial_path(destination);
    let _ = std::fs::remove_file(&partial);
    unsafe {
        session.setOutputURL(Some(&file_url(&partial)));
        session.setOutputFileType(AVFileTypeMPEG4);
        session.setShouldOptimizeForNetworkUse(true);
        if mode == TrimMode::Precise {
            // Without a composition, the preset passes H.264 through and hides pre-roll frames
            // with an edit list, which some upload tools ignore. A composition forces a re-encode.
            #[allow(deprecated)]
            let composition = AVVideoComposition::videoCompositionWithPropertiesOfAsset(&asset);
            session.setVideoComposition(Some(&composition));
        }
        let timescale = 600_000;
        session.setTimeRange(CMTimeRange::new(
            CMTime::with_seconds(start, timescale),
            CMTime::with_seconds(end - start, timescale),
        ));
    }

    let (tx, rx) = mpsc::sync_channel(1);
    let done = RcBlock::new(move || {
        let _ = tx.send(());
    });
    unsafe { session.exportAsynchronouslyWithCompletionHandler(&done) };
    let finished = rx.recv_timeout(Duration::from_secs(30 * 60)).is_ok();

    let status = unsafe { session.status() };
    if !finished || status != AVAssetExportSessionStatus::Completed {
        if !finished {
            unsafe { session.cancelExport() };
        }
        let _ = std::fs::remove_file(&partial);
        let detail = unsafe { session.error() }.map(|e| e.localizedDescription().to_string());
        return Err(CaptureError::new(format!(
            "Export failed: {}.",
            detail.as_deref().unwrap_or(if finished { "unknown error" } else { "timed out" })
        )));
    }
    std::fs::rename(&partial, destination).map_err(|e| {
        let _ = std::fs::remove_file(&partial);
        CaptureError::new(format!("Saving the export failed: {e}."))
    })
}
