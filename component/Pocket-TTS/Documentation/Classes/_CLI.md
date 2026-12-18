# _CLI (internal convention)

`cs._CLI.new(executableName : Text; target : Text)` is the reusable bundled
executable resolver. Hosts can technically access `cs.Pocket._CLI`; underscore
naming is not access control in 4D.

This resolves a standalone CLI for separate-process execution, not a native 4D
plug-in. A plug-in must be installed in the host; this resolver and component
packaging cannot privately load or deploy it, satisfy its installation requirement,
or turn it into a component-private backend.

`resolve() : Object` accepts only a lowercase CLI basename matching
`^[a-z][a-z0-9-]{0,62}$`. It never accepts a path, searches `PATH`, changes
permissions, downloads a file or invokes a shell. Resolution uses `/RESOURCES/bin`
only:

| Host and explicit target | Resolved file |
| --- | --- |
| macOS, empty or `macOS-universal` | `/RESOURCES/bin/macOS/<name>` |
| Windows, `Windows-x64` | `/RESOURCES/bin/Windows/<name>.exe` |
| Windows, `Windows-arm64` or `Windows-ARM64` | `/RESOURCES/bin/Windows/arm64/<name>.exe` |

On macOS any other target is rejected. On Windows the target is mandatory and no
architecture is inferred from processor names. Other operating systems return
`unsupported_platform`. A missing bundled file returns `missing_executable`; a
missing executable is not discovered through any fallback. The returned file is
constructed from the resolved virtual path using `File(file.platformPath;
fk platform path)`.

`execute(arguments : Collection; options : Object) : Object` resolves the file and
delegates to `_Process`; it returns the raw process envelope. `launch(arguments;
options)` does the same without waiting and returns an object containing the
`4D.SystemWorker` in `worker`. A missing `arguments` collection is rejected, but
empty collections are allowed. `options` is optional. See [`_Process`](_Process.md)
and [`TTS`](TTS.md) for the feature-level result shape and error envelope.

For Pocket TTS the component uses target `macOS-universal` by default on macOS and
requires an explicit Windows target. The Windows ARM64 artifact is a separate
`Windows/arm64` resource, not an emulated x64 launch. The target is selected by the
host, not by the library.

The read-only `compiled` Boolean evaluates `Is compiled mode` inside the component.
The source/compiled host fixtures use it to reject an interpreted fallback. Release
packaging and host tests remain authoritative for compiled-mode evidence.
