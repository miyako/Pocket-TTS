# PocketTTS for 4D
## Consolidated developer design and implementation specification

**Status:** Consolidated proposal for implementation planning. This document merges the strongest common recommendations from six design drafts (`claude.md`, `gemini.md`, `gpt.md`, `grok.md`, `meta.md`, and `mistral.md`) in the supplied archive. It deliberately distinguishes stable architectural decisions from upstream details that must be verified against a pinned revision before implementation.

**Target component:** `PocketTTS.4dbase`  
**Public 4D class:** `cs.Pocket.TTS`  
**Native executable:** `pocket-tts-4d` (`pocket-tts-4d.exe` on Windows)  
**Inference runtime:** Kyutai Pocket TTS Rust implementation, preferably the upstream Rust port built on `xn-ptts`  
**Compatibility target:** `miyako/Phonon` `DESIGN.md` and the public behavior of `cs.Phonon.TTS`

---

# 1. Executive summary

Build PocketTTS as a sibling to PhononTTS: the 4D-facing API, job model, process lifecycle, error envelope, audio output modes, cache controls, and JSON Lines worker protocol should remain as close to Phonon as possible. Replace only the inference-specific layer and expose Pocket-specific concepts—language/model variants, voice KV states, voice export, and sampling controls—without leaking those details into unrelated host code.

The component must be a native Rust application. Python, PyTorch, and Transformers must not be runtime dependencies. The Hugging Face Transformers implementation is useful as a semantic reference for model behavior and parameter names, but not as the production inference engine.

The core design is:

1. A Rust executable owns inference, model and voice loading, PCM generation, playback, WAV writing, job execution, and model cache operations.
2. The 4D component wraps that executable through `4D.SystemWorker`.
3. Both one-shot (`cli`) and persistent (`server`) backends expose the same 4D API.
4. `file`, `device`, and `both` output modes consume one synthesis stream. `both` must never synthesize twice.
5. The persistent worker uses versioned JSONL over stdin/stdout for control and events. Audio remains inside the native process; if a future host integration requires an external audio channel, use an authenticated loopback transport only as a documented fallback.
6. Streaming is a first-class requirement: playback should begin before the utterance has finished generating, provided the pinned Rust runtime exposes incremental decoded audio.
7. Voice preparation and exported voice states are first-class operations because loading a precomputed voice state is expected to be materially cheaper than encoding a reference recording for every request.

**Important implementation constraint:** several upstream facts in the source drafts conflict or are revision-sensitive. Do not bake uncertain values into the API or promise them in documentation until they have been checked against the exact pinned Rust revision and model assets. The open verification checklist in §17 is a release gate.

# 2. Goals and non-goals

## 2.1 Goals for v1

- Native Rust inference path; no Python or PyTorch at runtime.
- macOS universal binary (arm64 + x86_64) and Windows x64, subject to upstream build/runtime support.
- WAV synthesis to 24 kHz mono PCM16.
- Playback through a selected local output device.
- Simultaneous playback and recording from the same generated PCM stream.
- True incremental streaming from inference to playback.
- Asynchronous jobs with status, progress, completion, errors, and cancellation.
- Persistent worker that keeps the model warm across requests.
- Voice discovery, named voices, local audio voice cloning, and loading exported `.safetensors` voice states.
- Voice export operation (`export-voice` / `exportVoice`).
- Model/language variant discovery and download/cache management.
- Explicit offline mode with deterministic no-network behavior.
- 4D API and JSONL protocol compatible in shape with Phonon.
- Diagnostics (`version`, `doctor`) and structured machine-readable output.
- Clear license metadata for models, voices, and bundled assets.

## 2.2 Explicit non-goals for v1

- Python, PyTorch, or Transformers runtime.
- SSML, phoneme injection, pronunciation dictionaries, or guaranteed pause markup.
- A native speaking-rate control unless the pinned runtime proves one exists.
- Pitch-shifting or naive resampling as a substitute for speaking-rate control.
- A public HTTP server as the primary 4D transport.
- Windows ARM support unless upstream support is verified and included in the release matrix.
- A promise of bit-identical output to Python or another implementation.
- Silent fallback to a different model, voice, or license.
- Multiple simultaneous synthesis jobs in one worker unless concurrency and audio routing are proven safe. The recommended v1 policy is one active synthesis per worker.

# 3. Product and model characteristics

Pocket TTS is a compact continuous-audio text-to-speech system. The design drafts describe a causal language model that produces continuous audio latents at approximately 12.5 frames per second (one frame about 80 ms), with a Mimi-based decoder producing 24 kHz mono audio. The drafts cite a roughly 100M-parameter default model, with smaller and language-specific variants.

These characteristics shape the component architecture:

- Treat the inference output as a stream of decoded audio frames/chunks, not as a completed file that must be post-processed before playback.
- Use 24 kHz mono as the canonical internal audio format if confirmed by the pinned runtime.
- Keep the PCM distribution layer independent of the inference engine.
- Report measured time-to-first-audio and real-time factor; do not guarantee particular laptop benchmarks.
- Treat voice state as model-dependent. A voice state created for one model/config may not be valid for another.
- Treat language variants as model/config selections, not merely text-normalization preferences.

The exact model architecture, dimensions, sampling defaults, variant identifiers, and decoder behavior must be recorded in the release's `version` output and developer documentation only after verification.

# 4. Identity and compatibility contract

## 4.1 Naming

| Item | Value |
|---|---|
| Repository | `Pocket` (or `PocketTTS`, choose one repository name and use it consistently) |
| 4D component | `PocketTTS.4dbase` |
| Public namespace/class | `cs.Pocket.TTS` |
| Native executable | `pocket-tts-4d` |
| Windows executable | `pocket-tts-4d.exe` |
| Runtime | Pinned Kyutai Pocket TTS Rust port / `xn-ptts` integration |
| Default model selector | `english` (resolved to the pinned default English checkpoint/config) |
| Canonical audio | 24 kHz mono; internal sample type and WAV encoding verified at pin time |
| Protocol | JSON Lines, protocol version 1 |

Use `pocket-tts-4d`, not `pocket-tts`, to avoid colliding with Kyutai's upstream CLI and to make it clear that this executable implements the 4D component contract rather than upstream command semantics.

## 4.2 Meaning of “Phonon-compatible”

Compatibility means the host application should need only the namespace and engine-specific configuration values changed for common workflows. Preserve:

- Constructor/result-envelope conventions.
- `synthesize`, `speak`, `speakToFile`, `speakAndRecord`, and `play` method family.
- Job handles and lifecycle methods.
- `file`, `device`, and `both` output modes.
- `cli` and `server` backend selection.
- Cache folder, offline, timeout, device, and thread configuration where supported.
- JSONL control/event structure and stable job states.
- Existing Phonon error codes wherever their semantics apply.

Compatibility does **not** mean pretending Pocket supports Phonon's model lattice, quantization behavior, or rate control. Pocket-specific options must be capability-gated and documented. Unsupported controls must return a structured error rather than being ignored or approximated silently.

## 4.3 Shared implementation strategy

Prefer extracting or reusing a small shared Rust core from the Phonon implementation rather than independently reimplementing protocol, audio routing, job state, and process management. A shared workspace could build both `phonon-tts` and `pocket-tts-4d` against the same:

- protocol and event types;
- job manager and cancellation state;
- PCM distributor;
- WAV writer;
- CPAL playback abstraction;
- model/asset cache utilities;
- diagnostics and error serialization.

Keep Pocket inference behind an engine adapter/trait so upstream runtime changes do not force changes to the 4D API or protocol.

# 5. Architecture

## 5.1 Runtime topology

```text
4D host database
  |
  +-- cs.Pocket.TTS
        |
        +-- _CLI / _Process / _WorkerController / _Job
        |      |
        |      +-- 4D.SystemWorker
        |              |
        |              +-- Resources/bin/<platform>/pocket-tts-4d
        |                      |
        |                      +-- protocol + job manager
        |                      +-- Pocket engine adapter
        |                      |      +-- selected model/config
        |                      |      +-- voice catalog / voice KV state
        |                      |      +-- streaming inference + decoder
        |                      |
        |                      +-- PCM distributor
        |                             +-- bounded playback queue -> CPAL
        |                             +-- WAV writer -> PCM16 file
        |
        +-- settings, model/voice discovery, cache management
```

The native process owns all expensive or timing-sensitive work. The 4D layer is an adapter and lifecycle manager, not an audio engine.

## 5.2 Engine abstraction

Keep the inference engine behind a narrow internal interface. This is illustrative Rust, not a claim about the upstream crate's current API:

```rust
pub trait TtsEngine {
    fn capabilities(&self) -> EngineCapabilities;
    fn load_model(&mut self, model: &ModelSpec) -> Result<ModelInfo, TtsError>;
    fn prepare_voice(&mut self, voice: &VoiceSpec) -> Result<VoiceHandle, TtsError>;
    fn stream(
        &mut self,
        text: &str,
        voice: &VoiceHandle,
        params: &SynthesisParams,
        sink: &mut dyn AudioSink,
        cancel: &CancellationToken,
    ) -> Result<SynthesisResult, TtsError>;
}
```

The actual API may be iterator-, callback-, channel-, or buffer-based. The adapter must preserve incremental delivery if the runtime supports it. If only complete-buffer synthesis is available, the team must not label playback “true streaming”; that limitation requires an explicit scope decision.

## 5.3 Model residency and worker policy

Recommended v1 policy:

- One model resident per worker.
- One active synthesis job per worker.
- Voice states cached per selected model/config and voice identity.
- A request selecting a different model triggers a controlled model switch/reload.
- Model and voice loading are visible job stages/events.
- Worker shutdown releases audio devices, model memory, voice state, child processes, and temporary files.
- The worker must remain usable after a cancelled job.

Parallel synthesis can be considered later after verifying runtime thread safety, memory usage, voice-state isolation, and non-overlapping playback behavior.

## 5.4 Upstream executable versus custom executable

Do not make the upstream stock `pocket-tts generate` command the normal execution path. It is useful for diagnostics and file-only fallback experiments, but the component requires a stable 4D-specific contract for:

- JSONL events;
- job IDs and cancellation;
- playback and device enumeration;
- `both` mode from a single PCM stream;
- model/voice cache status;
- structured errors and doctor checks.

The recommended implementation is a custom `pocket-tts-4d` executable built on the upstream Rust inference library/port. Optionally bundle the upstream stock binary under a clearly separated diagnostic directory. Never conflate its `serve` command with the component's `serve` command.

# 6. Model and language selection

## 6.1 Public model selector

Pocket's upstream `--language` option selects a model/config variant. The component should therefore expose a single canonical `model` selector that can represent either:

- a built-in language/model variant identifier, such as `english` or a verified variant;
- a custom config YAML path;
- a revision-pinned Hugging Face config URI;
- an HTTPS config URL, if supported and permitted by the runtime.

Examples (illustrative; verify names and URI syntax at pin time):

```text
model: "english"
model: "french_24l"
model: "english_drifting_26-09"
model: "/absolute/path/to/custom.yaml"
model: "hf://owner/repository/config.yaml@<revision>"
```

Do not hard-code a stale list of variants into the 4D class. The backend's `models` command is authoritative. A shipped catalog may provide display metadata, but it must be versioned and reconciled with the runtime.

## 6.2 Language property

For Phonon API compatibility, an optional `language` property may be accepted as a convenience alias/hint. Define and document deterministic rules:

1. If `model` is a built-in language variant, derive the display language from that variant.
2. If only `language` is provided, resolve it to the backend's default built-in model for that language.
3. If a custom config is selected, `language` is only a text-normalization/default-voice hint if the runtime supports such a hint. It must not silently replace the config.
4. If `model` and `language` conflict, return `language_model_mismatch` or a structured validation error. Do not silently choose one.
5. ISO aliases such as `en`, `fr`, `de`, `es`, `it`, `pt`, and `nl` may be accepted only where the backend can map them unambiguously.

The source drafts disagree on whether to make `language` and `model` mutually exclusive or allow `language` as metadata when `model` is custom. Recommended resolution: one canonical selector in the request (`model`), with `language` optional metadata/hint. The CLI may offer `--language` as a compatibility alias, but the parser must reject ambiguous simultaneous selectors.

## 6.3 Model metadata

`models` should return structured entries with, where known:

- stable model/config identifier;
- display name and language;
- model family/variant;
- flow head type (e.g. LSD or drifting) if exposed by the pinned runtime;
- model size/parameter metadata if authoritative;
- supported sampling controls;
- supported quantization modes, if any;
- required runtime/CPU features;
- cache state and asset completeness;
- license identifier and license URL;
- source/revision and resolved immutable revision;
- warnings and compatibility notes.

Unknown metadata should be `null` or omitted, not guessed.

## 6.4 Quantization

Do not assume Phonon's `q8` means the same thing for Pocket. Some drafts propose mapping `q8`/`int8` to an upstream int8 option; others recommend omitting quantization until the Rust runtime proves support.

Recommended contract:

- `quantization` is optional and defaults to the upstream runtime's verified default.
- `none` is accepted as an explicit request for the default/non-quantized path.
- `q8` and `int8` are accepted only if the pinned runtime reports or proves support.
- Unsupported quantization returns `unsupported_option`.
- `version.capabilities.quantization` is the authoritative list.
- Do not silently substitute a different checkpoint or quantization mode.

# 7. Voice system

## 7.1 Voice forms

Support the following forms where the pinned runtime supports them:

| Form | Example | Behavior |
|---|---|---|
| Built-in named voice | `alba` | Resolve through the selected model's voice catalog |
| Local audio sample | `./reference.wav` | Prepare/clone voice state from audio |
| Exported voice state | `./my-voice.safetensors` | Load precomputed state |
| Remote voice asset | `hf://...` or HTTPS | Download/cache only when network is permitted |
| Precomputed latent/state reference | Runtime-specific | Expose only if the Rust runtime supports a stable format |

A voice is model-dependent. Catalog voices must be queried for the selected model/config. A voice exported for one model must not be assumed valid for another.

## 7.2 Voice resolution

Resolve a voice deterministically:

1. Existing local file path.
2. Supported remote asset URI, subject to online/offline policy.
3. Built-in catalog name for the selected model.
4. If no voice was supplied, use the model's documented default only if the runtime defines one.

If a caller explicitly names a voice that does not exist for the selected model, return `voice_not_found`. Never silently substitute another voice.

## 7.3 Voice preparation and caching

Voice preparation can be more expensive than loading a precomputed voice state. The persistent worker should cache prepared voice states using a key derived from:

- model/config identity and immutable revision;
- voice source type;
- source identity/path or remote asset ID;
- content hash where applicable;
- relevant voice preprocessing/version metadata.

Do not mutate a shared cached voice state if synthesis extends or modifies its KV cache. Clone an immutable base state per job, or reload it, depending on the upstream runtime's actual semantics. This must be verified with a concurrency/lifecycle test.

Emit a `voice_prepared` (or equivalent) event with source kind, cache hit/miss, and elapsed time. Do not emit source audio contents or sensitive path details unnecessarily.

## 7.4 Voice export

Provide:

```text
pocket-tts-4d export-voice --voice ./reference.wav --out ./my-voice.safetensors
```

and:

```4d
$result:=$tts.exportVoice($referenceFile; $outputFile; {overwrite: False})
```

Voice export converts a supported reference recording into a reusable voice state. It should:

- validate the input format and duration;
- apply the upstream-supported sample preprocessing;
- write to a caller-selected path;
- avoid overwriting unless explicitly requested;
- record model/config identity in Safetensors metadata if supported, otherwise in a sidecar manifest;
- include a content hash and format/version marker;
- return a structured result with output path, model identity, and metadata;
- never upload or retain source audio unless explicitly required by the runtime and disclosed.

A default cache location may be offered, but user-specified output should remain authoritative.

## 7.5 Voice cloning consent and privacy

Audio voice cloning must be an explicit action. Require an explicit opt-in option such as `allowVoiceCloning: True` / `allow_clone: true` when the voice source is an audio recording. The exact wording and policy text should be included in the component documentation and surfaced in API docs.

Treat source recordings and exported voice states as sensitive user data:

- Do not log audio contents.
- Do not copy source recordings into the model cache unless required and disclosed.
- Do not transmit audio to a remote service.
- Do not bundle user-created voices in releases.
- Document that callers must have lawful permission and consent to use the speaker's voice.
- Preserve per-voice license metadata for built-in voices.

If the pinned upstream runtime has a different explicit consent requirement, follow the stricter requirement.

## 7.6 Voice catalog response

Each voice entry should include available fields such as:

```json
{
  "name": "alba",
  "model": "english",
  "language": "en",
  "source": "builtin",
  "cached": true,
  "license": null,
  "license_url": null
}
```

Do not invent licenses. Unknown license data must be represented as unknown and flagged for release review.

# 8. Audio pipeline

## 8.1 Canonical format

Target canonical audio: mono, 24 kHz, decoded PCM from the Pocket audio decoder. Confirm sample type and frame/chunk boundaries against the pinned runtime.

WAV v1 output: RIFF/WAVE, mono, 24 kHz, PCM16. If the runtime yields float32, convert with a documented clipping/rounding policy.

## 8.2 Output modes

| Mode | Required behavior |
|---|---|
| `file` | Generate WAV only |
| `device` | Play generated audio through selected local output device |
| `both` | Write WAV and play the exact same generated PCM stream simultaneously |

`both` is one synthesis with fan-out, not two synthesis calls. The file and playback branches must receive the same canonical samples before device-specific conversion.

## 8.3 PCM distributor

Use a bounded fan-out distributor:

```text
Pocket decoder
    |
    v
canonical PCM stream (24 kHz mono)
    |
    +--> WAV writer (24 kHz mono PCM16)
    |
    +--> device adapter
            +--> resampler if device rate differs
            +--> channel mapping if required
            +--> bounded CPAL playback queue
```

Requirements:

- No blocking file I/O or inference work in the CPAL callback.
- Explicit queue capacity and back-pressure policy.
- No unbounded buffering for long text.
- Playback must not block inference indefinitely.
- A device failure must produce a structured job error and close/finalize the file according to the partial-file policy.
- Device-specific resampling/channel mapping occurs only on the playback branch.
- The WAV branch remains canonical 24 kHz mono.
- `both` output must be sample-identical before device resampling.

## 8.4 Streaming and latency

Streaming means the first decoded audio is routed to the device before the complete utterance has been generated. It is not enough to write a complete WAV and then play it.

The 12.5 Hz latent cadence implies an approximately 80 ms frame interval if confirmed. The source drafts cite around 200 ms time-to-first-audio and roughly 6x real-time on a recent Apple laptop for one setup. These are indicative upstream claims only. Measure and report actual values on each supported platform.

Expose metrics in the final result/events:

- `first_audio_ms`;
- generated audio duration;
- wall-clock synthesis duration;
- real-time factor;
- optional chunk/frame counters.

## 8.5 Long text and chunking

The model processor may split long text into sentence-aligned chunks. Keep chunking inside the native backend; do not require the 4D caller to split text.

Requirements:

- Preserve sentence order.
- Bound memory use.
- Report chunk progress when available.
- Avoid audible clicks/gaps at chunk boundaries.
- Test decoder state continuity or reset behavior explicitly.
- Do not promise arbitrary infinite text length; enforce a documented safe limit if the runtime requires one.
- SSML, pause tags, and guaranteed silence insertion are out of scope for v1.

## 8.6 Speaking rate

Pocket TTS does not appear to expose a documented equivalent to Phonon's duration/rate control. Therefore:

- Accept `rate` for source-level API compatibility only if required by the Phonon surface.
- `rate: 1.0` is the only guaranteed v1 value.
- Other values return `unsupported_option` (or the established Phonon-compatible error code) with `details.field = "rate"`.
- Do not fake speed by changing sample rate; that changes pitch.
- A future pitch-preserving DSP time-scale stage may be considered only after quality, latency, and streaming behavior are measured. If implemented, apply it before fan-out so file and playback remain aligned.

# 9. Sampling controls

Expose only parameters supported by the pinned Rust runtime. Candidate Pocket-specific controls from the source drafts include:

- `temperature`;
- flow/sampler decode steps (upstream naming may be `sampler_decode_steps` or `lsd_decode_steps`);
- `noise_clamp`;
- `eos_threshold`;
- `frames_after_eos` or the runtime's equivalent;
- random seed only if deterministic seed support is verified.

Do not hard-code disputed defaults. The source drafts cite different temperature defaults across upstream documentation surfaces. The executable must report its effective defaults in `version` and model metadata.

Recommended JSON shape:

```json
{
  "sampling": {
    "temperature": null,
    "steps": null,
    "noise_clamp": null,
    "eos_threshold": null,
    "frames_after_eos": null,
    "seed": null
  }
}
```

`null` means “use the pinned runtime's effective default.” A model whose flow head does not use a particular parameter must report that capability and reject explicitly supplied unsupported values rather than silently ignoring them.

# 10. Native CLI contract

## 10.1 Executable and grammar

```text
pocket-tts-4d <command> [global options] [command options]
```

The CLI is component-owned and stable. It is syntactically inspired by Phonon and should not pretend to be a byte-for-byte copy of Kyutai's stock CLI.

## 10.2 Commands

| Command | Purpose |
|---|---|
| `version` | Executable/protocol/runtime versions, capabilities, effective defaults |
| `synthesize` | One-shot synthesis |
| `serve` | Persistent JSONL worker over stdio |
| `voices` | List voices for a model/config |
| `devices` | Enumerate audio output devices |
| `models` | List known models/configs and cache state |
| `download-model` | Download and validate model assets |
| `export-voice` | Convert reference audio to reusable voice state |
| `status` | Worker/job status |
| `doctor` | Validate runtime, CPU features, model/voice assets, and audio subsystem |

Optional convenience subcommands may be added (`voices list`, `voices inspect`, `models inspect`, `models clear`) but the flat commands above are the stable v1 contract. If nested forms are implemented, retain flat aliases or document them as equivalent.

## 10.3 Global options

```text
--protocol <N>            Requested protocol version
--cache-dir <PATH>        Component-specific cache root
--offline                 Disable all network access
--threads <N>             CPU thread count; 0 means runtime automatic if supported
--log-level <LEVEL>       error | warn | info | debug; stderr only
--request <FILE|->        JSON request file, or stdin when "-"
```

Credentials must never be placed in command-line arguments. If authenticated model downloads are supported, use the environment or a secure credential mechanism documented by the runtime.

## 10.4 Synthesize options

Prefer `--request FILE` for production and long text. Short command-line flags are for diagnostics and simple use:

```text
pocket-tts-4d synthesize --request request.json

pocket-tts-4d synthesize \
  --text "Hello from 4D." \
  --model english \
  --voice alba \
  --output-mode file \
  --file ./speech.wav
```

Recommended flags:

| Flag | Meaning |
|---|---|
| `--request FILE` | JSON request; preferred |
| `--text TEXT` | Short text only; convenience/debugging |
| `--text-file FILE` | Read text without shell quoting/length issues |
| `--model REF` | Built-in variant or custom config |
| `--language ID` | Compatibility alias for built-in model selection |
| `--voice REF` | Catalog name, local audio, exported state, or supported URI |
| `--allow-clone` | Explicit permission gate for audio-file voice cloning |
| `--temperature N` | Sampling control if supported |
| `--steps N` | Flow decode steps if supported |
| `--noise-clamp N` | Sampling control if supported |
| `--eos-threshold N` | EOS control if supported |
| `--frames-after-eos N` | Trailing-frame control if supported |
| `--output-mode MODE` | `file`, `device`, or `both` |
| `--file PATH` | Output WAV path |
| `--device ID` | Audio output device (not compute device) |
| `--overwrite` | Replace existing output |
| `--offline` | No network access for this invocation |

Do not overload `--device` to mean CPU/GPU selection. Use `--compute cpu` if compute selection is needed. CPU is the v1 baseline.

## 10.5 Stock CLI compatibility

The upstream binary may use different names or meanings, including a `--device` flag for compute selection and a `serve` command for HTTP. The component CLI must preserve its own stable meanings:

- Component `serve` = JSONL worker.
- Component `--device` = audio output device.
- Component `--model` = config/model selector.
- Upstream-specific flags may be accepted as aliases only when unambiguous.
- A stock upstream binary may be bundled for diagnostics, but not used as the normal 4D backend unless a documented reduced-capability fallback is explicitly selected.

# 11. JSON request and event protocol

## 11.1 General rules

- Protocol version 1.
- One JSON object per line.
- stdout is reserved for protocol messages only.
- stderr is reserved for diagnostics/logging.
- Every job-scoped event includes `protocol`, `event`, and `job_id`.
- `request_id` correlates the caller's request with the accepted job.
- Unknown event names must be safely ignorable by clients.
- Unknown request fields should be rejected with a structured validation error in v1. Do not silently ignore typos.
- Every command/query returns a terminal structured result.
- Do not send binary PCM over the JSONL control stream.

## 11.2 Synthesis request

```json
{
  "protocol": 1,
  "request_id": "request-uuid",
  "operation": "synthesize",
  "text": "Hello from Pocket TTS.",
  "model": "english",
  "language": "en",
  "voice": "alba",
  "allow_clone": false,
  "quantization": null,
  "sampling": {
    "temperature": null,
    "steps": null,
    "noise_clamp": null,
    "eos_threshold": null,
    "frames_after_eos": null,
    "seed": null
  },
  "output": {
    "mode": "both",
    "file": "/absolute/path/speech.wav",
    "device": "default",
    "overwrite": false,
    "partial_file_policy": "delete"
  },
  "offline": false
}
```

Fields that are not supported by the pinned runtime should be omitted or rejected, not silently ignored. The final schema should be generated/validated from the capability matrix.

## 11.3 Events

Core event set:

```json
{"protocol":1,"event":"accepted","request_id":"r1","job_id":"j1"}
{"protocol":1,"event":"model_loaded","job_id":"j1","model":"english","elapsed_ms":410}
{"protocol":1,"event":"voice_prepared","job_id":"j1","voice":"alba","source":"builtin","cached":true,"elapsed_ms":20}
{"protocol":1,"event":"synthesis_started","job_id":"j1"}
{"protocol":1,"event":"first_audio","job_id":"j1","elapsed_ms":210}
{"protocol":1,"event":"playing","job_id":"j1","device_id":"default"}
{"protocol":1,"event":"progress","job_id":"j1","audio_duration_ms":1200,"chunk":1,"chunks":3}
{"protocol":1,"event":"completed","job_id":"j1","duration_ms":3400,"audio_duration_ms":2900,"first_audio_ms":210,"rtf":1.17,"output_file":"/absolute/path/speech.wav"}
```

Terminal events are `completed`, `cancelled`, and `failed`. Query commands may return a single `result` event/object. Exact field names should be frozen in a protocol schema before the first release.

Suggested job stages:

```text
queued
  -> loading_model
  -> preparing_voice
  -> running
  -> finalizing
  -> completed

Any non-terminal stage
  -> cancelling
  -> cancelled

Any non-terminal stage
  -> failed
```

Stages may be skipped when model/voice data are already cached. Clients must not assume every intermediate event appears.

## 11.4 Worker control operations

The `serve` process reads JSONL commands from stdin:

```json
{"protocol":1,"request_id":"r1","operation":"synthesize","text":"Hello.","model":"english","voice":"alba","output":{"mode":"device","device":"default"}}
{"protocol":1,"request_id":"r2","operation":"cancel","job_id":"j1"}
{"protocol":1,"request_id":"r3","operation":"status","job_id":"j1"}
{"protocol":1,"request_id":"r4","operation":"warm","model":"english","voice":"alba"}
{"protocol":1,"request_id":"r5","operation":"shutdown"}
```

Required operations: `synthesize`, `cancel`, `status`, `voices`, `devices`, `models`, `download_model`, `export_voice`, `warm`, and `shutdown`.

Cancellation is by job ID. Stop generation at the smallest safe upstream boundary (ideally between latent/audio frames), finalize or delete partial output according to policy, release per-job voice state, emit `cancelled`, and leave the worker ready for the next job.

Process termination is an emergency fallback, not the normal cancellation mechanism. `terminate()` must be idempotent and must not leave child processes behind.

## 11.5 Transport fallback

Preferred transport is JSONL over stdin/stdout, with audio handled internally. If a specific 4D.SystemWorker limitation makes this impossible, use loopback IPC only:

- bind to `127.0.0.1`, not all interfaces;
- choose an ephemeral port;
- use a per-process random token;
- pass the token through a protected environment channel, never argv;
- reject unauthenticated clients;
- clean up listener and token on shutdown.

Do not expose the upstream HTTP UI as the 4D protocol.

# 12. Public 4D API

## 12.1 Constructor

Recommended shape:

```4d
var $tts : cs.Pocket.TTS

$tts:=cs.Pocket.TTS.new({
    backend: "server";       // "cli" | "server"
    model: "english";
    language: "en";
    voice: "alba";
    quantization: "none";
    sampling: {};
    allowVoiceCloning: False;
    threads: 0;
    cacheFolder: Folder(fk user preferences folder).folder("PocketTTS");
    offline: False;
    timeout: 300
})
```

Defaults must be reconciled with the pinned runtime. Do not hard-code a sampling default that conflicts with upstream. Prefer `null`/unset to mean “use runtime default.”

## 12.2 Configuration methods

Preserve Phonon methods where meaningful:

- `setModel(model)`
- `setLanguage(language)`
- `setVoice(voice)`
- `setRate(rate)` — compatibility method; only `1.0` supported in v1
- `setQuantization(value)` — capability-gated
- `setThreads(count)` — only if supported
- `setDevice(device)`
- `setCacheFolder(folder)`
- `setOffline(boolean)`
- `setBackend("cli"|"server")`

Pocket additions:

- `setSampling(object)`
- `setAllowVoiceCloning(boolean)`
- `setTemperature(value)` (convenience)
- `setSamplerDecodeSteps(value)` or the finalized runtime-specific name
- `setEosThreshold(value)`
- `setNoiseClamp(value)` if supported

Getters may be provided for configuration inspection, but should not be required for the initial compatibility contract.

## 12.3 Synthesis methods

Preserve Phonon's signatures and result semantics:

```4d
$result:=$tts.synthesize("Hello from Pocket TTS."; $file; {overwrite: True})

$job:=$tts.speak("Hello from Pocket TTS."; {output: "device"; wait: False})

$job:=$tts.speakToFile("Save this speech."; $file; {overwrite: True})

$job:=$tts.speakAndRecord(
    "Play and record the same generated audio.";
    $file;
    {device: "default"}
)

$result:=$tts.play($file; {device: "default"})
```

The exact positional/option conventions should be copied from the Phonon `DESIGN.md` rather than independently invented. Keep Pocket-only settings in the options object.

## 12.4 Job handle

Preserve the Phonon job abstraction:

- `id`
- `status()`
- `wait(timeout?)`
- `stop()` and/or `cancel()` (one canonical name plus alias if needed)
- `isFinished()`
- `result()`

Class-level operations:

- `getStatus(jobID)`
- `stop(jobID)`
- `stopAll()`
- `terminate()`

Job status should expose stable state, progress, and error details. Pocket may add `chunk`, `chunks`, and `voice_source` metadata without changing the base contract.

## 12.5 Discovery and maintenance

Required methods:

- `listVoices(options?)`
- `listDevices()`
- `listModels()`
- `listLanguages()` if it can be derived reliably
- `downloadModel(model; options?)`
- `isModelCached(model)`
- `clearModelCache(model?)`
- `exportVoice(source; file; options?)`
- `preloadVoice(voice)` / `warmVoice(voice)` if useful
- `version()`
- `doctor()`
- `terminate()`

All methods return the Phonon-style `{ok; value; error}` envelope unless the original Phonon contract specifies otherwise. Do not create a second error-handling convention for Pocket.

# 13. Result and error model

## 13.1 Result envelope

Use the established Phonon envelope:

```json
{
  "ok": false,
  "value": null,
  "error": {
    "code": "unsupported_option",
    "message": "The selected model does not support this option.",
    "details": {"field": "rate", "value": 1.2}
  }
}
```

The exact 4D representation should match Phonon's object conventions (`{ok; value; error}`).

## 13.2 Error codes

Reuse Phonon error codes verbatim wherever possible. Pocket-specific additions proposed by the source drafts:

| Code | Meaning |
|---|---|
| `unsupported_option` / `unsupported_control` | Option exists in the cross-engine API but is unsupported by this runtime/model |
| `consent_required` | Audio-file voice requested without explicit cloning opt-in |
| `voice_load_failed` | Voice source unreadable, corrupt, or unsupported |
| `voice_model_mismatch` | Exported voice belongs to a different model/config |
| `voice_not_found` | Named/remote voice cannot be resolved |
| `voice_not_cached` | Offline mode and required voice asset is not cached |
| `voice_export_failed` | Voice export/preparation failed |
| `invalid_config` | Custom YAML malformed or missing required fields/assets |
| `config_not_found` | Config path/URI cannot be resolved |
| `language_model_mismatch` | Explicit language hint conflicts with selected model |
| `cpu_feature_missing` | Required CPU feature unavailable |
| `voice_cloning_not_authorized` | Model/checkpoint does not permit the requested cloning path |

Choose one canonical name for each semantic error before freezing protocol v1. Avoid keeping synonymous error codes in the released API.

# 14. Cache, downloads, and offline behavior

## 14.1 Cache isolation

Use a component-specific cache by default:

```text
<user-preferences>/PocketTTS/
    models/
    configs/
    tokenizers/
    voices/
    manifests/
    tmp/
```

Set `HF_HOME` or the runtime's equivalent to the configured cache directory for the child process. Do not implicitly reuse a global Hugging Face cache unless the caller explicitly points `cacheFolder` at it.

## 14.2 Asset manifest

For each model/config, maintain a manifest containing:

- model/config ID;
- source and immutable revision;
- exact required filenames;
- file sizes and cryptographic hashes;
- tokenizer assets;
- decoder/codec assets;
- voice assets included or separately required;
- license metadata;
- runtime compatibility version;
- completion/validation status.

`downloadModel`, `isModelCached`, `clearModelCache`, and offline checks must use the manifest rather than testing for one checkpoint file.

## 14.3 Offline guarantees

When offline mode is enabled:

- no network request may be attempted;
- missing model/config/tokenizer/voice assets fail quickly with a structured cache error;
- do not silently fall back to a different model or built-in voice;
- `doctor()` reports missing assets and cache completeness;
- downloads must validate hashes before marking an asset cached.

A remote voice URI is an asset dependency and must obey the same offline rules.

## 14.4 Download behavior

Downloads should be atomic where possible: write to a temporary location, verify hashes/metadata, then promote into the cache. Interrupted downloads must not appear cached. Support cancellation for long downloads if the worker protocol allows it.

# 15. Platform, packaging, and performance

## 15.1 Initial target matrix

| Platform | Target | Release requirement |
|---|---|---|
| macOS Apple Silicon | arm64 | Native build and audio tests |
| macOS Intel | x86_64 | Build/runtime feature validation |
| macOS universal | arm64 + x86_64 | Combine with `lipo`, sign/notarize as required |
| Windows | x86_64 | MSVC build and audio tests |
| Windows ARM | deferred | Do not claim support without verified upstream/runtime build |

The actual CPU and OS baseline must be derived from the pinned runtime. The source drafts disagree about whether AVX2, x86-64-v3, FMA/F16C, or an SSE4.2 fallback is required. Do not publish a CPU floor until tested.

## 15.2 CPU feature detection

`doctor()` must detect required CPU features before inference starts and return a structured result, not allow an illegal-instruction crash. If multiple binaries are shipped (for example, a fast AVX2 build and a lower-feature fallback), select them deterministically and report the selected variant.

Do not assume a fallback binary exists. The SSE4.2 variant and its quantization behavior are verification items, not guaranteed v1 features.

## 15.3 Packaging

Suggested component layout:

```text
PocketTTS/
  Project/
    Sources/
      Classes/
        TTS.4dm
        _CLI.4dm
        _Process.4dm
        _WorkerController.4dm
        _Job.4dm
        _Settings.4dm
      Methods/
        _CaptureError.4dm
        TEST_TTS.4dm
    Resources/
      bin/
        macOS/
          pocket-tts-4d
        Windows/
          pocket-tts-4d.exe
      models/                 # optional bundled models
      voices/                 # optional curated, licensed voices
      licenses/
  rust/
    Cargo.toml
    Cargo.lock
    src/
      main.rs
      cli/
      protocol/
      engine/
      model/
      voice/
      audio/
      jobs/
  Documentation/
    Classes/TTS.md
    Architecture.md
    CLI.md
    Protocol.md
    Troubleshooting.md
    Licensing.md
  tests/
    cli/
    protocol/
    audio/
    engine/
    host/
  README.md
  LICENSE
  template.json
```

Commit `Cargo.lock`, pin the upstream Git revision, record compiler/toolchain versions, and make release builds reproducible.

# 16. Testing and acceptance criteria

## 16.1 Engine smoke tests

- Load the default English model and synthesize a short phrase.
- Verify output sample rate, channels, sample type, and plausible non-silent audio.
- Verify first audio arrives before synthesis completion when streaming is claimed.
- Verify measured timing fields are populated.
- Verify a second request reuses the loaded model.

## 16.2 Voice tests

- Built-in voice discovery for each supported model/language.
- Audio-file cloning with consent absent: must fail with `consent_required`.
- Audio-file cloning with consent: prepare and synthesize successfully where authorized.
- Export voice to Safetensors and reload it.
- Verify model mismatch is detected.
- Verify second use hits the worker voice cache.
- Verify cache entries do not mutate/corrupt across sequential jobs.
- Verify invalid/corrupt voice files fail cleanly.

## 16.3 Audio tests

- `file` mode creates valid WAV.
- `device` mode plays through selected device.
- `both` mode produces one synthesis and identical canonical PCM in file and playback branches.
- Device sample-rate conversion does not change WAV output.
- Device unplug/failure is handled without hanging the worker.
- Queue pressure and slow disk behavior remain bounded.
- Partial files are finalized or deleted according to policy.
- Long-text chunk joins do not introduce clicks or unintended gaps.

## 16.4 Protocol and job tests

- JSONL stdout contains no logs or human-readable diagnostics.
- Every request receives a terminal result/event.
- Invalid JSON, unsupported protocol, unknown fields, and invalid options return stable structured errors.
- Cancel a running job; verify the worker can process a subsequent job.
- `terminate()` is idempotent and leaves no child processes.
- Worker restart and crash recovery are tested.
- Older clients ignore additive event fields/events.

## 16.5 Cache/offline tests

- Download a model and validate every required asset.
- `isModelCached` is true only when all required assets pass validation.
- Missing asset in offline mode fails without a network attempt.
- Corrupt hash invalidates the cache entry.
- Model/voice/config revisions are pinned and reported.
- `clearModelCache` does not delete unrelated component data.

## 16.6 Platform tests

- macOS arm64 and x86_64 launch and synthesize.
- Windows x64 launch and synthesize.
- CPU feature detection catches unsupported hardware before inference.
- Device enumeration and playback are tested on each supported OS.
- Code signing/notarization and Windows packaging are verified in release CI.

## 16.7 Acceptance gates

A v1 release is not complete until:

1. The pinned Rust runtime is documented and licensed.
2. Streaming capability has been demonstrated or explicitly downgraded in scope.
3. File/device/both paths pass the same-stream test.
4. Cancellation leaves the worker reusable.
5. Offline mode is proven not to access the network.
6. Model and voice licenses are inventoried.
7. Public API and JSONL schemas are frozen and documented.
8. All claimed platforms pass CI and manual audio tests.

# 17. Implementation sequence and unresolved upstream verification

## Phase 0 — Pin and verify upstream

Before building the 4D wrapper:

1. Choose the exact upstream repository/crate and immutable commit: Kyutai's Rust port or direct `xn-ptts` dependency.
2. Verify crate license, model license, voice licenses, and redistribution terms.
3. Compile a minimal Rust prototype on each target platform.
4. Load the default model and generate a short phrase.
5. Determine whether inference exposes decoded PCM incrementally (iterator/callback/channel) or only as a completed buffer.
6. Determine exact PCM format, frame/chunk granularity, and decoder state behavior.
7. Verify voice loading, audio cloning, Safetensors export, and model identity validation.
8. Record exact model variant IDs and asset filenames/hashes.
9. Determine supported sampling and quantization controls and their effective defaults.
10. Determine CPU/OS feature floor and whether alternate binaries are required.

## Phase 1 — Minimal native engine

- Implement model loading and one-shot WAV synthesis.
- Implement engine adapter and capability reporting.
- Implement voice resolution and preparation.
- Add `version`, `models`, `voices`, and `doctor`.
- Add deterministic errors and cache manifests.

## Phase 2 — Streaming audio and worker protocol

- Implement PCM distributor, WAV writer, CPAL playback.
- Prove `file`, `device`, and `both` modes.
- Implement JSONL protocol and persistent `serve`.
- Implement jobs, progress, cancellation, and worker shutdown.
- Add voice/model warm-cache behavior.

## Phase 3 — 4D adapter

- Create `cs.Pocket.TTS` and supporting classes by reusing Phonon structure.
- Implement constructor/settings normalization.
- Implement synthesis methods and job handle.
- Implement discovery, cache, export, and diagnostics methods.
- Ensure all methods use the Phonon result envelope and error conventions.

## Phase 4 — Production hardening

- Platform builds and packaging.
- Offline validation and download integrity.
- Voice consent/privacy documentation.
- Full test matrix and CI.
- API/CLI/protocol docs and migration examples.

## 17.1 Open questions that block final API decisions

| Question | Why it matters | Required evidence |
|---|---|---|
| Does the pinned Rust runtime expose incremental decoded PCM? | Determines whether true streaming can be delivered | Minimal frame-streaming prototype |
| Can cancellation stop between frames without corrupting decoder/worker state? | Required for reliable async jobs | Cancel-and-next-job test |
| Can a prepared voice KV state be cloned cheaply and safely? | Determines voice cache design | Repeated sequential job test |
| Does voice export write Safetensors directly? | Determines export implementation and metadata | Round-trip prototype |
| How is model identity represented in exported voice files? | Prevents cross-model misuse | Metadata inspection / sidecar design |
| What are exact model variant IDs and asset dependencies? | Required for discovery, downloads, and offline mode | Pinned catalog and asset inventory |
| What sampling parameters are exposed by Rust, and what are their defaults? | Prevents false API promises | Source/API inspection and runtime tests |
| Does int8 quantization exist for Pocket in the selected runtime? | Determines `quantization` API | Benchmark and correctness tests |
| What CPU features and OS versions are required? | Determines packaging and install-time selection | CI/hardware matrix |
| What are the licenses for weights and every shipped voice? | Required for redistribution/compliance | License inventory at pinned revision |
| Does the runtime support a custom config's language override? | Determines `language` semantics | Config/normalizer test |
| Does chunking preserve decoder continuity? | Affects long-text audio quality | Long-text click/gap test |

# 18. Recommended v1 decisions

To prevent the implementation from stalling on conflicting draft suggestions, adopt the following defaults unless Phase 0 evidence disproves them:

1. **Identity:** `PocketTTS.4dbase`, `cs.Pocket.TTS`, `pocket-tts-4d`.
2. **Architecture:** Rust custom wrapper over the pinned Pocket Rust runtime; no Python.
3. **Compatibility:** reuse Phonon's public API shape, job abstraction, result envelope, and JSONL conventions.
4. **Model selector:** one canonical `model` field; `language` is a convenience alias/hint with strict conflict handling.
5. **Output:** canonical 24 kHz mono PCM; WAV PCM16; `file`, `device`, `both` from one stream.
6. **Worker:** persistent JSONL stdio worker is the default; one active synthesis per worker in v1.
7. **Voice:** built-in, audio sample, and exported Safetensors state; voice states scoped to a model.
8. **Export:** `export-voice` and `exportVoice` are included in v1.
9. **Consent:** audio cloning requires explicit opt-in.
10. **Sampling:** expose only runtime-verified controls; unset values inherit pinned runtime defaults.
11. **Rate:** only `1.0` in v1; reject other values rather than changing pitch or silently ignoring them.
12. **Quantization:** capability-gated; do not assume `q8` support.
13. **Cache:** component-specific cache with full asset manifest and strict offline behavior.
14. **Platform:** macOS universal and Windows x64 are targets, not claims, until built and tested.
15. **Stock binary:** diagnostic-only; do not make it the normal component backend.
16. **Streaming:** mandatory acceptance gate for the full v1 scope. If the pinned runtime cannot stream, revise the product scope explicitly before promising playback-before-completion.

# 19. Source reconciliation notes

The six source drafts converge strongly on the Rust-first architecture, Phonon-shaped 4D API, JSONL persistent worker, one-stream audio fan-out, model/voice cache, voice export, and explicit verification before coding.

They differ on several implementation details. This consolidated specification intentionally resolves them conservatively:

- **Executable name:** use `pocket-tts-4d` to avoid collision with upstream `pocket-tts`.
- **Namespace:** use `cs.Pocket.TTS` for the compact Phonon sibling naming.
- **Backend:** prefer a custom wrapper over the Rust library rather than wrapping stock CLI commands as the primary implementation.
- **Model/language:** use one canonical model selector; treat language as a hint/alias rather than a second ambiguous selector.
- **Quantization:** capability-gated rather than promising int8/q8.
- **Sampling defaults:** report actual pinned-runtime defaults rather than hard-coding conflicting values found in upstream docs.
- **Rate:** unsupported beyond 1.0 in v1.
- **Voice cloning:** explicit consent gate and model-specific voice state.
- **CPU fallback:** do not promise AVX2/SSE4.2 variants until verified.
- **Streaming:** required only if the Rust runtime proves incremental decoded output; otherwise stop and make a deliberate scope decision rather than claiming it based on latent-frame architecture alone.

---

## Deliverables expected from the implementation

- `PocketTTS.4dbase` component project.
- Rust workspace and reproducible release build.
- `pocket-tts-4d` binaries for each supported platform.
- Frozen CLI, JSONL protocol, and 4D API documentation.
- Model/voice catalog and asset manifests.
- License inventory and notices.
- Automated CLI/protocol/engine/audio/host tests.
- `doctor()` output that explains runtime, CPU, model, voice, cache, and audio readiness.
- Example 4D project demonstrating WAV synthesis, device playback, both mode, async cancellation, voice export, model download, and offline operation.
