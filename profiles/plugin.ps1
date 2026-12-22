param(
    [Parameter(Mandatory)]
    [ValidateSet('build', 'rust', 'csharp')]
    [string]$Stage
)

$ErrorActionPreference = 'Stop'
$tools = $env:MBRC_TOOLS
if (Test-Path "$PSScriptRoot\tools.txt") {
    $tools = (Get-Content "$PSScriptRoot\tools.txt" -Raw).Trim()
}
if (-not $tools) { throw 'MBRC_TOOLS is required' }
$env:CARGO_HOME = "$tools\cargo"
$env:RUSTUP_HOME = "$tools\rustup"
$env:FNM_DIR = "$tools\fnm"
$env:COREPACK_HOME = "$tools\corepack"
$env:COREPACK_ENABLE_DOWNLOAD_PROMPT = '0'
$env:NUGET_PACKAGES = "$tools\nuget"
$env:DOTNET_CLI_HOME = "$tools\dotnet"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'
$env:CI = 'true'
$env:PATH = "$tools\cargo\bin;$tools\bin;$env:PATH"

switch ($Stage) {
    'build' {
        $drive = [IO.DriveInfo]::new((Get-Location).Drive.Root)
        if (-not $drive.IsReady) { throw 'Worker disk information unavailable' }
        $free = $drive.AvailableFreeSpace
        Write-Host "Available bytes on worker volume $free"
        if ($free -lt 4GB) { throw 'Less than 4 GiB available for verification' }
        foreach ($tool in 'cargo', 'rustup', 'dotnet', 'git', 'fnm') {
            if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "Missing tool $tool" }
        }
        & "$tools\bin\fnm.exe" env --shell powershell | Out-String | Invoke-Expression
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
        $version = (Get-Content 'packages\web-app\.nvmrc' -Raw).Trim()
        & "$tools\bin\fnm.exe" use $version --install-if-missing
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
        corepack enable
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
        powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File .\build.ps1 -Configuration Release
    }
    'rust' { cargo test --workspace --locked }
    'csharp' { dotnet test tests/csharp/MusicBeeRemote.Core.Tests.csproj --configuration Release --no-build }
}
exit $LASTEXITCODE
