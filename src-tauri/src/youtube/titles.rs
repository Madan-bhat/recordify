//! Auto titles for YouTube uploads from clip filenames / source labels.

/// Build a YouTube title from a clip file stem (or raw filename).
/// Softens the "Display yyyy-mm-dd at HH.MM.SS" naming into something readable,
/// and optionally marks Shorts.
pub fn auto_title(stem_or_name: &str, duration_secs: Option<f64>, shorts_mode: &str) -> String {
    let mut title = humanize_stem(stem_or_name);
    if title.is_empty() {
        title = "Recordify clip".into();
    }
    if should_mark_shorts(duration_secs, shorts_mode) && !title.to_ascii_lowercase().contains("#shorts") {
        // Keep under YouTube's 100-char limit.
        let suffix = " #Shorts";
        let max = 100usize.saturating_sub(suffix.len());
        if title.chars().count() > max {
            title = title.chars().take(max).collect();
        }
        title.push_str(suffix);
    } else if title.chars().count() > 100 {
        title = title.chars().take(100).collect();
    }
    title
}

pub fn auto_description(duration_secs: Option<f64>, shorts_mode: &str) -> String {
    if should_mark_shorts(duration_secs, shorts_mode) {
        "Captured with Recordify\n\n#Shorts".into()
    } else {
        "Captured with Recordify".into()
    }
}

pub fn should_mark_shorts(duration_secs: Option<f64>, shorts_mode: &str) -> bool {
    match shorts_mode.trim().to_ascii_lowercase().as_str() {
        "always" => true,
        "off" | "never" | "" => false,
        // "auto" (default): under YouTube Shorts length.
        _ => duration_secs.is_some_and(|d| d > 0.5 && d <= 60.0),
    }
}

fn humanize_stem(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    for ext in [".mp4", ".MP4", ".mov", ".MOV", ".m4v", ".M4V"] {
        if let Some(stripped) = s.strip_suffix(ext) {
            s = stripped.to_owned();
            break;
        }
    }
    // "App Name 2026-03-14 at 15.22.01" → "App Name · Mar 14, 2026 3:22 PM"
    if let Some((label, rest)) = s.rsplit_once(' ') {
        if let Some(pretty) = pretty_timestamp(rest) {
            let label = label.trim();
            if !label.is_empty() {
                return format!("{label} · {pretty}");
            }
            return pretty;
        }
    }
    // Also handle "label yyyy-mm-dd at HH.MM.SS" where label itself has spaces —
    // the rsplit above only peels the time token; try peeling "at HH.MM.SS" + date.
    if let Some((before_at, time)) = s.rsplit_once(" at ") {
        if looks_like_clock(time) {
            if let Some((label, date)) = before_at.rsplit_once(' ') {
                if looks_like_date(date) {
                    if let Some(pretty) = pretty_timestamp(&format!("{date} at {time}")) {
                        let label = label.trim();
                        if !label.is_empty() {
                            return format!("{label} · {pretty}");
                        }
                        return pretty;
                    }
                }
            }
        }
    }
    s
}

fn looks_like_date(s: &str) -> bool {
    // yyyy-mm-dd
    let parts: Vec<_> = s.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 4
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].len() == 2
        && parts[2].len() == 2
}

fn looks_like_clock(s: &str) -> bool {
    // HH.MM.SS
    let parts: Vec<_> = s.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
}

fn pretty_timestamp(token: &str) -> Option<String> {
    // Expect "yyyy-mm-dd at HH.MM.SS" as a single leftover, or just the time after we peeled wrong.
    let (date, time) = if let Some((d, t)) = token.split_once(" at ") {
        (d, t)
    } else {
        return None;
    };
    if !looks_like_date(date) || !looks_like_clock(time) {
        return None;
    }
    let mut dp = date.split('-');
    let y: i32 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    let mut tp = time.split('.');
    let hh: u32 = tp.next()?.parse().ok()?;
    let mm: u32 = tp.next()?.parse().ok()?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = *months.get((m as usize).saturating_sub(1))?;
    let (h12, ampm) = match hh {
        0 => (12, "AM"),
        1..=11 => (hh, "AM"),
        12 => (12, "PM"),
        _ => (hh - 12, "PM"),
    };
    Some(format!("{month} {d}, {y} {h12}:{mm:02} {ampm}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanizes_display_filename() {
        let t = auto_title("Built-in Display 2026-03-14 at 15.22.01", Some(30.0), "off");
        assert!(t.contains("Built-in Display"));
        assert!(t.contains("Mar 14, 2026"));
        assert!(t.contains("3:22 PM"));
        assert!(!t.contains("#Shorts"));
    }

    #[test]
    fn shorts_auto_under_60() {
        let t = auto_title("Game 2026-03-14 at 15.22.01", Some(45.0), "auto");
        assert!(t.contains("#Shorts"));
    }

    #[test]
    fn shorts_auto_over_60_skips() {
        let t = auto_title("Game 2026-03-14 at 15.22.01", Some(90.0), "auto");
        assert!(!t.contains("#Shorts"));
    }
}
