param(
    [Parameter(Mandatory)][string]$PortableRoot,
    [Parameter(Mandatory)][ipaddress]$Address,
    [string]$Share,
    [ValidatePattern('^[A-Za-z]$')][string]$Drive = 'Z'
)
$ErrorActionPreference = 'Stop'
$runner = Join-Path (Split-Path $PSScriptRoot) 'mbrc-runner.exe'
$account = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($account)
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or ![Diagnostics.Process]::GetCurrentProcess().SessionId) { throw 'Use an interactive limited desktop account' }
if ($Address.AddressFamily -ne 'InterNetwork') { throw 'Use the VM IPv4 address' }
$private = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'MBRC-Runner'
$identity = Join-Path $private 'desktop'
[IO.Directory]::CreateDirectory($private) | Out-Null
if (!(Test-Path -LiteralPath "$identity\peer.der")) {
    Write-Host 'Pair a dedicated desktop client on Linux using mbrc-runner pair <desktop-identity> client'
    & $runner pair $identity server
    if ($LASTEXITCODE) { throw 'Desktop pairing failed' }
}
$mapped = $false
try {
    if ($Share) {
        if ($Share -notmatch '^\\\\[^\\/]+\\[^\\/]+$') { throw 'Expected a direct UNC share' }
        $user = Read-Host 'Read-only NAS account'
        if (!$user) { throw 'Account required' }
        & "$env:SystemRoot\System32\net.exe" use "${Drive}:" $Share '*' "/user:$user" '/persistent:no'
        if ($LASTEXITCODE) { throw 'Mapping failed' }
        $mapped = $true
    }
    if (Test-Path -LiteralPath (Join-Path (Split-Path $runner) 'desktop-listener.enabled') -PathType Leaf) {
        $runner = Join-Path (Split-Path $runner) 'mbrc-desktop.exe'
    }
    & $runner quic-desktop "${Address}:44335" $identity $PortableRoot
    if ($LASTEXITCODE) { throw 'Desktop companion stopped' }
} finally {
    if ($mapped) { & "$env:SystemRoot\System32\net.exe" use "${Drive}:" /delete }
}
