param([switch]$Rollback, [ValidatePattern('^[0-9a-f]{64}$')][string]$Apply)

$ErrorActionPreference = 'Stop'
$root = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'MusicBee Remote Runner'
if ($PSCommandPath -ne "$root\scripts\update-runner.ps1") { throw 'Use the installed tray in Program Files.' }
$runner = "$root\mbrc-runner.exe"
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($admin -ne [bool]$Apply) { throw 'Start the tray as a regular desktop user.' }
$base = if ($admin) { $root } else { [IO.Path]::GetTempPath() }
$dir = Join-Path $base ([guid]::NewGuid().ToString())
$file = "$dir\runner-setup.exe"
$repo = 'musicbeeremote/mbrc-runner'
$flags = @('update','--stage')
if ($Rollback) { $flags += '--rollback' }
try {
    New-Item -ItemType Directory -Path $dir | Out-Null
    Push-Location -LiteralPath $dir
    try {
        $json = & $runner @flags
        if ($LASTEXITCODE -ne 0) { throw 'No verified change available. Check the release, network and rollback record.' }
        $release = $json | ConvertFrom-Json
    } finally { Pop-Location }
    $digest = $release.sha256
    if ($digest -cnotmatch '^[0-9a-f]{64}$' -or (Get-FileHash -LiteralPath $file).Hash -ne $digest) { throw 'Installer mismatch' }
    if ($admin) {
        if ($Apply -ne $digest) { throw 'Release changed during approval' }
        $process = Start-Process -FilePath $file -WorkingDirectory $dir -Wait -PassThru
        if ($process.ExitCode -ne 0 -or (& $runner --version) -ne "mbrc-runner $($release.version)") { throw 'Installation cancelled or failed' }
        Set-Content -LiteralPath "$root\previous-version" -Value $release.current -Encoding ASCII
    } else {
        $gh = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'GitHub CLI\gh.exe'
        $env:GH_HOST = 'github.com'
        $tag = "v$($release.version)"
        $commit = & $gh api "repos/$repo/commits/$tag" --jq .sha
        if ($LASTEXITCODE -ne 0 -or $commit -cnotmatch '^[0-9a-f]{40}$') { throw 'Release commit unavailable' }
        $handle = [IO.File]::OpenRead($file)
        try {
            if ((Get-FileHash -LiteralPath $file).Hash -ne $digest) { throw 'Staged file changed' }
            & $gh attestation verify $file --repo $repo --signer-workflow "$repo/.github/workflows/ci.yml" --source-ref "refs/tags/$tag" --source-digest $commit --deny-self-hosted-runners
            if ($LASTEXITCODE -ne 0) { throw 'Provenance verification failed' }
        } finally { $handle.Dispose() }
        Add-Type -AssemblyName System.Windows.Forms
        if ([Windows.Forms.MessageBox]::Show("Install verified $tag over $($release.current)?", 'MusicBee Remote Runner', 'YesNo') -eq 'Yes') {
            $arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Apply $digest"
            if ($Rollback) { $arguments += ' -Rollback' }
            $child = Start-Process "$PSHOME\powershell.exe" -WorkingDirectory $root -ArgumentList $arguments -Verb RunAs -Wait -PassThru
            if ($child.ExitCode -ne 0) { throw 'Update did not complete. Check the installed version.' }
        }
    }
} catch {
    Write-Warning $_.Exception.Message
    Read-Host 'Press Enter to close' | Out-Null
    exit 1
} finally {
    if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
    if (Test-Path -LiteralPath $dir) { [IO.Directory]::Delete($dir) }
    if (!$admin -and (Test-Path "$root\mbrc-tray.exe")) { Start-Process "$root\mbrc-tray.exe" }
}
