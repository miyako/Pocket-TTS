//! Versioned JSON Lines protocol: stable error codes, failures and the stdout event writer.
//!
//! stdout carries one JSON object per line and nothing else; stderr is diagnostics only.

use serde::Serialize;
use serde_json::{Map, Value, json};
use std::io::Write;
use std::sync::Mutex;

/// The only protocol version this executable speaks.
pub const PROTOCOL: u64 = 1;

/// Stable machine-readable error codes. Messages may change; these may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    InvalidArgument,
    EmptyText,
    ProtocolMismatch,
    ModelNotFound,
    ModelNotCached,
    ModelDownloadFailed,
    ModelLoadFailed,
    VoiceNotFound,
    VoiceNotCached,
    VoiceLoadFailed,
    VoiceModelMismatch,
    VoiceExportFailed,
    VoiceCloningNotAuthorized,
    ConsentRequired,
    UnsupportedOption,
    UnsupportedControl,
    ConfigNotFound,
    InvalidConfig,
    LanguageModelMismatch,
    CpuFeatureMissing,
    UnsupportedFormat,
    OutputFileError,
    AudioDeviceNotFound,
    AudioDeviceError,
    AudioBackpressure,
    Cancelled,
    /// Reserved for clients: the 4D layer reports its own startup and job timeouts with it.
    #[allow(dead_code)]
    Timeout,
    QueueFull,
    BackendError,
    InternalError,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::InvalidArgument => "invalid_argument",
            Code::EmptyText => "empty_text",
            Code::ProtocolMismatch => "protocol_mismatch",
            Code::ModelNotFound => "model_not_found",
            Code::ModelNotCached => "model_not_cached",
            Code::ModelDownloadFailed => "model_download_failed",
            Code::ModelLoadFailed => "model_load_failed",
            Code::VoiceNotFound => "voice_not_found",
            Code::VoiceNotCached => "voice_not_cached",
            Code::VoiceLoadFailed => "voice_load_failed",
            Code::VoiceModelMismatch => "voice_model_mismatch",
            Code::VoiceExportFailed => "voice_export_failed",
            Code::VoiceCloningNotAuthorized => "voice_cloning_not_authorized",
            Code::ConsentRequired => "consent_required",
            Code::UnsupportedOption => "unsupported_option",
            Code::UnsupportedControl => "unsupported_control",
            Code::ConfigNotFound => "config_not_found",
            Code::InvalidConfig => "invalid_config",
            Code::LanguageModelMismatch => "language_model_mismatch",
            Code::CpuFeatureMissing => "cpu_feature_missing",
            Code::UnsupportedFormat => "unsupported_format",
            Code::OutputFileError => "output_file_error",
            Code::AudioDeviceNotFound => "audio_device_not_found",
            Code::AudioDeviceError => "audio_device_error",
            Code::AudioBackpressure => "audio_backpressure",
            Code::Cancelled => "cancelled",
            Code::Timeout => "timeout",
            Code::QueueFull => "queue_full",
            Code::BackendError => "backend_error",
            Code::InternalError => "internal_error",
        }
    }
}

/// A failure with a stable code, a human message and structured details.
#[derive(Clone, Debug)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    pub details: Value,
}

impl Failure {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: Value::Object(Map::new()),
        }
    }

    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        if let Value::Object(map) = &mut self.details {
            map.insert(key.to_string(), value.into());
        }
        self
    }

    pub fn to_json(&self) -> Value {
        json!({"code": self.code.as_str(), "message": self.message, "details": self.details})
    }

    /// The single stderr line a failed non-streaming command writes.
    pub fn envelope(&self) -> Value {
        json!({"protocol": PROTOCOL, "error": self.to_json()})
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

/// Serializes whole lines to stdout, so concurrent writers never interleave a line.
pub struct Events {
    lock: Mutex<()>,
    quiet: bool,
}

impl Events {
    pub fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            quiet: false,
        }
    }

    /// Events that write nothing: the client reads status files instead.
    pub fn quiet() -> Self {
        Self {
            lock: Mutex::new(()),
            quiet: true,
        }
    }

    /// Write `event` as one line. `protocol` is added first; the serializer escapes all text.
    pub fn emit(&self, event: &str, job_id: Option<&str>, fields: Value) {
        if self.quiet {
            return;
        }
        self.write(event, job_id, fields);
    }

    /// Write a command/query response even when job progress events are suppressed.
    /// `--events none` silences job traffic, not the terminal result required for a request.
    pub fn respond(&self, event: &str, job_id: Option<&str>, fields: Value) {
        self.write(event, job_id, fields);
    }

    fn write(&self, event: &str, job_id: Option<&str>, fields: Value) {
        let line = event_line(event, job_id, fields);
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = std::io::stdout().lock();
        // A closed stdout means the client is gone; there is nobody left to tell.
        let _ = out.write_all(line.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }
}

impl Default for Events {
    fn default() -> Self {
        Self::new()
    }
}

/// One compact JSON object: `protocol`, `event`, `job_id` (when job-scoped), then `fields`.
pub fn event_line(event: &str, job_id: Option<&str>, fields: Value) -> String {
    let mut map = Map::new();
    map.insert("protocol".into(), json!(PROTOCOL));
    map.insert("event".into(), json!(event));
    if let Some(id) = job_id {
        map.insert("job_id".into(), json!(id));
    }
    if let Value::Object(extra) = fields {
        for (k, v) in extra {
            map.entry(k).or_insert(v);
        }
    }
    Value::Object(map).to_string()
}

/// Print a single-object response for a non-streaming command.
pub fn print_object(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_serialize_as_their_stable_names() {
        for code in [
            Code::InvalidArgument,
            Code::ModelNotCached,
            Code::AudioBackpressure,
            Code::QueueFull,
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), json!(code.as_str()));
        }
    }

    #[test]
    fn event_lines_are_single_compact_objects_with_escaped_text() {
        let line = event_line(
            "completed",
            Some("j1"),
            json!({"output_file": "a\"b\n\u{1}"}),
        );
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["protocol"], 1);
        assert_eq!(v["event"], "completed");
        assert_eq!(v["job_id"], "j1");
        assert_eq!(v["output_file"], "a\"b\n\u{1}");
        assert!(line.starts_with(r#"{"protocol":1,"event":"completed","job_id":"j1""#));
    }

    #[test]
    fn fields_cannot_override_the_envelope() {
        let v: Value =
            serde_json::from_str(&event_line("x", None, json!({"protocol": 9, "event": "y"})))
                .unwrap();
        assert_eq!(v["protocol"], 1);
        assert_eq!(v["event"], "x");
    }
}
