param([switch]$Doctor, [ValidateSet('Pause','Resume')][string]$Maintenance)
$ErrorActionPreference = 'Stop'
$install = Split-Path $PSScriptRoot
$runner = Join-Path $install 'mbrc-runner.exe'
$data = Join-Path $env:ProgramData 'MBRC-Runner'
$profilePath = Join-Path $install 'profiles\plugin.ps1'
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Use administrator PowerShell' }

function Get-RoleProgram($Role) {
    Join-Path (Split-Path $runner) "mbrc-$($Role.ToLowerInvariant()).exe"
}

if ($Maintenance) {
    $runner = Join-Path $env:ProgramFiles 'MusicBee Remote Runner\mbrc-runner.exe'
    $store = Join-Path $data 'store'
    $tasks = @{}
    $addresses = @{Builder="127.0.0.1"}
    $ports = @{Builder=44334;Broker=44333}
    foreach ($role in 'Builder','Broker') {
        $task = Get-ScheduledTask -TaskPath '\' -TaskName "MBRC-Runner-$role"
        $action = @($task.Actions)
        if ($action.Count -ne 1 -or $action[0].Execute -notin @($runner,(Get-RoleProgram $role)) -or $task.Principal.RunLevel -ne 'Limited') { throw "Expected a single limited $role task using the CLI or its role executable" }
        $arguments = $action[0].Arguments
        if ($role -eq 'Builder') {
            $expected = 'quic-listen "127.0.0.1:44334" "{0}\builder\server" "{0}\store" --profile "{1}\profiles\plugin.ps1"' -f $data,(Split-Path $runner)
            if ($arguments -ne $expected) { throw 'Unexpected builder configuration' }
        } else {
            if ($arguments -notmatch '^quic-broker "([0-9.]+):44333" ') { throw 'Unexpected broker endpoint' }
            $addresses.Broker = $Matches[1]
            $expected = 'quic-broker "{0}:44333" "{1}\broker\external" "127.0.0.1:44334" "{1}\broker\client"' -f $Matches[1],$data
            if ($arguments -ne $expected) { throw 'Unexpected broker configuration' }
        }
        $tasks[$role] = $task
    }
    function Wait-State($Role,$State) {
        for ($i=0; $i -lt 60; $i++) {
            if ((Get-ScheduledTask -TaskPath '\' -TaskName "MBRC-Runner-$Role").State -eq $State) { return }
            Start-Sleep -Milliseconds 250
        }
        throw "Task $Role did not reach $State"
    }
    if ($Maintenance -eq 'Resume') {
        foreach ($role in 'Builder','Broker') {
            if ($tasks[$role].State -eq 'Ready') { Start-ScheduledTask -InputObject $tasks[$role] }
            Wait-State $role Running
        }
        $owners = @{}
        $stable = 0
        for ($attempt=0; $attempt -lt 30; $attempt++) {
            Start-Sleep -Seconds 1
            foreach ($role in 'Builder','Broker') {
                $task = Get-ScheduledTask -TaskPath '\' -TaskName "MBRC-Runner-$role"
                if ($task.State -ne 'Running') { throw "$role stopped during startup" }
                $endpoints = @(Get-NetUDPEndpoint -LocalAddress $addresses[$role] -LocalPort $ports[$role] -ErrorAction SilentlyContinue)
                if (!$endpoints.Count -and !$owners.ContainsKey($role)) { continue }
                if ($endpoints.Count -ne 1) { throw "Expected one UDP listener for $role" }
                $owner = $endpoints[0].OwningProcess
                if ((Get-Process -Id $owner).Path -ne $tasks[$role].Actions.Execute) { throw "Unexpected listener for $role" }
                if ($owners.ContainsKey($role) -and $owners[$role] -ne $owner) { throw "$role restarted during startup" }
                $owners[$role] = $owner
            }
            if ($owners.Count -eq 2) {
                $stable++
                if ($stable -ge 5) { return }
            }
        }
        throw 'Timed out waiting for both worker listeners'
    }
    if ($tasks.Builder.State -ne 'Running' -or $tasks.Broker.State -ne 'Running') {
        throw "Expected two running tasks. Builder is $($tasks.Builder.State), Broker is $($tasks.Broker.State)."
    }
    try {
        $lock = [IO.File]::Open("$store\worker.lock",'OpenOrCreate','Read','None')
    } catch {
        throw "Cannot reserve the worker for maintenance. Check for an active job and store permissions. $($_.Exception.Message)"
    }
    $stopped = @()
    try {
        foreach ($role in 'Broker','Builder') {
            try { Stop-ScheduledTask -InputObject $tasks[$role] }
            catch { throw "Could not stop MBRC-Runner-$role. $($_.Exception.Message)" }
            $stopped += $role
            Wait-State $role Ready
        }
    } catch {
        foreach ($role in 'Builder','Broker') {
            if ($role -in $stopped) { Start-ScheduledTask -InputObject $tasks[$role] -ErrorAction Continue }
        }
        throw
    } finally { $lock.Dispose() }
    return
}

function Show-Checks {
    & $runner --version
    foreach ($path in 'broker\external\peer.der','broker\client\peer.der','builder\server\peer.der','store','tools\cargo\bin\cargo.exe','tools\bin\fnm.exe') {
        [pscustomobject]@{Check=$path;Present=(Test-Path -LiteralPath "$data\$path")}
    }
    Get-ScheduledTask -TaskName 'MBRC-Runner-*' -ErrorAction SilentlyContinue | Format-Table TaskName,State,@{Name='LogonType';Expression={$_.Principal.LogonType}}
    Get-NetUDPEndpoint -LocalPort 44333,44334,44335 -ErrorAction SilentlyContinue | Format-Table LocalAddress,LocalPort,OwningProcess
    Get-NetFirewallRule -Name 'MBRC-Runner-*' -ErrorAction SilentlyContinue | Get-NetFirewallAddressFilter | Format-Table LocalAddress,RemoteAddress
}
function Get-NextStep {
    if (!(Test-Path -LiteralPath $data)) { return 'initialize' }
    foreach ($path in 'broker\external\identity.key','broker\client\peer.der','builder\server\peer.der','store','tools') {
        if (!(Test-Path -LiteralPath "$data\$path")) {
            Write-Host "Incomplete isolated installation. Inspect $data\$path before continuing."
            return 'quit'
        }
    }
    foreach ($path in 'tools\cargo\bin\cargo.exe','tools\bin\fnm.exe') {
        if (!(Test-Path -LiteralPath "$data\$path")) {
            Write-Host "Prepare builder tools first. Missing $data\$path. See docs\isolation.md."
            return 'quit'
        }
    }
    foreach ($role in 'Builder','Broker') {
        $task = Get-ScheduledTask -TaskName "MBRC-Runner-$role" -ErrorAction SilentlyContinue
        if (!$task) { return 'workers' }
        if ($task.State -ne 'Running' -or $task.Actions.Execute -notin @($runner,(Get-RoleProgram $role))) {
            Write-Host "Inspect the existing $role startup task before continuing."
            return 'quit'
        }
    }
    if (!(Test-Path "$data\broker\external\peer.der") -or !(Get-NetFirewallRule -Name 'MBRC-Runner-Broker' -ErrorAction SilentlyContinue)) { return 'workers' }
    if (Test-Path "$install\mbrc-tray.exe") {
        if (!(Get-NetFirewallRule -Name 'MBRC-Runner-Desktop' -ErrorAction SilentlyContinue)) { return 'desktop' }
        Write-Host 'Open MusicBee Remote Runner Tray from the Start menu without elevation.'
    }
    Write-Host 'Run mbrc-runner doctor on Linux to test the saved connections.'
    return 'quit'
}
function Read-Address($Prompt) {
    $value = [ipaddress](Read-Host $Prompt)
    if ($value.AddressFamily -ne 'InterNetwork' -or $value.GetAddressBytes()[0] -in 0,127 -or $value.GetAddressBytes()[0] -ge 224) { throw 'Expected a unicast IPv4 address' }
    $value.IPAddressToString
}
function Add-Endpoint($Role,$Port,$Program) {
    $name = "MBRC-Runner-$Role"
    if (Get-NetFirewallRule -Name $name -ErrorAction SilentlyContinue) { throw "Rule $name exists. Inspect it before changing access." }
    New-NetFirewallRule -Name $name -DisplayName $name -Action Allow -Direction Inbound -Protocol UDP -Program $Program -LocalAddress $local -RemoteAddress $client -LocalPort $Port -Profile Private | Out-Null
}
function Read-Account($Role) {
    $suggested = @{Builder='mbrc-build';Broker='mbrc-broker';Desktop='mbrc-agent'}[$Role]
    $user = Read-Host "Local limited $Role account [$suggested]"
    if (!$user) { $user = $suggested }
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
$next = Get-NextStep
Write-Host "Recommended action $next"
if ($Doctor) { return }
$mode = Read-Host "Choose initialize, workers, desktop or quit [$next]"
if (!$mode) { $mode = $next }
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
    $listener = Get-RoleProgram Desktop
    if (!(Test-Path -LiteralPath $listener -PathType Leaf)) { throw "Missing $listener" }
    if ((Read-Host "Allow only $client to reach $listener at ${local}:44335 UDP? Type allow") -ne 'allow') { return }
    Add-Endpoint Desktop 44335 $listener
    if (!(Test-Path -LiteralPath "$install\desktop-listener.enabled")) { New-Item -ItemType File -Path "$install\desktop-listener.enabled" | Out-Null }
    if (Test-Path "$install\mbrc-tray.exe") { Write-Host 'Open MusicBee Remote Runner Tray from the Start menu without elevation.' }
    else { Write-Host 'Run scripts\start-desktop.ps1 in the limited desktop session.' }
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
        if ($task.State -ne "Running" -or $task.Actions.Execute -notin @($runner,(Get-RoleProgram $role))) { throw "Inspect existing $role task before retrying" }
        Write-Host "Keeping running $role task"
        continue
    }
    $options = @{Role=$role;Account=$account;Runner=(Get-RoleProgram $role)}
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
$brokerProgram = (Get-ScheduledTask -TaskPath '\' -TaskName 'MBRC-Runner-Broker').Actions.Execute
if ($brokerProgram -notin @($runner,(Get-RoleProgram Broker))) { throw 'Unexpected broker program' }
if ((Read-Host "Allow only $client to reach $brokerProgram at ${local}:44333 UDP? Type allow") -eq 'allow') { Add-Endpoint Broker 44333 $brokerProgram }
Show-Checks
