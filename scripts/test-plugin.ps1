param([string]$Installer = "$PSScriptRoot\install-plugin.ps1")
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$names = 'mb_remote.dll','mbrc_core.dll','mbrc-helper.exe'
function Assert-Version($Version) {
    foreach ($name in $names) {
        if ([IO.File]::ReadAllText("$root\Plugins\$name") -ne "$Version-$name") { throw "Unexpected $name" }
    }
}
function Assert-Rejected {
    try { & $Installer @options } catch { Write-Host $_.Exception.Message; return }
    throw 'Unexpected success'
}
try {
    [IO.Directory]::CreateDirectory("$root\Plugins") | Out-Null
    [IO.Directory]::CreateDirectory("$root\bundle") | Out-Null
    [IO.File]::WriteAllText("$root\MusicBee.exe",'synthetic')
    $hashes = foreach ($name in $names) {
        [IO.File]::WriteAllText("$root\Plugins\$name","old-$name")
        [IO.File]::WriteAllText("$root\bundle\$name","new-$name")
        (Get-FileHash "$root\bundle\$name").Hash
    }
    $report = "$root\report.json"
    @{job=@{id='job-abc123';passed=$true;plugin_sha256=$hashes}} | ConvertTo-Json -Depth 4 | Set-Content $report -Encoding Ascii
    $options = @{PortableRoot=$root;Bundle="$root\bundle";Report=$report;ReportSha256=('0'*64)}
    Assert-Rejected
    $options.ReportSha256 = (Get-FileHash $report).Hash
    $state = [IO.Directory]::CreateDirectory("$root\.mbrc-plugin")
    [IO.File]::WriteAllText("$state\pending","test")
    Assert-Rejected
    [IO.File]::Delete("$state\pending")
    [IO.File]::WriteAllText("$state\state.json",'{"original":["a","b","c"]}')
    Assert-Rejected
    [IO.File]::Delete("$state\state.json")
    & $Installer @options -WhatIf
    Assert-Version old
    [IO.File]::WriteAllText("$root\bundle\mb_remote.dll",'changed')
    Assert-Rejected
    [IO.File]::WriteAllText("$root\bundle\mb_remote.dll",'new-mb_remote.dll')
    $lock = [IO.File]::Open("$root\Plugins\mbrc_core.dll",'Open','Read','Read')
    try { Assert-Rejected } finally { $lock.Dispose() }
    Assert-Version old
    if (!(Get-ChildItem "$root\.mbrc-backups\MBRC-Backup-*\staging\mb_remote.dll.failed")) { throw 'Rollback not exercised' }
    $result = & $Installer @options
    Assert-Version new
    & $Installer -Restore -PortableRoot $root -Bundle $result.Backup -Report $result.Report -ReportSha256 $result.ReportSha256 | Out-Null
    Assert-Version old
    $store = "$root\.mbrc-backups"
    $legacy = Split-Path -Leaf $result.Backup
    [IO.Directory]::Move($result.Backup,"$root\$legacy")
    $pending = & $Installer @options
    foreach ($index in 1..4) {
        $saved = & $Installer @options
        & $Installer -Complete -PortableRoot $root -Bundle $saved.Backup -Report $saved.Report -ReportSha256 $saved.ReportSha256
        if (Test-Path -LiteralPath "$($saved.Backup)\staging") { throw 'Duplicate staging files retained' }
        if ($index -eq 1) {
            $first = $saved.Backup
            [IO.File]::SetLastWriteTimeUtc("$first\ready",[DateTime]::UtcNow.AddDays(-1))
        }
    }
    if ((Test-Path -LiteralPath $first) -or @(Get-ChildItem "$store\*\ready").Count -ne 3) { throw 'Rotation failed' }
    if (!(Test-Path -LiteralPath $pending.Backup)) { throw 'Unconfirmed backup lost' }
    if (!(Get-ChildItem "$store\*\staging\mb_remote.dll.failed")) { throw 'Rollback evidence lost' }
    & $Installer -PortableRoot $root -RemoveLegacy $legacy -WhatIf
    if (!(Test-Path -LiteralPath "$root\$legacy")) { throw 'Legacy backup lost' }
    [IO.File]::WriteAllText("$root\$legacy\extra",'keep')
    $rejected = $false
    try { & $Installer -PortableRoot $root -RemoveLegacy $legacy } catch { $rejected = $true }
    if (!$rejected) { throw 'Unexpected legacy contents accepted' }
    [IO.File]::Delete("$root\$legacy\extra")
    & $Installer -PortableRoot $root -RemoveLegacy $legacy
    if (Test-Path -LiteralPath "$root\$legacy") { throw 'Legacy cleanup failed' }
    & $Installer -Restore -PortableRoot $root -Bundle $saved.Backup -Report $saved.Report -ReportSha256 $saved.ReportSha256 | Out-Null
    Assert-Version new
    'Plugin installation, rotation and rollback passed'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
