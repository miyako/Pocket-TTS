property executableName : Text
property target : Text

Class constructor($executableName : Text; $target : Text)
	This.executableName:=$executableName
	This.target:=$target

Function get compiled()->$compiled : Boolean
	$compiled:=Is compiled mode

// Resolve the bundled executable. Architecture is selected explicitly by the host
// through target; it is never inferred from freeform processor names.
Function resolve()->$result : Object
	var $platform; $name : Text
	var $file : 4D.File
	If (Not(Match regex("^[a-z][a-z0-9-]{0,62}$"; This.executableName)))
		return New object("ok"; False; "error"; New object("code"; "invalid_argument"; "message"; "Executable name must be a CLI basename, not a path"))
	End if
	$name:=This.executableName
	Case of
		: (Is macOS)
			If ((This.target#"") & (This.target#"macOS-universal"))
				return New object("ok"; False; "error"; New object("code"; "unsupported_architecture"; "message"; "macOS requires macOS-universal"))
			End if
			$platform:="macOS"
			$file:=Folder("/RESOURCES").folder("bin").folder("macOS").file($name)
		: (Is Windows)
			Case of
				: (This.target="Windows-x64")
					$file:=Folder("/RESOURCES").folder("bin").folder("Windows").file($name+".exe")
				: ((This.target="Windows-arm64") | (This.target="Windows-ARM64"))
					$file:=Folder("/RESOURCES").folder("bin").folder("Windows").folder("arm64").file($name+".exe")
				Else
					return New object("ok"; False; "error"; New object("code"; "unsupported_architecture"; "message"; "An explicit Windows-x64 or Windows-arm64 target is required"))
			End case
		Else
			return New object("ok"; False; "error"; New object("code"; "unsupported_platform"; "message"; "Only macOS and Windows are supported"))
	End case
	If (Not($file.exists))
		return New object("ok"; False; "error"; New object("code"; "missing_executable"; "message"; $file.path))
	End if
	$result:=New object("ok"; True; "file"; File($file.platformPath; fk platform path))

Function execute($arguments : Collection; $options : Object)->$result : Object
	var $resolved : Object
	If ($arguments=Null)
		return New object("ok"; False; "error"; New object("code"; "invalid_argument"; "message"; "Arguments collection is required"))
	End if
	$resolved:=This.resolve()
	If (Not($resolved.ok))
		return $resolved
	End if
	$result:=cs._Process.new().execute($resolved.file; $arguments; $options)

Function launch($arguments : Collection; $options : Object)->$result : Object
	var $resolved : Object
	If ($arguments=Null)
		return New object("ok"; False; "error"; New object("code"; "invalid_argument"; "message"; "Arguments collection is required"))
	End if
	$resolved:=This.resolve()
	If (Not($resolved.ok))
		return $resolved
	End if
	$result:=cs._Process.new().launch($resolved.file; $arguments; $options)
