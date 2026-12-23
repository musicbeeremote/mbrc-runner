param([switch]$Doctor)
$ErrorActionPreference = 'Stop'
$install = Split-Path $PSScriptRoot
$runner = Join-Path $install 'mbrc-runner.exe'
$data = Join-Path $env:ProgramData 'MBRC-Runner'
$profilePath = Join-Path $install 'profiles\plugin.ps1'
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Use administrator PowerShell' }

function Show-Checks {
    & $runner --version
    foreach ($path in 'broker\external\peer.der','broker\client\peer.der','builder\server\peer.der','store','tools\cargo\bin\cargo.exe','tools\bin\fnm.exe') {
        [pscustomobject]@{Check=$path;Present=(Test-Path -LiteralPath "$data\$path")}
    }
    Get-ScheduledTask -TaskName 'MBRC-Runner-*' -ErrorAction SilentlyContinue | Format-Table TaskName,State
    Get-NetUDPEndpoint -LocalPort 44333,44334,44335 -ErrorAction SilentlyContinue | Format-Table LocalAddress,LocalPort,OwningProcess
    Get-NetFirewallRule -Name 'MBRC-Runner-*' -ErrorAction SilentlyContinue | Get-NetFirewallAddressFilter | Format-Table LocalAddress,RemoteAddress
}
function Read-Address($Prompt) {
    $value = [ipaddress](Read-Host $Prompt)
    if ($value.AddressFamily -ne 'InterNetwork' -or $value.GetAddressBytes()[0] -in 0,127 -or $value.GetAddressBytes()[0] -ge 224) { throw 'Expected a unicast IPv4 address' }
    $value.IPAddressToString
}
function Add-Endpoint($Role,$Port) {
    $name = "MBRC-Runner-$Role"
    if (Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue) { throw "Rule $name exists. Inspect it before changing access." }
    New-NetFirewallRule -Name $name -DisplayName $name -Action Allow -Direction Inbound -Protocol UDP -Program $runner -LocalAddress $local -RemoteAddress $client -LocalPort $Port -Profile Private | Out-Null
}
function Read-Account($Role) {
    $user = Read-Host "Local limited $Role account"
    if ($user -notmatch '^[a-zA-Z0-9._-]+$') { throw 'Expected a local account name' }
    if (!(Get-LocalUser -Name $user -ErrorAction SilentlyContinue)) {
        if ((Read-Host "Create limited local account $user ? Type create") -ne 'create') { throw 'Cancelled' }
        $password = Read-Host "New password for $user" -AsSecureString
        $created = New-LocalUser -Name $user -Password $password
        Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $created
    }
    $user
}
Show-Checks
if ($Doctor) { return }
$mode = Read-Host 'Choose initialize, workers, desktop or quit'
if ($mode -eq 'initialize') {
    if (Test-Path -LiteralPath $data) { throw 'Existing installation. Use workers or desktop.' }
    $roles = @{Broker=Read-Account Broker;Builder=Read-Account Builder;Desktop=Read-Account Desktop}
    & "$PSScriptRoot\initialize-roles.ps1" @roles
    if ((Read-Host 'Type initialize to create protected directories and identities') -ne 'initialize') { return }
    & "$PSScriptRoot\initialize-roles.ps1" @roles -Apply
    Set-Content -LiteralPath "$install\profiles\tools.txt" -Value "$data\tools" -Encoding UTF8
    Write-Host 'Provision the builder tools and batch logon rights as described in docs\isolation.md, then run workers.'
    return
}
if ($mode -notin 'workers','desktop') { return }
$local = Read-Address 'Windows VM IPv4 address'
$client = Read-Address 'Linux peer IPv4 address'
$interface = Get-NetIPAddress -IPAddress $local -AddressFamily IPv4
if ((Get-NetConnectionProfile -InterfaceIndex $interface.InterfaceIndex).NetworkCategory -ne 'Private') { throw 'Use a trusted private network' }
if ($mode -eq 'desktop') {
    if ((Read-Host "Allow only $client to reach $runner at ${local}:44335 UDP? Type allow") -ne 'allow') { return }
    Add-Endpoint Desktop 44335
    Write-Host 'Run scripts\start-desktop.ps1 in the limited desktop session.'
    return
}
if (!(Test-Path "$data\builder\server\peer.der") -or !(Test-Path "$data\tools\cargo\bin\cargo.exe") -or !(Test-Path "$data\tools\bin\fnm.exe")) { throw 'Finish initialization and tool provisioning first' }
if (!(Test-Path "$data\broker\external\peer.der")) {
    & $runner pair "$data\broker\external" server
    if ($LASTEXITCODE) { throw 'Broker pairing failed' }
}
foreach ($role in 'Builder','Broker') {
    $folder = "$data\$role"
    $rules = (Get-Acl -LiteralPath $folder).GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
    $members = @($rules | Where-Object { $_.IdentityReference.Value -notin 'S-1-5-18','S-1-5-32-544' })
    if ($members.Count -ne 1) { throw "Inspect $role ACL" }
    $user = Get-LocalUser -SID $members[0].IdentityReference
    $account = "$env:COMPUTERNAME\$($user.Name)"
    $task = Get-ScheduledTask -TaskName "MBRC-Runner-$role" -ErrorAction SilentlyContinue
    if ($task) {
        if ($task.State -ne "Running" -or $task.Actions.Execute -ne $runner) { throw "Inspect existing $role task before retrying" }
        Write-Host "Keeping running $role task"
        continue
    }
    $options = @{Role=$role;Account=$account;Runner=$runner}
    if ($role -eq 'Builder') {
        $options += @{Store="$data\store";BuildProfile=$profilePath;Identity="$folder\server";Address='127.0.0.1:44334'}
    } else {
        $options += @{Identity="$folder\external";BrokerClient="$folder\client";Address="${local}:44333"}
    }
    & "$PSScriptRoot\register-quic.ps1" @options
    if ((Read-Host "Type register to install $role for $account") -ne 'register') { return }
    $credential = Get-Credential -UserName $account -Message "Register $role startup task"
    & "$PSScriptRoot\register-quic.ps1" @options -Credential $credential -Apply
}
if ((Read-Host "Allow only $client to reach $runner at ${local}:44333 UDP? Type allow") -eq 'allow') { Add-Endpoint Broker 44333 }
Show-Checks
