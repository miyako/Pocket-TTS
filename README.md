# Pocket TTS for 4D

Pocket TTS brings local, multilingual text-to-speech to 4D. The component bundles
Kyutai's Pocket TTS runtime as a native command-line executable and exposes it as
a normal 4D class, `cs.Pocket.TTS`. Your host project can synthesize speech to a
WAV file, play it through an audio device, or do both at once. No cloud service
is required: the model runs locally and only the model/voice assets are
downloaded.

The component supports:

* seven languages (English, French, German, Spanish, Italian, Portuguese and
  Dutch);
* 24 kHz, mono, 16-bit PCM WAV output;
* the built-in Pocket TTS voices, plus voice cloning from a WAV, FLAC or
  safetensors voice source;
* playback through CoreAudio on macOS and WASAPI on Windows;
* a persistent JSONL worker for repeated requests, with job status,
  cancellation and a bounded queue;
* model/voice discovery, explicit downloads and offline operation.

## Requirements

* **4D 20 LTS or later** with support for 4D classes (`cs`) and `4D.SystemWorker`.
  The current release is compiled and tested with **tool4d 20.7 build 101905**.
* One of the bundled executables:

  | Platform | Component target | Bundled executable |
  | --- | --- | --- |
  | macOS (Intel and Apple Silicon) | `macOS-universal` | `Resources/bin/macOS/pocket-tts-cli` |
  | Windows x64 | `Windows-x64` | `Resources/bin/Windows/pocket-tts-cli.exe` |
  | Windows ARM64 | `Windows-arm64` | `Resources/bin/Windows/arm64/pocket-tts-cli.exe` |

  The component does not run an executable from `PATH`; it always uses the
  binary inside its own `Resources` folder. The target is explicit, not guessed.
* Internet access for the first use of a model or voice, unless you pre-cache it.
  The English model cache is approximately 230 MB. Audio devices are not needed
  for file output.

## Installation

### From a release

A published release contains `Pocket-TTS.zip`. Quit 4D, extract the archive, and
copy `Pocket-TTS.4dbase` into the `Components` folder of your host project (the
folder next to the host's `.4DProject`). Restart 4D and the classes are available
as `cs.Pocket.TTS`.

The release also publishes the standalone command-line assets:

* `pocket-tts-cli-macos-universal.zip`
* `pocket-tts-cli-windows-x64.zip`
* `pocket-tts-cli-windows-arm.zip`

Use those only if you want to call the CLI directly from a shell or another
process. The component does not need them separately.

The standalone CLI speaks protocol version 1. Its top-level probe is:

| Invocation | Standard output |
| --- | --- |
| `pocket-tts-cli --version` | `{"protocol":1,"version":"21.0.2"}` |

Add `--help` after a command for its options. The component's `version()` method
returns a larger build and capability envelope with the same protocol and
component version.

### Through the 4D Dependency manager

When the repository is published, add `miyako/Pocket-TTS` as a dependency and
select the release tag. Keep the tag format used by the release (for example
`0.1.0`). Dependency manager installation downloads the compiled component; it
does not build the CLI.

### After installation

The component is ready to use. Its default persistent worker starts on the first
synthesis and is scoped to the component's state folder. Call `terminate()` from
your host's `On Exit` if you want to stop the worker explicitly. A fresh instance
can call `terminate()` too, so you do not need to keep the original object.

## Quick start: text to WAV

Place this in a host method. On Windows choose the target that matches the
executable you want to run (`Windows-x64` is the usual choice).

```4d
var $tts : cs.Pocket.TTS
var $download; $result : Object
var $target : Text
var $wav : 4D.File
var $options : Object

If (Is Windows)
	$target:="Windows-x64" // or "Windows-arm64" on ARM64 Windows
Else
	$target:="macOS-universal"
End if

$tts:=cs.Pocket.TTS.new(New object("target"; $target; "timeout"; 600))

// Optional: download the model now so the first synthesis is not also a download.
$download:=$tts.downloadModel("english")
If (Not($download.ok))
	ALERT("Model download failed: "+$download.error.message)
Else
	$wav:=Folder(fk temporary folder).file("pocket-hello.wav")
	$options:=New object("overwrite"; True; "timeout"; 600)
	$result:=$tts.synthesize("Hello from 4D. This is Pocket TTS speaking."; $wav; $options)
	If ($result.ok)
		ALERT("Wrote "+$result.value.output_file)
	Else
		ALERT($result.error.code+": "+$result.error.message)
	End if
End if
```

The WAV is mono, 16-bit PCM at 24 kHz. A successful result has `ok:true`,
`error:null`, and a `value` object containing `file` (a 4D `File`), `output_file`
(native path), `duration_ms`, `synthesis_ms`, `sample_rate`, `channels`,
`encoding`, `model`, `language`, `voice` and `quantization`.

To play an existing WAV while developing, call `play`. It blocks until playback
ends and needs a working audio device:

```4d
$result:=$tts.play($wav; New object("device"; "default"; "timeout"; 60))
```

To play synthesized speech without writing a file, use `speak`. It returns a job
handle; `wait()` returns the final envelope:

```4d
var $job; $result : Object
$job:=$tts.speak("This sentence is played directly.")
$result:=$job.wait(60)
```

Use file synthesis for headless hosts and servers. A missing or unavailable
audio device produces an `audio_device_error` or `audio_device_not_found` error;
it does not prevent `synthesize` from working.

## Choosing a voice and language

```4d
var $voices; $changed; $result : Object

$voices:=$tts.listVoices(New object("model"; "english"; "catalogOnly"; True))
If ($voices.ok)
	// $voices.value.voices is a collection of voice objects.
	// Each entry includes name, language, license, license_url and cached.
End if

// Change settings for later calls.
$changed:=$tts.configure(New object("voice"; "alba"; "sampling"; New object("steps"; 4; "seed"; 42)))
```

`listVoices()` returns the authoritative list for a model, including each
voice's license. The default English voice is `alba`. The 27 English voices come
from different datasets and do **not** all share one license. In particular,
`cosette` and `jean` are **CC-BY-NC-4.0**; other voices are CC-BY-4.0 or CC0.
The model's own CC-BY-4.0 license does not replace a voice's license. Read
[`PocketTTS-Voice-NOTICES.txt`](component/Pocket-TTS/Resources/licenses/PocketTTS-Voice-NOTICES.txt)
before redistributing audio made with a particular voice.

Clone a voice by supplying a source file or URL as `voice` and explicitly
allowing cloning:

```4d
var $cloned : Object
$cloned:=$tts.synthesize("This uses my recorded voice."; $wav; New object( \
	"voice"; "/absolute/path/to/reference.wav"; \
	"allowVoiceCloning"; True; "overwrite"; True))
```

Only clone voices you have the right to use. Recorded voices, custom `.safetensors`
states and exported states are your responsibility; the component does not grant
rights to them. The same restriction applies to commercial use of the CC-BY-NC
built-in voices.

Voice cloning from a recording needs the gated `kyutai/pocket-tts` model. Accept
its license on Hugging Face and authenticate before launching 4D. The CLI reads
`HF_TOKEN` or `HUGGING_FACE_HUB_TOKEN`, then `HF_TOKEN_PATH`, then the default
`~/.cache/huggingface/token` file. Tokens are not stored by the component. If the
gated model cannot be downloaded, the CLI can fall back to the public
`kyutai/pocket-tts-without-voice-cloning` model; that model cannot clone. Call
`listModels()` and inspect `cached` and `cloning_cached` before relying on
cloning; `downloadModel()` also returns `voice_cloning`.

Models are identified by the names accepted by `listModels()`. The normal
language models are `english`, `french`, `german`, `spanish`, `italian`,
`portuguese` and `dutch`; additional size/version variants are listed by
`listModels()`.

## Voice cloning and voice export

`exportVoice(voice; file)` writes a reusable `.safetensors` voice state. It
accepts a built-in voice name, a `.safetensors` file or an audio source. Export
creates the file through the CLI and returns the CLI's metadata, including the
SHA-256 of the state.

```4d
var $exported : Object
$exported:=$tts.exportVoice("alba"; Folder(fk temporary folder).file("alba.safetensors"); \
	New object("overwrite"; True))
```

## Configuration

Create the object with defaults, then change only what you need:

```4d
var $tts : cs.Pocket.TTS
var $result : Object
$tts:=cs.Pocket.TTS.new(New object( \
	"target"; "macOS-universal"; \
	"model"; "english"; \
	"language"; "en"; \
	"voice"; "alba"; \
	"timeout"; 300))
$result:=$tts.configure(New object("sampling"; New object("temperature"; 0.7; "steps"; 8)))
```

| Setting | Default | Notes |
| --- | --- | --- |
| `target` | `macOS-universal` on macOS; required on Windows | Use the explicit platform target. |
| `model` | `english` | Built-in model id or custom YAML path/URL. |
| `language` | empty | Empty or one of `en`, `fr`, `de`, `es`, `it`, `pt`, `nl`. |
| `voice` | `alba` | Built-in name, `.safetensors` state or audio source. |
| `backend` | `server` | `server` keeps a persistent worker; `cli` starts one process per synthesis. |
| `quantization` | `f32` | Only `f32` (alias `none`). `q8`/`int8` are rejected. |
| `rate` | `1.0` | Only `1.0`. Pocket TTS does not offer variable speed or pitch. |
| `allowVoiceCloning` | `false` | Must be true for an audio-file voice source. |
| `threads` | `0` | Zero lets the CLI choose; a positive value caps worker threads. |
| `device` | `default` | Output device id, or `default`. |
| `sampling` | `{}` | `temperature`, `steps`, `noise_clamp`, `eos_threshold`, `frames_after_eos`, `seed`. |
| `cacheFolder` | User preferences folder / `PocketTTS` | 4D `Folder` for downloaded models and voice assets. |
| `stateFolder` | Temporary folder / `PocketTTS` / structure hash | 4D `Folder` for worker state, job status and control files. |
| `offline` | `false` | When true, never download; uncached assets fail. |
| `timeout` | `300` | Seconds for a request wait. |

Use the setters or `configure()` to change these. Unknown keys, wrong types and
out-of-range values return `{ok:false; error:{code; message; details}}` without
changing the current configuration. There are also convenience setters for the
sampling controls (`setTemperature`, `setSamplerDecodeSteps`, `setEosThreshold`,
`setNoiseClamp`, `setFramesAfterEos`, `setSeed`), and for the folders and
network/thread settings.

## Working with jobs

`speak()` returns a `cs._Job` unless you pass `wait:true`, in which case it
waits and returns the final envelope. `speakToFile()` and `speakAndRecord()` also
return job handles. `synthesize()` is the synchronous convenience method: it
starts the job and waits for it.

A job handle exposes:

| Member | Use |
| --- | --- |
| `id`, `mode`, `ok`, `value`, `error` | Identity and start-time information. |
| `status()` | Latest status object; a non-finished job reports its stage. |
| `isFinished()` | Whether a terminal status has been written. |
| `result()` | Final envelope once finished. |
| `wait(seconds)` | Wait up to the given number of seconds. |
| `cancel()`, `stop()` | Request cancellation. |

A timed-out `wait()` returns a `timeout` envelope but leaves the job running;
you can wait again or cancel it. Call `getStatus()`, `stop(jobID)` or `stopAll()`
on the component when you only have an id. `stopAll()` cancels queued and
running work. `terminate()` stops the worker; a fresh instance can call it from
`On Exit`.

The persistent backend accepts requests asynchronously through a queue of at
most 32 jobs and serves one synthesis at a time. See the
[`TTS` class documentation](component/Pocket-TTS/Documentation/Classes/TTS.md)
and [`_Job` documentation](component/Pocket-TTS/Documentation/Classes/_Job.md)
for the complete lifecycle and status fields.

## Discovery, cache and health

| Method | Result |
| --- | --- |
| `version()` | Protocol, component version and advertised capabilities/defaults. |
| `listDevices()` | CoreAudio/WASAPI output devices and the default id. May be empty on a headless host. |
| `listModels()` | Built-in models, language, cache state and voice-cloning cache state. |
| `listVoices(options)` | Voices for a model, including license and cache state. Supports `catalogOnly`. |
| `doctor()` | Diagnostics for the configured environment and model. |
| `downloadModel(model)` | Download assets into the cache, respecting `offline` and `threads`. |
| `isModelCached(model)` | Whether the CLI reports all assets for that model as cached. |
| `exportVoice(voice; file; options)` | Write a voice state. |
| `clearModelCache([model])` | Destructive: stops the worker and removes remote Model/Http cache folders. |

Discovery and control methods return an envelope with `stdout`, `stderr` and
`exitCode` from the CLI process. A failed command is returned in `error`, not
thrown. Job handles return status-file data instead of raw streams. A CLI
failure is never converted into a success.

## Errors and return values

All public calls return a structured object. The common shape is:

```json
{ "ok": false, "value": null, "error": { "code": "model_not_cached", "message": "...", "details": {} } }
```

On success, `error` is null. Component-side errors have stable codes such as
`invalid_argument`, `empty_text`, `unsupported_option`, `unsupported_format`,
`missing_executable`, `unsupported_platform`, `unsupported_architecture`,
`timeout`, `cancelled` and `protocol_mismatch`. The CLI adds feature errors such
as `model_not_cached`, `model_load_failed`, `voice_not_found`,
`voice_cloning_not_authorized`, `queue_full` and `audio_device_not_found`.
Preserve `error.code` for program logic and show `error.message` to the user.
The full list is in the [`TTS` documentation](component/Pocket-TTS/Documentation/Classes/TTS.md#errors).

Jobs have their own lifecycle errors (`not_finished`, `cancelled`,
`process_terminated`, `timeout`); read `job.result()` or `job.wait()` and check
`ok` before using `value`.

## Validate before synthesizing

`validate(text; options)` builds the canonical request and asks the CLI to parse
it with a dry run. It returns `{ok:true, value:{valid:true; request:{...}; ...}}`.
This catches bad arguments, unsupported rate/quantization and malformed request
fields without loading a model or producing audio. It does **not** prove that
the model is cached or that the text fits the runtime's context limit; use
`synthesize()` or `speak()` for a real check.

```4d
var $validation : Object
$validation:=$tts.validate("Check this text before a long run."; New object("output"; "device"))
```

`validate` supports the same synthesis options, including `output` (`device`,
`file` or `both`) and `file` when file output is requested.

## Platform and verification notes

* The component is a **4D component** that launches a separate native process.
  It is not a 4D plug-in; do not install it as one.
* The macOS binary is a universal Intel/Apple Silicon executable. Apple's
  notarization ticket cannot be stapled into a bare executable. The notarization
  signing container is a DMG that is notarized and stapled; the published
  component ZIP is rebuilt from that DMG, while the standalone CLI ZIPs are
  notarized and cannot be stapled.
* The Windows executables use the static Microsoft C runtime for their target,
  so no Visual C++ redistributable DLLs are required. `advapi32`, `kernel32`,
  `crypt32`, audio/WASAPI, WinRT and other Windows system DLLs remain OS
  dependencies.
* Voice cloning needs the gated `kyutai/pocket-tts` model when available. Without
  access to it, the public `kyutai/pocket-tts-without-voice-cloning` model is
  used and cloning is unavailable.
* `clearModelCache()` deletes downloaded model assets. It does not delete the
  cache root or user-provided voices.

The component's own automation and local acceptance verifies the macOS Apple
Silicon host path with the free tool4d. Native Intel 4D, Windows 4D, Windows ARM
4D and Dependency manager installation are separate observations and are not
claimed by that local run. Hosted CI must exercise each of those on its native
platform; a successful build for another OS is not runtime evidence.

## Signing and redistribution

`release-policy.json` in this repository requires Apple notarization and Windows
Authenticode for every version unless the policy is deliberately changed. Hosted
release builds fail closed when the required credentials or the central Windows
signing authorization are unavailable; they never fall back to an unsigned
release. Local inspection packages built outside the release workflow are
unsigned.

The component is MIT-licensed. The bundled Pocket TTS runtime, the `ptts` crate
and its dependencies, the model and the voice datasets have their own licenses.
Redistribution notices are in
[`component/Pocket-TTS/Resources/licenses/`](component/Pocket-TTS/Resources/licenses/).
Read them before redistributing the component or generated audio.

## Release and version maintenance

This section is for maintainers who publish the component; installing or using
it does not require this setup.

Component releases use prefix-free SemVer: `0.1.0`, not `v0.1.0`. The
[Follow 4D version reference](https://blog.4d.com/follow-4d-version-a-smarter-way-to-manage-your-dependencies/)
describes host-version-aligned tags such as `20.2.3` and `20R3.2`. Ordinary
component SemVer does not activate or imply Follow4D compatibility, and this
pipeline does not implement those host-aligned R-release tags. A release asset
is named from its validated tag, for example:

```json
{"tag": "0.1.0", "version": "0.1.0"}
```

The two checked-in release workflows are validated against
[`workflow-contract.json`](workflow-contract.json) by
[`scripts/workflow_contract.py`](scripts/workflow_contract.py). Install its
pinned parser with `python3 -m pip install -r tooling/requirements-workflow.txt`
before validation. combined **Build** updates synchronized source metadata, then compiles, signs,
tests and publishes the prepared commit. Neither creates an unsigned
fallback when the policy requires signing.

Authorized maintainers configure the six Apple credential names using the
[user-owned credential setup](AGENTS.md#user-owned-credential-setup-and-reuse)
and `scripts/set-release-secrets.sh`. Windows Authenticode uses the central
`miyako/4d-windows-signing` service and requires that repository to be enrolled
before a Build can publish. Do not paste credential values into source or
workflow files.

## For 4D developers: API details and development

* [`TTS` class documentation](component/Pocket-TTS/Documentation/Classes/TTS.md)
  — complete public API, settings, request mapping and errors.
* [`_Job` documentation](component/Pocket-TTS/Documentation/Classes/_Job.md) —
  job handles and lifecycle.
* [`DESIGN.md`](DESIGN.md) — CLI protocol, engine design, performance and platform
  contracts.
* [`AGENTS.md`](AGENTS.md) — repository build, host acceptance and release rules.

To rebuild and test from source, follow [AGENTS.md](AGENTS.md). In short, the CLI
is Rust (`cd cli && cargo test`), the native binaries are built with
`scripts/build_cli.py`, and the component is compiled, packaged and loaded in a
real host by `scripts/accept_local.py`. The local tool4d download is pinned in
`package.json`.


## Component package layout and releases

The authoritative component version is stored in the root `Info.plist` and is
synchronized with `package.json`, `template.json`, CLI metadata, documentation
and host contracts. Release archives contain `<repository>.4dbase/Contents/`
with `Contents/Info.plist` and the component resources under `Contents/`.

For tool4d 20.8 host acceptance only, `scripts/test_4d.py` stages a temporary
exact-byte runtime view with the archived `.4DZ`, `Resources`, and `Libraries`
adjacent to one another. This view is test-only and is never substituted for the
strict `Contents/`-based release ZIP.

Run **Build** on `main` with the optional semantic `mode` input (patch is the
default). One dispatch bumps and synchronizes the plist and other version
surfaces, commits the prepared source, validates that exact commit, and uses
the bumped version as the prefix-free tag. The former standalone version-bump
workflow is no longer used. Existing tags, releases and signing policy entries
are not rewritten.
