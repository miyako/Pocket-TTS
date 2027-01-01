# TTS (Pocket TTS)

`cs.Pocket.TTS` is the host-facing Pocket TTS feature class. In a host component it
is installed under the namespace configured in `settings.4DSettings`
(`cs.Pocket.TTS` here); component-internal code uses `cs.TTS`.

The component bundles `pocket-tts-cli` and runs it as a separate process through
`4D.SystemWorker`. It is not a native 4D plug-in and does not load a plug-in from
component Resources. All synthesis, WAV writing, model loading, playback and voice
state export happen in the CLI process.

## Construction and targets

```4d
var $tool : cs.Pocket.TTS
var $result : Object
$tool:=cs.Pocket.TTS.new()
$result:=$tool.synthesize("Hello from Pocket TTS."; Folder(Temporary folder; fk platform path).file("hello.wav"))
```

The constructor accepts:

* a target text such as `"macOS-universal"`, `"Windows-x64"` or
  `"Windows-arm64"`; or
* an options object containing any subset of the settings below; or
* `Null`, which uses the defaults.

`target` is explicit. It is never inferred from processor names or free-form text.
On macOS the default is `macOS-universal` and an empty target or
`macOS-universal` are the only accepted values. On Windows the target must be
explicit: `Windows-x64` or `Windows-arm64`/`Windows-ARM64`. The resolver looks only
under `/RESOURCES/bin`:

| Target | Executable |
| --- | --- |
| `macOS-universal` | `/RESOURCES/bin/macOS/pocket-tts-cli` |
| `Windows-x64` | `/RESOURCES/bin/Windows/pocket-tts-cli.exe` |
| `Windows-arm64` | `/RESOURCES/bin/Windows/arm64/pocket-tts-cli.exe` |

A constructor validation failure is stored in `configurationError`; it is not
thrown. `synthesize`, `validate`, discovery methods and `exportVoice` return that
error inside the normal `{ok:false,...}` envelope. Existing queued job handles
also remain structured results.

## Settings

| Setting | Default | Accepted values |
| --- | --- | --- |
| `backend` | `"server"` | `"server"` for a persistent worker; `"cli"` for one process per synthesis |
| `target` | `"macOS-universal"` on macOS; `""` elsewhere | Explicit platform target |
| `model` | `"english"` | Built-in model id or custom YAML path/URL |
| `language` | `""` | Empty or `en`, `fr`, `de`, `es`, `it`, `pt`, `nl` |
| `quantization` | `"f32"` | `"f32"`, or alias `"none"` (normalized to `"f32"`) |
| `voice` | `"alba"` | Built-in voice name, `.safetensors` state, or audio source |
| `rate` | `1.0` | Only `1.0`; other values fail with `unsupported_option` |
| `sampling` | `{}` | Optional sampling object, see below |
| `allowVoiceCloning` | `false` | Boolean; required by the CLI for audio-file voice sources |
| `threads` | `0` | Non-negative integer; `0` lets the CLI choose |
| `device` | `"default"` | Output device passed to the CLI |
| `cacheFolder` | User preferences folder / `PocketTTS` | `4D.Folder` for models and voice assets |
| `stateFolder` | Temporary folder / `PocketTTS` / structure hash | `4D.Folder` for worker jobs and status |
| `offline` | `false` | Boolean; prevents network downloads |
| `timeout` | `300` | Positive number of seconds for request waits |

Unknown settings and unknown per-call options are rejected.
`configure(options)` validates every key before applying anything. The setters
return the same envelope and do not change the setting when validation fails:

`setModel`, `setLanguage`, `setVoice`, `setRate`, `setQuantization`, `setThreads`,
`setDevice`, `setCacheFolder`, `setStateFolder`, `setOffline`, `setBackend`,
`setSampling`, `setAllowVoiceCloning`, `setTimeout`, `setTemperature`,
`setSamplerDecodeSteps`, `setEosThreshold`, `setNoiseClamp`, `setFramesAfterEos`
and `setSeed`.

Sampling keys are `temperature`, `steps`, `noise_clamp`, `eos_threshold`,
`frames_after_eos` and `seed`. Values are validated for type and range; `Null`
means "use the CLI default". `seed` belongs inside `sampling` in the wire request.
The component accepts a top-level `seed` convenience and places it in `sampling`.

### Compatibility restrictions

* **Rate** is fixed at `1.0`. Pocket TTS does not implement variable speaking speed
  or pitch; the component does not emulate it by resampling. `setRate(2)`,
  `{rate: 0.5}` and similar calls return `unsupported_option`.
* **Quantization** is `f32` in this runtime. `q8` and `int8` return
  `unsupported_option` rather than falling back silently.
* **Playback of an existing file** uses the CLI `play` command. `play(file; options)`
  validates the WAV path and options in the component, then runs
  `play --file <file> [--device <id>]`. The success value is the CLI object with
  `file`, device identity, stream format, frame/duration counts, `played_samples`
  and `underruns`. A host without a usable output device returns
  `audio_device_not_found` or `audio_device_error`; playback support is not inferred
  from the absence of an error. `speak` and `speakAndRecord` still synthesize directly
  to a device.
* **`validate`** uses the CLI dry-run. It builds the canonical request, runs
  `synthesize --request <file> --dry-run`, and returns the CLI dry-run result with
  `valid:true` and the canonical `request` attached. Dry-run checks the CLI request
  and component arguments without loading model assets or synthesizing audio; it is
  not a guarantee that the model is cached or that the text fits a runtime limit.
* Audio-device output is available through `speak`, `speakAndRecord` and `play`, but
  file synthesis is the portable path for headless hosts.

## Synthesis methods

| Method | Behaviour |
| --- | --- |
| `synthesize(text; file; options)` | Starts a job and waits. Returns the job result envelope, not a job handle. |
| `speak(text; options)` | Starts device synthesis. Without `wait:true` returns `cs._Job`; with `wait:true` returns the result envelope. |
| `speakToFile(text; file; options)` | Starts file synthesis and returns `cs._Job`. |
| `speakAndRecord(text; file; options)` | Starts synthesis to both device and file and returns `cs._Job`. |
| `validate(text; options)` | CLI dry-run validation; returns `{valid:true,request,...}`. |
| `play(file; options)` | Plays an existing WAV through the CLI; `device` and `timeout` are the accepted play options. |
| `getStatus(jobID)`, `stop(jobID)`, `stopAll()` | Job status and cancellation helpers. |
| `terminate()` | Stops jobs and the worker; safe from a fresh instance. |

A job handle has `id`, `mode`, `ok`, `value`, `error`, `status()`, `result()`,
`isFinished()`, `wait(timeout)`, `cancel()` and `stop()`. See [`_Job`](_Job.md).
`wait()` returns `{ok:false,error:{code:"timeout",...}}` while the job keeps running.
The default wait is the instance timeout.

Text must be Text, contain no NUL, and must not be empty or whitespace-only. File
and both modes require a real `4D.File`. The file name must end in `.wav` because
the CLI writes 16-bit PCM WAV; a different extension returns `unsupported_format`.
File output is the only path that is guaranteed to work without an audio device.

Common per-call options are `model`, `language`, `quantization`, `voice`, `rate`,
`device`, `sampling`, `allowVoiceCloning`, `timeout`, `wait`, `overwrite`,
`createFolders`/`create_folders`, `partialFilePolicy`/`partial_file_policy`, the six
sampling conveniences, and `output`/`file` for `validate`. Known aliases are
normalized to snake_case in the wire request. An option that is not in this list is
rejected with `invalid_argument` and a detail naming the option. `play` is stricter:
only `device` and `timeout` are accepted, and every other option is rejected as an
unknown play option. `play` receives a real `4D.File` (not a Blob), requires an
existing `.wav` file, and waits up to the instance timeout unless its `timeout`
option overrides it.

### Result value

A successful `synthesize`/`wait` result has the customary `ok`, `value` and `error`
fields (`error` is `Null` on success). The CLI's completed job result is in `value`,
including `mode`, `output_file` (when a file was produced), `sample_rate`,
`channels`, `encoding`, `samples`, `duration_ms`, `synthesis_ms`, `first_audio_ms`,
`model`, `language`, `voice`, `quantization`, `rate` (1.0) and `device_id`.
`value.job_id` is added by the component; `value.file` is a host-only `4D.File`
object for the native output path. The job handle returns no `stdout`, `stderr` or
`exitCode` because worker and one-shot jobs read status files instead of streaming
events.

A successful `play` result has `value` fields `file`, `device_id`, `device_name`,
`sample_rate`, `channels`, `samples`, `duration_ms`, `played_samples` and
`underruns`. A successful `validate` result keeps the CLI dry-run fields in `value`
and adds `valid:true` and the canonical `request`; a dry-run response that does not
report a boolean `dry_run:true` is rejected as `invalid_protocol`.

Discovery and control methods that run a non-streaming command return
`{ok:true,value:<CLI JSON>,error:Null,stdout:Text,stderr:Text,exitCode:0}`.
A CLI failure is decoded from its JSON failure envelope on stderr and returned as
`{ok:false,value:Null,error:{code,message,details},stdout,stderr,exitCode}`. It is
never raised as an uncaught 4D error.

## Request mapping

The component sends protocol version 1. The request is compact JSON and contains
only the fields below:

```json
{
  "protocol": 1,
  "request_id": "<uuid>",
  "operation": "synthesize",
  "text": "Hello.",
  "model": "english",
  "allow_clone": false,
  "quantization": "f32",
  "sampling": {"temperature": 0.7, "steps": 8},
  "output": {
    "mode": "file",
    "file": "/absolute/path/hello.wav",
    "device": "default",
    "overwrite": false,
    "create_folders": false,
    "partial_file_policy": "delete"
  },
  "offline": false
}
```

`language` and `voice` are omitted when empty. `job_id` is added for worker
requests. `rate` is not a request field (the accepted rate is always 1.0).
Top-level `seed` is not a request field; it is placed in `sampling`. The CLI rejects
unknown request fields. The component does not bypass that validation.

The persistent backend starts `serve --state-dir <stateFolder>/server --events none`.
The worker writes `server.json`, `jobs/<job-id>.json` and `control/` under that
state folder. `backend:"cli"` writes one request file and launches
`synthesize --request FILE --status-file FILE --cancel-file FILE`; no event stream
is needed. Changing `cacheFolder`, `offline` or `threads` restarts a live worker on
the next synthesis because those are process-level settings. Model, language,
voice, sampling and output settings are per request.

`terminate()` asks a live worker to stop, closes its input, waits a finite time, and
then falls back to process termination if necessary. Without a stored handle it
writes `control/shutdown` only when `server.json` is present, waits up to ten
seconds for the marker to disappear, and never treats a stale marker as success.
Calling it repeatedly, or from a fresh instance that only knows the shared state
folder, is supported.

## Discovery, cache and export

| Method | CLI command | Notes |
| --- | --- | --- |
| `version()` | `version` | Returns protocol, version and advertised capabilities/defaults. |
| `listDevices()` | `devices` | May legitimately return an empty device list on a headless host. |
| `listModels()` | `models` | Entries include model id, language, cached and cloning-cached state. |
| `listVoices(options)` | `voices` | Accepts model/language overrides and `catalogOnly`. |
| `downloadModel(model; options)` | `download-model` | Uses component cache/offline/threads settings. |
| `isModelCached(model)` | `models` | Uses the CLI's authoritative `cached` flag. |
| `doctor()` | `doctor` | Includes the configured model when one is selected. |
| `exportVoice(voice; file; options)` | `export-voice` | Writes a `.safetensors` state; `--out`, optional `--overwrite`, `--create-folders`, `--allow-clone`. |
| `clearModelCache(model)` | none | Component-side destructive helper; stops the worker, then removes `<cache>/huggingface` and `<cache>/http`. |

The executable's top-level `--version` probe is the compact protocol envelope
`{"protocol":1,"version":"21.0.0"}`. The component's `version()` method uses the
richer `version` command, which carries the same protocol and component version
plus build, defaults and capability details.

`exportVoice` accepts a built-in voice name, a `.safetensors` state, or an audio
source. Supplying an audio source is an explicit request to export it; the
`allowVoiceCloning` setting adds `--allow-clone` when the target CLI requires that
audit flag. A successful export result is the CLI's object, normally including
`output_file`, model, language, format, SHA-256 and metadata. The host caller is
responsible for the rights to any voice it exports.

`clearModelCache` is intentionally destructive and accepts an ignored model
argument for API compatibility. It clears every remote model asset under the
configured cache root, not the root itself.

## Errors

Local validation uses these stable codes:

* `invalid_argument` — wrong type, unknown setting/option, NUL, missing required
  file, or unsupported value; `details` identifies the field.
* `empty_text` — empty or whitespace-only synthesis text.
* `unsupported_option` — rate other than 1.0 or unsupported quantization.
* `unsupported_format` — file output not named `.wav`.
* `invalid_protocol` — a CLI response is not a JSON object or carries a
  non-numeric protocol.
* `protocol_mismatch` — a numeric protocol other than 1.
* `missing_executable`, `unsupported_architecture`, `unsupported_platform` —
  resolver failures; there is no PATH fallback.
* `launch_failed`, `process_error`, `process_terminated`, `cli_error` — process
  failures, with available streams and details preserved.
* `timeout`, `cancelled`, `not_finished`, `internal_error` — job lifecycle errors.

CLI failure envelopes contribute their own stable codes, such as `model_not_cached`,
`model_load_failed`, `voice_not_found`, `voice_cloning_not_authorized`,
`unsupported_option`, `output_file_error`, `audio_device_not_found`,
`queue_full` and `backend_error`. The component preserves the CLI's `message` and
`details`; it does not rewrite a CLI error into success.

## Testing

The source host fixture (`tests/host`) uses file synthesis because it cannot assume
an audio device. It checks the WAV signature and length, the completed result
fields, `validate` dry-run responses, `play` success or a structured
`audio_device_not_found`/`audio_device_error`, job termination, the strict request
protocol, and the generic process negatives (missing resource, unsupported target,
launch failure, NUL, unsupported argument types and missing required inputs). The
host runner treats `success:true` and `finished:true` as completion evidence only
after the final Smoke phase. These tests do not replace a native compiler or a real
host run.

No syntax metadata is synthesized by this documentation. If completion metadata is
required, regenerate `Resources/en.lproj/syntaxEN.json` with the actual 4D compiler
and verify that `TTS` and `_Job` are present.
