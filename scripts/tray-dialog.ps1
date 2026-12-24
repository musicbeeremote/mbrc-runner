param([Parameter(Mandatory)][ValidateSet('Settings','Log','Pair','Remove','Test','CheckAccount')][string]$Action)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$private = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'MBRC-Runner'
$path = Join-Path $private 'tray.json'
$startupKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startupName = 'MBRC Desktop'
if ($Action -eq 'CheckAccount') {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    if (!$identity.User.IsAccountSid() -or $identity.Groups.Value -contains 'S-1-5-32-544' -or ![Diagnostics.Process]::GetCurrentProcess().SessionId) { throw 'Choose a non-administrator account in an interactive session.' }
    return
}
if ($Action -eq 'Remove') {
    Remove-ItemProperty -LiteralPath $startupKey -Name $startupName -ErrorAction SilentlyContinue
    return
}
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[Windows.Forms.Application]::EnableVisualStyles()

function New-Dialog($Title, $Height) {
    $form = [Windows.Forms.Form]::new()
    $form.Text = $Title
    $form.Font = [Drawing.Font]::new('Segoe UI',10)
    $form.ClientSize = [Drawing.Size]::new(560,$Height)
    $form.StartPosition = 'CenterScreen'
    $form.FormBorderStyle = 'FixedDialog'
    $form.MaximizeBox = $false
    $form.MinimizeBox = $false
    $form.AutoScaleMode = 'Dpi'
    $form.TopMost = $true
    $form
}

function Add-Field($Form,$Kind,$Text,$X,$Y,$Width,$Height) {
    $control = New-Object "System.Windows.Forms.$Kind"
    $control.Text = $Text
    $control.SetBounds($X,$Y,$Width,$Height)
    $Form.Controls.Add($control)
    $control
}

function Add-Buttons($Form,$Title,$Y) {
    $ok = Add-Field $Form Button $Title 270 $Y 156 36
    $cancel = Add-Field $Form Button 'Cancel' 436 $Y 100 36
    $ok.DialogResult = 'OK'
    $cancel.DialogResult = 'Cancel'
    $Form.AcceptButton = $ok
    $Form.CancelButton = $cancel
}

function Show-Settings {
    $config = if (Test-Path -LiteralPath $path) {
        [IO.File]::ReadAllText($path) | ConvertFrom-Json
    } else {
        $addresses = @([Net.Dns]::GetHostAddresses([Net.Dns]::GetHostName()) | Where-Object { $_.AddressFamily -eq 'InterNetwork' -and ![Net.IPAddress]::IsLoopback($_) })
        $ip = if ($addresses.Count -eq 1) { $addresses[0].IPAddressToString } else { '' }
        [pscustomobject]@{account='mbrc-agent';address=$ip;portable='';share='';drive='Z';remember=$false;startup=$true}
    }
    $form = New-Dialog 'MusicBee Remote Runner Tray settings' 434
    try {
        $null = Add-Field $form Label 'Run MusicBee and QUIC in a separate limited Windows account.' 24 20 512 30
        $fields = @{}
        $y=66
        foreach ($row in @('account','Local test account'),@('address','VM IPv4 address'),@('portable','Portable folder'),@('share','Read-only share'),@('drive','Drive letter')) {
            $name = $row[0]
            $null = Add-Field $form Label $row[1] 24 $y 146 28
            $fields[$name] = Add-Field $form TextBox $config.$name 172 $y 364 28
            $y += 44
        }
        $fields.portable.Width = 274
        $browse = Add-Field $form Button 'Browse' 452 152 84 30
        $browse.Add_Click({
            $folder = [Windows.Forms.FolderBrowserDialog]::new()
            try { if ($folder.ShowDialog($form) -eq 'OK') { $fields.portable.Text = $folder.SelectedPath } } finally { $folder.Dispose() }
        })
        $fields.drive.MaxLength = 1
        $remember = Add-Field $form CheckBox 'Save the Windows login in Credential Manager' 24 278 512 28
        $remember.Checked = $config.remember
        $startup = Add-Field $form CheckBox 'Start when I sign in' 24 306 512 28
        $startup.Checked = $config.startup
        $null = Add-Field $form Label 'Leave the share blank for local files. The NAS controls write access.' 24 342 520 30
        Add-Buttons $form 'Save and start' 380
        if ($Action -eq 'Test') { return }
        while ($form.ShowDialog() -eq 'OK') {
            try {
                $account = $fields.account.Text.Trim()
                if ($account -notmatch '^[A-Za-z0-9_-][A-Za-z0-9._-]{0,19}$' -or $account.EndsWith('.') -or $account -eq $env:USERNAME) { throw 'Enter a separate local account.' }
                $sid = ([Security.Principal.NTAccount]::new($env:COMPUTERNAME,$account)).Translate([Security.Principal.SecurityIdentifier])
                if ($sid.Value -match '-500$') { throw 'Use a limited account.' }
                $ip = [ipaddress]$fields.address.Text.Trim()
                if ($ip.AddressFamily -ne 'InterNetwork' -or [Net.IPAddress]::IsLoopback($ip) -or $ip.IPAddressToString -notin [Net.Dns]::GetHostAddresses([Net.Dns]::GetHostName()).IPAddressToString) { throw 'Choose a local VM IPv4 address.' }
                $portable = $fields.portable.Text.Trim().TrimEnd('\')
                if ($portable -notmatch '^[A-Za-z]:\\' -or !(Test-Path -LiteralPath "$portable\MusicBee.exe" -PathType Leaf)) { throw 'Select the local folder containing MusicBee.exe.' }
                $share = $fields.share.Text.Trim().TrimEnd('\')
                if ($share -and $share -notmatch '^\\\\(?![^\\]*@)[^\\/:"<>|?*\x00-\x1f]+(?<![. ])(\\[^\\/:"<>|?*\x00-\x1f]+(?<![. ]))+$') { throw 'Enter \\server\share or \\server\share\folder, or leave it empty.' }
                $drive = $fields.drive.Text.Trim().ToUpperInvariant()
                if ($drive -notmatch '^[A-Z]$') { throw 'Choose one drive letter.' }
                $next = @{account=$account;address=$ip.IPAddressToString;portable=$portable;share=$share;drive=$drive;remember=$remember.Checked;startup=$startup.Checked}
                [IO.File]::WriteAllText($path,($next | ConvertTo-Json -Compress))
                if ($startup.Checked) {
                    if (!(Test-Path $startupKey)) { New-Item $startupKey -Force | Out-Null }
                    Set-ItemProperty -LiteralPath $startupKey -Name $startupName -Value ('"' + $root + '\mbrc-tray.exe"')
                } else {
                    Remove-ItemProperty -LiteralPath $startupKey -Name $startupName -ErrorAction SilentlyContinue
                }
                return
            } catch {
                [Windows.Forms.MessageBox]::Show($_.Exception.Message,'MusicBee Remote Runner Tray') | Out-Null
            }
        }
        exit 2
    } finally { $form.Dispose() }
}

function Show-Pairing {
    $identity = Join-Path $private 'desktop'
    if (Test-Path -LiteralPath "$identity\peer.der") { throw 'Revoke the current pairing before replacing it.' }
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = "$root\mbrc-runner.exe"
    $start.Arguments = 'pair "' + $identity + '" server'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $pair = [Diagnostics.Process]::Start($start)
    $form = New-Dialog 'Pair Linux desktop client' 354
    try {
        $certificate = $pair.StandardOutput.ReadLine()
        if (!$certificate) { throw $pair.StandardError.ReadToEnd() }
        $null = Add-Field $form Label 'Copy this public certificate into the Linux pairing prompt.' 24 20 520 28
        $local = Add-Field $form TextBox $certificate 24 50 512 90
        $local.Multiline = $true
        $local.Height = 90
        $local.ReadOnly = $true
        $local.ScrollBars = 'Vertical'
        $null = Add-Field $form Label 'Paste the Linux public certificate within five minutes.' 24 156 520 28
        $peer = Add-Field $form TextBox '' 24 184 512 90
        $peer.Multiline = $true
        $peer.Height = 90
        $peer.ScrollBars = 'Vertical'
        Add-Buttons $form 'Compare keys' 294
        if ($form.ShowDialog() -ne 'OK') { exit 2 }
        $value = $peer.Text.Trim()
        if ($value -notmatch '^[a-zA-Z0-9+/]{1,8192}={0,2}$') { throw 'Expected a single public certificate.' }
        $pair.StandardInput.WriteLine($value)
        $lines = @()
        while ($null -ne ($line=$pair.StandardError.ReadLine())) {
            if ($line -match '^[a-f0-9]{8}( [a-f0-9]{8}){7}$') { $lines += $line }
            if ($lines.Count -eq 2) { break }
        }
        if ($lines.Count -ne 2) { throw 'Pairing failed. Check the client certificate and time limit.' }
        $text = "Do both fingerprints match the Linux terminal exactly?`r`n`r`n" + ($lines -join "`r`n")
        if ([Windows.Forms.MessageBox]::Show($text,'Verify both keys','YesNo','Question','Button2') -ne 'Yes') { exit 2 }
        $pair.StandardInput.WriteLine('trust')
        $pair.WaitForExit()
        if ($pair.ExitCode) { throw 'Pairing expired or failed.' }
    } finally {
        if (!$pair.HasExited) { $pair.Kill() }
        $pair.Dispose()
        $form.Dispose()
    }
}

switch ($Action) {
    'Settings' { Show-Settings }
    'Test' { Show-Settings }
    'Pair' { Show-Pairing }
    'Log' {
        $form = New-Dialog 'MusicBee Remote Runner Tray log' 420
        try {
            $log = Get-Content -LiteralPath "$private\desktop.log" -Tail 120 -ErrorAction SilentlyContinue
            $box = Add-Field $form TextBox ($log -join "`r`n") 12 12 536 396
            $box.Multiline = $true
            $box.Height = 396
            $box.ReadOnly = $true
            $box.ScrollBars = 'Vertical'
            $form.ShowDialog() | Out-Null
        } finally { $form.Dispose() }
    }
}
