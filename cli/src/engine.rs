//! Model selection, loading, voice-state cache, synthesis and voice export.
//!
//! Only the f32 CPU backend is built and advertised by v0.1.0. The model layer keeps one
//! resident model per worker; a job changes the engine only when the model/config or the
//! load-time sampling controls change.

use crate::config::{Config, FlowType, available_configs, available_languages};
use crate::defaults;
use crate::download;
use crate::model::{self, LoadOptions, TtsModel, VoiceState};
use crate::protocol::{Code, Failure, PROTOCOL};
use crate::request::{Job, Sampling};
use crate::rng;
use anyhow::anyhow;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

/// The runtime version string reported by `version` and `serve`.
pub const BACKEND_VERSION: &str = "ptts 0.4.0-rc.3";

/// The component supports one CPU backend in v0.1.0.
pub type Backend = xn::Unquantized<f32, xn::CpuDevice>;

/// Model licence for the official weights.
pub const MODEL_LICENSE: &str = "cc-by-4.0";
pub const MODEL_LICENSE_URL: &str = "https://creativecommons.org/licenses/by/4.0/";
pub const MODEL_CARD_URL: &str = "https://huggingface.co/kyutai/pocket-tts";
pub const PUBLIC_MODEL_CARD_URL: &str =
    "https://huggingface.co/kyutai/pocket-tts-without-voice-cloning";
pub const VOICE_TERMS_URL: &str = "https://huggingface.co/kyutai/tts-voices";
pub const VOICE_LICENSE_CC0: &str = "CC0-1.0";
pub const VOICE_LICENSE_CC0_URL: &str = "https://creativecommons.org/publicdomain/zero/1.0/";
pub const VOICE_LICENSE_CC_BY: &str = "CC-BY-4.0";
pub const VOICE_LICENSE_CC_BY_URL: &str = "https://creativecommons.org/licenses/by/4.0/";
pub const VOICE_LICENSE_CC_BY_NC: &str = "CC-BY-NC-4.0";
pub const VOICE_LICENSE_CC_BY_NC_URL: &str = "https://creativecommons.org/licenses/by-nc/4.0/";
pub const VOICE_CACHE_ENTRIES: usize = 4;
pub const VOICE_STATE_FORMAT: &str = "pocket-tts-voice-state";
pub const VOICE_STATE_VERSION: u32 = 1;
const REFERENCE_LIMIT_SECONDS: u64 = 30;

const LANGUAGES: &[(&str, &str)] = &[
    ("english", "en"),
    ("french", "fr"),
    ("german", "de"),
    ("spanish", "es"),
    ("italian", "it"),
    ("portuguese", "pt"),
    ("dutch", "nl"),
];

pub fn default_model() -> &'static str {
    defaults::DEFAULT_LANGUAGE
}

/// A resolved model/config selection. `language` is the config id for built-ins and `None` for
/// custom configs; `language_code` is the two-letter tag when known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSelection {
    pub model: String,
    pub builtin: bool,
    pub language: Option<String>,
    pub language_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LanguageHint {
    model: String,
    base: &'static str,
    code: &'static str,
}

fn base_of(id: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|(base, _)| id == *base || id.starts_with(&format!("{base}_")))
        .map(|(base, _)| *base)
}

fn base_for_code(value: &str) -> Option<(&'static str, &'static str)> {
    LANGUAGES.iter().copied().find(|(_, code)| *code == value)
}

fn language_hint(value: &str) -> Result<Option<LanguageHint>, Failure> {
    let lower = value.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "default" || lower == "auto" {
        return Ok(None);
    }
    if let Some((base, code)) = base_for_code(&lower) {
        return Ok(Some(LanguageHint {
            model: base.to_string(),
            base,
            code,
        }));
    }
    let available = available_languages();
    if let Some(model) = available
        .iter()
        .find(|model| model.eq_ignore_ascii_case(&lower))
    {
        if let Some(base) = base_of(model) {
            let code = LANGUAGES
                .iter()
                .find(|(name, _)| *name == base)
                .map(|(_, code)| *code)
                .unwrap_or("");
            return Ok(Some(LanguageHint {
                model: model.to_string(),
                base,
                code,
            }));
        }
    }
    Err(Failure::new(
        Code::InvalidArgument,
        format!("unsupported language '{value}'"),
    )
    .with("field", "language")
    .with("value", value)
    .with("available", json!(available)))
}

fn looks_like_config(value: &str) -> bool {
    value.starts_with("hf://")
        || value.starts_with("http://")
        || value.starts_with("https://")
        || value.contains('/')
        || value.contains('\\')
        || value.ends_with(".yaml")
        || value.ends_with(".yml")
}

/// Resolve the canonical model selector. `language` is a compatibility hint, not a second
/// authoritative selector.
pub fn select_model(
    model: Option<&str>,
    language: Option<&str>,
    default_model: &str,
) -> Result<ModelSelection, Failure> {
    let hint = match language {
        None => None,
        Some(value) => language_hint(value)?,
    };
    let requested = model.filter(|value| !value.is_empty() && *value != "default");
    if let Some(value) = requested {
        if looks_like_config(value) {
            if hint.is_some() {
                return Err(Failure::new(
                    Code::LanguageModelMismatch,
                    "a custom config defines its own language; omit the language hint",
                )
                .with("field", "language")
                .with("value", language.unwrap_or(""))
                .with("model", value));
            }
            return Ok(ModelSelection {
                model: value.to_string(),
                builtin: false,
                language: None,
                language_code: None,
            });
        }
        let lower = value.to_ascii_lowercase();
        let available = available_languages();
        let model = if let Some((base, _)) = base_for_code(&lower) {
            base.to_string()
        } else if let Some(model) = available.iter().find(|model| **model == lower) {
            (*model).to_string()
        } else {
            return Err(
                Failure::new(Code::ModelNotFound, format!("unknown model '{value}'"))
                    .with("field", "model")
                    .with("value", value),
            );
        };
        let base = base_of(&model).unwrap_or(defaults::DEFAULT_LANGUAGE);
        let code = LANGUAGES
            .iter()
            .find(|(name, _)| *name == base)
            .map(|(_, code)| code.to_string());
        if let Some(hint) = &hint {
            if hint.base != base {
                return Err(Failure::new(
                    Code::LanguageModelMismatch,
                    "the language hint conflicts with the selected model",
                )
                .with("field", "language")
                .with("value", language.unwrap_or(""))
                .with("model", model)
                .with("language", hint.model.clone()));
            }
        }
        return Ok(ModelSelection {
            model: model.clone(),
            builtin: true,
            language: Some(model),
            language_code: code,
        });
    }
    if let Some(hint) = hint {
        let code = Some(hint.code.to_string());
        return Ok(ModelSelection {
            model: hint.model.clone(),
            builtin: true,
            language: Some(hint.model),
            language_code: code,
        });
    }
    let fallback = default_model.to_string();
    let lower = fallback.to_ascii_lowercase();
    if let Some((base, code)) = base_for_code(&lower) {
        return Ok(ModelSelection {
            model: base.to_string(),
            builtin: true,
            language: Some(base.to_string()),
            language_code: Some(code.to_string()),
        });
    }
    let available = available_languages();
    if let Some(model) = available.iter().find(|model| **model == lower) {
        let base = base_of(model).unwrap_or(defaults::DEFAULT_LANGUAGE);
        let code = LANGUAGES
            .iter()
            .find(|(name, _)| *name == base)
            .map(|(_, code)| code.to_string());
        return Ok(ModelSelection {
            model: (*model).to_string(),
            builtin: true,
            language: Some((*model).to_string()),
            language_code: code,
        });
    }
    Err(Failure::new(
        Code::ModelNotFound,
        format!("unknown default model '{fallback}'"),
    )
    .with("field", "model"))
}

fn map_config_error(error: anyhow::Error, model: &str) -> Failure {
    let message = format!("{error:#}");
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("config file not found") || lower.contains("cannot download") {
        Code::ConfigNotFound
    } else if lower.contains("invalid config")
        || lower.contains("invalid type")
        || lower.contains("unknown field")
        || lower.contains("config should be")
    {
        Code::InvalidConfig
    } else {
        Code::ConfigNotFound
    };
    Failure::new(code, message).with("model", model)
}

fn map_load_error(error: anyhow::Error, model: &str) -> Failure {
    let message = format!("{error:#}");
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("offline mode and the asset is not cached") {
        Code::ModelNotCached
    } else if lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("gated")
        || lower.contains("cannot download")
        || lower.contains("network")
        || lower.contains("timed out")
        || lower.contains("dns")
    {
        Code::ModelDownloadFailed
    } else if lower.contains("cpu")
        || lower.contains("avx")
        || lower.contains("fma")
        || lower.contains("instruction set")
    {
        Code::CpuFeatureMissing
    } else {
        Code::ModelLoadFailed
    };
    Failure::new(code, message).with("model", model)
}

fn map_voice_error(error: anyhow::Error, info: &VoiceInfo) -> Failure {
    let message = format!("{error:#}");
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("offline mode and the asset is not cached") {
        Code::VoiceNotCached
    } else if lower.contains("voice cloning") || lower.contains("without voice cloning") {
        Code::VoiceCloningNotAuthorized
    } else if lower.contains("shape")
        || lower.contains("dimension")
        || lower.contains("dtype")
        || lower.contains("tensor")
    {
        Code::VoiceModelMismatch
    } else if info.source == "builtin" && (lower.contains("not found") || lower.contains("404")) {
        Code::VoiceNotFound
    } else {
        Code::VoiceLoadFailed
    };
    Failure::new(code, message)
        .with("voice", info.voice.clone())
        .with("source", info.source.clone())
}

/// Fail before inference when the binary needs a CPU feature this machine lacks.
pub fn check_cpu() -> Result<(), Failure> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut missing = Vec::new();
        for (name, present) in [
            ("avx2", is_x86_feature_detected!("avx2")),
            ("fma", is_x86_feature_detected!("fma")),
            ("sse4.2", is_x86_feature_detected!("sse4.2")),
        ] {
            if !present {
                missing.push(name);
            }
        }
        if !missing.is_empty() {
            return Err(Failure::new(
                Code::CpuFeatureMissing,
                format!(
                    "this build requires x86-64-v3 CPU features; missing: {}",
                    missing.join(", ")
                ),
            )
            .with("missing", json!(missing))
            .with("required", json!(null)));
        }
    }
    Ok(())
}

fn common_assets_ready(config: &Config) -> bool {
    let tokenizer =
        download::is_cached(&config.flow_lm.lookup_table.tokenizer_path).unwrap_or(false);
    let mimi = config
        .mimi
        .weights_path
        .as_deref()
        .map(|path| download::is_cached(path).unwrap_or(false))
        .unwrap_or(true);
    tokenizer && mimi
}

/// Cache state of one model config. The public fallback is enough for offline use without
/// voice cloning; it is not enough for an audio-file voice.
#[derive(Clone, Debug)]
pub struct ModelAssets {
    pub entries: Vec<Value>,
    pub full: bool,
    pub public: bool,
    pub split: bool,
}

impl ModelAssets {
    pub fn cached(&self) -> bool {
        self.full || self.public || self.split
    }
    pub fn cloning_cached(&self) -> bool {
        self.full
    }
    pub fn route(&self) -> &'static str {
        if self.full {
            "full"
        } else if self.public {
            "without_voice_cloning"
        } else if self.split {
            "split"
        } else {
            "none"
        }
    }
}

fn push_asset(entries: &mut Vec<Value>, kind: &str, reference: &str) {
    if entries
        .iter()
        .any(|entry| entry["kind"] == kind && entry["reference"] == reference)
    {
        return;
    }
    entries.push(json!({
        "kind": kind,
        "reference": reference,
        "cached": download::is_cached(reference).unwrap_or(false),
    }));
}

pub fn model_assets(config: &Config) -> ModelAssets {
    let mut entries = Vec::new();
    push_asset(
        &mut entries,
        "tokenizer",
        &config.flow_lm.lookup_table.tokenizer_path,
    );
    if let Some(path) = config.mimi.weights_path.as_deref() {
        push_asset(&mut entries, "mimi", path);
    }
    if let Some(path) = config.weights_path.as_deref() {
        push_asset(&mut entries, "weights", path);
    }
    if let Some(path) = config.flow_lm.weights_path.as_deref() {
        push_asset(&mut entries, "flow_lm", path);
    }
    if let Some(path) = config.weights_path_without_voice_cloning.as_deref() {
        push_asset(&mut entries, "weights_without_voice_cloning", path);
    }
    let common = common_assets_ready(config);
    let full = config
        .weights_path
        .as_deref()
        .map(|path| common && download::is_cached(path).unwrap_or(false))
        .unwrap_or(false);
    let public = config
        .weights_path_without_voice_cloning
        .as_deref()
        .map(|path| common && download::is_cached(path).unwrap_or(false))
        .unwrap_or(false);
    let split = config.weights_path.is_none()
        && common
        && config
            .flow_lm
            .weights_path
            .as_deref()
            .map(|path| download::is_cached(path).unwrap_or(false))
            .unwrap_or(false);
    ModelAssets {
        entries,
        full,
        public,
        split,
    }
}

fn weights_reference(model: &TtsModel<Backend>) -> String {
    if model.has_voice_cloning() {
        if let Some(path) = model.config.weights_path.as_deref() {
            return path.to_string();
        }
    } else if let Some(path) = model.config.weights_path_without_voice_cloning.as_deref() {
        return path.to_string();
    }
    model
        .config
        .weights_path
        .as_deref()
        .or(model.config.flow_lm.weights_path.as_deref())
        .unwrap_or("unknown")
        .to_string()
}

/// Load-time sampling is part of the engine identity; temperature, noise clamp and seed can be
/// changed for each job without reloading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineKey {
    pub model: String,
    pub quantization: String,
    pub steps: Option<usize>,
    pub eos_threshold_bits: Option<u32>,
}

impl EngineKey {
    pub fn for_job(job: &Job) -> Self {
        Self {
            model: job.selection.model.clone(),
            quantization: job.quantization.clone(),
            steps: job.sampling.steps,
            eos_threshold_bits: job.sampling.eos_threshold.map(f32::to_bits),
        }
    }
}

#[derive(Clone, Debug)]
pub struct VoiceInfo {
    pub voice: String,
    pub source: String,
    pub source_ref: String,
    pub path: String,
    pub cached: bool,
    pub elapsed_ms: u64,
    pub cloning: bool,
    pub default: bool,
}

#[derive(Clone, Debug)]
pub struct GenerationResult {
    pub first_audio_ms: Option<u64>,
    pub audio_duration_ms: u64,
    pub samples: u64,
    pub elapsed_ms: u64,
}

struct ResolvedVoice {
    info: VoiceInfo,
    state: Arc<VoiceState<Backend>>,
}

#[derive(Debug, Deserialize)]
struct VoiceMetadata {
    format: Option<String>,
    version: Option<u32>,
    model: Option<String>,
    state_sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(non_snake_case)]
struct VoiceMetadataOut {
    format: String,
    version: u32,
    protocol: u32,
    model: String,
    language: Option<String>,
    language_code: Option<String>,
    weights_ref: String,
    source_kind: String,
    source: String,
    source_sha256: String,
    state_sha256: String,
    created_at_ms: u64,
    preprocessing: Value,
}

pub struct Engine {
    pub key: EngineKey,
    pub selection: ModelSelection,
    pub model: TtsModel<Backend>,
    voices: VecDeque<(String, Arc<VoiceState<Backend>>)>,
}

impl Engine {
    /// Select, download and load a model. `offline` is applied to the process-wide asset
    /// resolver; callers set the job's effective offline mode first.
    pub fn load(
        selection: &ModelSelection,
        sampling: &Sampling,
        quantization: &str,
    ) -> Result<Self, Failure> {
        if quantization != "f32" {
            return Err(Failure::new(
                Code::UnsupportedOption,
                "this build supports only f32 quantization",
            )
            .with("field", "quantization")
            .with("value", quantization));
        }
        check_cpu()?;
        let (config, origin) = if selection.builtin {
            let language = selection.language.as_deref().ok_or_else(|| {
                Failure::new(
                    Code::InternalError,
                    "a built-in model selection has no language",
                )
                .with("model", selection.model.clone())
            })?;
            Config::load(Some(language), None).map_err(|e| map_config_error(e, &selection.model))?
        } else {
            Config::load(None, Some(&selection.model))
                .map_err(|e| map_config_error(e, &selection.model))?
        };
        if sampling.steps.is_some() && config.flow_type() != FlowType::Lsd {
            return Err(Failure::new(
                Code::UnsupportedOption,
                "sampling.steps applies only to the LSD flow head",
            )
            .with("field", "sampling.steps")
            .with("value", sampling.steps)
            .with(
                "flow",
                format!("{:?}", config.flow_type()).to_ascii_lowercase(),
            ));
        }
        let options = LoadOptions {
            temperature: sampling.temperature,
            sampler_decode_steps: sampling
                .steps
                .unwrap_or(defaults::DEFAULT_SAMPLER_DECODE_STEPS),
            noise_clamp: sampling.noise_clamp,
            eos_threshold: sampling.eos_threshold,
        };
        log::info!("loading Pocket TTS model {}", selection.model);
        let model = TtsModel::<Backend>::load(config, origin, &options)
            .map_err(|e| map_load_error(e, &selection.model))?;
        let key = EngineKey {
            model: selection.model.clone(),
            quantization: quantization.to_string(),
            steps: sampling.steps,
            eos_threshold_bits: sampling.eos_threshold.map(f32::to_bits),
        };
        Ok(Self {
            key,
            selection: selection.clone(),
            model,
            voices: VecDeque::new(),
        })
    }

    pub fn key_for(job: &Job) -> EngineKey {
        EngineKey::for_job(job)
    }

    pub fn sample_rate(&self) -> usize {
        self.model.sample_rate()
    }

    pub fn has_voice_cloning(&self) -> bool {
        self.model.has_voice_cloning()
    }

    fn cache_get(&mut self, key: &str) -> Option<Arc<VoiceState<Backend>>> {
        let index = self.voices.iter().position(|(cached, _)| cached == key)?;
        let item = self.voices.remove(index)?;
        let state = item.1.clone();
        self.voices.push_back(item);
        Some(state)
    }

    fn cache_put(&mut self, key: String, state: Arc<VoiceState<Backend>>) {
        if let Some(index) = self.voices.iter().position(|(cached, _)| *cached == key) {
            self.voices.remove(index);
        }
        self.voices.push_back((key, state));
        while self.voices.len() > VOICE_CACHE_ENTRIES {
            self.voices.pop_front();
        }
    }

    fn resolve_voice(
        &mut self,
        requested: Option<&str>,
        allow_clone: bool,
        default_display: &str,
    ) -> Result<ResolvedVoice, Failure> {
        let started = Instant::now();
        let (kind, display, source_reference, explicit_default): (
            &'static str,
            String,
            String,
            bool,
        ) = match requested {
            Some(name) if defaults::is_predefined_voice(name) => {
                if !self.selection.builtin {
                    return Err(Failure::new(
                        Code::VoiceModelMismatch,
                        "predefined voices are available only for built-in models",
                    )
                    .with("field", "voice")
                    .with("value", name)
                    .with("model", self.selection.model.clone()));
                }
                let language = self.selection.language.as_deref().ok_or_else(|| {
                    Failure::new(
                        Code::InternalError,
                        "a built-in model has no language for a predefined voice",
                    )
                })?;
                (
                    "builtin",
                    name.to_string(),
                    defaults::get_predefined_voice(language, name),
                    false,
                )
            }
            Some(other) if model::is_safetensors_source(other) => {
                ("voice_state", other.to_string(), other.to_string(), false)
            }
            Some(other) => {
                if !self.model.has_voice_cloning() {
                    return Err(Failure::new(Code::VoiceCloningNotAuthorized, "this model cannot clone a voice from audio; use a predefined voice or an exported .safetensors state")
                        .with("field", "voice")
                        .with("value", other)
                        .with("model", self.selection.model.clone()));
                }
                if !allow_clone {
                    return Err(Failure::new(
                        Code::ConsentRequired,
                        "using an audio recording as a voice requires allow_clone: true",
                    )
                    .with("field", "allow_clone")
                    .with("value", other));
                }
                ("audio", other.to_string(), other.to_string(), false)
            }
            None => {
                if self.selection.builtin {
                    let language = self
                        .selection
                        .language
                        .as_deref()
                        .unwrap_or(defaults::DEFAULT_LANGUAGE);
                    let name = defaults::get_default_voice_for_language(Some(language), false);
                    if defaults::is_predefined_voice(&name) {
                        let source = defaults::get_predefined_voice(language, &name);
                        ("builtin", name, source, true)
                    } else {
                        ("audio", default_display.to_string(), name, true)
                    }
                } else {
                    let source = defaults::get_default_voice_for_language(None, true);
                    if !self.model.has_voice_cloning() {
                        return Err(Failure::new(Code::VoiceCloningNotAuthorized, "a custom model's default voice is an audio prompt, but these weights cannot clone voices")
                            .with("field", "voice")
                            .with("value", default_display)
                            .with("model", self.selection.model.clone()));
                    }
                    if !allow_clone {
                        return Err(Failure::new(Code::ConsentRequired, "a custom model's default voice is an audio prompt; set allow_clone: true")
                            .with("field", "allow_clone")
                            .with("value", default_display));
                    }
                    ("audio", default_display.to_string(), source, true)
                }
            }
        };
        let was_cached = download::is_cached(&source_reference).unwrap_or(false);
        let resolved = self
            .resolve_voice_source(&kind, &source_reference, &display)
            .map_err(|error| {
                let info = VoiceInfo {
                    voice: display.clone(),
                    source: kind.to_string(),
                    source_ref: source_reference.clone(),
                    path: String::new(),
                    cached: was_cached,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    cloning: kind == "audio",
                    default: explicit_default,
                };
                match error {
                    ResolveError::Failure(failure) => failure,
                    ResolveError::Backend(error) => map_voice_error(error, &info),
                }
            })?;
        let info = VoiceInfo {
            voice: display,
            source: kind.to_string(),
            source_ref: source_reference,
            path: resolved.path.to_string_lossy().into_owned(),
            cached: was_cached,
            elapsed_ms: started.elapsed().as_millis() as u64,
            cloning: kind == "audio",
            default: explicit_default,
        };
        let key = format!(
            "{}\u{0}{}\u{0}{}",
            self.selection.model, info.source_ref, info.path
        );
        if let Some(state) = self.cache_get(&key) {
            return Ok(ResolvedVoice { info, state });
        }
        let state = self.load_voice_state(&info, &resolved.path)?;
        let state = Arc::new(state);
        self.cache_put(key, state.clone());
        Ok(ResolvedVoice { info, state })
    }

    fn resolve_voice_source(
        &self,
        kind: &str,
        source: &str,
        _display: &str,
    ) -> Result<ResolvedSource, ResolveError> {
        let path = download::download_if_necessary(source).map_err(ResolveError::Backend)?;
        if kind == "voice_state" {
            if let Some(sidecar) = read_sidecar(&path) {
                if sidecar.format.as_deref() == Some(VOICE_STATE_FORMAT) {
                    if sidecar.version != Some(VOICE_STATE_VERSION) {
                        return Err(ResolveError::Failure(
                            Failure::new(
                                Code::VoiceLoadFailed,
                                "unsupported exported voice-state version",
                            )
                            .with("voice", _display)
                            .with("version", sidecar.version),
                        ));
                    }
                    if sidecar.model.as_deref() != Some(self.selection.model.as_str()) {
                        return Err(ResolveError::Failure(
                            Failure::new(
                                Code::VoiceModelMismatch,
                                "the exported voice state belongs to a different model",
                            )
                            .with("voice", _display)
                            .with("model", self.selection.model.clone())
                            .with("voice_model", sidecar.model),
                        ));
                    }
                    if let Some(expected) = sidecar.state_sha256.as_deref() {
                        let actual = sha256_file(&path).map_err(ResolveError::Backend)?;
                        if !actual.eq_ignore_ascii_case(expected) {
                            return Err(ResolveError::Failure(
                                Failure::new(
                                    Code::VoiceLoadFailed,
                                    "the voice-state file does not match its sidecar hash",
                                )
                                .with("voice", _display)
                                .with("path", path.to_string_lossy().into_owned()),
                            ));
                        }
                    }
                }
            }
        }
        Ok(ResolvedSource { path })
    }

    fn load_voice_state(
        &mut self,
        info: &VoiceInfo,
        _path: &Path,
    ) -> Result<VoiceState<Backend>, Failure> {
        let source = match info.source.as_str() {
            "builtin" => info.voice.clone(),
            "voice_state" => info.source_ref.clone(),
            "audio" => info.source_ref.clone(),
            _ => info.source_ref.clone(),
        };
        self.model
            .get_state_for_audio_prompt(&source, info.source == "audio")
            .map_err(|e| map_voice_error(e, info))
            .map_err(|failure| {
                if failure.code == Code::VoiceCloningNotAuthorized && info.source == "audio" {
                    Failure::new(Code::VoiceCloningNotAuthorized, failure.message)
                        .with("voice", info.voice.clone())
                        .with("source", info.source.clone())
                } else {
                    failure
                }
            })
    }

    pub fn prepare_voice(
        &mut self,
        requested: Option<&str>,
        allow_clone: bool,
    ) -> Result<VoiceInfo, Failure> {
        let default_display = if self.selection.builtin {
            defaults::get_default_voice_for_language(self.selection.language.as_deref(), false)
        } else {
            "default".to_string()
        };
        self.resolve_voice(requested, allow_clone, &default_display)
            .map(|resolved| resolved.info)
    }

    /// Generate audio. The callback receives canonical mono f32 PCM at [`Self::sample_rate`].
    /// Cancellation is polled every 100 ms; the upstream stop flag is set at the first
    /// observation. The user callback runs on this thread (so it may use non-Send playback).
    pub fn synthesize(
        &mut self,
        text: &str,
        requested: Option<&str>,
        allow_clone: bool,
        sampling: &Sampling,
        cancelled: &dyn Fn() -> bool,
        on_voice: &mut dyn FnMut(&VoiceInfo),
        on_first_audio: &mut dyn FnMut(u64),
        on_chunk: &mut dyn FnMut(&[f32]) -> Result<(), Failure>,
    ) -> Result<GenerationResult, Failure> {
        if cancelled() {
            return Err(Failure::new(
                Code::Cancelled,
                "the job was cancelled before synthesis started",
            ));
        }
        let default_display = if self.selection.builtin {
            defaults::get_default_voice_for_language(self.selection.language.as_deref(), false)
        } else {
            "default".to_string()
        };
        let resolved = self.resolve_voice(requested, allow_clone, &default_display)?;
        on_voice(&resolved.info);
        self.model
            .set_sampling(sampling.temperature, sampling.noise_clamp, sampling.seed)
            .map_err(|e| {
                Failure::new(
                    Code::BackendError,
                    format!("cannot configure sampling: {e}"),
                )
            })?;
        let started = Instant::now();
        let stop = AtomicBool::new(false);
        let (tx, rx) = sync_channel::<Vec<f32>>(8);
        let frames_after_eos = sampling.frames_after_eos;
        let model = &self.model;
        let state = &resolved.state;
        let mut first_audio_ms = None;
        let mut samples = 0u64;
        let mut sink_failure: Option<Failure> = None;
        let mut was_cancelled = false;
        let mut generation_error: Option<anyhow::Error> = None;

        std::thread::scope(|scope| {
            let stop_ref = &stop;
            let generation = scope.spawn(move || {
                model
                    .generate_audio_stream(
                        state,
                        text,
                        defaults::MAX_TOKEN_PER_CHUNK,
                        frames_after_eos,
                        stop_ref,
                        &mut |pcm| {
                            tx.send(pcm.to_vec())
                                .map_err(|_| anyhow!("audio consumer stopped"))
                        },
                    )
                    .map_err(|error| error)
            });
            loop {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(chunk) => {
                        if chunk.is_empty() {
                            continue;
                        }
                        let first = first_audio_ms.is_none();
                        if first {
                            let elapsed = started.elapsed().as_millis() as u64;
                            first_audio_ms = Some(elapsed);
                            on_first_audio(elapsed);
                        }
                        samples += chunk.len() as u64;
                        if let Err(failure) = on_chunk(&chunk) {
                            stop.store(true, Ordering::Release);
                            if failure.code == Code::Cancelled {
                                was_cancelled = true;
                            } else {
                                sink_failure = Some(failure);
                            }
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if cancelled() {
                            stop.store(true, Ordering::Release);
                            was_cancelled = true;
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(rx);
            generation_error = generation.join().ok().and_then(|result| result.err());
        });

        if sink_failure.is_none() && !was_cancelled {
            if let Some(error) = generation_error {
                return Err(Failure::new(
                    Code::BackendError,
                    format!("synthesis failed: {error:#}"),
                ));
            }
        }
        if let Some(failure) = sink_failure {
            return Err(failure);
        }
        if was_cancelled || cancelled() {
            return Err(Failure::new(Code::Cancelled, "synthesis was cancelled"));
        }
        if samples == 0 {
            return Err(Failure::new(
                Code::BackendError,
                "the model produced no audio",
            ));
        }
        let rate = self.sample_rate().max(1) as u64;
        let audio_duration_ms = (samples * 1000 + rate / 2) / rate;
        Ok(GenerationResult {
            first_audio_ms,
            audio_duration_ms,
            samples,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Convert a reference recording or existing state into a reusable state file plus sidecar.
    /// Invoking export is the explicit consent for an audio source.
    pub fn export_voice(
        &mut self,
        requested: Option<&str>,
        out: &Path,
        overwrite: bool,
        create_folders: bool,
    ) -> Result<Value, Failure> {
        let export_failure = |message: String| {
            Failure::new(Code::VoiceExportFailed, message)
                .with("output", out.to_string_lossy().into_owned())
                .with("voice", requested.unwrap_or("default"))
        };
        if out
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.eq_ignore_ascii_case("safetensors"))
            != Some(true)
        {
            return Err(export_failure(
                "the output must end with .safetensors".into(),
            ));
        }
        let parent = out
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if !parent.exists() {
            if create_folders {
                std::fs::create_dir_all(parent)
                    .map_err(|e| export_failure(format!("cannot create the output folder: {e}")))?;
            } else {
                return Err(export_failure(format!(
                    "the output folder does not exist: {}",
                    parent.display()
                )));
            }
        }
        let mut sidecar = out.as_os_str().to_os_string();
        sidecar.push(".json");
        let sidecar = PathBuf::from(sidecar);
        if out.exists() && !overwrite {
            return Err(export_failure(
                "the output file already exists; pass --overwrite".into(),
            ));
        }
        if sidecar.exists() && !overwrite {
            return Err(export_failure(
                "the sidecar file already exists; pass --overwrite".into(),
            ));
        }
        let default_display = if self.selection.builtin {
            defaults::get_default_voice_for_language(self.selection.language.as_deref(), false)
        } else {
            "default".to_string()
        };
        let resolved = self.resolve_voice(requested, true, &default_display)?;
        if out == Path::new(&resolved.info.path) {
            return Err(export_failure(
                "refusing to replace the source voice file".into(),
            ));
        }
        let prefix = format!(".pocket-voice-{}-", std::process::id());
        let temp = tempfile::Builder::new()
            .prefix(&prefix)
            .suffix(".tmp")
            .tempfile_in(parent)
            .map_err(|e| export_failure(format!("cannot create a temporary output: {e}")))?;
        let temp_path = temp.into_temp_path();
        resolved
            .state
            .export(&temp_path)
            .map_err(|e| export_failure(format!("cannot write the voice state: {e:#}")))?;
        let state_sha256 = sha256_file(&temp_path)
            .map_err(|e| export_failure(format!("cannot hash the exported state: {e:#}")))?;
        let source_sha256 = sha256_file(Path::new(&resolved.info.path)).unwrap_or_default();
        let metadata = VoiceMetadataOut {
            format: VOICE_STATE_FORMAT.to_string(),
            version: VOICE_STATE_VERSION,
            protocol: PROTOCOL as u32,
            model: self.selection.model.clone(),
            language: self.selection.language.clone(),
            language_code: self.selection.language_code.clone(),
            weights_ref: weights_reference(&self.model),
            source_kind: resolved.info.source.clone(),
            source: resolved.info.source_ref.clone(),
            source_sha256,
            state_sha256: state_sha256.clone(),
            created_at_ms: crate::job::now_ms(),
            preprocessing: json!({
                "max_reference_seconds": REFERENCE_LIMIT_SECONDS,
                "truncate_reference": true,
                "format": "mono f32 at 24 kHz before model normalization",
            }),
        };
        let metadata_json = serde_json::to_string_pretty(&metadata)
            .map_err(|e| export_failure(format!("cannot serialize the sidecar: {e}")))?;
        if overwrite {
            if out.exists() {
                std::fs::remove_file(out)
                    .map_err(|e| export_failure(format!("cannot replace the output file: {e}")))?;
            }
            if sidecar.exists() {
                std::fs::remove_file(&sidecar)
                    .map_err(|e| export_failure(format!("cannot replace the sidecar file: {e}")))?;
            }
        }
        temp_path.persist(out).map_err(|e| {
            export_failure(format!(
                "cannot move the voice state into place: {}",
                e.error
            ))
        })?;
        if let Err(error) = std::fs::write(&sidecar, metadata_json) {
            let _ = std::fs::remove_file(out);
            return Err(export_failure(format!("cannot write the sidecar: {error}")));
        }
        Ok(json!({
            "protocol": PROTOCOL,
            "operation": "export_voice",
            "output": out.to_string_lossy().into_owned(),
            "sidecar": sidecar.to_string_lossy().into_owned(),
            "model": self.selection.model,
            "language": self.selection.language,
            "voice": resolved.info.voice,
            "source_kind": resolved.info.source,
            "source": resolved.info.source_ref,
            "metadata": metadata,
            "size_bytes": std::fs::metadata(out).map(|metadata| metadata.len()).unwrap_or(0),
        }))
    }
}

struct ResolvedSource {
    path: PathBuf,
}

enum ResolveError {
    Failure(Failure),
    Backend(anyhow::Error),
}

fn read_sidecar(path: &Path) -> Option<VoiceMetadata> {
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(".json");
    let text = std::fs::read_to_string(PathBuf::from(sidecar)).ok()?;
    serde_json::from_str::<VoiceMetadata>(&text).ok()
}

fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)?;
    Ok(digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Upstream dataset licence for a predefined voice reference. Per-voice terms are
/// published by Kyutai in the voice repository; custom recordings remain user data.
pub fn voice_license(reference: &str) -> (Option<&'static str>, Option<&'static str>) {
    if reference.contains("/expresso/") || reference.contains("/ears/") {
        (
            Some(VOICE_LICENSE_CC_BY_NC),
            Some(VOICE_LICENSE_CC_BY_NC_URL),
        )
    } else if reference.contains("/vctk/")
        || reference.contains("/alba-mackenna/")
        || reference.contains("/cml-tts/")
        || reference.contains("//kyutai/pocket-tts/")
    {
        (Some(VOICE_LICENSE_CC_BY), Some(VOICE_LICENSE_CC_BY_URL))
    } else if reference.contains("/voice-donations/")
        || reference.contains("/voice-zero/")
        || reference.contains("/unmute-prod-website/")
    {
        (Some(VOICE_LICENSE_CC0), Some(VOICE_LICENSE_CC0_URL))
    } else {
        (None, None)
    }
}

/// Licence metadata for a known built-in model. Custom configs are reported as unknown.
pub fn model_license(model: &str, custom: bool) -> Value {
    if custom {
        return json!({
            "id": null, "url": null, "model_card": null,
            "voice_terms": VOICE_TERMS_URL,
        });
    }
    let base = base_of(model).unwrap_or(defaults::DEFAULT_LANGUAGE);
    let _ = base;
    json!({
        "id": MODEL_LICENSE,
        "url": MODEL_LICENSE_URL,
        "model_card": MODEL_CARD_URL,
        "public_model_card": PUBLIC_MODEL_CARD_URL,
        "voice_terms": VOICE_TERMS_URL,
        "voice_license": "varies by voice",
        "note": "The voice catalog reports CC0, CC-BY-4.0 or CC-BY-NC-4.0 per built-in voice; verify the upstream terms and your own rights for recorded or exported voices.",
    })
}

fn model_entry(id: &str, yaml: &str) -> Result<Value, Failure> {
    let config = Config::parse(yaml).map_err(|e| {
        Failure::new(
            Code::InvalidConfig,
            format!("embedded config {id} is invalid: {e:#}"),
        )
    })?;
    let assets = model_assets(&config);
    let base = base_of(id).unwrap_or(id);
    let code = LANGUAGES
        .iter()
        .find(|(name, _)| *name == base)
        .map(|(_, code)| *code);
    let variant = id
        .strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('_'))
        .unwrap_or("default");
    let flow = serde_json::to_value(config.flow_type()).unwrap_or(Value::Null);
    let steps_supported = config.flow_type() == FlowType::Lsd;
    let sampling_controls = if steps_supported {
        json!([
            "temperature",
            "steps",
            "noise_clamp",
            "eos_threshold",
            "frames_after_eos",
            "seed"
        ])
    } else {
        json!([
            "temperature",
            "noise_clamp",
            "eos_threshold",
            "frames_after_eos",
            "seed"
        ])
    };
    let default_voice = defaults::get_default_voice_for_language(Some(id), false);
    Ok(json!({
        "id": id,
        "display_name": id,
        "language": code,
        "language_name": base,
        "family": "Pocket TTS",
        "variant": variant,
        "flow_type": flow,
        "model_size": null,
        "sample_rate": config.mimi.sample_rate,
        "quantization": ["f32"],
        "sampling_controls": sampling_controls,
        "default_voice": default_voice,
        "default_temperature": config.default_temperature,
        "default_eos_threshold": config.default_eos_threshold,
        "default_steps": defaults::DEFAULT_SAMPLER_DECODE_STEPS,
        "default_seed": rng::default_seed(),
        "frames_after_eos": config.model_recommended_frames_after_eos,
        "cached": assets.cached(),
        "cloning_cached": assets.cloning_cached(),
        "cache_route": assets.route(),
        "assets": assets.entries,
        "weights_ref": config.weights_path,
        "weights_without_voice_cloning_ref": config.weights_path_without_voice_cloning,
        "license": MODEL_LICENSE,
        "license_url": MODEL_LICENSE_URL,
        "model_card": MODEL_CARD_URL,
        "source": "builtin",
        "warnings": if assets.cached() { json!([]) } else { json!(["model assets are not completely cached"]) },
    }))
}

/// All embedded built-in model configs and their cache state.
pub fn list_models() -> Result<Value, Failure> {
    let mut models = Vec::new();
    for (id, yaml) in available_configs() {
        models.push(model_entry(id, yaml)?);
    }
    Ok(json!({
        "protocol": PROTOCOL,
        "default_model": default_model(),
        "cache_dir": download::cache_directory().map_err(|e| Failure::new(Code::InternalError, format!("cannot resolve the cache directory: {e:#}")))?.to_string_lossy(),
        "models": models,
    }))
}

pub fn license_info() -> Value {
    json!({
        "component": {"id": "MIT", "url": "https://opensource.org/license/mit"},
        "rust": {"id": "MIT/Apache-2.0", "note": "Rust toolchain baseline; review the COPYRIGHT-library.html shipped with the toolchain"},
        "runtime": {"name": "xn-ptts/ptts", "version": BACKEND_VERSION, "url": "https://github.com/gabrieldemarmiesse/xn-ptts"},
        "model": {"id": MODEL_LICENSE, "url": MODEL_LICENSE_URL, "model_card": MODEL_CARD_URL},
        "voice": {"license": "varies by voice", "terms": VOICE_TERMS_URL, "note": "The voice catalog reports CC0, CC-BY-4.0 or CC-BY-NC-4.0 per built-in voice; recordings and exported states remain user data."},
    })
}

/// The JSON document of the `version` command. One line, protocol fields first.
pub fn version_json() -> Result<Value, Failure> {
    let config = Config::load(Some(default_model()), None)
        .map_err(|e| map_config_error(e, default_model()))?
        .0;
    let assets = model_assets(&config);
    Ok(json!({
        "protocol": PROTOCOL,
        "name": "pocket-tts-cli",
        "version": env!("CARGO_PKG_VERSION"),
        "upstream": BACKEND_VERSION,
        "upstream_revision": "7efa26973f81bba42cf2ace8da2c1eb9b605d54d",
        "build": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "quantization": "f32"},
        "capabilities": {
            "synthesis": true,
            "streaming": true,
            "output_modes": ["file", "device", "both"],
            "file_playback": true,
            "voices": {"predefined": true, "voice_state": true, "audio_cloning": true},
            "voice_cloning": "only when gated weights with the speaker encoder are present",
            "quantization": ["f32"],
            "sampling": ["temperature", "steps", "noise_clamp", "eos_threshold", "frames_after_eos", "seed"],
            "languages": LANGUAGES.iter().map(|(_, code)| *code).collect::<Vec<_>>(),
            "model_selection": "builtin id or custom YAML path/URI",
            "rate": [1.0],
            "worker": true,
        },
        "default_model": default_model(),
        "defaults": {
            "temperature": config.default_temperature,
            "steps": defaults::DEFAULT_SAMPLER_DECODE_STEPS,
            "noise_clamp": null,
            "eos_threshold": config.default_eos_threshold,
            "frames_after_eos": config.model_recommended_frames_after_eos,
            "seed": rng::default_seed(),
            "sample_rate": config.mimi.sample_rate,
            "channels": 1,
            "encoding": "pcm_s16le",
            "model_cached": assets.cached(),
            "cloning_cached": assets.cloning_cached(),
            "cache_route": assets.route(),
        },
        "limits": {
            "text_chars": crate::request::MAX_TEXT_CHARS,
            "queue": 32,
            "voice_cache_entries": VOICE_CACHE_ENTRIES,
            "reference_seconds": REFERENCE_LIMIT_SECONDS,
        },
        "license": license_info(),
        "model_license": model_license(default_model(), false),
    }))
}

/// One-shot `doctor` result. It applies no network operations unless a caller later downloads.
pub fn doctor(model: Option<&str>, language: Option<&str>) -> Result<Value, Failure> {
    let mut checks = Vec::new();
    checks.push(json!({"name": "cpu", "ok": check_cpu().is_ok(), "detail": check_cpu().err().map(|failure| failure.message)}));
    checks.push(json!({"name": "protocol", "ok": true, "detail": format!("protocol {PROTOCOL}")}));
    let selection = select_model(model, language, default_model())?;
    let config = if selection.builtin {
        Config::load(selection.language.as_deref(), None)
            .map_err(|e| map_config_error(e, &selection.model))?
            .0
    } else {
        Config::load(None, Some(&selection.model))
            .map_err(|e| map_config_error(e, &selection.model))?
            .0
    };
    let assets = model_assets(&config);
    checks.push(json!({"name": "model_config", "ok": true, "detail": selection.model}));
    checks.push(json!({"name": "model_assets", "ok": assets.cached(), "detail": {"cached": assets.cached(), "cloning_cached": assets.cloning_cached(), "route": assets.route(), "assets": assets.entries}}));
    let cache = download::cache_directory().map_err(|e| {
        Failure::new(
            Code::InternalError,
            format!("cannot resolve the cache directory: {e:#}"),
        )
    })?;
    checks.push(json!({"name": "cache", "ok": cache.exists() || std::fs::create_dir_all(&cache).is_ok(), "detail": cache.to_string_lossy()}));
    let devices = crate::playback::list_devices();
    checks.push(json!({"name": "audio", "ok": devices.is_ok(), "detail": match devices { Ok(value) => value, Err(failure) => json!({"error": failure.message}) }}));
    let ok = checks.iter().all(|check| check["ok"] == true);
    Ok(json!({
        "protocol": PROTOCOL,
        "ok": ok,
        "model": selection.model,
        "language": selection.language_code,
        "offline": download::offline(),
        "checks": checks,
        "version": env!("CARGO_PKG_VERSION"),
        "backend": BACKEND_VERSION,
        "cache_dir": cache.to_string_lossy(),
        "license": license_info(),
    }))
}

/// Download all assets needed to load a model. The full weights are preferred; the public
/// fallback is used when full weights cannot be fetched and the config defines that fallback.
pub fn download_model(selection: &ModelSelection) -> Result<Value, Failure> {
    check_cpu()?;
    let config = if selection.builtin {
        Config::load(selection.language.as_deref(), None)
            .map_err(|e| map_config_error(e, &selection.model))?
            .0
    } else {
        Config::load(None, Some(&selection.model))
            .map_err(|e| map_config_error(e, &selection.model))?
            .0
    };
    let download_one = |reference: &str, kind: &str| -> Result<PathBuf, Failure> {
        download::download_if_necessary(reference).map_err(|e| {
            let message = format!("{e:#}");
            let lower = message.to_ascii_lowercase();
            let code = if lower.contains("offline mode and the asset is not cached") {
                Code::ModelNotCached
            } else {
                Code::ModelDownloadFailed
            };
            Failure::new(code, message)
                .with("model", selection.model.clone())
                .with("asset", kind)
                .with("reference", reference)
        })
    };
    download_one(&config.flow_lm.lookup_table.tokenizer_path, "tokenizer")?;
    if let Some(path) = config.mimi.weights_path.as_deref() {
        download_one(path, "mimi")?;
    }
    let route = if let Some(path) = config.weights_path.as_deref() {
        match download_one(path, "weights") {
            Ok(_) => "full",
            Err(full_error) => {
                if let Some(fallback) = config.weights_path_without_voice_cloning.as_deref() {
                    download_one(fallback, "weights_without_voice_cloning").map_err(
                        |fallback_error| {
                            if full_error.code == Code::ModelNotCached
                                || fallback_error.code == Code::ModelNotCached
                            {
                                Failure::new(
                                    Code::ModelNotCached,
                                    format!(
                                        "no complete model route is cached; full: {}; fallback: {}",
                                        full_error.message, fallback_error.message
                                    ),
                                )
                                .with("model", selection.model.clone())
                            } else {
                                Failure::new(
                                    Code::ModelDownloadFailed,
                                    format!(
                                        "full weights: {}; fallback: {}",
                                        full_error.message, fallback_error.message
                                    ),
                                )
                                .with("model", selection.model.clone())
                            }
                        },
                    )?;
                    "without_voice_cloning"
                } else {
                    return Err(full_error);
                }
            }
        }
    } else if let Some(path) = config.flow_lm.weights_path.as_deref() {
        download_one(path, "flow_lm")?;
        "split"
    } else {
        return Err(
            Failure::new(Code::ModelLoadFailed, "the config names no weights path")
                .with("model", selection.model.clone()),
        );
    };
    let assets = model_assets(&config);
    // A real load validates the files, tokenizer and model dimensions. Keep no model resident.
    let sampling = Sampling::default();
    let engine = Engine::load(selection, &sampling, "f32")?;
    let cloning = engine.has_voice_cloning();
    let sample_rate = engine.sample_rate();
    drop(engine);
    Ok(json!({
        "protocol": PROTOCOL,
        "operation": "download_model",
        "model": selection.model,
        "language": selection.language,
        "language_code": selection.language_code,
        "route": route,
        "voice_cloning": cloning,
        "cached": assets.cached(),
        "cloning_cached": assets.cloning_cached(),
        "assets": assets.entries,
        "validated": true,
        "sample_rate": sample_rate,
        "license": if selection.builtin { model_license(&selection.model, false) } else { model_license(&selection.model, true) },
        "offline": download::offline(),
    }))
}

/// Catalog entries for one built-in model. Custom configs have no predefined catalog.
pub fn list_voices(selection: &ModelSelection) -> Result<Value, Failure> {
    if !selection.builtin {
        return Ok(json!({
            "protocol": PROTOCOL,
            "model": selection.model,
            "language": null,
            "default_voice": "default",
            "voices": [],
            "note": "custom configs have no predefined voice catalog; use a .safetensors state or a reference recording with allow_clone",
        }));
    }
    let language = selection
        .language
        .as_deref()
        .unwrap_or(defaults::DEFAULT_LANGUAGE);
    let default = defaults::get_default_voice_for_language(Some(language), false);
    let code = selection.language_code.clone();
    let mut voices = Vec::new();
    for name in defaults::predefined_voice_names() {
        let reference = defaults::get_predefined_voice(language, name);
        let origin = defaults::ORIGINS_OF_PREDEFINED_VOICES
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .map(|(_, origin)| *origin);
        let (license, license_url) = origin.map(voice_license).unwrap_or((None, None));
        voices.push(json!({
            "name": name,
            "model": selection.model,
            "language": code,
            "source": "builtin",
            "cached": download::is_cached(&reference).unwrap_or(false),
            "default": name == default,
            "license": license,
            "license_url": license_url,
            "origin": origin,
            "terms_url": VOICE_TERMS_URL,
            "reference": reference,
        }));
    }
    Ok(json!({
        "protocol": PROTOCOL,
        "model": selection.model,
        "language": code,
        "default_voice": default,
        "voices": voices,
        "source": "builtin",
    }))
}

/// Effective sampling values reported with a model.
pub fn effective_sampling(config: &Config, sampling: &Sampling) -> Value {
    let effective_steps = match config.flow_type() {
        FlowType::Lsd | FlowType::FlowMatching => sampling
            .steps
            .unwrap_or(defaults::DEFAULT_SAMPLER_DECODE_STEPS),
        FlowType::Drifting | FlowType::Pointwise => 1,
    };
    json!({
        "temperature": sampling.temperature.unwrap_or(config.default_temperature),
        "steps": effective_steps,
        "noise_clamp": sampling.noise_clamp,
        "eos_threshold": sampling.eos_threshold.unwrap_or(config.default_eos_threshold),
        "frames_after_eos": sampling.frames_after_eos.or(config.model_recommended_frames_after_eos),
        "seed": sampling.effective_seed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predefined_voice_licenses_follow_upstream_sources() {
        assert_eq!(
            voice_license("hf://kyutai/tts-voices/expresso/x.wav"),
            (
                Some("CC-BY-NC-4.0"),
                Some("https://creativecommons.org/licenses/by-nc/4.0/")
            )
        );
        assert_eq!(
            voice_license("hf://kyutai/tts-voices/ears/x.wav"),
            (
                Some("CC-BY-NC-4.0"),
                Some("https://creativecommons.org/licenses/by-nc/4.0/")
            )
        );
        assert_eq!(
            voice_license("hf://kyutai/tts-voices/vctk/x.wav"),
            (
                Some("CC-BY-4.0"),
                Some("https://creativecommons.org/licenses/by/4.0/")
            )
        );
        assert_eq!(
            voice_license("hf://kyutai/tts-voices/voice-donations/x.wav"),
            (
                Some("CC0-1.0"),
                Some("https://creativecommons.org/publicdomain/zero/1.0/")
            )
        );
        assert_eq!(
            voice_license("hf://kyutai/tts-voices/voice-zero/x.wav"),
            (
                Some("CC0-1.0"),
                Some("https://creativecommons.org/publicdomain/zero/1.0/")
            )
        );
        assert_eq!(
            voice_license("hf://kyutai/pocket-tts/x.wav"),
            (
                Some("CC-BY-4.0"),
                Some("https://creativecommons.org/licenses/by/4.0/")
            )
        );
        assert_eq!(voice_license("local-recording.wav"), (None, None));
    }
}
