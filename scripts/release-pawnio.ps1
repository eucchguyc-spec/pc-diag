#Requires -Version 7.2
# Called by release-bundle.ps1 before signing. Inputs always pass the same
# version, size, hash and Authenticode checks, including in offline QA.
[CmdletBinding()]
param([string]$PawnioCache)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$commit = '40a95f0c812b09f78e05b2d5aa4614cbcef67b0a' # PawnIO.Modules tag 0.2.12
$setupHash = '1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032'
$moduleHashes = [ordered]@{
    'AMDFamily17.bin' = 'dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91'
    'IntelMSR.bin'    = '30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12'
    'LpcIO.bin'       = 'b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e'
    'RyzenSMU.bin'    = '301d9ca397108e09f31bfbd5ac4c9bb4f352a5de68532c32db3ba7ddcde93450'
    'SmbusI801.bin'   = 'a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c'
    'SmbusPIIX4.bin'  = '91f9b4b1c39e3d399ce48477a89d8f6bd3e58a2241064a4daec3a1513dff56e5'
    'COPYING'         = '1e7e6bae5a5bde32f1ae5a7c37a082d1ab03cf89354f7f936ac40be9e39a6531'
}

$download = [string]::IsNullOrEmpty($PawnioCache)
if ($download) {
    $PawnioCache = Join-Path (Split-Path $PSScriptRoot -Parent) "target/pawnio-inputs-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $PawnioCache | Out-Null
}

function Assert-PawnioHash([string]$Name, [byte[]]$Bytes, [string]$Expected) {
    $actual = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant()
    if ($actual -cne $Expected) { throw "PawnIO SHA-256 mismatch for $Name" }
}

function Read-PinnedPawnioAsset([string]$Url, [string]$Name, [long]$Length, [string]$Sha256) {
    $path = Join-Path $PawnioCache $Name
    if ($download) {
        curl.exe --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --max-time 120 --max-filesize $Length --retry 1 --output $path $Url
        if ($LASTEXITCODE -ne 0) { throw "Download failed for $Name" }
    }
    $info = Get-Item -LiteralPath $path -Force
    if ($info.PSIsContainer -or $info.Length -ne $Length -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected PawnIO file or length for $Name"
    }
    # Deny writes and renames through signature verification. All later
    # processing uses these bytes, never a second copy read from disk.
    $lock = [IO.File]::OpenRead($info.FullName)
    try {
        $bytes = [IO.File]::ReadAllBytes($info.FullName)
        Assert-PawnioHash $Name $bytes $Sha256
        if ($Name -ceq 'PawnIO_setup.exe') {
            $signature = Get-AuthenticodeSignature -LiteralPath $info.FullName
            if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
                $info.VersionInfo.ProductVersion -cne '2.2.0.0' -or $info.VersionInfo.OriginalFilename -cne $Name) {
                throw 'Official PawnIO Setup identity or signature verification failed'
            }
        }
        Write-Host "Verified $Name ($Length bytes) sha256=$Sha256"
        return ,$bytes
    } finally { $lock.Dispose() }
}

function Read-ModuleSources([byte[]]$Raw) {
    # Include all module sources, headers and original build scripts. The
    # separate compiler packages in _pawn/ are intentionally not distributed.
    $source = [IO.Compression.ZipArchive]::new([IO.MemoryStream]::new($Raw, $false))
    $buffer = [IO.MemoryStream]::new()
    $zip = [IO.Compression.ZipArchive]::new($buffer, [IO.Compression.ZipArchiveMode]::Create, $true)
    try {
        $prefix = "PawnIO.Modules-$commit/"
        $count = 0
        foreach ($entry in $source.Entries) {
            if (!$entry.FullName.StartsWith($prefix, [StringComparison]::Ordinal)) { throw 'Unexpected source commit' }
            if (!$entry.Name) { continue }
            $name = $entry.FullName.Substring($prefix.Length)
            if ($name -cin '_pawn/pawn-4.1.7152-1.el9.src.rpm', '_pawn/pawn-4.1.7152-1.el9.x86_64.rpm') { continue }
            if ($name -cnotmatch '^([A-Za-z0-9_]+\.p|include/[a-z]+\.inc|sleepmode\.inc)$' -and
                $name -cnotin 'COPYING','README.md','.gitattributes','.gitignore','.vscode/tasks.json','.github/workflows/ci.yml') {
                throw "Unexpected file in the reviewed source tree: $name"
            }
            $copy = $zip.CreateEntry($name, [IO.Compression.CompressionLevel]::NoCompression)
            $copy.LastWriteTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            $copy.ExternalAttributes = 0
            $read = $entry.Open()
            $write = $copy.Open()
            try { $read.CopyTo($write) } finally { $write.Dispose(); $read.Dispose() }
            $count++
        }
        if ($count -ne 42) { throw 'Incomplete module sources' }
    } finally {
        $source.Dispose()
        $zip.Dispose()
        $buffer.Dispose()
    }
    return ,$buffer.ToArray()
}

$files = [ordered]@{}
$files['redist/PawnIO_setup.exe'] = Read-PinnedPawnioAsset 'https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe' 'PawnIO_setup.exe' 3410960 $setupHash
$raw = Read-PinnedPawnioAsset 'https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip' 'release_0_2_12.zip' 83556 '09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d'
$modules = [IO.Compression.ZipArchive]::new([IO.MemoryStream]::new($raw, $false))
try {
    foreach ($name in $moduleHashes.Keys) {
        $entry = $modules.GetEntry($name)
        if (!$entry) { throw "Missing module input $name" }
        $source = $entry.Open()
        $buffer = [IO.MemoryStream]::new()
        try { $source.CopyTo($buffer) } finally { $source.Dispose(); $buffer.Dispose() }
        $bytes = $buffer.ToArray()
        Assert-PawnioHash $name $bytes $moduleHashes[$name]
        $leaf = if ($name -ceq 'COPYING') { 'COPYING-Modules.txt' } else { $name }
        $files["drivers/pawnio/$leaf"] = $bytes
    }
} finally { $modules.Dispose() }
$sourceZip = Read-PinnedPawnioAsset "https://codeload.github.com/namazso/PawnIO.Modules/zip/$commit" 'PawnIO.Modules-0.2.12-source.zip' 1068160 '2ab927e3b99291a31bd10705c003b45d27683749a5f843e0f400e01dd581e442'
$files['drivers/pawnio/PawnIO.Modules-0.2.12-source.zip'] = Read-ModuleSources $sourceZip
$notices = Get-Item -LiteralPath (Join-Path $PSScriptRoot '../docs/THIRD_PARTY_NOTICES.md') -Force
if ($notices.PSIsContainer -or ($notices.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Invalid PawnIO notices' }
$noticeBytes = [IO.File]::ReadAllBytes($notices.FullName)
$text = [Text.Encoding]::UTF8.GetString($noticeBytes)
foreach ($required in 'namazso', 'Steve-Tech', 'COPYING-Modules.txt', 'without warranty', '0.2.12', $commit) {
    if (!$text.Contains($required)) { throw "Missing PawnIO notice for $required" }
}
$files['drivers/pawnio/THIRD_PARTY_NOTICES.md'] = $noticeBytes
return $files
