// Local text-to-speech with Kyutai Pocket TTS. Hosts use cs.Pocket.TTS.
// All inference, audio output and WAV writing happen in the bundled pocket-tts-cli process.
property _cli : cs._CLI
property settings : Object
property configurationError : Object
property _server : 4D.SystemWorker
property _serverKey : Text
property _jobs : Collection

Class constructor($options : Variant)
	var $applied : Object
	This.settings:=New object(\
		"backend"; "server"; \
		"model"; "english"; \
		"language"; ""; \
		"quantization"; "f32"; \
		"voice"; "alba"; \
		"rate"; 1; \
		"sampling"; New object; \
		"allowVoiceCloning"; False; \
		"threads"; 0; \
		"device"; "default"; \
		"cacheFolder"; This._defaultCacheFolder(); \
		"stateFolder"; This._defaultStateFolder(); \
		"offline"; False; \
		"timeout"; 300; \
		"target"; "")
	If (Is macOS)
		This.settings.target:="macOS-universal"
	End if
	This.configurationError:=Null
	This._server:=Null
	This._serverKey:=""
	This._jobs:=New collection
	Case of
		: (Value type($options)=Is text)
			This.settings.target:=$options
		: (Value type($options)=Is object)
			$applied:=This.configure($options)
			If (Not($applied.ok))
				This.configurationError:=$applied.error
			End if
	End case
	This._cli:=cs._CLI.new("pocket-tts-cli"; This.settings.target)

	// MARK: - Results

Function _ok($value : Variant)->$result : Object
	$result:=New object("ok"; True; "value"; $value; "error"; Null)

Function _fail($code : Text; $message : Text; $details : Object)->$result : Object
	If ($details=Null)
		$details:=New object
	End if
	$result:=New object("ok"; False; "value"; Null; "error"; New object("code"; $code; "message"; $message; "details"; $details))

Function _invalid($field : Text; $value : Variant; $message : Text)->$result : Object
	$result:=This._fail("invalid_argument"; $message; New object("field"; $field; "value"; $value))

	// MARK: - Defaults and paths

Function _defaultCacheFolder()->$folder : 4D.Folder
	$folder:=Folder(fk user preferences folder).folder("PocketTTS")

// One state folder per host structure, so a fresh instance finds the worker it must stop.
Function _defaultStateFolder()->$folder : 4D.Folder
	var $key : Text
	$key:=Substring(Generate digest(Structure file(*); SHA1 digest); 1; 16)
	$folder:=Folder(Temporary folder; fk platform path).folder("PocketTTS").folder($key)

Function _native($item : Object)->$path : Text
	If (Is Windows)
		$path:=$item.platformPath
	Else
		If (OB Instance of($item; 4D.Folder))
			$path:=Folder($item.platformPath; fk platform path).path
		Else
			$path:=File($item.platformPath; fk platform path).path
		End if
	End if

Function _isFolder($value : Variant)->$is : Boolean
	$is:=False
	If (Value type($value)=Is object)
		$is:=OB Instance of($value; 4D.Folder)
	End if

Function _isFile($value : Variant)->$is : Boolean
	$is:=False
	If (Value type($value)=Is object)
		$is:=OB Instance of($value; 4D.File)
	End if

	// MARK: - Configuration

// Apply any subset of the settings; validates every value before changing anything.
Function configure($options : Object)->$result : Object
	var $key : Text
	var $check : Object
	var $value : Variant
	If ($options=Null)
		return This._invalid("options"; Null; "options must be an object")
	End if
	For each ($key; $options)
		$check:=This._validate($key; $options[$key])
		If (Not($check.ok))
			return $check
		End if
	End for each
	For each ($key; $options)
		$value:=$options[$key]
		// The CLI advertises f32 for v0.1.0; "none" is accepted as its canonical alias.
		// Evaluate the key before comparing a Variant value. 4D does not
		// reliably short-circuit mixed-type comparisons.
		If ($key="quantization")
			If ($value="none")
				$value:="f32"
			End if
		End if
		If ($key="sampling")
			If (Value type($value)=Is object)
				$value:=OB Copy($value)
			End if
		End if
		This.settings[$key]:=$value
	End for each
	If ($options.target#Null)
		This._cli:=cs._CLI.new("pocket-tts-cli"; This.settings.target)
	End if
	$result:=This._ok(This._settingsSnapshot())

Function _settingsSnapshot()->$snapshot : Object
	$snapshot:=OB Copy(This.settings)
	$snapshot.cacheFolder:=This._native(This.settings.cacheFolder)
	$snapshot.stateFolder:=This._native(This.settings.stateFolder)

Function _validate($key : Text; $value : Variant)->$result : Object
	var $type : Integer
	$type:=Value type($value)
	$result:=This._ok(Null)
	Case of
		: ($key="backend")
			If ($type#Is text)
				return This._invalid($key; $value; "backend must be \"server\" or \"cli\"")
			End if
			If (($value#"server") & ($value#"cli"))
				return This._invalid($key; $value; "backend must be \"server\" or \"cli\"")
			End if
		: ($key="model")
			If ($type#Is text)
				return This._invalid($key; $value; "model must be text")
			End if
			If ($value="")
				return This._invalid($key; $value; "model must not be empty")
			End if
			If (Position(Char(0); $value; *)>0)
				return This._invalid($key; "<contains NUL>"; $key+" must not contain NUL")
			End if
		: (($key="voice") | ($key="device") | ($key="target"))
			If ($type#Is text)
				return This._invalid($key; $value; $key+" must be text")
			End if
			If (Position(Char(0); $value; *)>0)
				return This._invalid($key; "<contains NUL>"; $key+" must not contain NUL")
			End if
		: ($key="language")
			If ($type#Is text)
				return This._invalid($key; $value; "language must be text")
			End if
			If ($value#"")
				If (New collection("en"; "fr"; "de"; "es"; "it"; "pt"; "nl").indexOf($value)<0)
					return This._invalid($key; $value; "language must be empty or one of en, fr, de, es, it, pt, nl")
				End if
			End if
		: ($key="quantization")
			If ($type#Is text)
				return This._invalid($key; $value; "quantization must be \"f32\" (or the alias \"none\")")
			End if
			If (($value#"f32") & ($value#"none"))
				If (($value#"q8") | ($value#"int8"))
					return This._fail("unsupported_option"; "quantization \""+$value+"\" is not supported by this runtime"; New object("field"; "quantization"; "value"; $value))
				End if
				return This._invalid($key; $value; "quantization must be \"f32\" (or the alias \"none\")")
			End if
		: ($key="rate")
			If (($type#Is real) & ($type#Is longint))
				return This._invalid($key; $value; "rate must be the number 1.0")
			End if
			If ($value#1.0)
				return This._fail("unsupported_option"; "Only rate 1.0 is supported; speaking speed and pitch are not changed"; New object("field"; "rate"; "value"; $value))
			End if
		: (($key="threads") | ($key="timeout"))
			If (($type#Is real) & ($type#Is longint))
				return This._invalid($key; $value; $key+" must be a non-negative integer")
			End if
			If (($value<0) | ($value#Int($value)))
				return This._invalid($key; $value; $key+" must be a non-negative integer")
			End if
			If (($key="timeout") & ($value=0))
				return This._invalid($key; $value; "timeout must be positive")
			End if
		: (($key="offline") | ($key="allowVoiceCloning"))
			If ($type#Is boolean)
				return This._invalid($key; $value; $key+" must be a boolean")
			End if
		: ($key="sampling")
			$result:=This._validateSampling($value)
			If (Not($result.ok))
				return $result
			End if
		: (($key="cacheFolder") | ($key="stateFolder"))
			If (Not(This._isFolder($value)))
				return This._invalid($key; String($value); $key+" must be a 4D.Folder")
			End if
		Else
			return This._invalid($key; $value; "unknown setting")
	End case

Function _validateSampling($sampling : Variant)->$result : Object
	var $key : Text
	var $value : Variant
	var $type : Integer
	If (Value type($sampling)#Is object)
		return This._invalid("sampling"; $sampling; "sampling must be an object")
	End if
	For each ($key; $sampling)
		If (New collection("temperature"; "steps"; "noise_clamp"; "eos_threshold"; "frames_after_eos"; "seed").indexOf($key)<0)
			return This._invalid("sampling."+$key; $sampling[$key]; "unknown sampling option")
		End if
		$value:=$sampling[$key]
		If ($value#Null)
			$type:=Value type($value)
			If (($type#Is real) & ($type#Is longint))
				return This._invalid("sampling."+$key; $value; "sampling."+$key+" must be a number or null")
			End if
			If (($key="steps") | ($key="seed") | ($key="frames_after_eos"))
				If ($value#Int($value))
					return This._invalid("sampling."+$key; $value; "sampling."+$key+" must be an integer or null")
				End if
				If ($value<0)
					return This._invalid("sampling."+$key; $value; "sampling."+$key+" must be non-negative or null")
				End if
				If (($key="steps") & ($value<1))
					return This._invalid("sampling.steps"; $value; "sampling.steps must be at least 1")
				End if
			End if
			If (($key="temperature") & ($value<0))
				return This._invalid("sampling.temperature"; $value; "sampling.temperature must be non-negative")
			End if
			If (($key="noise_clamp") & ($value<0))
				return This._invalid("sampling.noise_clamp"; $value; "sampling.noise_clamp must be non-negative")
			End if
		End if
	End for each
	$result:=This._ok(Null)

Function _set($key : Text; $value : Variant)->$result : Object
	var $options : Object
	$options:=New object
	$options[$key]:=$value
	$result:=This.configure($options)

Function setModel($model : Text)->$result : Object
	$result:=This._set("model"; $model)

Function setLanguage($language : Text)->$result : Object
	$result:=This._set("language"; $language)

Function setVoice($voice : Text)->$result : Object
	$result:=This._set("voice"; $voice)

Function setRate($rate : Real)->$result : Object
	$result:=This._set("rate"; $rate)

Function setQuantization($value : Text)->$result : Object
	$result:=This._set("quantization"; $value)

Function setThreads($count : Integer)->$result : Object
	$result:=This._set("threads"; $count)

Function setDevice($deviceID : Text)->$result : Object
	$result:=This._set("device"; $deviceID)

Function setCacheFolder($folder : 4D.Folder)->$result : Object
	$result:=This._set("cacheFolder"; $folder)

Function setStateFolder($folder : 4D.Folder)->$result : Object
	$result:=This._set("stateFolder"; $folder)

Function setOffline($offline : Boolean)->$result : Object
	$result:=This._set("offline"; $offline)

Function setBackend($backend : Text)->$result : Object
	$result:=This._set("backend"; $backend)

Function setSampling($sampling : Object)->$result : Object
	$result:=This._set("sampling"; $sampling)

Function setAllowVoiceCloning($allow : Boolean)->$result : Object
	$result:=This._set("allowVoiceCloning"; $allow)

Function setTimeout($timeout : Integer)->$result : Object
	$result:=This._set("timeout"; $timeout)

// Update one sampling field, preserving every other caller-provided (including null) field.
Function _setSamplingKey($key : Text; $value : Variant)->$result : Object
	var $next : Object
	$next:=OB Copy(This.settings.sampling)
	If (Value type($next)#Is object)
		$next:=New object
	End if
	$next[$key]:=$value
	$result:=This._set("sampling"; $next)

Function setTemperature($temperature : Variant)->$result : Object
	$result:=This._setSamplingKey("temperature"; $temperature)

Function setSamplerDecodeSteps($steps : Variant)->$result : Object
	$result:=This._setSamplingKey("steps"; $steps)

Function setEosThreshold($threshold : Variant)->$result : Object
	$result:=This._setSamplingKey("eos_threshold"; $threshold)

Function setNoiseClamp($clamp : Variant)->$result : Object
	$result:=This._setSamplingKey("noise_clamp"; $clamp)

Function setFramesAfterEos($frames : Variant)->$result : Object
	$result:=This._setSamplingKey("frames_after_eos"; $frames)

Function setSeed($seed : Variant)->$result : Object
	$result:=This._setSamplingKey("seed"; $seed)

	// MARK: - One-shot commands

// Process-wide options, as arguments placed before the command.
Function _globalArguments()->$arguments : Collection
	$arguments:=New collection("--cache-dir"; This.settings.cacheFolder)
	If (This.settings.offline)
		$arguments.push("--offline")
	End if
	If (This.settings.threads>0)
		$arguments.push("--threads"; String(This.settings.threads))
	End if

Function _run($arguments : Collection; $timeout : Real)->$result : Object
	var $raw : Object
	If (This.configurationError#Null)
		return New object("ok"; False; "value"; Null; "error"; This.configurationError)
	End if
	If (Not(This.settings.cacheFolder.exists))
		This.settings.cacheFolder.create()
	End if
	If ($timeout<=0)
		$timeout:=This.settings.timeout
	End if
	$raw:=This._cli.execute($arguments; New object("timeout"; $timeout))
	$result:=This._parse($raw)

// Decode one single-object CLI response (stdout on success, stderr on failure) into the
// result envelope, keeping the raw streams and exit status for diagnostics.
Function _errorCode($result : Variant)->$code : Text
	$code:=""
	If (Value type($result)=Is object)
		If (Value type($result.error)=Is object)
			If (Value type($result.error.code)=Is text)
				$code:=$result.error.code
			End if
		End if
	End if

Function _parse($raw : Object)->$result : Object
	var $payload : Variant
	var $previous; $stream; $key : Text
	var $parseErrors : Collection
	var CLI_LastErrors : Collection
	$result:=New object("ok"; False; "value"; Null; "error"; Null)
	For each ($key; New collection("stdout"; "stderr"; "exitCode"))
		If (Value type($raw[$key])#Is undefined)
			$result[$key]:=$raw[$key]
		End if
	End for each
	If (Not($raw.ok))
		If ($raw.error=Null)
			$result.error:=New object("code"; "internal_error"; "message"; "Process failed without an error")
			return $result
		End if
		If ($raw.error.code#"cli_error")
			$result.error:=$raw.error
			return $result
		End if
		$stream:=String($raw.stderr)
	Else
		$stream:=String($raw.stdout)
	End if
	$previous:=Method called on error(ek local)
	CLI_LastErrors:=Null
	ON ERR CALL("_CaptureError"; ek local)
	$payload:=JSON Parse($stream)
	ON ERR CALL($previous; ek local)
	$parseErrors:=CLI_LastErrors
	CLI_LastErrors:=Null
	If (($parseErrors#Null) | (Value type($payload)#Is object))
		$result.error:=New object("code"; "invalid_protocol"; "message"; "CLI response must be a JSON object")
		return $result
	End if
	If ((Value type($payload.protocol)#Is real) & (Value type($payload.protocol)#Is longint))
		$result.error:=New object("code"; "invalid_protocol"; "message"; "Unsupported CLI protocol version")
		return $result
	End if
	If ($payload.protocol#1)
		$result.error:=New object("code"; "protocol_mismatch"; "message"; "Unsupported CLI protocol version")
		return $result
	End if
	If ($raw.ok)
		$result.ok:=True
		$result.value:=$payload
		return $result
	End if
	If (Value type($payload.error)=Is object)
		$result.error:=$payload.error
	Else
		$result.error:=$raw.error
	End if

Function version()->$result : Object
	$result:=This._run(New collection("version"); 30)

Function listDevices()->$result : Object
	$result:=This._run(New collection("devices"); 30)

Function listModels()->$result : Object
	$result:=This._run(This._globalArguments().push("models"); 30)

Function doctor()->$result : Object
	var $arguments : Collection
	$arguments:=This._globalArguments().push("doctor")
	If (This.settings.model#"")
		$arguments.push("--model"; This.settings.model)
	End if
	$result:=This._run($arguments; 60)

Function listVoices($options : Object)->$result : Object
	var $arguments : Collection
	var $settings : Object
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return $settings
	End if
	$arguments:=This._globalArguments().push("voices")
	If ($settings.value.model#"")
		$arguments.push("--model"; $settings.value.model)
	End if
	If ($settings.value.language#"")
		$arguments.push("--language"; $settings.value.language)
	End if
	If ((Count parameters>=1) & ($options#Null))
		If (Value type($options.catalogOnly)=Is boolean)
			If ($options.catalogOnly)
				$arguments.push("--catalog-only")
			End if
		End if
	End if
	$result:=This._run($arguments; 0)

Function downloadModel($model : Text; $options : Object)->$result : Object
	var $arguments : Collection
	var $settings : Object
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return $settings
	End if
	$arguments:=This._globalArguments().push("download-model"; "--quantization"; $settings.value.quantization)
	If ((Count parameters>=1) & (Value type($model)=Is text))
		If ($model#"")
			$arguments.push("--model"; $model)
		End if
	End if
	$result:=This._run($arguments; 0)

// True when the model's assets are in the cache folder (no network access). The
// models command's per-entry "cached" boolean is the CLI's authoritative answer.
Function isModelCached($model : Text)->$result : Object
	var $listed; $entry : Object
	var $target : Text
	var $models : Variant
	$listed:=This.listModels()
	If (Not($listed.ok))
		return $listed
	End if
	If (Value type($listed.value)#Is object)
		return This._fail("invalid_protocol"; "models response must be an object"; New object("field"; "value"; "value"; $listed.value))
	End if
	$target:=This.settings.model
	If ((Count parameters>=1) & (Value type($model)=Is text) & ($model#""))
		$target:=$model
	End if
	If (($target="") & (Value type($listed.value.default_model)=Is text))
		$target:=$listed.value.default_model
	End if
	$models:=$listed.value.models
	If (Value type($models)#Is collection)
		return This._fail("invalid_protocol"; "models response must contain a models array"; New object("field"; "value.models"))
	End if
	For each ($entry; $models)
		If (Value type($entry)=Is object)
			If ((Value type($entry.id)=Is text) & ($entry.id=$target))
				If (Value type($entry.cached)=Is boolean)
					return This._ok($entry.cached)
				End if
				return This._fail("invalid_protocol"; "A models entry must report cached as a boolean"; New object("field"; "value.models"; "model"; $target))
			End if
		End if
	End for each
	$result:=This._ok(False)

// Export a voice state to a .safetensors file. A non-builtin audio source is
// explicitly opted into by the act of calling exportVoice (and may additionally be
// audited with allowVoiceCloning); no separate consent flag is required for export.
Function exportVoice($voice : Variant; $file : 4D.File; $options : Object)->$result : Object
	var $callOptions; $settings : Object
	var $arguments : Collection
	var $source : Text
	var $limit : Real
	$callOptions:=This._validateCallOptions($options)
	If (Not($callOptions.ok))
		return $callOptions
	End if
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return $settings
	End if
	If ($file=Null)
		return This._invalid("file"; Null; "an output 4D.File is required")
	End if
	If (Not(This._isFile($file)))
		return This._invalid("file"; String($file); "file must be a 4D.File")
	End if
	$source:=""
	If ($voice#Null)
		If (Value type($voice)=Is text)
			$source:=$voice
		Else
			If (This._isFile($voice))
				If (Not($voice.exists))
					return This._invalid("voice"; This._native($voice); "voice file does not exist")
				End if
				$source:=This._native($voice)
			Else
				return This._invalid("voice"; $voice; "voice must be a name, reference, or 4D.File")
			End if
		End if
	End if
	If ($source="")
		$source:=$settings.value.voice
	End if
	If ($source="")
		return This._invalid("voice"; ""; "voice must not be empty")
	End if
	If (Position(Char(0); $source; *)>0)
		return This._invalid("voice"; "<contains NUL>"; "voice must not contain NUL")
	End if
	If (Position(Char(0); This._native($file); *)>0)
		return This._invalid("file"; "<contains NUL>"; "file path must not contain NUL")
	End if
	$arguments:=This._globalArguments().push("export-voice"; "--voice"; $source; "--out"; $file; "--model"; $settings.value.model; "--quantization"; $settings.value.quantization)
	If ($settings.value.language#"")
		$arguments.push("--language"; $settings.value.language)
	End if
	If ($options#Null)
		If (Value type($options.overwrite)=Is boolean)
			If ($options.overwrite)
				$arguments.push("--overwrite")
			End if
		End if
		If (Value type($options.createFolders)=Is boolean)
			If ($options.createFolders)
				$arguments.push("--create-folders")
			End if
		Else
			If (Value type($options.create_folders)=Is boolean)
				If ($options.create_folders)
					$arguments.push("--create-folders")
				End if
			End if
		End if
	End if
	If ($settings.value.allowVoiceCloning)
		$arguments.push("--allow-clone")
	End if
	$limit:=This.settings.timeout
	If ($options#Null)
		If ((Value type($options.timeout)=Is real) | (Value type($options.timeout)=Is longint))
			$limit:=$options.timeout
		End if
	End if
	$result:=This._run($arguments; $limit)

// The CLI has no per-model cache eviction command. After the worker has stopped,
// remove the remote asset cache roots (keeping the configured cache root itself).
// The model argument is accepted for API compatibility; this clears every model.
Function clearModelCache($model : Text)->$result : Object
	var $stopped : Object
	var $root; $folder : 4D.Folder
	var $name : Text
	$stopped:=This.terminate()
	If (Not($stopped.ok))
		return $stopped
	End if
	$root:=This.settings.cacheFolder
	For each ($name; New collection("huggingface"; "http"))
		$folder:=$root.folder($name)
		If ($folder.exists)
			$folder.delete(Delete with contents)
		End if
	End for each
	$result:=This._ok(New object("cleared"; "all"; "cacheFolder"; This._native($root)))

	// MARK: - Jobs

// Settings for one call: instance settings overridden by $options.
Function _merge($options : Object)->$result : Object
	var $merged : Object
	var $key : Text
	var $check : Object
	$merged:=OB Copy(This.settings)
	$merged.cacheFolder:=This.settings.cacheFolder
	$merged.stateFolder:=This.settings.stateFolder
	If ($options#Null)
		For each ($key; New collection("model"; "language"; "quantization"; "voice"; "rate"; "device"; "sampling"; "allowVoiceCloning"))
			If ($options[$key]#Null)
				$check:=This._validate($key; $options[$key])
				If (Not($check.ok))
					return $check
				End if
				If ($key="quantization")
					If ($options[$key]="none")
						$merged[$key]:="f32"
					Else
						$merged[$key]:=$options[$key]
					End if
				Else
					$merged[$key]:=$options[$key]
				End if
			End if
		End for each
	End if
	$result:=This._ok($merged)

// Reject unknown and malformed per-call options before any process is launched.
Function _validateCallOptions($options : Variant)->$result : Object
	var $key : Text
	var $value : Variant
	var $type : Integer
	var $check : Object
	var $prefix : Object
	If ($options=Null)
		return This._ok(Null)
	End if
	If (Value type($options)#Is object)
		return This._invalid("options"; $options; "options must be an object")
	End if
	For each ($key; $options)
		$value:=$options[$key]
		$type:=Value type($value)
		If (New collection("model"; "language"; "quantization"; "voice"; "rate"; "device"; "sampling"; "allowVoiceCloning"; "output"; "file"; "overwrite"; "createFolders"; "create_folders"; "partialFilePolicy"; "partial_file_policy"; "timeout"; "wait"; "catalogOnly"; "temperature"; "steps"; "noise_clamp"; "eos_threshold"; "frames_after_eos"; "seed").indexOf($key)<0)
			return This._invalid("options."+$key; $value; "unknown option")
		End if
		Case of
			: (New collection("model"; "language"; "quantization"; "voice"; "rate"; "device"; "sampling"; "allowVoiceCloning").indexOf($key)>=0)
				$check:=This._validate($key; $value)
				If (Not($check.ok))
					return $check
				End if
			: ($key="output")
				If ($type#Is text)
					return This._invalid("options.output"; $value; "options.output must be \"file\", \"device\", or \"both\"")
				End if
				If (New collection("file"; "device"; "both").indexOf($value)<0)
					return This._invalid("options.output"; $value; "options.output must be \"file\", \"device\", or \"both\"")
				End if
			: ($key="file")
				If ($value#Null)
					If (Not(This._isFile($value)))
						return This._invalid("options.file"; $value; "options.file must be a 4D.File")
					End if
				End if
			: (New collection("overwrite"; "createFolders"; "create_folders"; "wait"; "catalogOnly").indexOf($key)>=0)
				If ($type#Is boolean)
					return This._invalid("options."+$key; $value; "options."+$key+" must be a boolean")
				End if
			: (($key="partialFilePolicy") | ($key="partial_file_policy"))
				If ($type#Is text)
					return This._invalid("options."+$key; $value; "options."+$key+" must be \"delete\" or \"keep\"")
				End if
				If (New collection("delete"; "keep").indexOf($value)<0)
					return This._invalid("options."+$key; $value; "options."+$key+" must be \"delete\" or \"keep\"")
				End if
			: ($key="timeout")
				If (($type#Is real) & ($type#Is longint))
					return This._invalid("options.timeout"; $value; "options.timeout must be a positive number")
				End if
				If ($value<=0)
					return This._invalid("options.timeout"; $value; "options.timeout must be a positive number")
				End if
			: (New collection("temperature"; "steps"; "noise_clamp"; "eos_threshold"; "frames_after_eos"; "seed").indexOf($key)>=0)
				$prefix:=New object
				$prefix[$key]:=$value
				$check:=This._validateSampling($prefix)
				If (Not($check.ok))
					return $check
				End if
		End case
	End for each
	$result:=This._ok(Null)

Function _failedJob($result : Object)->$job : cs._Job
	$job:=cs._Job.new(""; ""; Null; Null; Null; 0)
	$job.ok:=False
	$job.value:=Null
	$job.error:=$result.error
	$job._final:=New object("protocol"; 1; "job_id"; ""; "state"; "failed"; "stage"; "failed"; "finished"; True; "error"; $result.error)

Function _request($id : Text; $mode : Text; $text : Text; $file : 4D.File; $settings : Object; $options : Object; $worker : Boolean)->$request : Object
	var $output : Object
	var $sampling : Object
	var $key : Text
	var $device : Text
	$device:="default"
	If ($mode#"file")
		$device:=$settings.device
	End if
	$output:=New object("mode"; $mode; "device"; $device)
	If ($file#Null)
		$output.file:=This._native($file)
		$output.overwrite:=False
		$output.create_folders:=False
		$output.partial_file_policy:="delete"
		If ($options#Null)
			If (Value type($options.overwrite)=Is boolean)
				$output.overwrite:=$options.overwrite
			End if
			If (Value type($options.createFolders)=Is boolean)
				$output.create_folders:=$options.createFolders
			Else
				If (Value type($options.create_folders)=Is boolean)
					$output.create_folders:=$options.create_folders
				End if
			End if
			If (Value type($options.partialFilePolicy)=Is text)
				$output.partial_file_policy:=$options.partialFilePolicy
			Else
				If (Value type($options.partial_file_policy)=Is text)
					$output.partial_file_policy:=$options.partial_file_policy
				End if
			End if
		End if
	End if
	$sampling:=New object
	If (Value type($settings.sampling)=Is object)
		$sampling:=OB Copy($settings.sampling)
	End if
	If ($options#Null)
		For each ($key; New collection("temperature"; "steps"; "noise_clamp"; "eos_threshold"; "frames_after_eos"; "seed"))
			If (Value type($options[$key])#Is undefined)
				$sampling[$key]:=$options[$key]
			End if
		End for each
	End if
	$request:=New object("protocol"; 1; "request_id"; $id; "operation"; "synthesize"; "text"; $text; "model"; $settings.model; "allow_clone"; $settings.allowVoiceCloning; "quantization"; $settings.quantization; "sampling"; $sampling; "output"; $output; "offline"; $settings.offline)
	If ($worker)
		$request.job_id:=$id
	End if
	If ($settings.language#"")
		$request.language:=$settings.language
	End if
	If ($settings.voice#"")
		$request.voice:=$settings.voice
	End if

Function _check($text : Text; $mode : Text; $file : 4D.File)->$result : Object
	If (This.configurationError#Null)
		return New object("ok"; False; "value"; Null; "error"; This.configurationError)
	End if
	If (New collection("file"; "device"; "both").indexOf($mode)<0)
		return This._invalid("mode"; $mode; "mode must be \"file\", \"device\", or \"both\"")
	End if
	If (Value type($text)#Is text)
		return This._invalid("text"; $text; "text must be text")
	End if
	If (Position(Char(0); $text; *)>0)
		return This._invalid("text"; "<contains NUL>"; "text must not contain NUL")
	End if
	If (Length(Replace string(Replace string(Replace string(Replace string($text; " "; ""; *); Char(Tab); ""; *); Char(Carriage return); ""; *); Char(Line feed); ""; *))=0)
		return This._fail("empty_text"; "text is empty or whitespace only"; New object("field"; "text"))
	End if
	If ($mode#"device")
		If ($file=Null)
			return This._invalid("file"; Null; "a 4D.File is required in "+$mode+" mode")
		End if
		If (Not(This._isFile($file)))
			return This._invalid("file"; String($file); "file must be a 4D.File in "+$mode+" mode")
		End if
		If (Position(Char(0); This._native($file); *)>0)
			return This._invalid("file"; "<contains NUL>"; "file path must not contain NUL")
		End if
		If (Lowercase($file.extension)#".wav")
			return This._fail("unsupported_format"; "Pocket TTS writes 16-bit PCM WAV files only"; New object("field"; "file"; "value"; $file.fullName))
		End if
	End if
	$result:=This._ok(Null)

// Start a job; returns a cs._Job (with ok/value/error) immediately.
Function _start($text : Text; $mode : Text; $file : 4D.File; $options : Object)->$job : cs._Job
	var $checked; $settings; $request; $launched; $server; $callOptions : Object
	var $id : Text
	var $jobs; $control; $requests : 4D.Folder
	var $statusFile; $cancelFile; $requestFile : 4D.File
	var $arguments : Collection
	var $limit : Real
	$checked:=This._check($text; $mode; $file)
	If (Not($checked.ok))
		return This._failedJob($checked)
	End if
	$callOptions:=This._validateCallOptions($options)
	If (Not($callOptions.ok))
		return This._failedJob($callOptions)
	End if
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return This._failedJob($settings)
	End if
	$limit:=This.settings.timeout
	If ($options#Null)
		If ((Value type($options.timeout)=Is real) | (Value type($options.timeout)=Is longint))
			$limit:=$options.timeout
		End if
	End if
	$id:=Generate UUID
	$request:=This._request($id; $mode; $text; $file; $settings.value; $options; (This.settings.backend="server"))
	If (Not(This.settings.cacheFolder.exists))
		This.settings.cacheFolder.create()
	End if
	If (This.settings.backend="server")
		$server:=This._ensureServer()
		If (Not($server.ok))
			return This._failedJob($server)
		End if
		$jobs:=This.settings.stateFolder.folder("server").folder("jobs")
		$control:=This.settings.stateFolder.folder("server").folder("control")
		$statusFile:=$jobs.file($id+".json")
		$cancelFile:=$control.file("cancel-"+$id)
		This._server.postMessage(JSON Stringify($request)+"\n")
		$job:=cs._Job.new($id; $mode; $statusFile; $cancelFile; This._server; $limit)
	Else
		$jobs:=This.settings.stateFolder.folder("oneshot").folder("jobs")
		$control:=This.settings.stateFolder.folder("oneshot").folder("control")
		$requests:=This.settings.stateFolder.folder("oneshot").folder("requests")
		$jobs.create()
		$control.create()
		$requests.create()
		$statusFile:=$jobs.file($id+".json")
		$cancelFile:=$control.file("cancel-"+$id)
		$requestFile:=$requests.file($id+".json")
		$requestFile.setText(JSON Stringify($request); "UTF-8-no-bom")
		$arguments:=This._globalArguments().push("synthesize"; "--request"; $requestFile; "--status-file"; $statusFile; "--cancel-file"; $cancelFile)
		$launched:=This._cli.launch($arguments; New object("timeout"; $limit; "closeInput"; True))
		If (Not($launched.ok))
			return This._failedJob($launched)
		End if
		$job:=cs._Job.new($id; $mode; $statusFile; $cancelFile; $launched.worker; $limit)
	End if
	This._jobs.push($job)

Function speak($text : Text; $options : Object)->$job : Object
	$job:=This._start($text; "device"; Null; $options)
	If ($options#Null)
		If (Value type($options.wait)=Is boolean)
			If ($options.wait)
				$job:=$job.wait()
			End if
		End if
	End if

Function speakToFile($text : Text; $file : 4D.File; $options : Object)->$job : cs._Job
	$job:=This._start($text; "file"; $file; $options)

Function speakAndRecord($text : Text; $file : 4D.File; $options : Object)->$job : cs._Job
	$job:=This._start($text; "both"; $file; $options)

// Synchronous WAV synthesis: returns the result envelope.
Function synthesize($text : Text; $file : 4D.File; $options : Object)->$result : Object
	var $job : cs._Job
	var $timeout : Real
	$job:=This._start($text; "file"; $file; $options)
	$timeout:=This.settings.timeout
	If ($options#Null)
		If ((Value type($options.timeout)=Is real) | (Value type($options.timeout)=Is longint))
			$timeout:=$options.timeout
		End if
	End if
	$result:=$job.wait($timeout)

// Play an existing WAV through the CLI's file-playback path. The Rust executable owns
// decoding and device playback; this method only validates the host argument and options.
Function play($file : 4D.File; $options : Object)->$result : Object
	var $callOptions; $settings : Object
	var $arguments : Collection
	var $device; $key : Text
	var $timeout : Real
	If ($file=Null)
		return This._invalid("file"; Null; "file must be a 4D.File")
	End if
	If (Not(This._isFile($file)))
		return This._invalid("file"; String($file); "file must be a 4D.File")
	End if
	If (Position(Char(0); This._native($file); *)>0)
		return This._invalid("file"; "<contains NUL>"; "file path must not contain NUL")
	End if
	If (Not($file.exists))
		return This._invalid("file"; This._native($file); "file does not exist")
	End if
	If (Lowercase($file.extension)#".wav")
		return This._fail("unsupported_format"; "play() accepts WAV files only"; New object("field"; "file"; "value"; $file.fullName))
	End if
	$callOptions:=This._validateCallOptions($options)
	If (Not($callOptions.ok))
		return $callOptions
	End if
	If ($options#Null)
		For each ($key; $options)
			If (($key#"device") & ($key#"timeout"))
				return This._invalid("options."+$key; $options[$key]; "unknown play option")
			End if
		End for each
	End if
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return $settings
	End if
	$device:=String($settings.value.device)
	$arguments:=This._globalArguments().push("play"; "--file"; $file)
	If ($device#"")
		$arguments.push("--device"; $device)
	End if
	$timeout:=This.settings.timeout
	If ($options#Null)
		If ((Value type($options.timeout)=Is real) | (Value type($options.timeout)=Is longint))
			$timeout:=$options.timeout
		End if
	End if
	$result:=This._run($arguments; $timeout)

// Validate arguments with the CLI's dry-run path. The canonical request is built locally
// first, then the CLI parses it without loading model assets or synthesizing audio. An ok
// result means both the component and the CLI accepted the arguments. The dry-run still
// cannot prove that the model is cached or that text fits the runtime's context limit.
Function validate($text : Text; $options : Object)->$result : Object
	var $checked; $callOptions; $settings; $request; $run; $value : Object
	var $arguments : Collection
	var $mode : Text
	var $file; $requestFile : 4D.File
	var $folder : 4D.Folder
	$mode:="device"
	$file:=Null
	If ($options#Null)
		If (Value type($options.output)=Is text)
			$mode:=$options.output
		End if
		If (This._isFile($options.file))
			$file:=$options.file
		End if
	End if
	$checked:=This._check($text; $mode; $file)
	If (Not($checked.ok))
		return $checked
	End if
	$callOptions:=This._validateCallOptions($options)
	If (Not($callOptions.ok))
		return $callOptions
	End if
	$settings:=This._merge($options)
	If (Not($settings.ok))
		return $settings
	End if
	$request:=This._request("validate"; $mode; $text; $file; $settings.value; $options; False)
	If (Not(This.settings.stateFolder.exists))
		This.settings.stateFolder.create()
	End if
	$folder:=This.settings.stateFolder.folder("validation")
	$folder.create()
	$requestFile:=$folder.file("validate-"+Generate UUID+".json")
	$requestFile.setText(JSON Stringify($request); "UTF-8-no-bom")
	$arguments:=This._globalArguments().push("synthesize"; "--request"; $requestFile; "--dry-run")
	$run:=This._run($arguments; 30)
	If ($requestFile.exists)
		$requestFile.delete()
	End if
	If (Not($run.ok))
		return $run
	End if
	If (Value type($run.value.dry_run)#Is boolean)
		return This._fail("invalid_protocol"; "CLI dry-run response must include a boolean dry_run"; New object("field"; "dry_run"; "value"; $run.value.dry_run))
	End if
	If (Not($run.value.dry_run))
		return This._fail("invalid_protocol"; "CLI dry-run response must report dry_run true"; New object("field"; "dry_run"; "value"; $run.value.dry_run))
	End if
	$value:=$run.value
	$value.valid:=True
	$value.request:=$request
	$result:=This._ok($value)

Function getStatus($jobID : Text)->$result : Object
	var $job : cs._Job
	For each ($job; This._jobs)
		If ($job.id=$jobID)
			return This._ok($job.status())
		End if
	End for each
	$result:=This._invalid("jobID"; $jobID; "no job with this id was started by this instance")

Function stop($jobID : Text)->$result : Object
	var $job : cs._Job
	For each ($job; This._jobs)
		If ($job.id=$jobID)
			return $job.cancel()
		End if
	End for each
	$result:=This._invalid("jobID"; $jobID; "no job with this id was started by this instance")

Function stopAll()->$result : Object
	var $job : cs._Job
	var $stopped : Collection
	$stopped:=New collection
	For each ($job; This._jobs)
		If (Not($job.isFinished()))
			$job.cancel()
			$stopped.push($job.id)
		End if
	End for each
	$result:=This._ok(New object("cancelled"; $stopped))

	// MARK: - Persistent worker

Function _serverFolder()->$folder : 4D.Folder
	$folder:=This.settings.stateFolder.folder("server")

// Process-level settings: changing one restarts the worker.
Function _key()->$key : Text
	$key:=This._native(This.settings.cacheFolder)+"|"+String(This.settings.offline)+"|"+String(This.settings.threads)

Function _ensureServer()->$result : Object
	var $launched : Object
	var $arguments : Collection
	If (This._server#Null)
		If ((Not(This._server.terminated)) & (This._serverKey=This._key()))
			return This._ok(Null)
		End if
		This.terminate()
	End if
	This._serverFolder().create()
	$arguments:=This._globalArguments().push("serve"; "--state-dir"; This._serverFolder(); "--events"; "none")
	$launched:=This._cli.launch($arguments; New object("timeout"; 0))
	If (Not($launched.ok))
		return $launched
	End if
	This._server:=$launched.worker
	This._serverKey:=This._key()
	$result:=This._ok(Null)

// Stop jobs and the persistent worker. Safe to call repeatedly and from a fresh instance:
// without a handle it asks the worker of this state folder to stop through a control file.
Function terminate()->$result : Object
	var $control; $server : 4D.File
	var $start : Integer
	var $stopped : Boolean
	This.stopAll()
	$server:=This._serverFolder().file("server.json")
	$stopped:=True
	If (This._server#Null)
		If (Not(This._server.terminated))
			This._server.postMessage("{\"protocol\":1,\"operation\":\"shutdown\"}\n")
			This._server.closeInput()
			This._server.wait(10)
			If (Not(This._server.terminated))
				This._server.terminate()
				This._server.wait(5)
			End if
		End if
		$stopped:=This._server.terminated
		This._server:=Null
		This._serverKey:=""
	Else
		If ($server.exists)
			$control:=This._serverFolder().folder("control").file("shutdown")
			This._serverFolder().folder("control").create()
			$control.setText(""; "UTF-8-no-bom")
			$start:=Milliseconds
			While (($server.exists) & ((Milliseconds-$start)<10000))
				DELAY PROCESS(Current process; 6)
			End while
			$stopped:=Not($server.exists)
		End if
	End if
	If ($stopped)
		$result:=This._ok(New object("terminated"; True))
	Else
		$result:=This._fail("timeout"; "The worker did not stop in time"; New object("stateFolder"; This._native(This._serverFolder())))
	End if
