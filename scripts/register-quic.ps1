param(
    [Parameter(Mandatory)][string]$Runner,
    [Parameter(Mandatory)][string]$Identity,
    [Parameter(Mandatory)][string]$Store,
    [Parameter(Mandatory)][string]$BuildProfile,
    [Parameter(Mandatory)][string]$Account,
    [Parameter(Mandatory)][string]$Address,
    [PSCredential]$Credential,
    [switch]$Apply
)

$ErrorActionPreference = 'Stop'
$name = 'MBRC-Runner-QUIC'
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
$admin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Write-Host "Elevated administrator = $admin"
if ($Apply -and -not $admin) { throw 'Open PowerShell with Run as administrator and retry' }
foreach ($path in $Runner, $Identity, $Store, $BuildProfile) {
    if (-not [IO.Path]::IsPathRooted($path) -or -not (Test-Path -LiteralPath $path)) { throw "Missing path $path" }
}
$sid = ([Security.Principal.NTAccount]::new($Account)).Translate([Security.Principal.SecurityIdentifier]).Value
$scheduler = New-Object -ComObject 'Schedule.Service'
$scheduler.Connect()
$folder = $scheduler.GetFolder('\')
$definition = $scheduler.NewTask(0)
$definition.Principal.UserId = $sid
$definition.Principal.LogonType = 2
$definition.Principal.RunLevel = 0
$definition.Settings.ExecutionTimeLimit = 'PT0S'
$definition.Settings.RestartInterval = 'PT1M'
$definition.Settings.RestartCount = 5
$definition.Settings.MultipleInstances = 2
$definition.Settings.DisallowStartIfOnBatteries = $false
$definition.Settings.StopIfGoingOnBatteries = $false
$definition.Triggers.Create(8) | Out-Null
$action = $definition.Actions.Create(0)
$action.Path = $Runner
$action.WorkingDirectory = Split-Path $Runner
$action.Arguments = 'quic-listen "{0}" "{1}" "{2}" --profile "{3}"' -f $Address, $Identity, $Store, $BuildProfile
Write-Host "Startup task $name for $Account"
Write-Host "$Runner $($action.Arguments)"
if (-not $Apply) { return }
if (-not $Credential) { throw 'Supply the limited worker account credential for registration' }
$credentialSid = ([Security.Principal.NTAccount]::new($Credential.UserName)).Translate([Security.Principal.SecurityIdentifier]).Value
if ($credentialSid -ne $sid) { throw 'Credential does not match the worker account' }
Write-Host 'Registering task'
$task = $folder.RegisterTaskDefinition($name, $definition, 2, $Account, $Credential.GetNetworkCredential().Password, 2)
Write-Host 'Starting task'
$started = Get-Date
$task.Run($null) | Out-Null
$deadline = $started.AddSeconds(30)
$running = 0
do {
    Start-Sleep -Seconds 1
    $task = $folder.GetTask($name)
    if ($task.State -eq 4) {
        $running++
        if ($running -ge 4) {
            Write-Host "Task $name is running"
            return
        }
    } else {
        $running = 0
    }
} while ((Get-Date) -lt $deadline)
$result = '0x{0:X8}' -f $task.LastTaskResult
Write-Host "Task state $($task.State), result $result"
$log = 'Microsoft-Windows-TaskScheduler/Operational'
Get-WinEvent -FilterHashtable @{LogName=$log; StartTime=$started} -ErrorAction SilentlyContinue |
    Where-Object { $_.Message -like "*$name*" } |
    Select-Object -First 5 Id, Message |
    Format-List
if ($task.LastTaskResult -eq 0x41303) {
    throw 'Task registered but never started. Check Task Scheduler history and batch logon rights before retrying.'
}
throw 'Task registered but did not remain running. Check Task Scheduler history before retrying.'
