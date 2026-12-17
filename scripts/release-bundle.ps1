# Build the exact flat archive consumed by diag-updater. No credentials here.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Repository,
    [switch]$BundlePawnio
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Tag -cnotmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid stable release tag' }
if ($Repository -cnotmatch '^[a-zA-Z0-9][a-zA-Z0-9-]{0,38}/[a-zA-Z0-9_.-]{1,100}$' -or $Repository.EndsWith('/..') -or $Repository.EndsWith('/.')) { throw 'Invalid repository' }
$root = Split-Path -Parent $PSScriptRoot
$version = $Tag.Substring(1)
$out = Join-Path $root 'target/release-assets'
if (Test-Path -LiteralPath $out) { throw 'Release output must be fresh. Move the previous target/release-assets aside.' }
$files = [ordered]@{
    'diag-ui.exe' = 'target/release/diag-ui.exe'
    'diag-cli.exe' = 'target/release/diag-cli.exe'
    'README.md' = 'README.md'
    'LICENSE' = 'LICENSE'
}
$kit = Join-Path $root 'drivers/pawnio'
if ($BundlePawnio -and (Test-Path -LiteralPath $kit -PathType Container)) {
    foreach ($folder in 'drivers','drivers/pawnio') {
        if ((Get-Item -LiteralPath (Join-Path $root $folder) -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Unsafe driver directory'}
    }
    foreach ($leaf in 'PawnIOLib.dll','PawnIO.sys','IntelMSR.bin','AMDFamily17.bin','RyzenSMU.bin','LpcIO.bin','SmbusI801.bin','SmbusPIIX4.bin','COPYING-Modules.txt','COPYING-PawnIO.txt') {
        $files["drivers/pawnio/$leaf"]="drivers/pawnio/$leaf"
    }
}
foreach($entry in $files.GetEnumerator()) {
    $source=Get-Item -LiteralPath (Join-Path $root $entry.Value) -Force
    if($source.PSIsContainer -or $source.Length -eq 0 -or ($source.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "Invalid release input $($entry.Key)"}
    if($entry.Key.EndsWith('.exe') -and ($source.VersionInfo.ProductVersion -cne $version -or $source.VersionInfo.OriginalFilename -cne $entry.Key)){throw 'Release executable version mismatch'}
}
$notes = [IO.File]::ReadAllText((Join-Path $root 'release-notes.md')).Trim()
$asset = "pc-diag-$Tag-windows-x64.zip"
New-Item -ItemType Directory -Path $out | Out-Null
$zip = Join-Path $out $asset
$archive = [IO.Compression.ZipFile]::Open($zip,[IO.Compression.ZipArchiveMode]::Create)
try {
    foreach($entry in $files.GetEnumerator()) {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,(Join-Path $root $entry.Value),$entry.Key,[IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally { $archive.Dispose() }
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    if ($archive.Entries.Count -ne $files.Count) {throw 'Unexpected release content'}
    foreach($name in $files.Keys) {
        $stream=$archive.GetEntry($name).Open()
        try {
            if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -cne (Get-FileHash -LiteralPath (Join-Path $root $files[$name]) -Algorithm SHA256).Hash) {throw 'Archive validation failed'}
        } finally {$stream.Dispose()}
    }
} finally {$archive.Dispose()}
$manifest = [ordered]@{
    schema_version = 1
    version = $version
    published_at_utc = [DateTime]::UtcNow.ToString('o')
    channel = 'stable'
    asset_name = $asset
    download_url = "https://github.com/$Repository/releases/download/$Tag/$asset"
    sha256 = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    size_bytes = (Get-Item -LiteralPath $zip).Length
    notes_markdown = $notes
    min_supported_from = $null
}
$bytes=[Text.Encoding]::UTF8.GetBytes(($manifest | ConvertTo-Json -Depth 4))
if ($bytes.Length -gt 262144 -or $manifest.size_bytes -gt 268435456) { throw 'Release exceeds client limits' }
[IO.File]::WriteAllBytes((Join-Path $out 'manifest.json'),$bytes)
Write-Output "$asset $($manifest.size_bytes) bytes sha256=$($manifest.sha256)"
