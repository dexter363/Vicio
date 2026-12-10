#Requires -Version 5.1
# Shared process, argument and snapshot handling for lab runners.

function Quote-EyeArgument([string]$Value) {
    $text=New-Object Text.StringBuilder
    $null=$text.Append('"');$slashes=0
    foreach($character in $Value.ToCharArray()) {
        if($character -eq '\') { $slashes++;continue }
        if($character -eq '"') { $null=$text.Append(('\'*(2*$slashes+1))) }
        elseif($slashes) { $null=$text.Append(('\'*$slashes)) }
        $slashes=0;$null=$text.Append($character)
    }
    $null=$text.Append(('\'*(2*$slashes)));$null=$text.Append('"')
    $text.ToString()
}
function New-EyeChildInfo([string]$Executable,$Spec,[string]$Mode,[string]$Dll,[string]$WorkingDirectory) {
    if($Spec.args -isnot [array] -or @($Spec.args).Count -eq 0) { throw 'Launch args must be a JSON array.' }
    $argsList=New-Object 'Collections.Generic.List[string]'
    for($index=0;$index -lt $Spec.args.Count;$index++) {
        $value=[string]$Spec.args[$index]
        if($value -eq '--set' -and $index+1 -lt $Spec.args.Count -and
            [string]$Spec.args[$index+1] -match '^VICIO_INTERCEPT_DLL=') { $index++;continue }
        if($value -match '^--set=VICIO_INTERCEPT_DLL=') { continue }
        if($value -match 'VICIO_INTERCEPT_DLL') { throw 'Unrecognized observer override in launch args.' }
        $argsList.Add($value)
    }
    $info=New-Object Diagnostics.ProcessStartInfo
    $info.FileName=$Executable;$info.WorkingDirectory=$WorkingDirectory
    $info.UseShellExecute=$false;$info.CreateNoWindow=$true
    $info.RedirectStandardOutput=$true;$info.RedirectStandardError=$true
    foreach($property in $Spec.env.PSObject.Properties) {
        if($property.Name -ne 'VICIO_INTERCEPT_DLL') {
            if($null -eq $property.Value) { $info.EnvironmentVariables.Remove($property.Name) }
            else { $info.EnvironmentVariables[$property.Name]=[string]$property.Value }
        }
    }
    # The service process and wrapper environment are never changed. A genuine
    # dictionary removal also handles inherited empty or stale observer values.
    $info.EnvironmentVariables.Remove('VICIO_INTERCEPT_DLL')
    if($Mode -eq 'On') {
        if(-not [IO.Path]::IsPathRooted($Dll)) { throw 'ON requires an absolute observer DLL path.' }
        $info.EnvironmentVariables['VICIO_INTERCEPT_DLL']=$Dll
        $argsList.Add('--set');$argsList.Add('VICIO_INTERCEPT_DLL='+$Dll)
    }
    $info.Arguments=(@($argsList | ForEach-Object { Quote-EyeArgument $_ }) -join ' ')
    $removed=@($Spec.env.PSObject.Properties | Where-Object {$null -eq $_.Value -and $_.Name -ne 'VICIO_INTERCEPT_DLL'} | ForEach-Object {$_.Name})
    if($Mode -ne 'On') {$removed+=@('VICIO_INTERCEPT_DLL')}
    $info | Add-Member -NotePropertyName EyeArgumentValues -NotePropertyValue @($argsList.ToArray())
    $info | Add-Member -NotePropertyName EyeRemovedEnvironmentKeys -NotePropertyValue @($removed)
    $info
}
function ConvertFrom-EyeJson([string]$Json) {
    if((Get-Command ConvertFrom-Json).Parameters.ContainsKey('DateKind')) {
        return ConvertFrom-Json -InputObject $Json -DateKind String
    }
    ConvertFrom-Json -InputObject $Json
}

function ConvertTo-EyeUtc($Timestamp) {
    if($Timestamp -is [DateTimeOffset]) {return $Timestamp.ToUniversalTime()}
    if($Timestamp -is [DateTime] -and $Timestamp.Kind -ne [DateTimeKind]::Unspecified) {
        return ([DateTimeOffset]$Timestamp).ToUniversalTime()
    }
    if($Timestamp -isnot [string] -or $Timestamp -notmatch '(?:Z|[+-]\d{2}:\d{2})$') {
        throw 'Missing time zone in service timestamp.'
    }
    [DateTimeOffset]::Parse($Timestamp,[Globalization.CultureInfo]::InvariantCulture).ToUniversalTime()
}

# Returns the holder's own active lease, $null on an unleased bed, and refuses another holder's active lease.
function Get-EyeServiceLease([string]$Lab,[string]$Holder) {

    $lease=(Invoke-EyeService $Lab $Holder 'lease' $null).lease
    if(-not $lease -or (ConvertTo-EyeUtc $lease.until) -le [DateTimeOffset]::UtcNow) {return $null}
    if(($lease.project+'/'+$lease.lane) -cne $Holder) {throw ('Bed is leased by '+$lease.project+'/'+$lease.lane+'; owned operation refused.')}

    [pscustomobject]@{since=(ConvertTo-EyeUtc $lease.since).ToString('o');until=(ConvertTo-EyeUtc $lease.until).ToString('o')}
}

function Assert-EyeServiceLease($Owned) {
    $null=Get-EyeServiceLease $Owned.lab $Owned.holder
}

function Invoke-EyeService([string]$Lab,[string]$Holder,[string]$Endpoint,$Body) {
    if($Endpoint -notin 'proc','lease') {throw 'Unsupported owned service endpoint.'}
    $token=[IO.File]::ReadAllText((Join-Path $Lab '.testbed-token')).Trim()
    if(-not $token -or -not $Holder) {throw 'Service token and holder are required.'}
    $request=[Net.HttpWebRequest]::Create('http://127.0.0.1:9850/'+$Endpoint)
    $request.Method=if($null -eq $Body){'GET'}else{'POST'}
    $request.Timeout=5000;$request.ReadWriteTimeout=5000;$request.Proxy=$null
    $request.Headers['X-TestBed-Token']=$token;$request.Headers['X-TestBed-Holder']=$Holder
    if($null -ne $Body) {
        $request.ContentType='application/json';$request.ServicePoint.Expect100Continue=$false
        $bytes=[Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Depth 8 -Compress))
        $request.ContentLength=$bytes.Length
        $stream=$request.GetRequestStream()
        try {$stream.Write($bytes,0,$bytes.Length)} finally {$stream.Dispose()}
    }
    try {$response=$request.GetResponse()}
    catch {
        # A service without the run-record endpoint: the record kept when this script started the run.
        $refused=$_.Exception.GetBaseException() -as [Net.WebException]
        $known=if($Endpoint -match '^runs\?id=(.+)$' -and $script:EyeServiceRuns){$script:EyeServiceRuns[$Matches[1]]}
        if($refused -and $refused.Response -and [int]$refused.Response.StatusCode -eq 404 -and $known) {return $known}
        throw
    }
    try {
        $reader=New-Object IO.StreamReader($response.GetResponseStream())
        try {$reply=ConvertFrom-EyeJson ($reader.ReadToEnd())} finally {$reader.Dispose()}
    } finally {$response.Dispose()}
    if($reply.PSObject.Properties['ok'] -and -not $reply.ok) {throw 'Service refused the owned operation.'}
    if($Endpoint -eq 'proc' -and $Body.action -eq 'run' -and [string]$reply.id -match '^\d{8}-\d{6}-[a-fA-F0-9]{6}$') {
        $born=try {(Get-Process -Id ([int]$reply.pid) -ErrorAction Stop).StartTime.ToUniversalTime()} catch {[DateTime]::UtcNow}
        if(-not $script:EyeServiceRuns) {$script:EyeServiceRuns=@{}}
        $script:EyeServiceRuns[[string]$reply.id]=[pscustomobject]@{id=[string]$reply.id;pid=$reply.pid;holder=$Holder
            exe=[string]$Body.exe;lab=$Lab;process_created_utc=$born.ToString('o')}
    }
    $reply
}
function Set-EyeServiceLaunchUncertain($Exception,[bool]$Probe,$Reply) {
    $prefix=if($Probe){'EyeServiceProbe'}else{'EyeService'}
    $Exception.Data[$prefix+'LaunchUnknown']=$true
    if($Reply -and [string]$Reply.id -match '^\d{8}-\d{6}-[a-fA-F0-9]{6}$') {$Exception.Data[$prefix+'ResponseRunId']=[string]$Reply.id}
    $reportedProcessId=0
    if($Reply -and [int]::TryParse([string]$Reply.pid,[ref]$reportedProcessId) -and $reportedProcessId -gt 0) {
        $Exception.Data[$prefix+'ResponseProcessId']=$reportedProcessId
    }
}
function Start-EyeServiceProcess($Info,[string]$Lab,[string]$Holder,[string]$ExpectedSha256,
    [ValidateSet('normal','hidden')][string]$Window='normal',[ValidateRange(0,86400)][int]$RequiredLeaseSeconds=0) {
    if(-not $Info.PSObject.Properties['EyeArgumentValues'] -or $ExpectedSha256 -notmatch '^[a-fA-F0-9]{64}$' -or
        (Get-FileHash -LiteralPath $Info.FileName).Hash -ne $ExpectedSha256) {throw 'Use a pinned New-EyeChildInfo for service launch.'}
    $environment=[ordered]@{}
    foreach($key in $Info.EnvironmentVariables.Keys) {$environment[$key]=[string]$Info.EnvironmentVariables[$key]}
    foreach($key in $Info.EyeRemovedEnvironmentKeys) {$environment[$key]=$null}
    $lease=Get-EyeServiceLease $Lab $Holder
    if($lease -and (ConvertTo-EyeUtc $lease.until) -lt [DateTimeOffset]::UtcNow.AddSeconds($RequiredLeaseSeconds)) {
        throw ('Service lease ends before the required '+$RequiredLeaseSeconds+' s run window; no process was launched.')
    }
    $launchQpc=[Diagnostics.Stopwatch]::GetTimestamp()
    try {
        $run=Invoke-EyeService $Lab $Holder 'proc' @{action='run';lab=(Split-Path -Leaf $Lab);exe=$Info.FileName
            cwd=$Info.WorkingDirectory;args=@($Info.EyeArgumentValues);env=$environment;capture=$true;window=$Window}
    } catch {
        Set-EyeServiceLaunchUncertain $_.Exception $false $null
        throw
    }
    $reportedProcessId=0
    if([string]$run.id -notmatch '^\d{8}-\d{6}-[a-fA-F0-9]{6}$' -or
        -not [int]::TryParse([string]$run.pid,[ref]$reportedProcessId) -or $reportedProcessId -le 0) {
        $failure=New-Object InvalidOperationException('Invalid owned service run identity.')
        Set-EyeServiceLaunchUncertain $failure $false $run
        throw $failure
    }
    try {
        $process=Get-Process -Id $reportedProcessId -ErrorAction Stop
        $null=$process.Handle
        $startup=[Diagnostics.Stopwatch]::StartNew()
        # A newborn process can have a birth time before its module path exists.
        while(-not $process.HasExited -and -not $process.Path -and $startup.ElapsedMilliseconds -lt 10000) {
            $null=$process.WaitForExit(10)
            $process.Refresh()
        }
        $owned=[pscustomobject]@{process=$process;processId=$reportedProcessId;lab=$Lab;holder=$Holder;runId=[string]$run.id
            executablePath=$Info.FileName;sha256=$ExpectedSha256;birthUtc=([DateTimeOffset]$process.StartTime).ToUniversalTime().ToString('o');lease=$lease
            environmentProof=$null;launchQpc=$launchQpc;serviceOwned=$true}
        Assert-EyeServiceProcess $owned
        $owned
    } catch {
        $failure=$_
        try {
            $null=Get-EyeServiceLease $Lab $Holder
            $null=Invoke-EyeService $Lab $Holder 'proc' @{action='kill';id=$run.id}
            $closed=Invoke-EyeService $Lab $Holder 'proc' @{action='wait';id=$run.id;timeout_s=1}
            if(-not $closed.exited) {throw 'Service startup cleanup remains unconfirmed.'}
        }
        catch {$failure.Exception.Data['EyeServiceCleanupPendingRunId']=[string]$run.id}
        throw $failure
    }
}
function Assert-EyeServiceProcess($Owned,[switch]$OwnershipOnly) {
    if($Owned.process.HasExited -or $Owned.process.Id -ne $Owned.processId -or
        $Owned.process.StartTime.ToUniversalTime() -ne (ConvertTo-EyeUtc $Owned.birthUtc).UtcDateTime -or
        -not [string]::Equals($Owned.process.Path,$Owned.executablePath,[StringComparison]::OrdinalIgnoreCase)) {throw 'Owned service process identity changed.'}
    if(-not $OwnershipOnly -and (Get-FileHash -LiteralPath $Owned.executablePath).Hash -ne $Owned.sha256) {throw 'Owned service artifact changed.'}
}
function Copy-EyeServiceOutput($Owned,[string]$Stem) {
    foreach($extension in 'out','err') {
        $source=Join-Path $Owned.lab ('_runs\'+$Owned.runId+'.'+$extension)
        $stream=[IO.File]::Open($source,'Open','Read',([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try {
            $length=$stream.Length;$cap=if($extension -eq 'out'){1048576}else{67108864}
            $bound=[Math]::Min($length,$cap);$used=[long]0
            $destination=$Stem+'.'+$extension
            $output=[IO.File]::Open($destination,'CreateNew','Write',[IO.FileShare]::Read)
            try {
                $buffer=New-Object byte[] 65536
                while($used -lt $bound) {
                    $count=$stream.Read($buffer,0,[int][Math]::Min($buffer.Length,$bound-$used))
                    if($count -eq 0) {break}
                    $output.Write($buffer,0,$count);$used+=$count
                }
            } finally {$output.Dispose()}
            [pscustomobject]@{source=$source;artifact=$destination;bytes=$used;sourceLength=$length;capBytes=$cap
                truncated=($used -lt $length);sha256=(Get-FileHash -LiteralPath $destination).Hash
                snapshotUtc=[DateTime]::UtcNow.ToString('o');completeStream=$false}
        } finally {$stream.Dispose()}
    }
}
function Stop-EyeServiceProcess($Owned) {
    if(-not $Owned.process.HasExited) {
        Assert-EyeServiceProcess $Owned -OwnershipOnly
        Assert-EyeServiceLease $Owned
        $null=Invoke-EyeService $Owned.lab $Owned.holder 'proc' @{action='kill';id=$Owned.runId}
        if(-not $Owned.process.WaitForExit(5000)) {throw 'Owned service process cleanup is unconfirmed.'}
    }
}
function Start-EyeOwnedProcess($Info) {
    $process=New-Object Diagnostics.Process
    $process.StartInfo=$Info
    if(-not $process.Start()) { $process.Dispose();throw 'Owned process did not start.' }
    [pscustomobject]@{process=$process;output=$process.StandardOutput.ReadToEndAsync();error=$process.StandardError.ReadToEndAsync()}
}
function Wait-LabOwnedExit {
    param(
        [Parameter(Mandatory)][Diagnostics.Process]$Process,
        [Parameter(Mandatory)][ValidateRange(0,300000)][int]$TimeoutMilliseconds
    )
    if (-not $Process.WaitForExit($TimeoutMilliseconds)) { throw 'Owned child did not exit within the wait budget.' }
    $Process.Refresh()
    $exitCode = $Process.ExitCode
    if ($null -eq $exitCode) { throw 'Owned child exited without a verified exit code.' }
    [int]$exitCode
}
function Finish-EyeOwnedProcess($Owned,[string]$Stem) {
    if($null -eq $Owned) { return }
    $exitWait = 0
    if(-not $Owned.process.HasExited) {
        $Owned.process.Kill()
        $exitWait = 5000
    }
    try {
        $null = Wait-LabOwnedExit -Process $Owned.process -TimeoutMilliseconds $exitWait
    } finally {
        if ($Owned.process.HasExited) {
            if(-not $Owned.output.Wait(3000) -or -not $Owned.error.Wait(3000)) { throw 'Owned child output did not close.' }
            [IO.File]::WriteAllText(($Stem+'.out'),$Owned.output.Result)
            [IO.File]::WriteAllText(($Stem+'.err'),$Owned.error.Result)
        }
    }
}
function Read-EyeSnapshot([string]$Path) {
    $sharing = [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, $sharing)
    $reader = $null
    try {
        $reader = New-Object IO.StreamReader($stream)
        ConvertFrom-EyeJson ($reader.ReadToEnd())
    } finally {
        if ($reader) { $reader.Dispose() } else { $stream.Dispose() }
    }
}
function Write-EyeAtomic($Value,[string]$Path) {
    $next=$Path+'.next'
    [IO.File]::WriteAllText($next,($Value | ConvertTo-Json -Depth 12),(New-Object Text.UTF8Encoding $false))
    if(Test-Path -LiteralPath $Path) { [IO.File]::Replace($next,$Path,[NullString]::Value) }
    else { [IO.File]::Move($next,$Path) }
}
