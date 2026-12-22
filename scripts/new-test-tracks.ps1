param(
    [Parameter(Mandatory)][string]$PortableRoot,
    [ValidateRange(1, 50)][int]$Count = 6
)

$ErrorActionPreference = 'Stop'
if ($PortableRoot -notmatch '^[a-zA-Z]:[\\/]') { throw 'Use an absolute local path' }
$root = Get-Item -LiteralPath $PortableRoot -Force
if (!$root.PSIsContainer -or [IO.DriveInfo]::new($root.PSDrive.Root).DriveType -ne 'Fixed') {
    throw 'A local fixed drive is required'
}
function Assert-PlainDirectory([IO.DirectoryInfo]$Directory) {
    for ($current = $Directory; $null -ne $current; $current = $current.Parent) {
        if ($current.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Reparse points are not supported' }
    }
}
Assert-PlainDirectory $root
if (!(Test-Path -LiteralPath (Join-Path $root.FullName 'MusicBee.exe') -PathType Leaf)) {
    throw 'Expected a portable MusicBee folder'
}
$data = Join-Path $root.FullName 'TestData'
if (!(Test-Path -LiteralPath $data)) { [IO.Directory]::CreateDirectory($data) | Out-Null }
Assert-PlainDirectory (Get-Item -LiteralPath $data -Force)
$batch = Join-Path $data ('MBRC-Synthetic-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $batch | Out-Null
for ($i = 1; $i -le $Count; $i++) {
    $seconds = 5 + $i
    $path = Join-Path $batch ('MBRC Synthetic {0:00} - Silence {1}s.wav' -f $i, $seconds)
    $stream = [IO.File]::Open($path, 'CreateNew', 'Write', 'None')
    $writer = [IO.BinaryWriter]::new($stream)
    try {
        $size = 44100 * 2 * $seconds
        $writer.Write([Text.Encoding]::ASCII.GetBytes('RIFF'))
        $writer.Write([int](36 + $size))
        $writer.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt '))
        $writer.Write([int]16)
        $writer.Write([int16]1)
        $writer.Write([int16]1)
        $writer.Write([int]44100)
        $writer.Write([int]88200)
        $writer.Write([int16]2)
        $writer.Write([int16]16)
        $writer.Write([Text.Encoding]::ASCII.GetBytes('data'))
        $writer.Write([int]$size)
        $writer.Write([byte[]]::new($size))
    } finally {
        $writer.Dispose()
    }
}
Write-Output $batch
