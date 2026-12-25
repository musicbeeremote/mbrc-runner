param([Parameter(Mandatory)][string]$Install)

$ErrorActionPreference = 'Stop'
if ($env:MBRC_TEST_ROLES -ne 'github-hosted') { throw 'Requires a disposable GitHub runner' }
$users = @()
try {
    foreach ($role in 'broker', 'builder', 'desktop') {
        $users += New-LocalUser -Name "test-$role" -NoPassword -Disabled
    }
    $params = @{ Broker = $users[0].Name; Builder = $users[1].Name; Desktop = $users[2].Name }
    & "$Install\scripts\initialize-roles.ps1" @params -Apply
    $data = Join-Path $env:ProgramData 'MBRC-Runner'
    foreach ($entry in 'broker\external\identity.key', 'broker\client\identity.key', 'builder\server\identity.key', 'builder\server\peer.der', 'store', 'tools') {
        $acl = Get-Acl -LiteralPath (Join-Path $data $entry)
        $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
        $expected = if ($entry.StartsWith('broker')) { $users[0].SID } else { $users[1].SID }
        $roleRules = @($rules | Where-Object { $_.IdentityReference.Value -notin 'S-1-5-18','S-1-5-32-544' })
        if ($roleRules.Count -ne 1 -or $roleRules[0].IdentityReference.Value -ne $expected.Value) { throw "Unexpected access to $entry" }
        $writable = ($roleRules[0].FileSystemRights -band [Security.AccessControl.FileSystemRights]::WriteData) -ne 0
        if ($writable -ne ($entry -in 'store','tools')) { throw "Unexpected write permission on $entry" }
    }
    & {
        $fake = @{}
        foreach ($role in 'Builder','Broker') {
            $arguments = if ($role -eq 'Builder') {
                'quic-listen "127.0.0.1:44334" "{0}\builder\server" "{0}\store" --profile "{1}\profiles\plugin.ps1"' -f $data,$Install
            } else {
                'quic-broker "192.0.2.10:44333" "{0}\broker\external" "127.0.0.1:44334" "{0}\broker\client"' -f $data
            }
            $fake["MBRC-Runner-$role"] = [pscustomobject]@{
                State='Running'
                Actions=[pscustomobject]@{Execute="$Install\mbrc-runner.exe";Arguments=$arguments}
                Principal=[pscustomobject]@{RunLevel='Limited'}
            }
        }
        function Get-ScheduledTask($TaskPath,$TaskName) { $fake[$TaskName] }
        function Start-ScheduledTask($InputObject) { $InputObject.State = 'Running' }
        function Stop-ScheduledTask($InputObject) {
            if ($simulation.mode -eq 'denyBuilder' -and $InputObject -eq $fake['MBRC-Runner-Builder']) { throw 'Access denied' }
            $InputObject.State = 'Ready'
        }
        $simulation = @{polls=0;mode='healthy'}
        function Start-Sleep($Seconds,$Milliseconds) {}
        function Get-Process($Id) {
            $name = if ($Id -eq 44333) { 'Broker' } else { 'Builder' }
            [pscustomobject]@{Path=$fake["MBRC-Runner-$name"].Actions.Execute}
        }
        function Get-NetUDPEndpoint($LocalAddress,$LocalPort,$ErrorAction) {
            $simulation.polls++
            if ($simulation.mode -eq 'stopped') { $fake['MBRC-Runner-Builder'].State = 'Ready' }
            if ($simulation.mode -eq 'missing') { return }
            if ($simulation.mode -eq 'restarted' -and $simulation.polls -gt 2) { $LocalPort++ }
            [pscustomobject]@{OwningProcess=$LocalPort}
        }
        & "$Install\scripts\setup.ps1" -Maintenance Pause
        if (@($fake.Values | Where-Object State -ne Ready).Count) { throw 'Fresh workers still running' }
        & "$Install\scripts\setup.ps1" -Maintenance Resume
        $fake['MBRC-Runner-Builder'].Actions.Execute = "$Install\mbrc-broker.exe"
        $rejected = $false
        try { & "$Install\scripts\setup.ps1" -Maintenance Pause } catch { $rejected = $true }
        if (!$rejected) { throw 'Wrong task executable accepted' }
        foreach ($role in 'Builder','Broker') {
            $fake["MBRC-Runner-$role"].Actions.Execute = "$Install\mbrc-$($role.ToLowerInvariant()).exe"
        }
        $simulation.polls = 0
        $busy = [IO.File]::Open("$data\store\worker.lock",'Open','Write','None')
        $rejected = $false
        try { & "$Install\scripts\setup.ps1" -Maintenance Pause } catch { $rejected = $true } finally { $busy.Dispose() }
        if (!$rejected -or @($fake.Values | Where-Object State -ne Running).Count) { throw 'Active worker interrupted' }
        $simulation.mode = 'denyBuilder'
        $rejected = $false
        try { & "$Install\scripts\setup.ps1" -Maintenance Pause } catch { $rejected = $_.Exception.Message -like '*MBRC-Runner-Builder*Access denied*' }
        if (!$rejected -or @($fake.Values | Where-Object State -ne Running).Count) { throw 'Broker rollback failed' }
        $simulation.mode = 'healthy'
        $stale = New-Item -ItemType File -Path "$data\store\running-job-stale1"
        & "$Install\scripts\setup.ps1" -Maintenance Pause
        $stale.Delete()
        if (@($fake.Values | Where-Object State -ne Ready).Count) { throw 'Workers still running' }
        & "$Install\scripts\setup.ps1" -Maintenance Resume
        if (@($fake.Values | Where-Object State -ne Running).Count -or $simulation.polls -lt 10) { throw 'Workers not verified' }
        foreach ($mode in 'stopped','missing','restarted') {
            $simulation.mode = $mode
            $simulation.polls = 0
            $rejected = $false
            try { & "$Install\scripts\setup.ps1" -Maintenance Resume } catch { $rejected = $true }
            if (!$rejected) { throw "Accepted unhealthy worker state $mode" }
        }
    }
    $portable = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'portable test')
    New-Item -Path "$portable\MusicBee.exe" -ItemType File | Out-Null
    $first = & "$Install\mbrc-runner.exe" test-tracks $portable.FullName 2
    $second = & "$Install\mbrc-runner.exe" test-tracks $portable.FullName 1
    if ($first -eq $second -or @(Get-ChildItem -LiteralPath $first).Count -ne 2) { throw 'Test batch overwritten' }
    if ((Get-ChildItem -LiteralPath $second).Length -ne 529244) { throw 'Unexpected WAV size' }
} finally {
    foreach ($user in $users) { Remove-LocalUser -SID $user.SID }
}
