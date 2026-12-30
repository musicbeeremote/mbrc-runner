[CmdletBinding(SupportsShouldProcess, ConfirmImpact='Medium', DefaultParameterSetName='Install')]
param(
    [Parameter(ParameterSetName='Install')][switch]$Restore,
    [Parameter(Mandatory,ParameterSetName='Complete')][switch]$Complete,
    [Parameter(Mandatory,ParameterSetName='Legacy')][ValidatePattern('^MBRC-Backup-[a-f0-9]{32}\z')][string]$RemoveLegacy,
    [Parameter(Mandatory)][string]$PortableRoot,
    [Parameter(Mandatory,ParameterSetName='Install')][Parameter(Mandatory,ParameterSetName='Complete')][string]$Bundle,
    [Parameter(Mandatory,ParameterSetName='Install')][Parameter(Mandatory,ParameterSetName='Complete')][string]$Report,
    [Parameter(Mandatory,ParameterSetName='Install')][Parameter(Mandatory,ParameterSetName='Complete')][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ReportSha256
)

$ErrorActionPreference = 'Stop'
$names = 'mb_remote.dll', 'mbrc_core.dll', 'mbrc-helper.exe'

function Get-LocalItem([string]$Path, [bool]$Directory) {
    if ($Path -notmatch '^[a-zA-Z]:[\\/]' -or $Path.Substring(2).Contains(':')) { throw 'Expected an absolute local path' }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -ne $Directory -or [IO.DriveInfo]::new($item.PSDrive.Root).DriveType -ne 'Fixed') { throw "Invalid local path: $Path" }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point: $Path" }
    $parent = if ($Directory) { $item.Parent } else { $item.Directory }
    for ($entry = $parent; $null -ne $entry; $entry = $entry.Parent) {
        if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Reparse point: $Path" }
    }
    $item.FullName
}

function Get-Digest([string]$Path) {
    $file = Get-LocalItem $Path $false
    $size = [IO.FileInfo]::new($file).Length
    if ($size -lt 1 -or $size -gt 64MB) { throw "Invalid file size: $file" }
    (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
}

function Assert-Stopped {
    foreach ($process in Get-Process -Name MusicBee -ErrorAction SilentlyContinue) {
        if (!$process.Path -or $process.Path -eq $exe) { throw 'Close MusicBee before installing' }
    }
}

$root = Get-LocalItem $PortableRoot $true
$exe = Get-LocalItem "$root\MusicBee.exe" $false
$plugins = Get-LocalItem "$root\Plugins" $true
$store = "$root\.mbrc-backups"

function Open-InstallLock {
    [IO.FileStream]::new("$root\.mbrc-install.lock",[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None,4096,[IO.FileOptions]::DeleteOnClose)
}

function Test-Backup([string]$Path, [string]$Pin, [bool]$Staged) {
    $null = Get-LocalItem $Path $true
    $receiptPath = "$Path\restore.json"
    if ((Get-Digest $receiptPath) -ne $Pin) { return $false }
    $data = [IO.File]::ReadAllText($receiptPath) | ConvertFrom-Json
    if ($data.portable -isnot [string] -or $data.portable -ne $root -or
        $data.restore_sha256 -isnot [array] -or $data.restore_sha256.Count -ne 3) { return $false }
    if (@(Get-ChildItem -LiteralPath $Path -Force).Count -ne 5) { return $false }
    if ($Staged) {
        $null = Get-LocalItem "$Path\staging" $true
        if (@(Get-ChildItem -LiteralPath "$Path\staging" -Force).Count -ne 3) { return $false }
    }
    for ($i=0; $i -lt 3; $i++) {
        $name = $names[$i]
        $hash = Get-Digest "$Path\$name"
        if ($hash -ne $data.restore_sha256[$i]) { return $false }
        if ($Staged -and (Get-Digest "$Path\staging\$name.previous") -ne $hash) { return $false }
    }
    return $true
}

function Remove-Staging([string]$Path) {
    foreach ($name in $names) { [IO.File]::Delete("$Path\staging\$name.previous") }
    [IO.Directory]::Delete("$Path\staging")
}

function Remove-BackupFiles([string]$Path) {
    foreach ($name in $names) { [IO.File]::Delete("$Path\$name") }
    [IO.File]::Delete("$Path\restore.json")
    [IO.Directory]::Delete($Path)
}

function Complete-Backup {
    $null = Get-LocalItem $store $true
    $path = Get-LocalItem $Bundle $true
    if ([IO.Path]::GetDirectoryName($path) -ne $store -or
        [IO.Path]::GetFileName($path) -notmatch '^MBRC-Backup-[a-f0-9]{32}$' -or
        $Report -ne "$path\restore.json" -or !(Test-Backup $path $ReportSha256 $true)) { throw 'Unexpected backup' }
    Remove-Staging $path
    $marker = "$path\ready"
    $stream = [IO.File]::Open($marker,'CreateNew','Write','None')
    try { $stream.Write([Text.Encoding]::ASCII.GetBytes($ReportSha256),0,64) } finally { $stream.Dispose() }
    $previous = foreach ($dir in Get-ChildItem -LiteralPath $store -Directory -Force) {
        if ($dir.FullName -eq $path -or $dir.Name -notmatch '^MBRC-Backup-[a-f0-9]{32}$' -or
            ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        $file = "$($dir.FullName)\ready"
        if (!(Test-Path -LiteralPath $file)) { continue }
        $null = Get-LocalItem $file $false
        $item = Get-Item -LiteralPath $file -Force
        if ($item.Length -ne 64) { throw 'Invalid backup marker' }
        $pin = [IO.File]::ReadAllText($file)
        if (!(Test-Backup $dir.FullName $pin $false)) { throw 'Unexpected backup contents' }
        $item
    }
    foreach ($item in ($previous | Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 2)) {
        [IO.File]::Delete($item.FullName)
        Remove-BackupFiles $item.DirectoryName
    }
}

if ($Complete -or $RemoveLegacy) {
    $target = if ($Complete) { $store } else { "$root\$RemoveLegacy" }
    if (!$PSCmdlet.ShouldProcess($target, $PSCmdlet.ParameterSetName)) { return }
    $lock = Open-InstallLock
    try {
        if (Test-Path -LiteralPath "$root\.mbrc-plugin\pending") { throw 'Plugin switch in progress' }
        if ($Complete) { Complete-Backup }
        else {
            Assert-Stopped
            $null = Get-LocalItem $target $true
            $pin = Get-Digest "$target\restore.json"
            if (!(Test-Backup $target $pin $true)) { throw 'Unexpected legacy backup' }
            Remove-Staging $target
            Remove-BackupFiles $target
        }
    } finally { $lock.Dispose() }
    return
}

$source = Get-LocalItem $Bundle $true
$receipt = Get-LocalItem $Report $false
if ([IO.FileInfo]::new($receipt).Length -gt 16MB) { throw 'Report too large' }
$bytes = [IO.File]::ReadAllBytes($receipt)
$sha = [Security.Cryptography.SHA256]::Create()
try { $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-','') } finally { $sha.Dispose() }
if ($digest -ne $ReportSha256) { throw 'Report digest mismatch' }
$record = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
if ($Restore) {
    if ($record.portable -ne $root -or $source -ne [IO.Path]::GetDirectoryName($receipt)) { throw 'Wrong backup location' }
    $expected = $record.restore_sha256
    $action = "Restore $source"
} else {
    if ($record.job.passed -isnot [bool] -or !$record.job.passed -or $record.job.id -cnotmatch '^job-[A-Za-z0-9]{6}$') { throw 'Expected a successful verification' }
    $expected = $record.job.plugin_sha256
    $action = "Install $($record.job.id)"
}
if ($expected -isnot [array] -or $expected.Count -ne 3) { throw 'Missing plugin hashes' }
$old = @()
for ($i=0; $i -lt 3; $i++) {
    $name = $names[$i]
    if ($expected[$i] -isnot [string] -or $expected[$i] -notmatch '^[a-f0-9]{64}$' -or (Get-Digest "$source\$name") -ne $expected[$i]) { throw "Bundle mismatch: $name" }
    $old += Get-Digest "$plugins\$name"
}
if (!$PSCmdlet.ShouldProcess($plugins, $action)) { return }
Assert-Stopped
$lock = Open-InstallLock
try {
    $switch = "$root\.mbrc-plugin"
    if (Test-Path -LiteralPath "$switch\pending") { throw 'Plugin switch in progress' }
    if ((Test-Path -LiteralPath "$switch\state.json") -and (Get-Content -Raw -LiteralPath "$switch\state.json" | ConvertFrom-Json).original) { throw 'Restore the archived plugin first' }
    [IO.Directory]::CreateDirectory($store) | Out-Null
    $store = Get-LocalItem $store $true
    $backup = Join-Path $store ('MBRC-Backup-' + [guid]::NewGuid().ToString('N'))
    $stage = Join-Path $backup 'staging'
    [IO.Directory]::CreateDirectory($stage) | Out-Null
    for ($i=0; $i -lt 3; $i++) {
        $name = $names[$i]
        [IO.File]::Copy("$plugins\$name","$backup\$name")
        [IO.File]::Copy("$source\$name","$stage\$name")
        if ((Get-Digest "$backup\$name") -ne $old[$i] -or (Get-Digest "$stage\$name") -ne $expected[$i]) { throw 'Files changed during staging' }
    }
    $receiptPath = "$backup\restore.json"
    $json = @{portable=$root;restore_sha256=$old} | ConvertTo-Json
    [IO.File]::WriteAllText($receiptPath,$json)
    $pin = Get-Digest $receiptPath
    Write-Host "Backup $backup"
    Write-Host "Restore report SHA256 $pin"
    $changed = 0
    try {
        foreach ($name in $names) {
            Assert-Stopped
            if ((Get-Digest "$plugins\$name") -ne $old[$changed]) { throw 'Installed file changed' }
            [IO.File]::Replace("$stage\$name","$plugins\$name","$stage\$name.previous")
            $changed++
            if ((Get-Digest "$plugins\$name") -ne $expected[$changed-1]) { throw 'Installed digest mismatch' }
        }
    } catch {
        $failure = $_
        $errors = @()
        while ($changed -gt 0) {
            $changed--
            $name = $names[$changed]
            try {
                [IO.File]::Replace("$stage\$name.previous","$plugins\$name","$stage\$name.failed")
                if ((Get-Digest "$plugins\$name") -ne $old[$changed]) { throw 'Restore digest mismatch' }
            } catch { $errors += $name }
        }
        if ($errors.Count) { throw "Rollback incomplete for $errors. Keep MusicBee closed. Backup $backup" }
        throw $failure
    }
    [pscustomobject]@{Backup=$backup; Report=$receiptPath; ReportSha256=$pin}
} finally { $lock.Dispose() }
