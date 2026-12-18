//! One synthesis job: the state machine, its status file and the PCM fan-out.
//!
//! Each chunk from the backend is written to the WAV file and queued for playback in turn, so
//! `both` mode records exactly the samples it plays, from a single synthesis.

use crate::engine::{Engine, EngineKey, VoiceInfo};
use crate::playback::Playback;
use crate::protocol::{Code, Events, Failure};
use crate::request::{Job, Mode};
use crate::wav::WavSink;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Audio milliseconds between `progress` events.
const PROGRESS_EVERY_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Queued,
    Initializing,
    LoadingModel,
    Running,
    Playing,
    Completed,
    Cancelled,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Initializing => "initializing",
            State::LoadingModel => "loading_model",
            State::Running => "running",
            State::Playing => "playing",
            State::Completed => "completed",
            State::Cancelled => "cancelled",
            State::Failed => "failed",
        }
    }
    pub fn is_terminal(self) -> bool {
        self >= State::Completed
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Write `value` to `path` through a temporary sibling and a rename, so readers never see a
/// partial document.
///
/// On Windows a reader holding the file open makes the rename fail briefly, so it is retried.
pub fn write_atomic(path: &Path, value: &Value) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, value.to_string())?;
    let mut attempt = 0;
    loop {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 50 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
}

/// A job's observable status, mirrored to JSONL events and an optional status file.
pub struct Tracker<'a> {
    events: &'a Events,
    file: Option<PathBuf>,
    pub job_id: String,
    state: State,
    stage: String,
    created_at: u64,
    started_at: Option<u64>,
    clock: Instant,
    first_audio_ms: Option<u64>,
    audio_duration_ms: u64,
    output_file: Option<String>,
    device_id: Option<String>,
    error: Option<Value>,
    result: Option<Value>,
}

impl<'a> Tracker<'a> {
    pub fn new(events: &'a Events, job_id: &str, file: Option<PathBuf>) -> Self {
        Self {
            events,
            file,
            job_id: job_id.to_string(),
            state: State::Queued,
            stage: "queued".into(),
            created_at: now_ms(),
            started_at: None,
            clock: Instant::now(),
            first_audio_ms: None,
            audio_duration_ms: 0,
            output_file: None,
            device_id: None,
            error: None,
            result: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    pub fn status(&self) -> Value {
        json!({
            "protocol": crate::protocol::PROTOCOL,
            "job_id": self.job_id,
            "state": self.state.as_str(),
            "stage": self.stage,
            "finished": self.state.is_terminal(),
            "created_at": self.created_at,
            "started_at": self.started_at,
            "first_audio_ms": self.first_audio_ms,
            "audio_duration_ms": self.audio_duration_ms,
            "elapsed_ms": self.started_at.map(|_| self.elapsed_ms()),
            "output_file": self.output_file,
            "device_id": self.device_id,
            "error": self.error,
            "result": self.result,
        })
    }

    fn persist(&self) {
        if let Some(path) = &self.file {
            if let Err(e) = write_atomic(path, &self.status()) {
                eprintln!(
                    "pocket-tts-cli: cannot write status {}: {e}",
                    path.display()
                );
            }
        }
    }

    /// Emit `event` and move to `state`. States only move forward; a terminal state is final.
    pub fn event(&mut self, event: &str, state: Option<State>, fields: Value) {
        if self.state.is_terminal() {
            return;
        }
        if let Some(next) = state {
            if next > self.state || next.is_terminal() {
                if self.started_at.is_none() && next >= State::Initializing {
                    self.started_at = Some(now_ms());
                    self.clock = Instant::now();
                }
                self.state = next;
            }
        }
        self.stage = event.to_string();
        self.events.emit(event, Some(&self.job_id), fields);
        self.persist();
    }

    pub fn fail(&mut self, failure: &Failure) {
        if failure.code == Code::Cancelled {
            self.event(
                "cancelled",
                Some(State::Cancelled),
                json!({"elapsed_ms": self.elapsed_ms(), "output_file": self.output_file}),
            );
            return;
        }
        self.error = Some(failure.to_json());
        self.event(
            "failed",
            Some(State::Failed),
            json!({"error": failure.to_json(), "output_file": self.output_file}),
        );
    }

    pub fn complete(&mut self, result: Value) {
        self.result = Some(result.clone());
        self.event("completed", Some(State::Completed), result);
    }
}

/// Keep the loaded engine when the key matches; otherwise drop it first (bounding memory) and
/// load the requested model.
pub fn ensure_engine(
    slot: &mut Option<Engine>,
    key: EngineKey,
    job: &Job,
    tracker: &mut Tracker,
) -> Result<(), Failure> {
    if slot.as_ref().is_some_and(|e| e.key == key) {
        return Ok(());
    }
    *slot = None;
    tracker.event(
        "loading_model",
        Some(State::LoadingModel),
        json!({"model": key.model, "quantization": key.quantization, "language": job.selection.language_code}),
    );
    let started = Instant::now();
    let engine = Engine::load(&job.selection, &job.sampling, &job.quantization)?;
    tracker.event(
        "model_loaded",
        None,
        json!({
            "model": job.selection.model,
            "quantization": job.quantization,
            "sample_rate": engine.sample_rate(),
            "load_ms": started.elapsed().as_millis() as u64,
            "voice_cloning": engine.has_voice_cloning(),
            "license": crate::engine::model_license(&job.selection.model, !job.selection.builtin),
        }),
    );
    *slot = Some(engine);
    Ok(())
}

/// Run `job` to a terminal state. Every outcome is reported through `tracker`.
pub fn run(
    slot: &mut Option<Engine>,
    job: &Job,
    offline: bool,
    cancelled: &dyn Fn() -> bool,
    tracker: &mut Tracker,
) {
    crate::download::set_offline(offline || job.offline);
    if let Err(failure) = run_inner(slot, job, cancelled, tracker) {
        tracker.fail(&failure);
    }
}

fn run_inner(
    slot: &mut Option<Engine>,
    job: &Job,
    cancelled: &dyn Fn() -> bool,
    tracker: &mut Tracker,
) -> Result<(), Failure> {
    let check = || {
        if cancelled() {
            Err(Failure::new(Code::Cancelled, "cancelled"))
        } else {
            Ok(())
        }
    };
    tracker.event(
        "started",
        Some(State::Initializing),
        json!({"mode": job.mode.as_str(), "offline": crate::download::offline()}),
    );
    check()?;
    let key = EngineKey::for_job(job);
    ensure_engine(slot, key, job, tracker)?;
    check()?;
    let engine = slot
        .as_mut()
        .ok_or_else(|| Failure::new(Code::InternalError, "no engine"))?;
    let info = engine.prepare_voice(job.voice.as_deref(), job.allow_clone)?;
    tracker.event(
        "voice_prepared",
        None,
        json!({
            "voice": info.voice,
            "source": info.source,
            "cached": info.cached,
            "elapsed_ms": info.elapsed_ms,
            "cloning": info.cloning,
            "default": info.default,
        }),
    );
    check()?;
    let sample_rate = engine.sample_rate() as u32;
    let sampling_json = crate::engine::effective_sampling(&engine.model.config, &job.sampling);
    let license = crate::engine::model_license(&job.selection.model, !job.selection.builtin);

    // Open both destinations before generating anything, so a bad path or device fails fast.
    let mut sink = match (&job.file, job.mode.writes_file()) {
        (Some(path), true) => Some(WavSink::create(
            path,
            sample_rate,
            job.overwrite,
            job.create_folders,
        )?),
        _ => None,
    };
    let mut playback = match job.mode.plays() {
        true => Some(Playback::open(&job.device, sample_rate)?),
        false => None,
    };
    if let Some(p) = &playback {
        tracker.device_id = Some(p.device_id.clone());
    }

    tracker.event(
        "synthesis_started",
        Some(State::Running),
        json!({
            "voice": info.voice,
            "source": info.source,
            "sample_rate": sample_rate,
            "model": job.selection.model,
            "language": job.selection.language_code,
            "sampling": sampling_json,
        }),
    );

    let synthesis_started = Instant::now();
    let tracker_cell = RefCell::new(tracker);
    let mut samples = 0u64;
    let mut next_progress = PROGRESS_EVERY_MS;
    let mut announced_playing = false;
    let synthesis = {
        let cell = &tracker_cell;
        let mut on_voice = |_info: &VoiceInfo| {};
        let mut on_first_audio = |_engine_ms: u64| {
            let mut t = cell.borrow_mut();
            let ms = t.elapsed_ms();
            t.first_audio_ms = Some(ms);
            t.event("first_audio", None, json!({"elapsed_ms": ms}));
        };
        let mut on_chunk = |chunk: &[f32]| -> Result<(), Failure> {
            let mut t = cell.borrow_mut();
            if let Some(s) = sink.as_mut() {
                s.write(chunk)?;
            }
            if let Some(p) = playback.as_mut() {
                p.push(chunk, cancelled)?;
                if !announced_playing && p.played_samples() > 0 {
                    announced_playing = true;
                    t.event(
                        "playing",
                        Some(State::Playing),
                        json!({"device_id": p.device_id, "device_name": p.device_name}),
                    );
                }
            }
            samples += chunk.len() as u64;
            t.audio_duration_ms = (samples * 1000 + sample_rate as u64 / 2) / sample_rate as u64;
            if t.audio_duration_ms >= next_progress {
                next_progress = t.audio_duration_ms + PROGRESS_EVERY_MS;
                let played_ms = playback
                    .as_ref()
                    .map(|p| p.played_samples() * 1000 / p.device_rate.max(1) as u64);
                let audio_duration_ms = t.audio_duration_ms;
                t.event(
                    "progress",
                    None,
                    json!({"audio_duration_ms": audio_duration_ms, "played_ms": played_ms}),
                );
            }
            Ok(())
        };
        engine.synthesize(
            &job.text,
            job.voice.as_deref(),
            job.allow_clone,
            &job.sampling,
            cancelled,
            &mut on_voice,
            &mut on_first_audio,
            &mut on_chunk,
        )
    };
    let tracker = tracker_cell.into_inner();

    let outcome = match synthesis {
        Ok(generation) => {
            if let Some(p) = playback.as_mut() {
                if !announced_playing {
                    tracker.event(
                        "playing",
                        Some(State::Playing),
                        json!({"device_id": p.device_id, "device_name": p.device_name}),
                    );
                }
                if let Err(failure) = p.drain(cancelled) {
                    Err(failure)
                } else {
                    Ok(generation)
                }
            } else {
                Ok(generation)
            }
        }
        Err(failure) => Err(failure),
    };

    let synthesis_ms = synthesis_started.elapsed().as_millis() as u64;
    match outcome {
        Ok(generation) => {
            if let Some(p) = playback.as_mut() {
                p.stop();
            }
            let output = match sink.take() {
                Some(s) => {
                    let path = s.finish()?;
                    let path = path.to_string_lossy().into_owned();
                    tracker.output_file = Some(path.clone());
                    Some(path)
                }
                None => None,
            };
            let audio_duration_ms = generation.audio_duration_ms;
            let duration_ms = tracker.elapsed_ms();
            let rtf = if audio_duration_ms > 0 {
                ((duration_ms as f64 / audio_duration_ms as f64) * 1000.0).round() / 1000.0
            } else {
                0.0
            };
            let mut result = Map::new();
            result.insert("mode".into(), json!(job.mode.as_str()));
            result.insert("output_file".into(), json!(output));
            result.insert("sample_rate".into(), json!(sample_rate));
            result.insert("channels".into(), json!(1));
            result.insert(
                "encoding".into(),
                json!(if job.mode == Mode::Device {
                    Value::Null
                } else {
                    json!("pcm_s16le")
                }),
            );
            result.insert("samples".into(), json!(generation.samples));
            result.insert("audio_duration_ms".into(), json!(audio_duration_ms));
            result.insert("duration_ms".into(), json!(duration_ms));
            result.insert(
                "synthesis_ms".into(),
                json!(generation.elapsed_ms.min(synthesis_ms)),
            );
            result.insert("first_audio_ms".into(), json!(tracker.first_audio_ms));
            result.insert("rtf".into(), json!(rtf));
            result.insert("model".into(), json!(job.selection.model));
            result.insert("language".into(), json!(job.selection.language_code));
            result.insert("quantization".into(), json!(job.quantization));
            result.insert("sampling".into(), json!(sampling_json));
            result.insert("voice".into(), json!(info.voice));
            result.insert("voice_source".into(), json!(info.source));
            result.insert("voice_cached".into(), json!(info.cached));
            result.insert("rate".into(), json!(1.0));
            result.insert(
                "device_id".into(),
                json!(playback.as_ref().map(|p| p.device_id.clone())),
            );
            result.insert(
                "device_channels".into(),
                json!(playback.as_ref().map(|p| p.channels)),
            );
            result.insert(
                "underruns".into(),
                json!(playback.as_ref().map(|p| p.underruns())),
            );
            result.insert("license".into(), json!(license));
            tracker.complete(Value::Object(result));
            Ok(())
        }
        Err(failure) => {
            if let Some(p) = playback.as_mut() {
                p.stop();
            }
            if let Some(s) = sink.take() {
                tracker.output_file = s
                    .abandon(job.partial_file_policy)
                    .map(|p| p.to_string_lossy().into_owned());
            }
            Err(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_monotonic_and_terminal_is_final() {
        let events = Events::new();
        let dir = std::env::temp_dir().join(format!("phonon-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("j.json");
        let mut t = Tracker::new(&events, "j", Some(file.clone()));
        t.event("started", Some(State::Initializing), json!({}));
        t.event("synthesis_started", Some(State::Running), json!({}));
        t.event("loading_model", Some(State::LoadingModel), json!({}));
        assert_eq!(t.state(), State::Running, "no going back");
        t.fail(&Failure::new(Code::Cancelled, "x"));
        assert_eq!(t.state(), State::Cancelled);
        t.complete(json!({}));
        assert_eq!(t.state(), State::Cancelled, "terminal is final");
        let status: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(status["state"], "cancelled");
        assert_eq!(status["finished"], true);
        assert!(status["started_at"].is_u64());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failures_carry_their_code() {
        let events = Events::new();
        let mut t = Tracker::new(&events, "j", None);
        t.fail(&Failure::new(Code::ModelNotCached, "offline"));
        assert_eq!(t.status()["error"]["code"], "model_not_cached");
        assert_eq!(t.status()["state"], "failed");
    }
}
