param(
    [Parameter(Mandatory)][string]$Broker,
    [Parameter(Mandatory)][string]$Builder,
    [Parameter(Mandatory)][string]$Desktop,
    [switch]$Apply
)

$ErrorActionPreference = 'Stop'
$root = Join-Path $env:ProgramData 'MBRC-Runner'
$runner = Join-Path (Split-Path $PSScriptRoot) 'mbrc-runner.exe'
$accounts = @($Broker, $Builder, $Desktop)
$users = foreach ($account in $accounts) {
    if ($account -notmatch '^[A-Za-z0-9._-]+$') { throw 'Expected a local account name' }
    Get-LocalUser -Name $account -ErrorAction Stop
}
if (@($users.SID.Value | Sort-Object -Unique).Count -ne 3) { throw 'Three distinct local accounts required' }
$admins = Get-LocalGroupMember -SID 'S-1-5-32-544' -ErrorAction Stop
foreach ($user in $users) {
    if ($admins.SID.Value -contains $user.SID.Value) { throw "Administrator role rejected for $($user.Name)" }
}
if (Test-Path -LiteralPath $root) { throw "Refusing to reuse $root" }
if (!(Test-Path -LiteralPath $runner -PathType Leaf)) { throw 'Run the installed copy of this script' }
if ([IO.DriveInfo]::new([IO.Path]::GetPathRoot($root)).DriveType -ne 'Fixed') { throw 'Local fixed drive required' }
if ((Get-Item -LiteralPath $env:ProgramData -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected ProgramData reparse point' }
Write-Host "New root $root"
Write-Host "Broker $Broker reads broker identities"
Write-Host "Builder $Builder reads its loopback identity and modifies store and tools"
Write-Host "Desktop $Desktop retains its existing installation"
if (!$Apply) { return }
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Administrator required' }

function New-ProtectedDirectory([string]$Path) {
    $directory = New-Item -Path $Path -ItemType Directory -ErrorAction Stop
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($id in 'S-1-5-18', 'S-1-5-32-544') {
        $sid = [Security.Principal.SecurityIdentifier]::new($id)
        $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
    }
    $acl.SetOwner([Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'))
    Set-Acl -LiteralPath $directory.FullName -AclObject $acl
}

function Grant-Role([string]$Path, $User, [string]$Rights) {
    $acl = Get-Acl -LiteralPath $Path
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($User.SID, $Rights, 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
    Set-Acl -LiteralPath $Path -AclObject $acl
}

function Invoke-Runner {
    & $runner @args
    if ($LASTEXITCODE -ne 0) { throw 'Identity setup failed' }
}

New-ProtectedDirectory $root
foreach ($name in 'broker', 'builder', 'store', 'tools') {
    New-ProtectedDirectory (Join-Path $root $name)
}
$client = Join-Path $root 'broker\client'
$server = Join-Path $root 'builder\server'
$clientHash = Invoke-Runner quic-init $client client
$serverHash = Invoke-Runner quic-init $server server
Invoke-Runner quic-enroll $server "$client\identity.der" $clientHash
Invoke-Runner quic-enroll $client "$server\identity.der" $serverHash
Invoke-Runner quic-init "$root\broker\external" server
Grant-Role "$root\broker" $users[0] 'ReadAndExecute'
Grant-Role "$root\builder" $users[1] 'ReadAndExecute'
Grant-Role "$root\store" $users[1] 'Modify'
Grant-Role "$root\tools" $users[1] 'Modify'
