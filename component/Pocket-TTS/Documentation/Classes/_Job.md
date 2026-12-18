# _Job

`cs._Job` is the handle returned by the asynchronous Pocket TTS methods
`speakToFile` and `speakAndRecord`, and by `speak` unless `wait` is true. It reads
the native process's status file; it never parses audio or treats stdout as the
job result.

| Member | Meaning |
| --- | --- |
| `id` | The request/job id shown to the CLI. |
| `mode` | `"device"`, `"file"` or `"both"`. |
| `ok` | Initially true; a failed synchronous validation sets it false. |
| `error` | The validation error for a failed start, otherwise `Null`. |
| `status()` | Reads the latest status object; while the status file is absent it returns a queued object. |
| `isFinished()` | True when the status object's `finished` is true. |
| `result()` | Returns the result envelope; not finished, completed, cancelled or failed are distinguished. |
| `wait(timeout)` | Polls or waits up to the specified seconds; the default is the component timeout. |
| `cancel()` / `stop()` | Creates an empty `cancel-<id>` marker in the worker's control folder. |
| `value` | A start-time record containing `job_id` and `mode`. |

The status file is read as UTF-8 JSON with `_CaptureError`; malformed, unreadable
or non-object content is treated as no status and a fresh read is attempted. The
status file contains the CLI's job state (`protocol`, `job_id`, `state`, `stage`,
`finished`, and a completed `result` or failure `error`).

`wait` uses `DELAY PROCESS` and a finite deadline. A timed-out wait returns
`{ok:false,value:Null,error:{code:"timeout",...}}` but leaves the job alive; it can
be waited on again or cancelled. This is a component-side wait deadline, separate
from the CLI's synthesis failure. A process that exits before writing a finished
status produces a `process_terminated` result with the worker's exit code and
stderr when available.

For a completed job, `result()` copies the CLI result, adds `job_id`, and, when the
CLI returned `output_file`, adds a host-only `value.file` File object. This File
object is not part of the CLI JSON and must be reduced to a native path before
compact JSON serialization. Cancelled jobs return `{ok:false,error:{code:"cancelled",
...}}`; failed jobs preserve the CLI error object and add an `internal_error` only
if the CLI failed without one.

A job returned by an invalid start does not run a process and does not create a
status file. Its status is a synthetic failed object with `finished:true`, so
`wait()` returns the validation envelope immediately. Calling `cancel()` on it is
safe and reports the finished state. `cs._Job` is internal infrastructure; host
code normally uses the envelopes returned by `cs.Pocket.TTS` and checks job
lifecycle through the handle's methods.

The job's progress file lives under `<stateFolder>/server/jobs/<id>.json` for the
persistent backend or `<stateFolder>/oneshot/jobs/<id>.json` for the one-shot
backend. Cancellation markers are `control/cancel-<id>` in the corresponding
folder. The component's `terminate()` can stop the worker; a job handle then
reports `process_terminated` unless its final status was already written.
