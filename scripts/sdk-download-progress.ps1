# Common transfer loop for the launcher-owned SDK fetchers. Standalone fetchers keep their console behavior.
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

function Write-SdkDownloadProgress([string]$Message, [long]$Completed, $Total) {
    $line = [ordered]@{ schema = 1; message = $Message; completed = $Completed; total = $Total } | ConvertTo-Json -Compress
    [Console]::WriteLine("VICTORY-LAUNCHER-DOWNLOAD $line")
    [Console]::Out.Flush()
}

function Receive-SdkResponse([Net.HttpWebResponse]$Response, [IO.Stream]$Output, [string]$Message) {
    $length = $Response.ContentLength
    $total = if ($length -gt 0) { $length } else { $null }
    [long]$count = 0
    [long]$reported = 0
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Write-SdkDownloadProgress $Message $count $total
    $inputStream = $Response.GetResponseStream()
    try {
        $buffer = [byte[]]::new(65536)
        while (($read = $inputStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $Output.Write($buffer, 0, $read)
            $count += $read
            if ($reported -eq 0 -or $clock.ElapsedMilliseconds -ge 200) {
                Write-SdkDownloadProgress $Message $count $total
                $reported = $count
                $clock.Restart()
            }
        }
        if ($length -ge 0 -and $count -ne $length) {
            throw "Download ended at $count of $length bytes."
        }
        if ($count -ne $reported) { Write-SdkDownloadProgress $Message $count $total }
    } finally { $inputStream.Dispose() }
}

function Get-SdkScratchFile([string]$Name) {
    Join-Path $ProgressDirectory ([Guid]::NewGuid().ToString('N') + '-' + [IO.Path]::GetFileName($Name))
}

function Receive-SdkFile([string]$Url, [string]$Path, [string]$Message) {
    $request = [Net.HttpWebRequest]::Create($Url)
    $request.UserAgent = 'Vicio'
    $response = $request.GetResponse()
    try {
        $stream = [IO.File]::Open($Path, 'CreateNew', 'Write', 'None')
        try { Receive-SdkResponse $response $stream $Message }
        finally { $stream.Dispose() }
    } finally { $response.Close() }
}

function Publish-SdkFile([string]$From, [string]$To) {
    if ([IO.File]::Exists($To)) { [IO.File]::Replace($From, $To, [NullString]::Value) }
    else { [IO.File]::Move($From, $To) }
}
