//! Logs as the Python package prints them: `LEVEL: message` on stderr, for this crate only.

struct Logger {
    level: log::LevelFilter,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level && metadata.target().starts_with("pocket_tts")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            log::Level::Error => "ERROR",
            log::Level::Warn => "WARNING",
            log::Level::Info => "INFO",
            log::Level::Debug => "DEBUG",
            log::Level::Trace => "TRACE",
        };
        eprintln!("{level}: {}", record.args());
    }

    fn flush(&self) {}
}

/// Parse an explicit `--log-level` value. `off` silences even errors.
pub fn parse_level(value: &str) -> Option<log::LevelFilter> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" => Some(log::LevelFilter::Off),
        "error" => Some(log::LevelFilter::Error),
        "warn" | "warning" => Some(log::LevelFilter::Warn),
        "info" => Some(log::LevelFilter::Info),
        "debug" => Some(log::LevelFilter::Debug),
        "trace" => Some(log::LevelFilter::Trace),
        _ => None,
    }
}

/// Diagnostics are opt-in through `--log-level`; the default keeps stderr empty for scripting.
pub fn init_level(level: log::LevelFilter) {
    let _ = log::set_boxed_logger(Box::new(Logger { level }));
    log::set_max_level(level);
}

/// `quiet` keeps the errors only.
pub fn init(quiet: bool) {
    init_level(if quiet {
        log::LevelFilter::Error
    } else {
        log::LevelFilter::Info
    });
}
