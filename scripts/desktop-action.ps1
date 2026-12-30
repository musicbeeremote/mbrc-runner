param(
    [Parameter(Mandatory)][string]$PortableRoot,
    [Parameter(Mandatory)][ValidateSet('checktracks','waittracks','waitpreset','metrics','status','start','starttest','startnas','stop','restart','deploy')][string]$Action,
    [string]$Bundle,
    [string]$LibraryDirectory,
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

function Start-Player([string]$Library) {
    $player = Get-Player
    if (!$player) {
        $launch = @{FilePath=$exe.FullName; WorkingDirectory=$exe.DirectoryName}
        if ($Library) { $launch.ArgumentList = '/Library="' + $Library + '"' }
        Start-Process @launch
    } elseif ($Library) {
        throw 'MusicBee already running during library selection'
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
    try {
        & $install -Complete -PortableRoot $PortableRoot -Bundle $saved.Backup -Report $saved.Report -ReportSha256 $saved.ReportSha256
    } catch { Write-Warning "Plugin started but backup cleanup failed: $_" }
}

if ($Action -in 'checktracks','waittracks','waitpreset') {
    if ($Mode -ne 'api' -or !(Test-Api (Get-Player))) { throw 'Start the v6 test player first' }
    if (@([IO.DriveInfo]::GetDrives() | Where-Object DriveType -eq 'Network').Count) { throw 'Disconnect mapped network drives before importing' }
    $album = 'MBRC-Synthetic-Preflight'
    if ($Action -in 'waittracks','waitpreset') {
        $album = Split-Path -Leaf $Bundle
        if ($album -cnotmatch '^MBRC-Synthetic-[a-zA-Z0-9]{16}$') { throw 'Invalid batch' }
        $count = @(Get-ChildItem -LiteralPath $Bundle -File | Where-Object { $_.Extension -in '.wav','.mp3' }).Count
        if ($count -lt 1 -or $count -gt 50) { throw 'Invalid batch size' }
    }
    $filter = if ($Action -eq 'waitpreset') { @{query=$album;limit=50} } else { @{album=$album;limit=50} }
    $body = [Text.Encoding]::UTF8.GetBytes(($filter | ConvertTo-Json -Compress))
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    do {
        $request = [Net.HttpWebRequest]::Create('http://127.0.0.1:3000/api/v6/library_tracks')
        $request.Proxy = $null
        $request.AllowAutoRedirect = $false
        $request.Timeout = 3000
        $request.ReadWriteTimeout = 3000
        $request.Method = 'POST'
        $request.ContentType = 'application/json'
        $stream = $request.GetRequestStream()
        try { $stream.Write($body,0,$body.Length) } finally { $stream.Dispose() }
        $response = $request.GetResponse()
        try {
            $reader = [IO.StreamReader]::new($response.GetResponseStream())
            try { $page = $reader.ReadToEnd() | ConvertFrom-Json } finally { $reader.Dispose() }
        } finally { $response.Dispose() }
        if ($null -eq $page.items) { throw 'Invalid library reply' }
        if ($Action -eq 'checktracks') { 'ready'; return }
        if ($page.total -eq $count -and $page.items.Count -eq $count) {
            ConvertTo-Json -InputObject @($page.items | Select-Object album,title,genre) -Compress -Depth 4
            return
        }
        Start-Sleep -Seconds 2
    } while ([DateTime]::UtcNow -lt $deadline -and (Test-Api (Get-Player)))
    throw 'Timed out waiting for the monitored folder'
}

if ($Action -eq 'metrics') { Get-Metrics; return }

switch ($Action) {
    'start' { Start-Player }
    { $_ -in 'starttest','startnas' } {
        if ($Action -eq 'starttest' -and @([IO.DriveInfo]::GetDrives() | Where-Object DriveType -eq 'Network').Count) {
            throw 'Disconnect mapped network drives before selecting the test library'
        }
        $database = Get-Item -LiteralPath (Join-Path $LibraryDirectory 'MusicBeeLibrary.mbl') -Force
        if ($database.PSIsContainer -or ($database.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid library database' }
        Stop-Player
        Start-Player $database.DirectoryName
    }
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
