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
foreach ($path in 'profiles\plugin.ps1', 'scripts\setup.ps1', 'scripts\start-desktop.ps1', 'scripts\desktop-action.ps1', 'scripts\register-quic.ps1', 'scripts\initialize-roles.ps1', 'scripts\new-test-tracks.ps1', 'scripts\install-plugin.ps1', 'docs\isolation.md', 'docs\setup.md') {
    if ((Get-FileHash "$root\$path").Hash -ne (Get-FileHash $path).Hash) { throw "File mismatch $path" }
}
foreach ($file in Get-ChildItem "$root\scripts\*.ps1") {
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
if ((Get-Content "$root\profiles\tools.txt") -ne 'synthetic') { throw 'Operator settings removed' }
