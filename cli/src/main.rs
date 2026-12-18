//! `pocket-tts-cli`: the native runtime of the Pocket-TTS 4D component.
//!
//! Local text-to-speech on Kyutai's `ptts` runtime, with streaming device playback, WAV
//! recording from the same PCM stream, voice-state export, and a persistent JSONL worker.
//! stdout is the versioned protocol; stderr is diagnostics only.

mod audio;
mod config;
mod defaults;
mod download;
mod engine;
mod job;
mod logging;
mod model;
mod playback;
mod protocol;
mod request;
mod rng;
mod serve;
mod status;
mod text;
mod tokenizer;
mod wav;
mod weights;

use clap::{Parser, Subcommand};
use engine::ModelSelection;
use protocol::{Code, Events, Failure, PROTOCOL, print_object};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Parser, Debug)]
#[command(
    name = "pocket-tts-cli",
    disable_version_flag = true,
    about = "Local text-to-speech for the Pocket-TTS 4D component"
)]
struct Cli {
    /// Print {"protocol":1,"version":...} and exit.
    #[arg(long = "version", global = false)]
    version: bool,
    /// Requested protocol version (only 1 is supported).
    #[arg(long = "protocol", global = true, default_value_t = 1)]
    protocol: u64,
    /// Model cache folder; absolute.
    #[arg(long = "cache-dir", global = true)]
    cache_dir: Option<PathBuf>,
    /// Never contact the network; fail with model_not_cached instead.
    #[arg(long, global = true)]
    offline: bool,
    /// CPU threads for inference (0 = one per logical core).
    #[arg(long, global = true, default_value_t = 0)]
    threads: usize,
    /// stderr diagnostic level: off | error | warn | info | debug | trace.
    #[arg(long = "log-level", global = true)]
    log_level: Option<String>,
    /// JSON synthesis request file, or `-` for stdin.
    #[arg(long, global = true, value_name = "FILE")]
    request: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Executable, protocol, backend versions and effective defaults.
    Version,
    /// One-shot synthesis from a JSON request or the convenience flags below.
    Synthesize {
        /// Short text for diagnostics; use --request for production.
        #[arg(long)]
        text: Option<String>,
        /// Read text from a UTF-8 file.
        #[arg(long = "text-file")]
        text_file: Option<PathBuf>,
        /// Built-in model id or config reference.
        #[arg(long)]
        model: Option<String>,
        /// Compatibility alias for a built-in language.
        #[arg(long)]
        language: Option<String>,
        /// Catalog name, audio reference, exported state, or supported URI.
        #[arg(long)]
        voice: Option<String>,
        /// Explicit consent for cloning an audio reference.
        #[arg(long = "allow-clone")]
        allow_clone: bool,
        #[arg(long, allow_hyphen_values = true)]
        temperature: Option<f32>,
        #[arg(long)]
        steps: Option<usize>,
        #[arg(long = "noise-clamp", allow_hyphen_values = true)]
        noise_clamp: Option<f32>,
        #[arg(long = "eos-threshold", allow_hyphen_values = true)]
        eos_threshold: Option<f32>,
        #[arg(long = "frames-after-eos")]
        frames_after_eos: Option<usize>,
        #[arg(long)]
        seed: Option<u64>,
        /// `file` (default), `device`, or `both`.
        #[arg(long = "output-mode")]
        output_mode: Option<String>,
        /// WAV output path in file/both mode; relative paths are resolved here.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Audio output device in device/both mode.
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        overwrite: bool,
        #[arg(long = "create-folders")]
        create_folders: bool,
        #[arg(long = "partial-file-policy")]
        partial_file_policy: Option<String>,
        #[arg(long)]
        quantization: Option<String>,
        /// Write the job status here atomically after every event.
        #[arg(long = "status-file")]
        status_file: Option<PathBuf>,
        /// Cancel the job when this file appears.
        #[arg(long = "cancel-file")]
        cancel_file: Option<PathBuf>,
        /// Validate the request and print the resolved job without synthesizing.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// Persistent worker: JSONL control on stdin, events on stdout.
    Serve {
        /// Folder for server.json, jobs/<id>.json status files and control/ requests.
        #[arg(long = "state-dir")]
        state_dir: PathBuf,
        /// stdout events: `all`, or `none` when the client reads the status files only.
        #[arg(long, default_value = "all", value_parser = ["all", "none"])]
        events: String,
    },
    /// List the voice catalog for a model.
    Voices {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        language: Option<String>,
        /// List the catalog without loading the model.
        #[arg(long = "catalog-only")]
        catalog_only: bool,
    },
    /// Output devices of the default audio host.
    Devices,
    /// Play an existing PCM16 WAV through an audio output device.
    Play {
        /// WAV file to play. Only mono/stereo 16-bit integer PCM is accepted.
        #[arg(long)]
        file: PathBuf,
        /// Audio output device id, or `default`.
        #[arg(long, default_value = "default")]
        device: String,
    },
    /// Models in the local cache and the built-in configs.
    Models,
    /// Download (or verify the cache of) a model and its runtime assets.
    DownloadModel {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long, default_value = "f32")]
        quantization: String,
    },
    /// Convert a voice reference to a reusable `.safetensors` state.
    ExportVoice {
        /// Built-in voice name, audio reference (invocation implies consent), or state.
        #[arg(long)]
        voice: Option<String>,
        /// Destination `.safetensors` state.
        #[arg(long = "out", visible_alias = "output")]
        out: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long, default_value = "f32")]
        quantization: String,
        /// Explicitly acknowledge audio voice cloning (optional for export).
        #[arg(long = "allow-clone")]
        allow_clone: bool,
        /// Replace an existing state and/or sidecar.
        #[arg(long)]
        overwrite: bool,
        /// Create missing parent folders.
        #[arg(long = "create-folders")]
        create_folders: bool,
    },
    /// Status of a persistent worker's state folder.
    Status {
        #[arg(long = "state-dir")]
        state_dir: PathBuf,
        #[arg(long = "job-id")]
        job_id: Option<String>,
    },
    /// Check the runtime, CPU features, model assets, cache and audio subsystem.
    Doctor {
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        language: Option<String>,
    },
}

/// Exit statuses: 0 success, 1 runtime failure, 2 invalid invocation, 3 cancelled.
const EXIT_FAILED: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_CANCELLED: i32 = 3;

fn fail(failure: Failure, status: i32) -> ! {
    eprintln!("{}", failure.envelope());
    std::process::exit(status);
}

fn usage(message: impl Into<String>) -> ! {
    fail(Failure::new(Code::InvalidArgument, message), EXIT_USAGE)
}

fn configure(cli: &Cli) {
    let level = match cli.log_level.as_deref() {
        None => log::LevelFilter::Error,
        Some(value) => logging::parse_level(value).unwrap_or_else(|| {
            usage(format!(
                "invalid --log-level '{value}'; use off|error|warn|info|debug|trace"
            ))
        }),
    };
    logging::init_level(level);
    if cli.protocol != PROTOCOL {
        usage(format!(
            "unsupported protocol {}; this executable speaks protocol {PROTOCOL}",
            cli.protocol
        ));
    }
    if let Some(dir) = &cli.cache_dir {
        if !dir.is_absolute() {
            usage("--cache-dir must be an absolute path");
        }
        // SAFETY: called once before any worker thread or model is started.
        unsafe { std::env::set_var("POCKET_TTS_CACHE", dir) };
    }
    if cli.threads > 0 {
        xn::set_num_threads(cli.threads);
    }
    download::set_offline(cli.offline);
}

fn normal_quantization(value: &str) -> Result<String, Failure> {
    match value.to_ascii_lowercase().as_str() {
        "f32" | "none" => Ok("f32".to_string()),
        _ => Err(Failure::new(
            Code::UnsupportedOption,
            "this build supports only f32 (alias none) quantization",
        )
        .with("field", "quantization")
        .with("value", value)),
    }
}

fn select(model: Option<&str>, language: Option<&str>) -> Result<ModelSelection, Failure> {
    engine::select_model(model, language, engine::default_model())
}

fn load_engine(selection: &ModelSelection) -> Result<engine::Engine, Failure> {
    engine::Engine::load(selection, &request::Sampling::default(), "f32")
}

fn read_request(path: &str) -> Result<Value, Failure> {
    let text = if path == "-" {
        let mut buffer = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buffer).map_err(|e| {
            Failure::new(
                Code::InvalidArgument,
                format!("cannot read the request from stdin: {e}"),
            )
        })?;
        buffer
    } else {
        std::fs::read_to_string(path).map_err(|e| {
            Failure::new(
                Code::InvalidArgument,
                format!("cannot read request file {path}: {e}"),
            )
            .with("field", "request")
        })?
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: Value = serde_json::from_str(text).map_err(|e| {
        Failure::new(Code::InvalidArgument, format!("request is not JSON: {e}"))
            .with("field", "request")
    })?;
    if !value.is_object() {
        return Err(
            Failure::new(Code::InvalidArgument, "the request must be a JSON object")
                .with("field", "request"),
        );
    }
    Ok(value)
}

fn request_fallback_id(value: &Value) -> String {
    value
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|id| request::valid_job_id(id))
        .map(str::to_string)
        .unwrap_or_else(|| format!("job-{}", std::process::id()))
}

struct Convenience {
    text: Option<String>,
    text_file: Option<PathBuf>,
    model: Option<String>,
    language: Option<String>,
    voice: Option<String>,
    allow_clone: bool,
    temperature: Option<f32>,
    steps: Option<usize>,
    noise_clamp: Option<f32>,
    eos_threshold: Option<f32>,
    frames_after_eos: Option<usize>,
    seed: Option<u64>,
    output_mode: Option<String>,
    file: Option<PathBuf>,
    device: Option<String>,
    overwrite: bool,
    create_folders: bool,
    partial_file_policy: Option<String>,
    quantization: Option<String>,
}

impl Convenience {
    fn used(&self) -> bool {
        self.text.is_some()
            || self.text_file.is_some()
            || self.model.is_some()
            || self.language.is_some()
            || self.voice.is_some()
            || self.allow_clone
            || self.temperature.is_some()
            || self.steps.is_some()
            || self.noise_clamp.is_some()
            || self.eos_threshold.is_some()
            || self.frames_after_eos.is_some()
            || self.seed.is_some()
            || self.output_mode.is_some()
            || self.file.is_some()
            || self.device.is_some()
            || self.overwrite
            || self.create_folders
            || self.partial_file_policy.is_some()
            || self.quantization.is_some()
    }

    fn request(&self) -> Result<Value, Failure> {
        let text = match (&self.text, &self.text_file) {
            (Some(_), Some(_)) => {
                return Err(Failure::new(
                    Code::InvalidArgument,
                    "use either --text or --text-file, not both",
                )
                .with("field", "text"));
            }
            (Some(text), None) => text.clone(),
            (None, Some(path)) => {
                let text = std::fs::read_to_string(path).map_err(|e| {
                    Failure::new(
                        Code::InvalidArgument,
                        format!("cannot read text file {}: {e}", path.display()),
                    )
                    .with("field", "text_file")
                })?;
                text.strip_prefix('\u{feff}').unwrap_or(&text).to_string()
            }
            (None, None) => {
                return Err(Failure::new(
                    Code::InvalidArgument,
                    "provide --request or --text/--text-file",
                )
                .with("field", "text"));
            }
        };
        let mode = self
            .output_mode
            .clone()
            .unwrap_or_else(|| "file".to_string());
        let file = match &self.file {
            Some(path) if path.is_absolute() => path.clone(),
            Some(path) => std::env::current_dir()
                .map_err(|e| {
                    Failure::new(
                        Code::InternalError,
                        format!("cannot resolve the output path: {e}"),
                    )
                })?
                .join(path),
            None => PathBuf::new(),
        };
        let file_value = if self.file.is_some() {
            json!(file.to_string_lossy())
        } else {
            Value::Null
        };
        let sampling = json!({
            "temperature": self.temperature,
            "steps": self.steps,
            "noise_clamp": self.noise_clamp,
            "eos_threshold": self.eos_threshold,
            "frames_after_eos": self.frames_after_eos,
            "seed": self.seed,
        });
        Ok(json!({
            "protocol": PROTOCOL,
            "operation": "synthesize",
            "text": text,
            "model": self.model,
            "language": self.language,
            "quantization": self.quantization,
            "voice": self.voice,
            "allow_clone": self.allow_clone,
            "sampling": sampling,
            "output": {
                "mode": mode,
                "file": file_value,
                "device": self.device,
                "overwrite": self.overwrite,
                "create_folders": self.create_folders,
                "partial_file_policy": self.partial_file_policy,
            },
        }))
    }
}

fn synthesize(
    request_path: Option<&str>,
    convenience: &Convenience,
    offline: bool,
    status_file: Option<PathBuf>,
    cancel_file: Option<PathBuf>,
    dry_run: bool,
) -> i32 {
    if request_path.is_some() && convenience.used() {
        eprintln!(
            "{}",
            Failure::new(
                Code::InvalidArgument,
                "--request cannot be combined with synthesis convenience flags"
            )
            .envelope()
        );
        return EXIT_USAGE;
    }
    let value = match request_path {
        Some(path) => read_request(path),
        None => convenience.request(),
    };
    let value = match value {
        Ok(value) => value,
        Err(failure) => {
            let events = Events::new();
            let mut tracker = job::Tracker::new(
                &events,
                &format!("job-{}", std::process::id()),
                status_file.clone(),
            );
            tracker.fail(&failure);
            eprintln!("{}", failure.envelope());
            return EXIT_USAGE;
        }
    };
    let fallback = request_fallback_id(&value);
    let job = match request::parse(value, &fallback, engine::default_model()) {
        Ok(job) => job,
        Err(failure) => {
            let events = Events::new();
            let mut tracker = job::Tracker::new(&events, &fallback, status_file);
            tracker.fail(&failure);
            eprintln!("{}", failure.envelope());
            return EXIT_USAGE;
        }
    };
    if dry_run {
        print_object(
            &json!({"protocol": PROTOCOL, "dry_run": true, "job": request::describe(&job)}),
        );
        return 0;
    }
    let events = Events::new();
    let mut tracker = job::Tracker::new(&events, &job.job_id, status_file);
    tracker.event(
        "accepted",
        None,
        json!({"request_id": job.request_id, "model": job.selection.model, "language": job.selection.language_code, "mode": job.mode.as_str()}),
    );
    let cancelled = Arc::new(AtomicBool::new(false));
    if let Some(path) = cancel_file {
        let flag = cancelled.clone();
        std::thread::spawn(move || {
            let mut seen = false;
            loop {
                let exists = path.exists();
                if exists && !seen {
                    flag.store(true, Ordering::SeqCst);
                } else if !exists {
                    seen = false;
                } else {
                    seen = true;
                    // Avoid a tight loop while the marker exists.
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                }
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
    }
    let mut slot: Option<engine::Engine> = None;
    let check = || cancelled.load(Ordering::SeqCst);
    job::run(&mut slot, &job, offline, &check, &mut tracker);
    match tracker.state() {
        job::State::Completed => 0,
        job::State::Cancelled => EXIT_CANCELLED,
        _ => EXIT_FAILED,
    }
}

fn status(state_dir: PathBuf, job_id: Option<String>) -> Result<Value, Failure> {
    status::read(&state_dir, job_id.as_deref())
}

fn play_chunk(
    playback: &mut playback::Playback,
    samples: &[i16],
    channels: usize,
) -> Result<(), Failure> {
    let mut pcm = Vec::with_capacity(samples.len() / channels);
    for frame in samples.chunks_exact(channels) {
        let sum: f32 = frame.iter().map(|&sample| sample as f32 / 32768.0).sum();
        pcm.push(sum / channels as f32);
    }
    playback.push(&pcm, &|| false)
}

fn play(file: PathBuf, device: String) -> Result<Value, Failure> {
    let mut reader = hound::WavReader::open(&file).map_err(|e| {
        Failure::new(
            Code::InvalidArgument,
            format!("cannot open WAV file {}: {e}", file.display()),
        )
        .with("field", "file")
        .with("path", file.to_string_lossy().into_owned())
    })?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
        return Err(Failure::new(
            Code::UnsupportedFormat,
            "playback accepts 16-bit integer PCM WAV only",
        )
        .with("field", "file")
        .with("bits_per_sample", spec.bits_per_sample));
    }
    let channels = spec.channels as usize;
    if channels == 0 || channels > 2 {
        return Err(Failure::new(
            Code::UnsupportedFormat,
            "playback accepts mono or stereo WAV only",
        )
        .with("field", "file")
        .with("channels", channels));
    }
    let mut playback = playback::Playback::open(&device, spec.sample_rate)?;
    let mut samples: Vec<i16> = Vec::with_capacity(channels * 4800);
    let mut frames: u64 = 0;
    for sample in reader.samples::<i16>() {
        let sample = sample.map_err(|e| {
            Failure::new(
                Code::InvalidArgument,
                format!("cannot read WAV file {}: {e}", file.display()),
            )
            .with("field", "file")
            .with("path", file.to_string_lossy().into_owned())
        })?;
        samples.push(sample);
        if samples.len() >= channels * 4800 {
            play_chunk(&mut playback, &samples, channels)?;
            frames += (samples.len() / channels) as u64;
            samples.clear();
        }
    }
    if samples.len() >= channels {
        let complete = samples.len() / channels * channels;
        play_chunk(&mut playback, &samples[..complete], channels)?;
        frames += (complete / channels) as u64;
    }
    playback.drain(&|| false)?;
    Ok(json!({
        "protocol": PROTOCOL,
        "file": file.to_string_lossy(),
        "device_id": playback.device_id,
        "device_name": playback.device_name,
        "sample_rate": spec.sample_rate,
        "channels": channels,
        "samples": frames,
        "duration_ms": frames * 1000 / u64::from(spec.sample_rate),
        "played_samples": playback.played_samples(),
        "underruns": playback.underruns(),
    }))
}

fn respond(result: Result<Value, Failure>) -> i32 {
    match result {
        Ok(value) => {
            print_object(&value);
            0
        }
        Err(failure) => {
            let status = match failure.code {
                Code::InvalidArgument | Code::ProtocolMismatch | Code::UnsupportedOption => {
                    EXIT_USAGE
                }
                _ => EXIT_FAILED,
            };
            eprintln!("{}", failure.envelope());
            status
        }
    }
}

fn main() {
    let args: Vec<String> = match std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect()
    {
        Ok(args) => args,
        Err(_) => usage("arguments must be valid UTF-8"),
    };
    if args.len() == 1 && args[0] == "--version" {
        println!(
            "{{\"protocol\":{PROTOCOL},\"version\":\"{}\"}}",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    let cli = match Cli::try_parse_from(std::iter::once("pocket-tts-cli".to_string()).chain(args)) {
        Ok(cli) => cli,
        Err(error) if matches!(error.kind(), clap::error::ErrorKind::DisplayHelp) => {
            let _ = error.print();
            std::process::exit(0);
        }
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            ) =>
        {
            let _ = error.print();
            std::process::exit(EXIT_USAGE);
        }
        Err(error) => {
            let message = error.to_string();
            let first: Vec<&str> = message
                .lines()
                .take_while(|line| !line.trim().is_empty())
                .map(str::trim)
                .collect();
            usage(first.join(" ").trim_start_matches("error: ").to_string());
        }
    };
    if cli.version {
        usage("--version takes no other arguments");
    }
    configure(&cli);
    if cli.request.is_some() && !matches!(&cli.command, Some(Command::Synthesize { .. })) {
        usage("--request is only valid with synthesize");
    }
    let offline = cli.offline;
    let exit = match cli.command {
        None => usage(
            "a command is required: version, synthesize, serve, voices, devices, play, models, download-model, export-voice, status or doctor",
        ),
        Some(Command::Version) => respond(engine::version_json()),
        Some(Command::Synthesize {
            text,
            text_file,
            model,
            language,
            voice,
            allow_clone,
            temperature,
            steps,
            noise_clamp,
            eos_threshold,
            frames_after_eos,
            seed,
            output_mode,
            file,
            device,
            overwrite,
            create_folders,
            partial_file_policy,
            quantization,
            status_file,
            cancel_file,
            dry_run,
        }) => {
            let convenience = Convenience {
                text,
                text_file,
                model,
                language,
                voice,
                allow_clone,
                temperature,
                steps,
                noise_clamp,
                eos_threshold,
                frames_after_eos,
                seed,
                output_mode,
                file,
                device,
                overwrite,
                create_folders,
                partial_file_policy,
                quantization,
            };
            synthesize(
                cli.request.as_deref(),
                &convenience,
                offline,
                status_file,
                cancel_file,
                dry_run,
            )
        }
        Some(Command::Serve { state_dir, events }) => {
            if !state_dir.is_absolute() {
                usage("--state-dir must be an absolute path");
            }
            match serve::run(serve::Options {
                state_dir,
                offline,
                quiet: events == "none",
            }) {
                Ok(()) => 0,
                Err(failure) => {
                    eprintln!("{}", failure.envelope());
                    EXIT_FAILED
                }
            }
        }
        Some(Command::Voices {
            model,
            language,
            catalog_only,
        }) => respond((|| {
            let selection = select(model.as_deref(), language.as_deref())?;
            if !catalog_only {
                let _engine = load_engine(&selection)?;
            }
            engine::list_voices(&selection)
        })()),
        Some(Command::Devices) => respond(playback::list_devices().map(|mut value| {
            value["protocol"] = json!(PROTOCOL);
            value
        })),
        Some(Command::Play { file, device }) => respond(play(file, device)),
        Some(Command::Models) => respond(engine::list_models()),
        Some(Command::DownloadModel {
            model,
            language,
            quantization,
        }) => respond((|| {
            normal_quantization(&quantization)?;
            let selection = select(model.as_deref(), language.as_deref())?;
            engine::download_model(&selection)
        })()),
        Some(Command::ExportVoice {
            voice,
            out,
            model,
            language,
            quantization,
            allow_clone,
            overwrite,
            create_folders,
        }) => respond((|| {
            let _ = allow_clone;
            normal_quantization(&quantization)?;
            let selection = select(model.as_deref(), language.as_deref())?;
            let mut engine = load_engine(&selection)?;
            let mut result =
                engine.export_voice(voice.as_deref(), &out, overwrite, create_folders)?;
            if result.get("protocol").is_none() {
                result["protocol"] = json!(PROTOCOL);
            }
            Ok(result)
        })()),
        Some(Command::Status { state_dir, job_id }) => respond(status(state_dir, job_id)),
        Some(Command::Doctor { model, language }) => {
            respond(engine::doctor(model.as_deref(), language.as_deref()))
        }
    };
    std::process::exit(exit);
}
