$ErrorActionPreference = 'Stop'
$root = Join-Path $env:ProgramFiles 'MusicBee Remote Runner'
$registry = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\mbrc-runner'
if ((Test-Path $root) -or (Test-Path $registry)) { throw 'Existing installation' }
$installer = Get-Item 'target/dist/*-setup.exe'
$zip = Get-Item 'target/dist/*.zip'
$hash = (Get-FileHash $env:BINARY).Hash
$version = & $env:BINARY --version
if ($LASTEXITCODE -ne 0) { throw 'Binary failed' }
Expand-Archive $zip.FullName -DestinationPath 'target/unpacked'
$portable = Get-Item 'target/unpacked/*/mbrc-runner.exe'
if ((Get-FileHash $portable.FullName).Hash -ne $hash) { throw 'Portable binary mismatch' }
$notices = Join-Path $portable.DirectoryName 'THIRD-PARTY-NOTICES.txt'
if (!(Select-String -Path $notices -SimpleMatch 'aws-lc-sys v' -Quiet)) { throw 'Missing license notices' }
$process = Start-Process $installer.FullName -ArgumentList '/S' -Wait -PassThru
if ($process.ExitCode -ne 0) { throw 'Installation failed' }
if ((Get-FileHash "$root\THIRD-PARTY-NOTICES.txt").Hash -ne (Get-FileHash $notices).Hash) { throw 'Notice mismatch' }
if ((Get-FileHash "$root\mbrc-runner.exe").Hash -ne $hash) { throw 'Installed binary mismatch' }
if ((& "$root\mbrc-runner.exe" --version) -ne $version) { throw 'Version mismatch' }
if ((Get-ItemProperty $registry).DisplayVersion -ne $version.Split(' ')[1]) { throw 'Registry mismatch' }
& "$PSScriptRoot\test-plugin.ps1" -Installer "$root\scripts\install-plugin.ps1"
$roles = @{
    'mbrc-runner.exe'=''
    'mbrc-broker.exe'=' Broker'
    'mbrc-builder.exe'=' Builder'
    'mbrc-desktop.exe'=' Desktop Listener'
    'mbrc-worker.exe'=' Worker'
    'mbrc-tray.exe'=' Tray Launcher'
    'mbrc-tray-agent.exe'=' Tray'
}
foreach ($binary in $roles.Keys) {
    $expected = (Get-FileHash "target/release/$binary").Hash
    foreach ($directory in $root,$portable.DirectoryName) {
        if ((Get-FileHash (Join-Path $directory $binary)).Hash -ne $expected) { throw "Binary mismatch for $binary" }
    }
    $info = (Get-Item "$root\$binary").VersionInfo
    $description = 'MusicBee Remote Runner' + $roles[$binary]
    if ($info.FileDescription -ne $description -or $info.OriginalFilename -ne $binary -or
        $info.ProductName -ne 'MusicBee Remote Runner' -or $info.CompanyName -ne 'MusicBee Remote' -or
        $info.FileVersion -ne $version.Split(' ')[1] -or $info.ProductVersion -ne $info.FileVersion) {
        throw "Unexpected version resource for $binary"
    }
    $lock = [IO.File]::OpenRead("$root\$binary")
    try {
        $blocked = Start-Process $installer.FullName -ArgumentList '/S' -Wait -PassThru
        if ($blocked.ExitCode -ne 32) { throw "Expected busy installer for $binary" }
    } finally { $lock.Dispose() }
}
if (Test-Path "$root\previous-version") { throw 'Unexpected rollback on first install' }
Set-ItemProperty $registry -Name DisplayVersion -Value '0.6.0'
$upgrade = Start-Process $installer.FullName -ArgumentList '/S' -Wait -PassThru
if ($upgrade.ExitCode -ne 0 -or (Get-Content "$root\previous-version" -Raw) -ne '0.6.0') { throw 'Rollback receipt missing' }
if ((Get-ItemProperty $registry).DisplayVersion -ne $version.Split(' ')[1]) { throw 'Upgrade version mismatch' }
$tray = Join-Path $root 'mbrc-tray.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'MusicBee Remote Runner\MusicBee Remote Runner Tray.lnk'
$diagnostics = Join-Path (Split-Path $shortcut) 'Tray diagnostics.lnk'
if (!(Test-Path -LiteralPath $diagnostics)) { throw 'Tray diagnostics shortcut missing' }
if (!(Test-Path -LiteralPath $shortcut)) { throw 'Tray shortcut missing' }
foreach ($program in $tray,"$root\mbrc-tray-agent.exe") {
    $check = Start-Process $program -ArgumentList '--self-test' -PassThru
    if (!$check.WaitForExit(15000) -or $check.ExitCode -ne 0) { throw "Native tray test failed for $program" }
}
& powershell.exe -STA -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$root\scripts\tray-dialog.ps1" Test
if ($LASTEXITCODE) { throw 'Tray settings dialog test failed' }
[void][scriptblock]::Create((Get-Content "$root\scripts\update-runner.ps1" -Raw))
foreach ($path in 'scripts\update-runner.ps1', 'scripts\tray-dialog.ps1', 'profiles\plugin.ps1', 'scripts\setup.ps1', 'scripts\start-desktop.ps1', 'scripts\desktop-action.ps1', 'scripts\register-quic.ps1', 'scripts\initialize-roles.ps1', 'scripts\install-plugin.ps1', 'docs\isolation.md', 'docs\setup.md') {
    if ((Get-FileHash "$root\$path").Hash -ne (Get-FileHash $path).Hash) { throw "File mismatch $path" }
}
foreach ($file in Get-ChildItem "$root\scripts\*.ps1","$root\profiles\*.ps1") {
    $errors = $null
    [void][Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$null, [ref]$errors)
    if ($errors.Count) { throw "$file $errors" }
}
if ($env:GITHUB_ACTIONS -eq 'true' -and $env:MBRC_TEST_ROLES -eq 'github-hosted') {
    & "$PSScriptRoot\test-roles.ps1" -Install $root
}
Set-Content "$root\profiles\tools.txt" 'synthetic'
$process = Start-Process "$root\uninstall.exe" -ArgumentList '/S' -Wait -PassThru
if ($process.ExitCode -ne 0 -or (Test-Path $registry) -or (Test-Path "$root\mbrc-runner.exe")) { throw 'Uninstall failed' }
if ((Test-Path "$root\previous-version") -or (Test-Path "$root\scripts\update-runner.ps1")) { throw 'Updater uninstall failed' }
if ((Test-Path $tray) -or (Test-Path $shortcut) -or (Test-Path $diagnostics)) { throw 'Tray uninstall failed' }
if ((Get-Content "$root\profiles\tools.txt") -ne 'synthetic') { throw 'Operator settings removed' }
foreach ($binary in $roles.Keys) {
    if (Test-Path (Join-Path $root $binary)) { throw "Uninstall left $binary" }
}
