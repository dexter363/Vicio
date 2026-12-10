#Requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateSet('check','build','test')][string]$Action = 'check',
    [ValidateSet('dev','release','diag','debugger')][string]$Profile = 'dev',
    [string[]]$Package = @(),
    [AllowEmptyString()][string[]]$CargoArgs = @(),
    [ValidateRange(0,120)][int]$WaitSeconds = 0
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'lab\owned-process.ps1')
$arguments = @($Action, '--profile', $Profile, '--jobs', '2')
foreach ($name in $Package) {
    if ($name -notmatch '^[a-zA-Z0-9][a-zA-Z0-9_-]*$') { throw "Invalid package name: '$name'." }
    $arguments += @('--package', $name)
}
foreach ($word in $CargoArgs) {
    if ($word -ceq '--') { break }
    if ($word -match '^(--(?:jobs|profile|release|config|manifest-path)(?:=|$)|-[^-]*[jr])') {
        throw 'Use the wrapper profile and job budget. Cargo job, profile, config and manifest overrides are reserved.'
    }
}
$arguments += $CargoArgs

function Format-BuildProcess($Node) {

    $text = [string]$Node.CommandLine
    if (-not $text) { $text = [string]$Node.Name }
    if ($text.Length -gt 300) { $text = $text.Substring(0, 300) + '...' }

    "pid $($Node.ProcessId): $text"
}

function Format-BuildBlockers($Blockers) {

    $table = @{}
    foreach ($entry in @(Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name,CommandLine,CreationDate -ErrorAction SilentlyContinue)) {
        $table[[int]$entry.ProcessId] = $entry
    }

    foreach ($blocker in $Blockers) {
        $node = $table[[int]$blocker.Id]
        if (-not $node) { "  pid $($blocker.Id) $($blocker.ProcessName) (exited before inspection)"; continue }
        '  ' + (Format-BuildProcess $node)
        $seen = @{ ([int]$node.ProcessId) = $true }
        for ($depth = 0; $depth -lt 8; $depth++) {
            $parent = $table[[int]$node.ParentProcessId]
            if (-not $parent -or $seen.ContainsKey([int]$parent.ProcessId) -or
                ($parent.CreationDate -and $node.CreationDate -and $parent.CreationDate -gt $node.CreationDate)) {
                "    <- parent pid $($node.ParentProcessId) (exited)"
                break
            }
            '    <- parent ' + (Format-BuildProcess $parent)
            $seen[[int]$parent.ProcessId] = $true
            $node = $parent
        }
    }
}

function Get-BuildGateHolder([string]$Path) {

    try { $holder = [IO.File]::ReadAllText($Path) | ConvertFrom-Json } catch { return '' }
    if (-not (Get-Process -Id ([int]$holder.pid) -ErrorAction SilentlyContinue)) { return '' }

    " Held by wrapper pid $($holder.pid) since $($holder.startedUtc) in $($holder.checkout): cargo $($holder.arguments)."
}

$slots = @(0..3 | ForEach-Object {
    $name = if ($_ -eq 0) { 'Global\Victory.CargoBuild' } else { "Global\Victory.CargoBuild.$_" }
    [Threading.Mutex]::new($false, $name)
})
$holderPaths = @(0..3 | ForEach-Object {
    $name = if ($_ -eq 0) { 'Victory.CargoBuild.holder.json' } else { "Victory.CargoBuild.holder.$_.json" }
    Join-Path ([IO.Path]::GetTempPath()) $name
})
$owned = $null
$holderPath = $null
$process = $null
$holder = $null
$budget = [Diagnostics.Stopwatch]::StartNew()
try {
    try {
        $index = [Threading.WaitHandle]::WaitAny([Threading.WaitHandle[]]$slots, [TimeSpan]::FromSeconds($WaitSeconds))
        if ($index -ne [Threading.WaitHandle]::WaitTimeout) { $owned = $slots[$index] }
    } catch [Threading.AbandonedMutexException] {
        $owned = $slots[$_.Exception.MutexIndex]
        [Console]::Error.WriteLine('Previous build wrapper exited without releasing its gate slot. Check for a remaining Cargo process before trying again.')
        exit 75
    }
    if (-not $owned) {
        [Console]::Error.WriteLine('All four build slots are busy.' + (@($holderPaths | ForEach-Object { Get-BuildGateHolder $_ }) -join '') + ' Continue other work or request a bounded -WaitSeconds.')
        exit 75
    }

    # The machine's threads less two, shared evenly with the Cargo builds already running, at least two each.
    $running = @(Get-Process -Name cargo -ErrorAction SilentlyContinue).Count
    $arguments[4] = [string][Math]::Max(2, [Math]::Floor(([Environment]::ProcessorCount - 2) / ($running + 1)))
    $checkout = Split-Path -Parent $PSScriptRoot
    $quoted = (@($arguments | ForEach-Object { Quote-EyeArgument $_ }) -join ' ')
    $holderPath = $holderPaths[$index]
    $holder = [ordered]@{ pid = $PID; checkout = $checkout; arguments = $quoted; startedUtc = [DateTime]::UtcNow.ToString('o') }
    [IO.File]::WriteAllText($holderPath, ($holder | ConvertTo-Json -Compress))

    $blockers = @(Get-Process -Name cargo -ErrorAction SilentlyContinue)
    while ($blockers.Count -ge $slots.Count -and $budget.Elapsed.TotalSeconds -lt $WaitSeconds) {
        Start-Sleep -Milliseconds 500
        $blockers = @(Get-Process -Name cargo -ErrorAction SilentlyContinue)
    }
    if ($blockers.Count -ge $slots.Count) {
        $report = @('Four Cargo processes are already running, some outside this build gate. Wait for one to exit before starting another build.'
            'Blocking processes and parent chains (do not stop another session''s process):') +
            @(Format-BuildBlockers $blockers)
        [Console]::Error.WriteLine(($report -join [Environment]::NewLine))
        exit 75
    }

    $cargo = Get-Command cargo.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $cargo.Source
    $info.WorkingDirectory = $checkout
    $info.UseShellExecute = $false
    $info.Arguments = $quoted
    $process = [Diagnostics.Process]::Start($info)
    if ($null -eq $process) { throw 'Cargo did not start.' }
    $process.WaitForExit()
    $code = $process.ExitCode
    if ($null -eq $code) { throw 'Cargo exited without an exit code.' }
    exit $code
} finally {
    if ($process) { $process.Dispose() }
    if ($owned) {
        if ($holder) { [IO.File]::Delete($holderPath) }
        $owned.ReleaseMutex()
    }
    foreach ($slot in $slots) { $slot.Dispose() }
}
