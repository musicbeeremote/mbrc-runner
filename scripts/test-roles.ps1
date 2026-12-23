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
    $portable = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP 'portable test')
    New-Item -Path "$portable\MusicBee.exe" -ItemType File | Out-Null
    $first = & "$Install\scripts\new-test-tracks.ps1" -PortableRoot $portable.FullName -Count 2
    $second = & "$Install\scripts\new-test-tracks.ps1" -PortableRoot $portable.FullName -Count 1
    if ($first -eq $second -or @(Get-ChildItem -LiteralPath $first).Count -ne 2) { throw 'Test batch overwritten' }
    if ((Get-ChildItem -LiteralPath $second).Length -ne 529244) { throw 'Unexpected WAV size' }
} finally {
    foreach ($user in $users) { Remove-LocalUser -SID $user.SID }
}
