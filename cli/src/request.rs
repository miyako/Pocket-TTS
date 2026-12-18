//! Synthesis requests: strict parsing and validation before any model work starts.

use crate::engine::{self, ModelSelection};
use crate::protocol::{Code, Failure, PROTOCOL};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::PathBuf;

/// Longest accepted text, in characters. Long text is chunked by the backend, but an
/// unbounded request is a mistake, not a feature.
pub const MAX_TEXT_CHARS: usize = 100_000;
/// The only quantization exposed by v0.1.0.
pub const QUANTIZATIONS: &[&str] = &["f32"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    File,
    Device,
    Both,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::File => "file",
            Mode::Device => "device",
            Mode::Both => "both",
        }
    }
    pub fn writes_file(self) -> bool {
        matches!(self, Mode::File | Mode::Both)
    }
    pub fn plays(self) -> bool {
        matches!(self, Mode::Device | Mode::Both)
    }
}

/// What happens to the destination when a job does not complete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartialFilePolicy {
    /// Remove the temporary file; the destination is left exactly as it was.
    #[default]
    Delete,
    /// Finalize a valid WAV of what was generated and move it to the destination.
    Keep,
}

/// Sampling controls accepted by the pinned Pocket runtime.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sampling {
    pub temperature: Option<f32>,
    pub steps: Option<usize>,
    pub noise_clamp: Option<f32>,
    pub eos_threshold: Option<f32>,
    pub frames_after_eos: Option<usize>,
    pub seed: Option<u64>,
}

impl Sampling {
    pub fn describe(&self) -> Value {
        json!({
            "temperature": self.temperature,
            "steps": self.steps,
            "noise_clamp": self.noise_clamp,
            "eos_threshold": self.eos_threshold,
            "frames_after_eos": self.frames_after_eos,
            "seed": self.seed,
        })
    }
    /// Effective seed: request seed, else the runtime's environment/default.
    pub fn effective_seed(&self) -> u64 {
        self.seed.unwrap_or_else(crate::rng::default_seed)
    }
}

/// A validated synthesis job.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub protocol: u32,
    pub request_id: Option<String>,
    pub job_id: String,
    pub text: String,
    pub selection: ModelSelection,
    pub quantization: String,
    pub voice: Option<String>,
    pub allow_clone: bool,
    pub sampling: Sampling,
    pub mode: Mode,
    pub file: Option<PathBuf>,
    pub device: String,
    pub overwrite: bool,
    pub create_folders: bool,
    pub partial_file_policy: PartialFilePolicy,
    pub offline: bool,
}

/// Job IDs become file names in the state folder, so they are restricted.
pub fn valid_job_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn invalid(field: &str, value: impl Into<Value>, message: impl Into<String>) -> Failure {
    Failure::new(Code::InvalidArgument, message)
        .with("field", field)
        .with("value", value)
}

fn unsupported(field: &str, value: impl Into<Value>, message: impl Into<String>) -> Failure {
    Failure::new(Code::UnsupportedOption, message)
        .with("field", field)
        .with("value", value)
}

/// Check the `protocol` member of any request object.
pub fn check_protocol(protocol: &Value) -> Result<(), Failure> {
    match protocol.as_u64() {
        Some(PROTOCOL) => Ok(()),
        _ => Err(Failure::new(
            Code::ProtocolMismatch,
            format!("unsupported protocol {protocol}; this executable speaks protocol {PROTOCOL}"),
        )
        .with("field", "protocol")
        .with("value", protocol.clone())),
    }
}

/// Map the camelCase aliases used by several clients onto the canonical snake_case names, and
/// reject an object that names the same field twice.
fn canonicalize(
    value: Value,
    aliases: &[(&'static str, &'static str)],
) -> Result<Map<String, Value>, Failure> {
    let object = value
        .as_object()
        .ok_or_else(|| Failure::new(Code::InvalidArgument, "request must be a JSON object"))?;
    let mut out = Map::new();
    for (key, item) in object {
        let name = aliases
            .iter()
            .find(|(alias, _)| alias == key)
            .map(|(_, canonical)| *canonical)
            .unwrap_or(key.as_str());
        if out.contains_key(name) {
            return Err(invalid(
                name,
                key.clone(),
                format!("'{key}' duplicates the '{name}' field"),
            ));
        }
        out.insert(name.to_string(), item.clone());
    }
    Ok(out)
}

fn unknown(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), Failure> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(
                key,
                object[key].clone(),
                format!("unknown field '{key}'"),
            ));
        }
    }
    Ok(())
}

fn bool_field(object: &Map<String, Value>, name: &str, default: bool) -> Result<bool, Failure> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(other) => Err(invalid(
            name,
            other.clone(),
            format!("{name} must be a boolean"),
        )),
    }
}

fn optional_string(object: &Map<String, Value>, name: &str) -> Result<Option<String>, Failure> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(other) => Err(invalid(
            name,
            other.clone(),
            format!("{name} must be a string"),
        )),
    }
}

fn required_text(object: &Map<String, Value>) -> Result<String, Failure> {
    match object.get("text") {
        Some(Value::String(text)) => {
            if text.contains('\0') {
                return Err(invalid(
                    "text",
                    "<contains NUL>",
                    "text must not contain NUL",
                ));
            }
            if text.trim().is_empty() {
                return Err(
                    Failure::new(Code::EmptyText, "text is empty or whitespace only")
                        .with("field", "text"),
                );
            }
            let chars = text.chars().count();
            if chars > MAX_TEXT_CHARS {
                return Err(invalid(
                    "text",
                    chars,
                    format!("text has {chars} characters; the limit is {MAX_TEXT_CHARS}"),
                ));
            }
            Ok(text.clone())
        }
        Some(other) => Err(invalid("text", other.clone(), "text must be a string")),
        None => Err(invalid("text", Value::Null, "text is required")),
    }
}

fn f32_field(object: &Map<String, Value>, name: &str) -> Result<Option<f32>, Failure> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number.as_f64().ok_or_else(|| {
                invalid(name, Value::Null, format!("{name} must be a finite number"))
            })?;
            if !value.is_finite() || value < f32::MIN as f64 || value > f32::MAX as f64 {
                return Err(invalid(
                    name,
                    number.clone(),
                    format!("{name} must be a finite number"),
                ));
            }
            Ok(Some(value as f32))
        }
        Some(other) => Err(invalid(
            name,
            other.clone(),
            format!("{name} must be a number"),
        )),
    }
}

fn usize_field(object: &Map<String, Value>, name: &str) -> Result<Option<usize>, Failure> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number.as_u64().ok_or_else(|| {
                invalid(
                    name,
                    number.clone(),
                    format!("{name} must be a non-negative integer"),
                )
            })?;
            usize::try_from(value)
                .map(Some)
                .map_err(|_| invalid(name, number.clone(), format!("{name} is too large")))
        }
        Some(other) => Err(invalid(
            name,
            other.clone(),
            format!("{name} must be an integer"),
        )),
    }
}

fn u64_field(object: &Map<String, Value>, name: &str) -> Result<Option<u64>, Failure> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number.as_u64().map(Some).ok_or_else(|| {
            invalid(
                name,
                number.clone(),
                format!("{name} must be a non-negative integer"),
            )
        }),
        Some(other) => Err(invalid(
            name,
            other.clone(),
            format!("{name} must be an integer"),
        )),
    }
}

fn parse_sampling(value: Option<&Value>) -> Result<Sampling, Failure> {
    let Some(value) = value else {
        return Ok(Sampling::default());
    };
    if value.is_null() {
        return Ok(Sampling::default());
    }
    let object = canonicalize(
        value.clone(),
        &[
            ("sampler_decode_steps", "steps"),
            ("samplerDecodeSteps", "steps"),
            ("noiseClamp", "noise_clamp"),
            ("eosThreshold", "eos_threshold"),
            ("framesAfterEos", "frames_after_eos"),
        ],
    )?;
    unknown(
        &object,
        &[
            "temperature",
            "steps",
            "noise_clamp",
            "eos_threshold",
            "frames_after_eos",
            "seed",
        ],
    )?;
    let sampling = Sampling {
        temperature: f32_field(&object, "temperature")?,
        steps: usize_field(&object, "steps")?,
        noise_clamp: f32_field(&object, "noise_clamp")?,
        eos_threshold: f32_field(&object, "eos_threshold")?,
        frames_after_eos: usize_field(&object, "frames_after_eos")?,
        seed: u64_field(&object, "seed")?,
    };
    if sampling.steps == Some(0) {
        return Err(invalid(
            "sampling.steps",
            0,
            "sampling.steps must be at least 1",
        ));
    }
    Ok(sampling)
}

fn parse_output(
    value: Option<&Value>,
) -> Result<(Mode, Option<PathBuf>, String, bool, bool, PartialFilePolicy), Failure> {
    let Some(value) = value else {
        return Err(invalid("output", Value::Null, "output is required"));
    };
    if value.is_null() {
        return Err(invalid("output", Value::Null, "output is required"));
    }
    let object = canonicalize(
        value.clone(),
        &[
            ("partialFilePolicy", "partial_file_policy"),
            ("createFolders", "create_folders"),
            ("outputMode", "mode"),
        ],
    )?;
    unknown(
        &object,
        &[
            "mode",
            "file",
            "device",
            "overwrite",
            "create_folders",
            "partial_file_policy",
        ],
    )?;
    let mode = match optional_string(&object, "mode")? {
        Some(mode) => match mode.to_ascii_lowercase().as_str() {
            "file" => Mode::File,
            "device" => Mode::Device,
            "both" => Mode::Both,
            _ => {
                return Err(unsupported(
                    "output.mode",
                    mode,
                    "output.mode must be file, device or both",
                ));
            }
        },
        None => {
            return Err(invalid(
                "output.mode",
                Value::Null,
                "output.mode is required",
            ));
        }
    };
    let file = optional_string(&object, "file")?;
    let device = optional_string(&object, "device")?.unwrap_or_else(|| "default".into());
    let overwrite = bool_field(&object, "overwrite", false)?;
    let create_folders = bool_field(&object, "create_folders", false)?;
    let partial = match optional_string(&object, "partial_file_policy")? {
        None => PartialFilePolicy::Delete,
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "delete" => PartialFilePolicy::Delete,
            "keep" => PartialFilePolicy::Keep,
            _ => {
                return Err(invalid(
                    "output.partial_file_policy",
                    value,
                    "partial_file_policy must be delete or keep",
                ));
            }
        },
    };
    let file = match (mode.writes_file(), file) {
        (true, None) => {
            return Err(invalid(
                "output.file",
                Value::Null,
                format!("output.file is required in {} mode", mode.as_str()),
            ));
        }
        (false, Some(f)) => {
            return Err(invalid(
                "output.file",
                f,
                "output.file is not allowed in device mode",
            ));
        }
        (false, None) => None,
        (true, Some(f)) => {
            let path = PathBuf::from(&f);
            if f.contains('\0') || !path.is_absolute() {
                return Err(invalid(
                    "output.file",
                    f,
                    "output.file must be an absolute path",
                ));
            }
            match path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
            {
                Some(e) if e == "wav" => {}
                _ => {
                    return Err(Failure::new(
                        Code::UnsupportedFormat,
                        "only .wav output is supported",
                    )
                    .with("field", "output.file")
                    .with("value", f));
                }
            }
            Some(path)
        }
    };
    if device.contains('\0') {
        return Err(invalid(
            "output.device",
            device,
            "output.device must not contain NUL",
        ));
    }
    if !mode.plays() && device != "default" {
        return Err(invalid(
            "output.device",
            device,
            "output.device is not allowed in file mode",
        ));
    }
    if mode.plays() && device.is_empty() {
        return Err(invalid(
            "output.device",
            device,
            "output.device must be 'default' or a device id from devices",
        ));
    }
    Ok((mode, file, device, overwrite, create_folders, partial))
}

/// Parse and validate one request object. `fallback_id` names the job when the request does not.
pub fn parse(value: Value, fallback_id: &str, default_model: &str) -> Result<Job, Failure> {
    if let Some(protocol) = value.get("protocol") {
        check_protocol(protocol)?;
    }
    let object = canonicalize(
        value,
        &[
            ("requestId", "request_id"),
            ("jobId", "job_id"),
            ("allowCloning", "allow_clone"),
            ("outputMode", "mode"),
        ],
    )?;
    // A top-level seed is a common Phonon field, but Pocket's seed belongs to the sampler.
    if object.contains_key("seed") {
        return Err(invalid(
            "seed",
            object["seed"].clone(),
            "seed belongs in sampling.seed",
        ));
    }
    if object.contains_key("mode") {
        return Err(invalid("mode", object["mode"].clone(), "use output.mode"));
    }
    unknown(
        &object,
        &[
            "protocol",
            "operation",
            "op",
            "request_id",
            "job_id",
            "text",
            "model",
            "language",
            "quantization",
            "voice",
            "rate",
            "allow_clone",
            "sampling",
            "output",
            "offline",
        ],
    )?;
    let protocol_value = object
        .get("protocol")
        .ok_or_else(|| invalid("protocol", Value::Null, "protocol is required"))?;
    check_protocol(protocol_value)?;
    if let Some(operation) = optional_string(&object, "operation")? {
        if operation != "synthesize" {
            return Err(invalid(
                "operation",
                operation,
                "unsupported operation; expected synthesize",
            ));
        }
    }
    if let Some(operation) = optional_string(&object, "op")? {
        if operation != "synthesize" {
            return Err(invalid(
                "op",
                operation,
                "unsupported operation; expected synthesize",
            ));
        }
    }
    let request_id = optional_string(&object, "request_id")?;
    if let Some(id) = &request_id {
        if id.contains('\0') || id.chars().count() > 200 {
            return Err(invalid(
                "request_id",
                id.as_str(),
                "request_id must be at most 200 characters and contain no NUL",
            ));
        }
    }
    let job_id = optional_string(&object, "job_id")?.unwrap_or_else(|| fallback_id.to_string());
    if !valid_job_id(&job_id) {
        return Err(invalid(
            "job_id",
            job_id,
            "job_id must be 1-64 ASCII letters, digits, '-' or '_'",
        ));
    }
    let text = required_text(&object)?;
    let model = optional_string(&object, "model")?;
    let language = optional_string(&object, "language")?;
    let selection = engine::select_model(model.as_deref(), language.as_deref(), default_model)?;
    let quantization = match optional_string(&object, "quantization")? {
        None => "f32".to_string(),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "f32" | "none" => "f32".to_string(),
            _ => {
                return Err(unsupported(
                    "quantization",
                    value,
                    "this build supports only f32 (alias none) quantization",
                ));
            }
        },
    };
    match object.get("rate") {
        None | Some(Value::Null) => {}
        Some(Value::Number(number)) => match number.as_f64() {
            Some(value) if value == 1.0 => {}
            _ => {
                return Err(unsupported(
                    "rate",
                    number.clone(),
                    "only rate 1.0 is supported",
                ));
            }
        },
        Some(other) => return Err(invalid("rate", other.clone(), "rate must be 1.0")),
    }
    let allow_clone = bool_field(&object, "allow_clone", false)?;
    // Voice is not validated here beyond its type; resolution depends on the selected model.
    let voice = match optional_string(&object, "voice")? {
        None => None,
        Some(value) if value.is_empty() || value == "default" => None,
        Some(value) if value.contains('\0') => {
            return Err(invalid("voice", value, "voice must not contain NUL"));
        }
        Some(value) => Some(value),
    };
    let sampling = parse_sampling(object.get("sampling"))?;
    let (mode, file, device, overwrite, create_folders, partial_file_policy) =
        parse_output(object.get("output"))?;
    let offline = bool_field(&object, "offline", false)?;
    Ok(Job {
        protocol: PROTOCOL as u32,
        request_id,
        job_id,
        text,
        selection,
        quantization,
        voice,
        allow_clone,
        sampling,
        mode,
        file,
        device,
        overwrite,
        create_folders,
        partial_file_policy,
        offline,
    })
}

/// The resolved job as JSON, for dry runs and status.
pub fn describe(job: &Job) -> Value {
    json!({
        "job_id": job.job_id,
        "request_id": job.request_id,
        "text": job.text,
        "model": job.selection.model,
        "language": job.selection.language,
        "language_code": job.selection.language_code,
        "quantization": job.quantization,
        "voice": job.voice,
        "allow_clone": job.allow_clone,
        "sampling": job.sampling.describe(),
        "mode": job.mode.as_str(),
        "file": job.file.as_ref().map(|f| f.to_string_lossy().into_owned()),
        "device": job.device,
        "overwrite": job.overwrite,
        "create_folders": job.create_folders,
        "partial_file_policy": match job.partial_file_policy { PartialFilePolicy::Delete => "delete", PartialFilePolicy::Keep => "keep" },
        "offline": job.offline,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Use the platform temp directory so the absolute-path requirement works on Windows too.
    fn output_file() -> String {
        std::env::temp_dir()
            .join("pocket-tts-request-test.wav")
            .to_string_lossy()
            .into_owned()
    }

    fn base() -> Value {
        json!({
            "protocol": 1,
            "operation": "synthesize",
            "job_id": "j-1",
            "text": "Hello.",
            "model": "english",
            "voice": "alba",
            "output": {"mode": "file", "file": output_file()}
        })
    }

    #[test]
    fn defaults_are_pocket_specific() {
        let job = parse(base(), "fallback", "english").unwrap();
        assert_eq!(job.selection.model, "english");
        assert_eq!(job.quantization, "f32");
        assert_eq!(job.output_mode_for_test(), Mode::File);
        assert!(!job.allow_clone);
        assert_eq!(job.sampling, Sampling::default());
    }

    impl Job {
        fn output_mode_for_test(&self) -> Mode {
            self.mode
        }
    }

    #[test]
    fn protocol_is_checked_first() {
        let mut value = base();
        value["protocol"] = json!(2);
        assert_eq!(
            parse(value, "f", "english").unwrap_err().code,
            Code::ProtocolMismatch
        );
    }

    #[test]
    fn quantization_and_rate_are_rejected_not_ignored() {
        let mut value = base();
        value["quantization"] = json!("q8");
        assert_eq!(
            parse(value, "f", "english").unwrap_err().code,
            Code::UnsupportedOption
        );
        let mut value = base();
        value["rate"] = json!(1.5);
        assert_eq!(
            parse(value, "f", "english").unwrap_err().code,
            Code::UnsupportedOption
        );
        let mut value = base();
        value["rate"] = json!(1.0);
        assert!(parse(value, "f", "english").is_ok());
    }

    #[test]
    fn unknown_fields_and_bad_output_are_named() {
        let mut value = base();
        value["typo"] = json!(true);
        let failure = parse(value, "f", "english").unwrap_err();
        assert_eq!(failure.details["field"], "typo");
        let mut value = base();
        value["output"] = json!({"mode": "file"});
        let failure = parse(value, "f", "english").unwrap_err();
        assert_eq!(failure.details["field"], "output.file");
    }

    #[test]
    fn sampling_seed_is_scoped() {
        let mut value = base();
        value["seed"] = json!(7);
        assert_eq!(
            parse(value, "f", "english").unwrap_err().details["field"],
            "seed"
        );
        let mut value = base();
        value["sampling"] = json!({"seed": 7, "steps": 2});
        let job = parse(value, "f", "english").unwrap();
        assert_eq!(job.sampling.seed, Some(7));
        assert_eq!(job.sampling.steps, Some(2));
    }

    #[test]
    fn unicode_text_has_a_character_limit() {
        let mut value = base();
        value["text"] = json!("é".repeat(MAX_TEXT_CHARS + 1));
        assert_eq!(
            parse(value, "f", "english").unwrap_err().code,
            Code::InvalidArgument
        );
    }
}
