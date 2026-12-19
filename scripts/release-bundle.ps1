#Requires -Version 7.2
# A single signature covers the app-only ZIP understood by older clients and
# the full package used by new clients. No signing credentials in this step.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Repository,
    # Optional directory containing the three exact upstream inputs for offline QA.
    [string]$PawnioCache
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Tag -cnotmatch '^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') { throw 'Invalid stable release tag' }
if ($Repository -cnotmatch '^[a-zA-Z0-9][a-zA-Z0-9-]{0,38}/[a-zA-Z0-9_.-]{1,100}$' -or $Repository.EndsWith('/..') -or $Repository.EndsWith('/.')) { throw 'Invalid repository' }
$root = Split-Path -Parent $PSScriptRoot
$version = $Tag.Substring(1)
$out = Join-Path $root 'target/release-assets'
if (Test-Path -LiteralPath $out) { throw 'Release output must be fresh. Move the previous target/release-assets aside.' }

function New-ReleaseArchive([string]$Name, [Collections.IDictionary]$Files, [string[]]$Allowed) {
    $zip = Join-Path $out $Name
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($entry in $Files.GetEnumerator()) {
            if ($entry.Key -cnotin $Allowed) { throw "Unexpected release path $($entry.Key)" }
            $stream = $archive.CreateEntry($entry.Key, [IO.Compression.CompressionLevel]::Optimal).Open()
            try { $stream.Write($entry.Value, 0, $entry.Value.Length) } finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }

    # Reopen the result and check every path and byte against the immutable
    # inputs. Neither ZIP may contain loose SYS or DLL files or local settings.
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if ($archive.Entries.Count -ne $Allowed.Count) { throw "Unexpected release content in $Name" }
        foreach ($path in $Allowed) {
            $item = $archive.GetEntry($path)
            if (!$item -or $item.Length -le 0 -or $item.Length -ne $Files[$path].Length) { throw "Missing or invalid $path" }
            $expected = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Files[$path]))
            $stream = $item.Open()
            try {
                if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -cne $expected) { throw "Archive validation failed for $path" }
            } finally { $stream.Dispose() }
        }
    } finally { $archive.Dispose() }

    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = (Get-Item -LiteralPath $zip).Length
    if ($size -gt 268435456) { throw 'Release ZIP exceeds client limit' }
    Write-Host "$Name $size bytes sha256=$hash"
    return [ordered]@{
        asset_name = $Name
        download_url = "https://github.com/$Repository/releases/download/$Tag/$Name"
        sha256 = $hash
        size_bytes = $size
    }
}

$basePaths = 'diag-ui.exe','diag-cli.exe','README.md','LICENSE'
$fullPaths = $basePaths + @(
    'redist/PawnIO_setup.exe',
    'drivers/pawnio/AMDFamily17.bin', 'drivers/pawnio/IntelMSR.bin',
    'drivers/pawnio/LpcIO.bin', 'drivers/pawnio/RyzenSMU.bin',
    'drivers/pawnio/SmbusI801.bin', 'drivers/pawnio/SmbusPIIX4.bin',
    'drivers/pawnio/COPYING-Modules.txt', 'drivers/pawnio/THIRD_PARTY_NOTICES.md',
    'drivers/pawnio/PawnIO.Modules-0.2.12-source.zip'
)
$files = [ordered]@{}
foreach ($name in $basePaths) {
    $path = if ($name.EndsWith('.exe')) { "target/release/$name" } else { $name }
    $file = Get-Item -LiteralPath (Join-Path $root $path) -Force
    if ($file.PSIsContainer -or !$file.Length -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Invalid release input $name"
    }
    if ($name.EndsWith('.exe') -and ($file.VersionInfo.ProductVersion -cne $version -or $file.VersionInfo.OriginalFilename -cne $name)) {
        throw 'Release executable version mismatch'
    }
    $files[$name] = [IO.File]::ReadAllBytes($file.FullName)
}
$notes = [IO.File]::ReadAllText((Join-Path $root 'release-notes.md')).Trim()
$extra = & (Join-Path $PSScriptRoot 'release-pawnio.ps1') -PawnioCache $PawnioCache
New-Item -ItemType Directory -Path $out | Out-Null
$base = New-ReleaseArchive "pc-diag-$Tag-windows-x64.zip" $files $basePaths
foreach ($item in $extra.GetEnumerator()) { $files.Add($item.Key, $item.Value) }
$full = New-ReleaseArchive "pc-diag-$Tag-windows-x64-full.zip" $files $fullPaths
$full.installer_sha256 = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($extra['redist/PawnIO_setup.exe'])).ToLowerInvariant()
$full.modules_version = '0.2.12'

$manifest = [ordered]@{
    schema_version = 1
    version = $version
    published_at_utc = [DateTime]::UtcNow.ToString('o')
    channel = 'stable'
    asset_name = $base.asset_name
    download_url = $base.download_url
    sha256 = $base.sha256
    size_bytes = $base.size_bytes
    notes_markdown = $notes
    min_supported_from = $null
    pawnio_bundle = $full
}
$bytes = [Text.Encoding]::UTF8.GetBytes(($manifest | ConvertTo-Json -Depth 4))
if ($bytes.Length -gt 262144) { throw 'Manifest exceeds client limit' }
[IO.File]::WriteAllBytes((Join-Path $out 'manifest.json'), $bytes)
