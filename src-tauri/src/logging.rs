//! Persistent logs under the OS app log directory so users can zip and share them.
//!
//! - macOS: `~/Library/Logs/dev.recordify.Recordify/recordify.log`
//! - Windows: `%LOCALAPPDATA%\dev.recordify.Recordify\logs\recordify.log`
//! - Linux: `~/.local/share/dev.recordify.Recordify/logs/recordify.log`

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BUNDLE_ID: &str = "dev.recordify.Recordify";
const LOG_NAME: &str = "recordify.log";
const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn log_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        return home.join("Library/Logs").join(BUNDLE_ID);
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        return base.join(BUNDLE_ID).join("logs");
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        data.join(BUNDLE_ID).join("logs")
    }
}

pub fn log_file_path() -> PathBuf {
    log_dir().join(LOG_NAME)
}

pub fn init() {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(LOG_NAME);
    rotate_if_large(&path);

    let file = match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Recordify: couldn't open log file {}: {e}", path.display());
            env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
            return;
        }
    };

    let writer = Mutex::new(TeeWriter {
        file,
        also_stderr: cfg!(debug_assertions),
    });

    let _ = writeln!(
        writer.lock().unwrap(),
        "----- Recordify {} starting ({}) -----",
        env!("CARGO_PKG_VERSION"),
        chrono_stamp()
    );

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, record| {
            writeln!(
                buf,
                "{} {:5} {} - {}",
                buf.timestamp_millis(),
                record.level(),
                record.target(),
                record.args()
            )
        })
        .target(env_logger::Target::Pipe(Box::new(LoggerPipe(writer))))
        .init();

    install_panic_hook(path);
    log::info!("logging to {}", log_file_path().display());
}

fn rotate_if_large(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() < MAX_BYTES {
        return;
    }
    let bak = path.with_extension("log.1");
    let _ = std::fs::remove_file(&bak);
    let _ = std::fs::rename(path, &bak);
}

fn chrono_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix={secs}")
}

fn install_panic_hook(log_path: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let msg = format!(
            "\n===== PANIC {} =====\n{info}\n\nBacktrace:\n{bt}\n===== END PANIC =====\n",
            chrono_stamp()
        );
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = f.write_all(msg.as_bytes());
            let _ = f.flush();
        }
        eprintln!("{msg}");
        previous(info);
    }));
}

struct TeeWriter {
    file: File,
    also_stderr: bool,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.also_stderr {
            let _ = io::stderr().write_all(buf);
        }
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.also_stderr {
            let _ = io::stderr().flush();
        }
        self.file.flush()
    }
}

/// env_logger Target::Pipe needs Write + Send; MutexGuard isn't that, so wrap.
struct LoggerPipe(Mutex<TeeWriter>);

impl Write for LoggerPipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}
