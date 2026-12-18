// A synthesis job handle. The native process writes the job's status atomically to a
// JSON file after every event; this class reads it, and asks for cancellation by creating
// a control file the process watches. It never holds audio or parses stdout.
property id : Text
property ok : Boolean
property error : Object
property value : Object
property mode : Text
property _statusFile : 4D.File
property _cancelFile : 4D.File
property _worker : 4D.SystemWorker
property _timeout : Real
property _final : Object

Class constructor($id : Text; $mode : Text; $statusFile : 4D.File; $cancelFile : 4D.File; $worker : 4D.SystemWorker; $timeout : Real)
	This.id:=$id
	This.mode:=$mode
	This.ok:=True
	This.error:=Null
	This.value:=New object("job_id"; $id; "mode"; $mode)
	This._statusFile:=$statusFile
	This._cancelFile:=$cancelFile
	This._worker:=$worker
	This._timeout:=$timeout
	This._final:=Null

Function _read()->$status : Object
	var $text : Text
	var $payload : Variant
	var $previous : Text
	var CLI_LastErrors : Collection
	If (This._statusFile=Null)
		return Null
	End if
	If (Not(This._statusFile.exists))
		return Null
	End if
	$previous:=Method called on error(ek local)
	CLI_LastErrors:=Null
	ON ERR CALL("_CaptureError"; ek local)
	$text:=This._statusFile.getText("UTF-8")
	$payload:=JSON Parse($text)
	ON ERR CALL($previous; ek local)
	If (CLI_LastErrors#Null)
		CLI_LastErrors:=Null
		return Null
	End if
	If (Value type($payload)#Is object)
		return Null
	End if
	If (Value type($payload.state)#Is text)
		return Null
	End if
	$status:=$payload

Function status()->$status : Object
	var $stderr : Text
	If (This._final#Null)
		return This._final
	End if
	$status:=This._read()
	If ($status#Null)
		If (Value type($status.finished)=Is boolean)
			If ($status.finished)
				This._final:=$status
				return $status
			End if
		End if
	End if
	If (This._worker#Null)
		If (This._worker.terminated)
			// The process may have written its final status just before exiting.
			$status:=This._read()
			If ($status#Null)
				If (Value type($status.finished)=Is boolean)
					If ($status.finished)
						This._final:=$status
						return $status
					End if
				End if
			End if
			$stderr:=String(This._worker.responseError)
			This._final:=New object("protocol"; 1; "job_id"; This.id; "state"; "failed"; "stage"; "failed"; "finished"; True; \
				"error"; New object("code"; "process_terminated"; "message"; "The native process exited before the job finished"; \
				"details"; New object("exitCode"; This._worker.exitCode; "stderr"; $stderr)))
			return This._final
		End if
	End if
	If ($status=Null)
		$status:=New object("protocol"; 1; "job_id"; This.id; "state"; "queued"; "stage"; "submitted"; "finished"; False)
	End if

Function isFinished()->$finished : Boolean
	$finished:=Bool(This.status().finished)

// Wait up to $timeout seconds (default: the instance timeout). A wait that times out
// returns error "timeout"; the job keeps running and can be waited for again or cancelled.
Function wait($timeout : Real)->$result : Object
	var $limit; $start : Integer
	var $seconds : Real
	$seconds:=This._timeout
	If (Count parameters>=1)
		If ($timeout>0)
			$seconds:=$timeout
		End if
	End if
	$start:=Milliseconds
	$limit:=$seconds*1000
	While (Not(This.isFinished()))
		If ((Milliseconds-$start)>=$limit)
			return New object("ok"; False; "value"; Null; "error"; New object("code"; "timeout"; "message"; "The job did not finish in time"; "details"; New object("job_id"; This.id; "seconds"; $seconds)))
		End if
		DELAY PROCESS(Current process; 3)
	End while
	$result:=This.result()

Function cancel()->$result : Object
	var $folder : 4D.Folder
	If (This.isFinished())
		return New object("ok"; True; "value"; New object("job_id"; This.id; "state"; This._final.state); "error"; Null)
	End if
	$folder:=This._cancelFile.parent
	If (Not($folder.exists))
		$folder.create()
	End if
	This._cancelFile.setText(""; "UTF-8-no-bom")
	$result:=New object("ok"; True; "value"; New object("job_id"; This.id; "state"; "cancelling"); "error"; Null)

Function stop()->$result : Object
	$result:=This.cancel()

Function result()->$result : Object
	var $status; $value : Object
	$status:=This.status()
	If (Not(Bool($status.finished)))
		return New object("ok"; False; "value"; Null; "error"; New object("code"; "not_finished"; "message"; "The job is still running"; "details"; New object("job_id"; This.id; "state"; $status.state)))
	End if
	Case of
		: ($status.state="completed")
			$value:=OB Copy($status.result)
			$value.job_id:=This.id
			If (Value type($value.output_file)=Is text)
				If (Is Windows)
					$value.file:=File($value.output_file; fk platform path)
				Else
					$value.file:=File($value.output_file; fk posix path)
				End if
			End if
			$result:=New object("ok"; True; "value"; $value; "error"; Null)
		: ($status.state="cancelled")
			$result:=New object("ok"; False; "value"; Null; "error"; New object("code"; "cancelled"; "message"; "The job was cancelled"; "details"; New object("job_id"; This.id; "output_file"; $status.output_file)))
		Else
			$result:=New object("ok"; False; "value"; Null; "error"; $status.error)
			If ($result.error=Null)
				$result.error:=New object("code"; "internal_error"; "message"; "The job failed without an error"; "details"; New object("job_id"; This.id))
			End if
	End case
