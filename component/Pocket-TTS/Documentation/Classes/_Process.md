# _Process (internal convention)

This adapter launches a standalone executable through `4D.SystemWorker`; it is not
a native 4D plug-in loader. Features requiring native 4D SDK integration belong to
the separate host-installed plug-in architecture, not a private component backend.

`cs._Process.new().execute(file : 4D.File; arguments : Collection; options : Object)
: Object` is the generic synchronous process adapter. It accepts an executable
`4D.File`, a Collection of arguments, and optional options. Arguments must be Text,
File or Folder; File/Folder values are expanded to physical POSIX paths on macOS or
platform paths on Windows. Plain Objects are rejected before object-instance checks,
as are numeric, Boolean, Null, date/time and Collection values. These return
`invalid_argument` rather than raising a 4D object-type error or launching a process.

NUL is rejected before launch. The check is a strict character search using
`Position(Char(0); $argument; *)>0`; ordinary Unicode, spaces, quotes and
backslashes are data. A missing executable File and a missing arguments Collection
return the same `invalid_argument` envelope. Empty argument collections are allowed.

`quote(argument : Text) : Text` always quotes one argument. macOS double quotes
escape backslashes and quotes; Windows follows the CRT backslash-before-quote and
trailing-backslash rules. This is 4D command-line parsing, not a shell. The
executable is a physical File path as required by SystemWorker. Real 4D native
round-trip tests are necessary on each platform; shell tests cannot prove this
quoting.

Options are `dataType:"text"`, `encoding:"UTF-8"`, `hideWindow:true`,
`timeout:30` and `currentDirectory:file.parent`. A positive timeout becomes the
SystemWorker timeout; zero or no timeout means no process timeout. `execute` closes
stdin immediately and waits, then reads `.response` (stdout), `.responseError`
(stderr), `.exitCode` and `.errors` separately. `launch` leaves stdin open unless
`options.closeInput` is true, returns `{ok:true,worker:<4D.SystemWorker>}`, and is
used for the persistent worker protocol.

Nonempty stderr does not turn a zero exit code into failure. Missing or undefined
exitCode is abnormal termination, not zero. Success results have `ok:true` plus
`stdout`, `stderr` and `exitCode`; failure results add `error` and keep any streams
or exit code that exist. Prelaunch failures have no invented exit code. The adapter
does not parse feature JSON; that belongs to the feature class.

Creation and launch errors are captured narrowly with `_CaptureError` and restore
`Method called on error(ek local)` immediately afterward. Diagnostic `Last errors`
are returned, not swallowed. There is no shared async queue, PID map or permanent
global handler. Character-oriented commands use text mode; binary protocols require
a deliberately separate Blob mode rather than corrupting UTF-8 text.
