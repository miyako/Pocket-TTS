//%attributes = {"invisible":true}
var $ignored : Integer
var $parameter; $name; $target; $text; $cachePath : Text
var $request; $result; $report; $apiResults; $case; $job; $synthesis; $settings : Object
var $tool; $secondary; $fresh : cs.Pocket.TTS
var $requestFile; $statusFile; $renamedExecutable : 4D.File
var $stateFolder; $requestsFolder; $serverFolder; $cacheFolder : 4D.Folder
var $serverMarker; $jobStatus; $wav; $directWav; $directRequestFile; $directStatusFile; $directCancelFile; $badRequestFile; $exportFile; $secondaryWav : 4D.File
var $blob : Blob
var $offset : Integer
var $apiSettings; $validations; $rejectedArguments; $rejectedNul; $protocolTypes; $protocolScalars : Collection
var $invalid; $unknownField : Variant
var HOST_StatusFile : 4D.File
var HOST_Phase : Text
var HOST_PreviousHandler : Text
$ignored:=Get database parameter(User param value; $parameter)
If (Is Windows)
	$requestFile:=File($parameter; fk platform path)
Else
	$requestFile:=File($parameter; fk posix path)
End if
$request:=JSON Parse($requestFile.getText())
If (Is Windows)
	$statusFile:=File($request.status; fk platform path)
Else
	$statusFile:=File($request.status; fk posix path)
End if
$statusFile.setText("{\"success\":false,\"phase\":\"starting\"}")
HOST_StatusFile:=$statusFile
HOST_Phase:="constructor"
HOST_PreviousHandler:=Method called on error(ek local)
ON ERR CALL("Host_error"; ek local)

$target:="macOS-universal"
If (Is Windows)
	$target:="Windows-x64"
End if
$stateFolder:=$requestFile.parent.folder("pocket state")
$stateFolder.create()
$requestsFolder:=$requestFile.parent
$serverFolder:=$stateFolder.folder("server")
$serverMarker:=$serverFolder.file("server.json")
$cacheFolder:=Folder(fk user preferences folder).folder("PocketTTS")
$tool:=cs.Pocket.TTS.new(New object("target"; $target; "stateFolder"; $stateFolder; "timeout"; 90))

If (Is Windows)
	$cachePath:=$cacheFolder.platformPath
Else
	$cachePath:=$cacheFolder.path
End if
$report:=New object("success"; True; "finished"; False; "cases"; New collection)
$report.target:=$target
$report.compiled:=$tool._cli.compiled
$report.configurationOK:=($tool.configurationError=Null)
$report.defaults:=New object("backend"; $tool.settings.backend; "model"; $tool.settings.model; "language"; $tool.settings.language; "voice"; $tool.settings.voice; "quantization"; $tool.settings.quantization; "rate"; $tool.settings.rate; "device"; $tool.settings.device; "offline"; $tool.settings.offline)
If ($request.expectCompiled#$report.compiled)
	$report.success:=False
End if
If (Not($report.configurationOK))
	$report.success:=False
End if

HOST_Phase:="API settings"
$apiResults:=New object
$apiResults.setModel:=$tool.setModel("english")
$apiResults.setLanguage:=$tool.setLanguage("en")
$apiResults.setVoice:=$tool.setVoice("alba")
$apiResults.setRate:=$tool.setRate(1.0)
$apiResults.setQuantization:=$tool.setQuantization("none")
$apiResults.setThreads:=$tool.setThreads(0)
$apiResults.setDevice:=$tool.setDevice("default")
$apiResults.setCacheFolder:=$tool.setCacheFolder($cacheFolder)
$apiResults.setStateFolder:=$tool.setStateFolder($stateFolder)
$apiResults.setOffline:=$tool.setOffline(False)
$apiResults.setBackend:=$tool.setBackend("server")
$apiResults.setAllowVoiceCloning:=$tool.setAllowVoiceCloning(False)
$apiResults.setTimeout:=$tool.setTimeout(90)
$apiResults.setTemperature:=$tool.setTemperature(0.7)
$apiResults.setSamplerDecodeSteps:=$tool.setSamplerDecodeSteps(4)
$apiResults.setSeed:=$tool.setSeed(42)
$apiResults.setSampling:=$tool.setSampling(New object("temperature"; 0.7; "steps"; 4; "seed"; 42))
$report.apiSettings:=$apiResults
$report.apiSettingsOK:=True
For each ($name; $apiResults)
	$result:=$apiResults[$name]
	If (Not($result.ok))
		$report.apiSettingsOK:=False
		$report.success:=False
	End if
End for each
$report.settings:=$tool._settingsSnapshot()
$settings:=$tool.settings

HOST_Phase:="negative settings"
$report.negativeRate:=$tool.setRate(2)
$report.negativeQuantization:=$tool.setQuantization("q8")
$report.negativeLanguage:=$tool.setLanguage("xx")
$report.negativeBackend:=$tool.setBackend("shell")
$report.negativeSampling:=$tool.setSampling(New object("unknown"; 1))
If ($report.negativeRate.ok | ($tool._errorCode($report.negativeRate)#"unsupported_option"))
	$report.success:=False
End if
If ($report.negativeQuantization.ok | ($tool._errorCode($report.negativeQuantization)#"unsupported_option"))
	$report.success:=False
End if
If ($report.negativeLanguage.ok | ($tool._errorCode($report.negativeLanguage)#"invalid_argument"))
	$report.success:=False
End if
If ($report.negativeBackend.ok | ($tool._errorCode($report.negativeBackend)#"invalid_argument"))
	$report.success:=False
End if
If ($report.negativeSampling.ok | ($tool._errorCode($report.negativeSampling)#"invalid_argument"))
	$report.success:=False
End if
$report.settingsUnchanged:=(($tool.settings.rate=1) & ($tool.settings.quantization="f32") & ($tool.settings.language="en") & ($tool.settings.backend="server") & ($tool.settings.voice="alba"))
If (Not($report.settingsUnchanged))
	$report.success:=False
End if

HOST_Phase:="speakToFile"
$text:="Pocket TTS host smoke test."
$wav:=$requestsFolder.file("pocket speech.wav")
If ($wav.exists)
	$wav.delete()
End if
$report.serverMarkerBeforeStart:=$serverMarker.exists
$job:=$tool.speakToFile($text; $wav; New object("timeout"; 120; "overwrite"; True))
$synthesis:=$job.wait(120)
$report.synthesis:=$synthesis
$report.synthesisOK:=$synthesis.ok
$report.serverMarkerAfterStart:=$serverMarker.exists
If (Not($synthesis.ok))
	$report.success:=False
End if
If (Value type($synthesis.value)=Is object)
	If (Value type($synthesis.value.file)#Is undefined)
		OB REMOVE($synthesis.value; "file")
	End if
End if
$report.jobID:=$job.id
If ($job.id#"")
	$jobStatus:=$serverFolder.folder("jobs").file($job.id+".json")
	$report.statusFileExists:=$jobStatus.exists
	$report.getStatus:=$tool.getStatus($job.id)
	$report.stop:=$tool.stop($job.id)
	$result:=cs.Pocket._CLI.new("pocket-tts-cli"; $target).execute(New collection("--cache-dir"; $cacheFolder; "status"; "--state-dir"; $serverFolder; "--job-id"; $job.id))
	$report.workerStatusRaw:=$result
	$report.workerStatus:=$tool._parse($result)
	If (Not($report.getStatus.ok))
		$report.success:=False
	End if
	If (Not($report.workerStatus.ok))
		$report.success:=False
	End if
Else
	$report.statusFileExists:=False
	$report.getStatus:=Null
	$report.stop:=Null
	$report.workerStatusRaw:=Null
	$report.workerStatus:=Null
	$report.success:=False
End if
$report.stopAll:=$tool.stopAll()
$report.missingJobGet:=$tool.getStatus("missing-host-job")
$report.missingJobStop:=$tool.stop("missing-host-job")
If ($report.missingJobGet.ok | ($tool._errorCode($report.missingJobGet)#"invalid_argument"))
	$report.success:=False
End if
If ($report.missingJobStop.ok | ($tool._errorCode($report.missingJobStop)#"invalid_argument"))
	$report.success:=False
End if

$report.wavPath:=$wav.path
$report.wavExists:=$wav.exists
$report.wavSize:=0
$report.wavRiff:=False
$report.wavWave:=False
$report.wavValid:=False
If ($wav.exists)
	$blob:=$wav.getContent()
	$report.wavSize:=BLOB size($blob)
	$report.wavNonEmpty:=($report.wavSize>44)
	$offset:=0
	$report.wavRiff:=(BLOB to text($blob; UTF8 text without length; $offset; 4)="RIFF")
	$offset:=8
	$report.wavWave:=(BLOB to text($blob; UTF8 text without length; $offset; 4)="WAVE")
	$report.wavValid:=($report.wavNonEmpty & $report.wavRiff & $report.wavWave)
Else
	$report.wavNonEmpty:=False
End if
If (Not($report.wavValid))
	$report.success:=False
End if

If (Value type($synthesis.value)=Is object)
	$report.rateIsOne:=($synthesis.value.rate=1.0)
	$report.modeFile:=($synthesis.value.mode="file")
	$report.channelsOne:=($synthesis.value.channels=1)
	$report.encodingPcm:=($synthesis.value.encoding="pcm_s16le")
	$report.sampleRate24000:=($synthesis.value.sample_rate=24000)
	$report.samplesPositive:=($synthesis.value.samples>0)
	$report.durationPositive:=($synthesis.value.duration_ms>0)
	$report.synthesisMsNonnegative:=($synthesis.value.synthesis_ms>=0)
	$report.modelEnglish:=($synthesis.value.model="english")
	$report.languageEn:=($synthesis.value.language="en")
	$report.voiceAlba:=($synthesis.value.voice="alba")
	$report.quantizationF32:=($synthesis.value.quantization="f32")
	If (Value type($synthesis.value.output_file)=Is text)
		$report.outputFileMatches:=($synthesis.value.output_file=$wav.path)
	Else
		$report.outputFileMatches:=False
	End if
Else
	$report.rateIsOne:=False
	$report.modeFile:=False
	$report.channelsOne:=False
	$report.encodingPcm:=False
	$report.sampleRate24000:=False
	$report.samplesPositive:=False
	$report.durationPositive:=False
	$report.synthesisMsNonnegative:=False
	$report.modelEnglish:=False
	$report.languageEn:=False
	$report.voiceAlba:=False
	$report.quantizationF32:=False
	$report.outputFileMatches:=False
End if

HOST_Phase:="model cache"
$report.modelCached:=$tool.isModelCached("english")
If (Not($report.modelCached.ok) | ($report.modelCached.value#True))
	$report.success:=False
End if

HOST_Phase:="play existing WAV"
$report.play:=$tool.play($wav; New object("device"; "default"; "timeout"; 60))
$report.playOK:=$report.play.ok
If (Not($report.playOK))
	If ($tool._errorCode($report.play)="audio_device_error")
		$report.playOK:=True
	End if
	If ($tool._errorCode($report.play)="audio_device_not_found")
		$report.playOK:=True
	End if
End if
If (Not($report.playOK))
	$report.success:=False
End if
$report.playUnsupported:=(Not($report.play.ok) & ($tool._errorCode($report.play)="unsupported_option"))
$report.playMissing:=$tool.play($requestsFolder.file("missing.wav"); New object("timeout"; 30))
$report.playBadOption:=$tool.play($wav; New object("bogusOption"; True))
If ($report.playUnsupported | $report.playMissing.ok | ($tool._errorCode($report.playMissing)#"invalid_argument"))
	$report.success:=False
End if
If ($report.playBadOption.ok | ($tool._errorCode($report.playBadOption)#"invalid_argument"))
	$report.success:=False
End if

HOST_Phase:="validate dry run"
$report.validations:=New collection
For each ($name; New collection("world"; "two words"; "quote \" and \\ slash"; "line"+Char(10)+"break"; "日本語 café"; "$() ; & % !"; " leading and trailing "))
	$result:=$tool.validate($name; New object("output"; "device"))
	If ($result.ok)
		$report.validations.push(New object("text"; $name; "result"; $result; "match"; ($result.value.request.text=$name)))
	Else
		$report.validations.push(New object("text"; $name; "result"; $result; "match"; False))
	End if
	If (Not($result.ok))
		$report.success:=False
	Else
		If (Not($result.value.valid) | (Not($result.value.dry_run)))
			$report.success:=False
		End if
		If ($result.value.request.text#$name)
			$report.success:=False
		End if
	End if
End for each

HOST_Phase:="generic component calls"
$report.badOption:=$tool.synthesize($text; $wav; New object("bogusOption"; True; "timeout"; 30))
$report.badRateCall:=$tool.synthesize($text; $wav; New object("rate"; 2; "timeout"; 30))
$report.badText:=$tool.synthesize(""; $wav; New object("timeout"; 30))
$report.badWhitespace:=$tool.synthesize(" "+Char(9)+Char(10); $wav; New object("timeout"; 30))
$report.badNulText:=$tool.synthesize("a"+Char(0)+"b"; $wav; New object("timeout"; 30))
$report.nullFile:=$tool.synthesize($text; Null; New object("timeout"; 30))
$report.badFormat:=$tool.synthesize($text; $requestsFolder.file("speech.mp3"); New object("timeout"; 30))
If ($report.badOption.ok | ($tool._errorCode($report.badOption)#"invalid_argument"))
	$report.success:=False
End if
If ($report.badRateCall.ok | ($tool._errorCode($report.badRateCall)#"unsupported_option"))
	$report.success:=False
End if
If ($report.badText.ok | ($tool._errorCode($report.badText)#"empty_text"))
	$report.success:=False
End if
If ($report.badWhitespace.ok | ($tool._errorCode($report.badWhitespace)#"empty_text"))
	$report.success:=False
End if
If ($report.badNulText.ok | ($tool._errorCode($report.badNulText)#"invalid_argument"))
	$report.success:=False
End if
If ($report.nullFile.ok | ($tool._errorCode($report.nullFile)#"invalid_argument"))
	$report.success:=False
End if
If ($report.badFormat.ok | ($tool._errorCode($report.badFormat)#"unsupported_format"))
	$report.success:=False
End if

HOST_Phase:="direct file argument"
$directWav:=$requestsFolder.file("direct speech.wav")
If ($directWav.exists)
	$directWav.delete()
End if
$directRequestFile:=$requestsFolder.file("direct request.json")
$directStatusFile:=$requestsFolder.file("direct status.json")
$directCancelFile:=$requestsFolder.file("direct cancel")
$directRequestFile.setText(JSON Stringify(New object("protocol"; 1; "request_id"; "direct-host"; "operation"; "synthesize"; "text"; $text; "model"; "english"; "language"; "en"; "voice"; "alba"; "allow_clone"; False; "quantization"; "f32"; "sampling"; New object("temperature"; 0.7; "steps"; 4; "seed"; 42); "output"; New object("mode"; "file"; "file"; $directWav.path; "device"; "default"; "overwrite"; True; "partial_file_policy"; "delete"; "create_folders"; False); "offline"; False)); "UTF-8-no-bom")
$result:=cs.Pocket._CLI.new("pocket-tts-cli"; $target).execute(New collection("--cache-dir"; $cacheFolder; "synthesize"; "--request"; $directRequestFile; "--status-file"; $directStatusFile; "--cancel-file"; $directCancelFile))
$report.fileArgument:=$result
If (Not($result.ok))
	$report.success:=False
End if
$report.directWavPath:=$directWav.path
$report.directWavExists:=$directWav.exists
$report.directWavSize:=0
$report.directWavRiff:=False
$report.directWavWave:=False
$report.directWavValid:=False
If ($directWav.exists)
	$blob:=$directWav.getContent()
	$report.directWavSize:=BLOB size($blob)
	$report.directWavRiff:=False
	$offset:=0
	$report.directWavRiff:=(BLOB to text($blob; UTF8 text without length; $offset; 4)="RIFF")
	$offset:=8
	$report.directWavWave:=(BLOB to text($blob; UTF8 text without length; $offset; 4)="WAVE")
	$report.directWavValid:=(($report.directWavSize>44) & $report.directWavRiff & $report.directWavWave)
End if
If (Not($report.directWavValid))
	$report.success:=False
End if

HOST_Phase:="direct unknown field"
$badRequestFile:=$requestsFolder.file("bad request.json")
$unknownField:=OB Copy(JSON Parse($directRequestFile.getText()))
$unknownField.unexpected_field:=True
$badRequestFile.setText(JSON Stringify($unknownField); "UTF-8-no-bom")
$result:=cs.Pocket._CLI.new("pocket-tts-cli"; $target).execute(New collection("--cache-dir"; $cacheFolder; "synthesize"; "--request"; $badRequestFile; "--status-file"; $requestsFolder.file("bad status.json")))
$report.unknownFieldRaw:=$result
$report.unknownFieldParsed:=$tool._parse($result)
$report.unknownFieldNamed:=False
If (Value type($report.unknownFieldParsed.error)=Is object)
	If (Value type($report.unknownFieldParsed.error.message)=Is text)
		$report.unknownFieldNamed:=(Position("unexpected_field"; $report.unknownFieldParsed.error.message; *)>0)
	End if
End if
If ($result.ok | ($result.exitCode#2) | (Not($report.unknownFieldNamed)))
	$report.success:=False
End if

HOST_Phase:="direct folder argument"
$result:=cs.Pocket._CLI.new("pocket-tts-cli"; $target).execute(New collection("--cache-dir"; $requestsFolder; "models"))
$report.folderArgument:=$result
If (Not($result.ok))
	$report.success:=False
End if

HOST_Phase:="features"
$exportFile:=$requestsFolder.file("exported voice.safetensors")
If ($exportFile.exists)
	$exportFile.delete()
End if
$result:=$tool.version()
$report.version:=$result
$report.versionFeatureOK:=$result.ok
$case:=New object("ok"; $result.ok; "value"; $result.value; "stdout"; $result.stdout; "stderr"; $result.stderr; "exitCode"; $result.exitCode)
$report.cases.push($case)
If (Not($result.ok))
	$report.success:=False
Else
	If (Value type($result.value.version)#Is text)
		$report.versionFeatureOK:=False
	Else
		If ($result.value.version="")
			$report.versionFeatureOK:=False
		End if
		If ($result.value.version#"21.0.2")
			$report.versionFeatureOK:=False
		End if
	End if
	If (Not($result.value.protocol=1))
		$report.versionFeatureOK:=False
	End if
End if
If (Not($report.versionFeatureOK))
	$report.success:=False
End if
$result:=$tool.listModels()
$report.modelsFeatureOK:=$result.ok
$case:=New object("ok"; $result.ok; "value"; $result.value; "stdout"; $result.stdout; "stderr"; $result.stderr; "exitCode"; $result.exitCode)
$report.cases.push($case)
If (Not($result.ok))
	$report.success:=False
Else
	If (Value type($result.value.models)#Is collection)
		$report.modelsFeatureOK:=False
	Else
		If ($result.value.models.length=0)
			$report.modelsFeatureOK:=False
		End if
	End if
End if
If (Not($report.modelsFeatureOK))
	$report.success:=False
End if
$result:=$tool.listVoices(New object("model"; "english"))
$report.voicesFeatureOK:=$result.ok
$case:=New object("ok"; $result.ok; "value"; $result.value; "stdout"; $result.stdout; "stderr"; $result.stderr; "exitCode"; $result.exitCode)
$report.cases.push($case)
If (Not($result.ok))
	$report.success:=False
Else
	If (Value type($result.value.voices)#Is collection)
		$report.voicesFeatureOK:=False
	Else
		If ($result.value.voices.length=0)
			$report.voicesFeatureOK:=False
		End if
	End if
End if
If (Not($report.voicesFeatureOK))
	$report.success:=False
End if
$result:=$tool.exportVoice("alba"; $exportFile; New object("overwrite"; False))
$report.exportFeatureOK:=$result.ok
$case:=New object("ok"; $result.ok; "value"; $result.value; "stdout"; $result.stdout; "stderr"; $result.stderr; "exitCode"; $result.exitCode)
$report.cases.push($case)
If (Not($result.ok))
	$report.success:=False
Else
	If (Value type($result.value.output)#Is text)
		$report.exportFeatureOK:=False
	End if
End if
If (Not($report.exportFeatureOK))
	$report.success:=False
End if
$report.caseCount:=$report.cases.length
$report.exportFileExists:=$exportFile.exists
If (Not($report.exportFileExists))
	$report.success:=False
End if

HOST_Phase:="devices and doctor"
$report.devices:=$tool.listDevices()
$report.doctor:=$tool.doctor()
If (Not($report.devices.ok) | (Not($report.doctor.ok)))
	$report.success:=False
End if

HOST_Phase:="worker lifecycle"
$report.serverMarkerBeforeTerminate:=$serverMarker.exists
$report.terminateAfterServer:=$tool.terminate()
$report.serverMarkerAfterTerminate:=$serverMarker.exists
If (Not($report.terminateAfterServer.ok) | $report.serverMarkerAfterTerminate)
	$report.success:=False
End if
$secondary:=cs.Pocket.TTS.new(New object("target"; $target; "stateFolder"; $stateFolder; "cacheFolder"; $cacheFolder; "timeout"; 90))
$report.secondarySettingsOK:=($secondary.setModel("english").ok & $secondary.setVoice("alba").ok & $secondary.setQuantization("none").ok)
$secondaryWav:=$requestsFolder.file("secondary speech.wav")
If ($secondaryWav.exists)
	$secondaryWav.delete()
End if
$job:=$secondary.speakToFile("Second Pocket TTS host smoke test."; $secondaryWav; New object("timeout"; 120; "overwrite"; True))
$synthesis:=$job.wait(120)
$report.secondarySynthesis:=$synthesis
$report.secondaryOK:=$synthesis.ok
If (Value type($synthesis.value)=Is object)
	If (Value type($synthesis.value.file)#Is undefined)
		OB REMOVE($synthesis.value; "file")
	End if
End if
$report.restartMarker:=$serverMarker.exists
$report.restartTerminate:=$secondary.terminate()
If (Not($report.secondaryOK) | (Not($report.restartMarker)) | (Not($report.restartTerminate.ok)))
	$report.success:=False
End if
$report.freshTerminate:=$secondary.terminate()
$report.freshMarker:=$serverMarker.exists
If (Not($report.freshTerminate.ok) | $report.freshMarker)
	$report.success:=False
End if

HOST_Phase:="renamed executable"
If (Is Windows)
	$renamedExecutable:=File($request.executable; fk platform path)
Else
	$renamedExecutable:=File($request.executable; fk posix path)
End if
$report.renamedExecutable:=cs.Pocket._Process.new().execute($renamedExecutable; New collection("--version"))
If (Not($report.renamedExecutable.ok))
	$report.success:=False
End if

HOST_Phase:="missing executable"
$result:=cs.Pocket._CLI.new("missing-cli"; $target).execute(New collection("--version"))
$report.missing:=$result
If ($tool._errorCode($result)#"missing_executable")
	$report.success:=False
End if
$result:=cs.Pocket.TTS.new("unsupported-arm-target").version()
$report.unsupported:=$result
If ($tool._errorCode($result)#"unsupported_architecture")
	$report.success:=False
End if

HOST_Phase:="launch failure"
$result:=cs.Pocket._Process.new().execute($requestFile; New collection)
$report.launch:=$result
If ($tool._errorCode($result)#"launch_failed")
	$report.success:=False
End if

HOST_Phase:="malformed protocol"
$result:=$tool._parse(New object("ok"; True; "stdout"; "not json"; "stderr"; ""; "exitCode"; 0))
$report.protocol:=$result
If ($result.ok | ($tool._errorCode($result)#"invalid_protocol"))
	$report.success:=False
End if
$report.protocolTypes:=New collection
For each ($name; New collection("{\"protocol\":true,\"message\":\"invalid\"}"; "{\"protocol\":false,\"message\":\"invalid\"}"))
	$result:=$tool._parse(New object("ok"; True; "stdout"; $name; "stderr"; ""; "exitCode"; 0))
	$report.protocolTypes.push($result)
	If ($result.ok | ($tool._errorCode($result)#"invalid_protocol"))
		$report.success:=False
	End if
End for each
$result:=$tool._parse(New object("ok"; True; "stdout"; "{\"protocol\":null,\"message\":\"invalid\"}"; "stderr"; ""; "exitCode"; 0))
$report.protocolNull:=$result
If ($result.ok | ($tool._errorCode($result)#"invalid_protocol"))
	$report.success:=False
End if
$report.protocolScalars:=New collection
For each ($name; New collection("true"; "false"; "null"; "1"; "[]"))
	$result:=$tool._parse(New object("ok"; True; "stdout"; $name; "stderr"; ""; "exitCode"; 0))
	$report.protocolScalars.push($result)
	If ($result.ok | ($tool._errorCode($result)#"invalid_protocol"))
		$report.success:=False
	End if
End for each

HOST_Phase:="scalar arguments"
$report.rejectedArguments:=New collection
For each ($invalid; New collection(123; 1.25; True; False; Null; Current date; Current time; New collection; New object))
	$result:=cs.Pocket._Process.new().execute($requestFile; New collection($invalid))
	$report.rejectedArguments.push(New object("type"; Value type($invalid); "result"; $result))
	If ($result.ok | ($tool._errorCode($result)#"invalid_argument"))
		$report.success:=False
	End if
End for each
$report.rejectedNul:=New collection
HOST_Phase:="NUL arguments"
For each ($name; New collection(Char(0)+"prefix"; "middle"+Char(0)+"suffix"; "trailing"+Char(0)))
	$result:=cs.Pocket._Process.new().execute($requestFile; New collection($name))
	$report.rejectedNul.push($result)
	If ($result.ok | ($tool._errorCode($result)#"invalid_argument"))
		$report.success:=False
	End if
End for each
$report.missingFile:=cs.Pocket._Process.new().execute(Null; New collection)
$report.missingArguments:=cs.Pocket._Process.new().execute($requestFile; Null)
If ($report.missingFile.ok | ($tool._errorCode($report.missingFile)#"invalid_argument"))
	$report.success:=False
End if
If ($report.missingArguments.ok | ($tool._errorCode($report.missingArguments)#"invalid_argument"))
	$report.success:=False
End if

$report.finished:=True
ON ERR CALL(HOST_PreviousHandler; ek local)
$statusFile.setText(JSON Stringify($report))
HOST_StatusFile:=Null
HOST_Phase:=""
HOST_PreviousHandler:=""
QUIT 4D
