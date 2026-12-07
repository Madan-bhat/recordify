use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_core_graphics::{CGDisplayIsBuiltin, CGMainDisplayID};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{SCContentFilter, SCRunningApplication, SCShareableContent, SCWindow};
use serde::{Deserialize, Serialize};

use crate::error::CaptureError;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CaptureSource {
    Display { id: u32 },
    /// Window IDs don't survive app relaunches, so the owning app is kept to find the window again.
    #[serde(rename_all = "camelCase")]
    Window { id: u32, bundle_id: Option<String>, title: Option<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceOption {
    pub source: CaptureSource,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SourceList {
    pub displays: Vec<SourceOption>,
    pub windows: Vec<SourceOption>,
}

struct SendContent(Retained<SCShareableContent>);
// SCShareableContent is an immutable snapshot; handing it to the waiting thread is safe.
unsafe impl Send for SendContent {}

/// Blocks until ScreenCaptureKit returns the shareable content. Call off the main thread.
fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let result = match unsafe { Retained::retain(content) } {
            Some(content) => Ok(SendContent(content)),
            None => Err(CaptureError::from_ptr(error, "Screen content isn't available.")),
        };
        let _ = tx.send(result);
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &handler,
        );
    }
    rx.recv_timeout(Duration::from_secs(15))
        .map_err(|_| CaptureError::new("Timed out listing screen content."))?
        .map(|c| c.0)
}

/// Normal app windows only: skips menus, overlays, and tiny utility strips.
fn is_capturable(window: &SCWindow) -> bool {
    let frame = unsafe { window.frame() };
    let normal = unsafe { window.owningApplication().is_some() && window.windowLayer() == 0 };
    normal && frame.size.width >= 200.0 && frame.size.height >= 150.0
}

fn is_own(app: &SCRunningApplication) -> bool {
    let pid = unsafe { app.processID() };
    pid as u32 == std::process::id()
}

fn display_name(id: u32, index: usize) -> String {
    if CGDisplayIsBuiltin(id) { "Built-in Display".to_owned() } else { format!("Display {}", index + 1) }
}

pub fn list_sources() -> Result<SourceList, CaptureError> {
    let content = shareable_content()?;
    let displays = unsafe { content.displays() }
        .iter()
        .enumerate()
        .map(|(i, d)| unsafe {
            let id = d.displayID();
            SourceOption {
                source: CaptureSource::Display { id },
                name: display_name(id, i),
                detail: format!("{}×{} pt", d.width(), d.height()),
            }
        })
        .collect();

    let mut windows: Vec<SourceOption> = unsafe { content.windows() }
        .iter()
        .filter(|w| is_capturable(w))
        .filter_map(|w| unsafe {
            let app = w.owningApplication()?;
            if is_own(&app) {
                return None;
            }
            let app_name = app.applicationName().to_string();
            if app_name.is_empty() {
                return None;
            }
            let title = w.title().map(|t| t.to_string()).filter(|t| !t.is_empty());
            let frame = w.frame();
            Some(SourceOption {
                name: match &title {
                    Some(t) => format!("{app_name} — {t}"),
                    None => app_name,
                },
                detail: format!("{}×{} pt", frame.size.width as i64, frame.size.height as i64),
                source: CaptureSource::Window {
                    id: w.windowID(),
                    bundle_id: Some(app.bundleIdentifier().to_string()),
                    title,
                },
            })
        })
        .collect();
    windows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(SourceList { displays, windows })
}

/// Builds a content filter, falling back to the main display or another window of the same app.
pub(crate) fn make_filter(source: Option<&CaptureSource>) -> Result<(Retained<SCContentFilter>, String), CaptureError> {
    let content = shareable_content()?;
    let own_apps: Vec<Retained<SCRunningApplication>> =
        unsafe { content.applications() }.iter().filter(|a| is_own(a)).collect();
    let own_apps = NSArray::from_retained_slice(&own_apps);
    let no_windows = NSArray::<SCWindow>::new();

    if let Some(CaptureSource::Window { id, bundle_id, title }) = source {
        let windows = unsafe { content.windows() };
        let by_id = windows.iter().find(|w| unsafe { w.windowID() } == *id);
        let mut candidates: Vec<Retained<SCWindow>> = windows
            .iter()
            .filter(|w| {
                is_capturable(w)
                    && unsafe { w.owningApplication() }
                        .is_some_and(|a| Some(unsafe { a.bundleIdentifier() }.to_string()) == *bundle_id)
            })
            .collect();
        let area = |w: &SCWindow| {
            let f = unsafe { w.frame() };
            f.size.width * f.size.height
        };
        candidates.sort_by(|a, b| area(b).total_cmp(&area(a)));
        let by_title = || {
            candidates
                .iter()
                .find(|w| title.is_some() && unsafe { w.title() }.map(|t| t.to_string()) == *title)
                .cloned()
        };
        let window = by_id.or_else(by_title).or_else(|| candidates.first().cloned()).ok_or_else(|| {
            let name = title.clone().or(bundle_id.clone()).unwrap_or_else(|| "The selected window".into());
            CaptureError::new(format!("{name} is no longer available. Choose another source."))
        })?;
        let label = unsafe { window.owningApplication() }
            .map(|a| unsafe { a.applicationName() }.to_string())
            .unwrap_or_else(|| "Window".into());
        let filter =
            unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
        return Ok((filter, label));
    }

    let displays = unsafe { content.displays() };
    let wanted = match source {
        Some(CaptureSource::Display { id }) => *id,
        _ => CGMainDisplayID(),
    };
    let (index, display) = displays
        .iter()
        .enumerate()
        .find(|(_, d)| unsafe { d.displayID() } == wanted)
        .or_else(|| displays.iter().enumerate().find(|(_, d)| unsafe { d.displayID() } == CGMainDisplayID()))
        .or_else(|| displays.iter().enumerate().next())
        .ok_or_else(|| CaptureError::new("No displays are available to capture."))?;
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &own_apps,
            &no_windows,
        )
    };
    Ok((filter, display_name(unsafe { display.displayID() }, index)))
}
