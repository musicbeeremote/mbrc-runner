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
    if (!(Get-ChildItem "$root\MBRC-Backup-*\staging\mb_remote.dll.failed")) { throw 'Rollback not exercised' }
    $result = & $Installer @options
    Assert-Version new
    & $Installer -Restore -PortableRoot $root -Bundle $result.Backup -Report $result.Report -ReportSha256 $result.ReportSha256 | Out-Null
    Assert-Version old
    'Plugin installation and rollback passed'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
