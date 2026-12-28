param(
    [Parameter(Mandatory)][string]$PortableRoot,
    [Parameter(Mandatory)][ValidateSet('metrics','status','start','stop','restart','deploy')][string]$Action,
    [string]$Bundle,
    [ValidateSet('api','baseline','legacy')][string]$Mode = 'api',
    [string]$ReportSha256
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (!$session -or $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Run the companion in a limited interactive session' }
$exe = Get-Item -LiteralPath (Join-Path $PortableRoot 'MusicBee.exe') -Force
if ($exe.PSIsContainer -or [IO.DriveInfo]::new($exe.PSDrive.Root).DriveType -ne 'Fixed') { throw 'Local portable installation required' }
for ($item = $exe.Directory; $null -ne $item; $item = $item.Parent) {
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected directory link' }
}
if ($exe.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected executable link' }

function Get-Player {
    $players = @(Get-Process MusicBee -ErrorAction SilentlyContinue)
    if (!$players.Count) { return }
    if ($players.Count -ne 1 -or $players[0].Path -ne $exe.FullName -or $players[0].SessionId -ne $session) { throw 'Another MusicBee instance exists' }
    $players[0]
}

function Test-Api($Player) {
    if (!$Player -or $Player.HasExited) { return $false }
    if ($Mode -eq 'baseline') {
        return $Player.Responding -and $Player.MainWindowHandle -ne [IntPtr]::Zero -and
            !(@(Get-NetTCPConnection -State Listen -LocalPort 3000 -ErrorAction SilentlyContinue | Where-Object OwningProcess -eq $Player.Id).Count)
    }
    $listeners = & "$env:SystemRoot\System32\netstat.exe" -ano -p TCP
    if (!($listeners -match ("^\s*TCP\s+(127\.0\.0\.1|0\.0\.0\.0):3000\s+0\.0\.0\.0:0\s+\S+\s+" + $Player.Id + '\s*$'))) { return $false }
    if ($Mode -eq 'legacy') { return $true }
    try {
        $request = [Net.HttpWebRequest]::Create('http://127.0.0.1:3000/api/v6/capabilities')
        $request.Proxy = $null
        $request.AllowAutoRedirect = $false
        $request.Timeout = 2000
        $response = $request.GetResponse()
        try { return $response.StatusCode -eq 200 -and !$Player.HasExited } finally { $response.Dispose() }
    } catch { return $false }
}

function Get-Metrics {
    $player = Get-Player
    if (!$player) { return '{"state":"stopped"}' }
    $sockets = @(Get-NetTCPConnection -ErrorAction Stop | Where-Object {
        $_.OwningProcess -eq $player.Id -and $_.LocalPort -eq 3000
    })
    $connections = @($sockets | Where-Object State -eq 'Established').Count
    $owned = @($sockets | Where-Object {
        $_.State -eq 'Listen' -and $_.LocalAddress -in '127.0.0.1','0.0.0.0'
    }).Count -gt 0
    $player.Refresh()
    if ($player.HasExited) { return '{"state":"stopped"}' }
    [ordered]@{
        state = 'running'
        pid = $player.Id
        started_ms = ([DateTimeOffset]$player.StartTime).ToUnixTimeMilliseconds()
        private_bytes = $player.PrivateMemorySize64
        working_set_bytes = $player.WorkingSet64
        handles = $player.HandleCount
        threads = $player.Threads.Count
        cpu_ms = [long]$player.TotalProcessorTime.TotalMilliseconds
        connections = $connections
        api_owned = $owned
    } | ConvertTo-Json -Compress
}

function Stop-Player {
    $player = Get-Player
    if (!$player) { return }
    if (!$player.CloseMainWindow() -or !$player.WaitForExit(15000)) { throw 'MusicBee did not exit cleanly. Check its desktop window.' }
}

function Start-Player {
    $player = Get-Player
    if (!$player) {
        Start-Process -FilePath $exe.FullName -WorkingDirectory $exe.DirectoryName
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(35)
    do {
        Start-Sleep -Milliseconds 500
        if (Test-Api (Get-Player)) { return }
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "MusicBee readiness check failed for $Mode"
}

function Update-Player {
    $install = "$PSScriptRoot\install-plugin.ps1"
    $options = @{PortableRoot=$PortableRoot;Bundle=$Bundle;Report="$Bundle\report.json";ReportSha256=$ReportSha256}
    & $install @options -WhatIf
    $running = Get-Player
    Stop-Player
    $saved = $null
    try {
        $saved = & $install @options
        Start-Player
    } catch {
        $failure = $_
        if ($saved) {
            Stop-Player
            & $install -Restore -PortableRoot $PortableRoot -Bundle $saved.Backup -Report $saved.Report -ReportSha256 $saved.ReportSha256 | Out-Null
            if ($running) { Start-Player }
            throw "Restored previous plugin after startup failure. $failure"
        }
        throw $failure
    }
}

if ($Action -eq 'metrics') { Get-Metrics; return }

switch ($Action) {
    'start' { Start-Player }
    'stop' { Stop-Player }
    'restart' { Stop-Player; Start-Player }
    'deploy' { Update-Player }
}
$current = Get-Player
if (!$current) { 'stopped' }
elseif (Test-Api $current) {
    $version = if ($Mode -eq 'baseline') { 'none' } else { (Get-Item -LiteralPath "$PortableRoot\Plugins\mb_remote.dll").VersionInfo.FileVersion }
    "ready pid=$($current.Id) plugin=$version mode=$Mode"
}
else { "running pid=$($current.Id) API unavailable" }
