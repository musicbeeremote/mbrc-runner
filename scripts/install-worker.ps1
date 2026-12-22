param(
    [Parameter(Mandatory)][string]$AgentRoot,
    [Parameter(Mandatory)][string]$AuthorizedKeys,
    [Parameter(Mandatory)][string]$Bundle,
    [Parameter(Mandatory)][string]$Key,
    [Parameter(Mandatory)][string]$BinaryHash,
    [Parameter(Mandatory)][string]$ProfileHash,
    [switch]$Apply
)

$ErrorActionPreference = 'Stop'
if ($AgentRoot -notmatch '^[A-Za-z]:\\[a-zA-Z0-9_\\.-]+$') { throw 'Unsupported root' }
if ($Key -notmatch '^ssh-ed25519 [A-Za-z0-9+/=]+$') { throw 'Invalid key' }
$install = Join-Path $AgentRoot 'bin\runner'
$tools = Join-Path $AgentRoot 'tools'
$store = Join-Path $tools 'runner\store'
$binary = Join-Path $Bundle 'mbrc-runner.exe'
$profileFile = Join-Path $Bundle 'plugin.ps1'
$command = "$install\mbrc-runner.exe worker $store --profile $install\plugin.ps1"
$entry = 'restrict,command="' + $command + '" ' + $Key + ' mbrc-runner'
if ((Get-FileHash $binary).Hash -ne $BinaryHash) { throw 'Binary mismatch' }
if ((Get-FileHash $profileFile).Hash -ne $ProfileHash) { throw 'Profile mismatch' }
if (-not (Test-Path $store -PathType Container)) { throw 'Missing worker store' }
$keys = [IO.File]::ReadAllText($AuthorizedKeys)
if ($keys.Contains($Key) -and -not ($keys -split '\r?\n' -ccontains $entry)) { throw 'Key already configured differently' }
Write-Host "Worker destination $install"
Write-Host "Worker data $store"
Write-Host "Restricted key file $AuthorizedKeys"
if (-not $Apply) { return }
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not ([Security.Principal.WindowsPrincipal]::new($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Administrator required' }
if (-not (Test-Path $install)) { New-Item -ItemType Directory -Path $install | Out-Null }
foreach ($file in 'mbrc-runner.exe', 'plugin.ps1') {
    $expected = if ($file -eq 'plugin.ps1') { $ProfileHash } else { $BinaryHash }
    $dest = Join-Path $install $file
    if (Test-Path $dest) {
        if ((Get-FileHash $dest).Hash -ne $expected) { throw "Existing file differs $file" }
    } else {
        $bytes = [IO.File]::ReadAllBytes((Join-Path $Bundle $file))
        $sha = [Security.Cryptography.SHA256]::Create()
        $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '')
        if ($digest -ne $expected) { throw "Bundle changed $file" }
        [IO.File]::WriteAllBytes($dest, $bytes)
    }
}
[IO.File]::WriteAllText("$install\tools.txt", $tools, [Text.Encoding]::ASCII)
if (-not $keys.Contains($Key)) {
    $prefix = if ($keys.Length -and -not $keys.EndsWith("`n")) { "`r`n" } else { '' }
    [IO.File]::AppendAllText($AuthorizedKeys, "$prefix$entry`r`n", [Text.Encoding]::ASCII)
}
Write-Host 'Runner installed'
