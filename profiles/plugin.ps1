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
        $reserve = 4GB
        if ($null -ne $env:MBRC_MIN_FREE_GIB) {
            if ($env:MBRC_MIN_FREE_GIB -notmatch '^[0-9]+$' -or [decimal]$env:MBRC_MIN_FREE_GIB -lt 1 -or [decimal]$env:MBRC_MIN_FREE_GIB -gt 17179869183) { throw 'Invalid MBRC_MIN_FREE_GIB' }
            $reserve = [decimal]$env:MBRC_MIN_FREE_GIB * 1GB
        }
        if ($free -lt $reserve) { throw "Verification has $free available bytes and requires $reserve bytes" }
        foreach ($tool in 'cargo', 'rustup', 'dotnet', 'git', 'fnm') {
            if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "Missing tool $tool" }
        }
        $targets = & "$tools\cargo\bin\rustup.exe" target list --installed
        if ($LASTEXITCODE -or 'i686-pc-windows-msvc' -notin $targets) { throw 'Install the i686-pc-windows-msvc target for the pinned Rust toolchain' }
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        $msbuild = $null
        if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
            $msbuild = & $vswhere -latest -prerelease -products * -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1
        }
        if (!$msbuild -or !(Test-Path -LiteralPath $msbuild -PathType Leaf)) {
            $candidates = foreach ($base in $env:ProgramFiles,${env:ProgramFiles(x86)}) {
                foreach ($year in '18','2022') {
                    foreach ($edition in 'Community','Professional','Enterprise','BuildTools') {
                        "$base\Microsoft Visual Studio\$year\$edition\MSBuild\Current\Bin\MSBuild.exe"
                    }
                }
            }
            if (!($candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1)) { throw 'Install the MSBuild component of Visual Studio or Build Tools' }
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
