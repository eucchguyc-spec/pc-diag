# Build from the clean inputs only. Never zip a directory used for real captures.
[CmdletBinding()]
param([switch]$IsolatedRelease, [string]$PawnioKit)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-PortablePayload([string]$Archive, [string]$Destination, $Expected) {
    Expand-Archive -LiteralPath $Archive -DestinationPath $Destination
    if (@(Get-ChildItem -LiteralPath $Destination -File -Recurse -Force).Count -ne $Expected.Count) {
        throw "UnexpectedArchiveContents $Archive"
    }
    foreach ($name in $Expected.Keys) {
        $file = Join-Path "$Destination\pc-diag" $name
        if ((Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $Expected[$name]).Hash) {
            throw "HashMismatch $name"
        }
    }
}

function Publish-PortableArchive([string]$Archive, [string]$Name) {
    $path = Join-Path 'dist' $Name
    Copy-Item -LiteralPath $Archive -Destination $path
    $digest = Get-FileHash -LiteralPath $path -Algorithm SHA256
    if ($digest.Hash -ne (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash) {
        throw "PublishedHashMismatch $Name"
    }
    Set-Content -LiteralPath "$path.sha256" -Encoding ascii -Value ($digest.Hash.ToLowerInvariant() + '  ' + $Name)
    $digest
}

$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { throw 'FormatCheckFailed' }
    # No third-party crates, std or native FFI allowed in the deployment kernel.
    New-Item -ItemType Directory -Path 'target' -Force | Out-Null
    rustc --edition=2024 --crate-type=lib --emit=metadata -Dwarnings scripts/verify-setup-memory.rs -o target/verify-setup-memory.rmeta
    if ($LASTEXITCODE -ne 0) { throw 'DeploymentMemoryBoundaryFailed' }
    cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { throw 'TestsFailed' }
    cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'ClippyFailed' }
    # Allow packaging while a user is running target\release\diag-ui.exe.
    # Reuse Cargo's intermediate cache, but publish to a separate directory.
    $artifacts = 'target'
    $priorBuildDir = $env:CARGO_BUILD_BUILD_DIR
    try {
        if ($IsolatedRelease) {
            $artifacts = 'target\portable-build'
            if (-not $priorBuildDir) {
                $env:CARGO_BUILD_BUILD_DIR = Join-Path $root 'target'
            }
        }
        cargo build --release --workspace --locked --target-dir $artifacts
        if ($LASTEXITCODE -ne 0) { throw 'BuildFailed' }
    } finally {
        if ($IsolatedRelease) { $env:CARGO_BUILD_BUILD_DIR = $priorBuildDir }
    }
    $release = Join-Path $artifacts 'release'

    $work = Join-Path 'target' ('portable-' + [guid]::NewGuid().ToString('N'))
    $stage = Join-Path $work 'pc-diag'
    $zip = Join-Path $work 'pc-diag-windows-x64.zip'
    $check = Join-Path $work 'verify'
    New-Item -ItemType Directory -Path "$stage\docs" | Out-Null
    $mt = Get-ChildItem -Path (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\*\x64\mt.exe') |
        Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
    if (-not $mt) { throw 'MissingWindowsSDKManifestTool' }
    $manifest = Join-Path $work 'manifest.xml'
    & $mt -nologo "-inputresource:$release\diag-ui.exe;#1" "-out:$manifest"
    if ($LASTEXITCODE -ne 0) { throw 'ManifestReadFailed' }
    [xml]$xml = Get-Content -LiteralPath $manifest -Encoding UTF8 -Raw
    $elevation = $xml.SelectSingleNode("//*[local-name()='requestedExecutionLevel']")
    $dpi = $xml.SelectSingleNode("//*[local-name()='dpiAwareness']")
    if ($elevation.level -cne 'requireAdministrator' -or $elevation.uiAccess -cne 'false' -or $dpi.InnerText -cne 'PerMonitorV2') {
        throw 'InvalidDesktopManifest'
    }
    $version = (& "$release\diag-cli.exe" --version) -replace '^diag-cli ', ''
    $identity = $xml.SelectSingleNode("/*[local-name()='assembly']/*[local-name()='assemblyIdentity']")
    if ($LASTEXITCODE -ne 0 -or !$version -or $identity.version -cne "$version.0") { throw 'ManifestVersionMismatch' }
    foreach ($app in 'diag-ui','diag-cli') {
        $image = Get-Item -LiteralPath "$release\$app.exe"
        $info = $image.VersionInfo
        if ($info.ProductVersion -cne $version -or $info.FileVersion -cne $version -or $info.OriginalFilename -cne "$app.exe") {
            throw "ImageVersionMismatch $app"
        }
        $bytes = [IO.File]::ReadAllBytes($image.FullName)
        $pe = [BitConverter]::ToInt32($bytes, 60)
        $machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
        $subsystem = [BitConverter]::ToUInt16($bytes, $pe + 24 + 68)
        $expected = if ($app -eq 'diag-ui') { 2 } else { 3 }
        if ($machine -ne 0x8664 -or $subsystem -ne $expected) { throw "InvalidPE $app" }
        Write-Output "$app x64 subsystem=$subsystem bytes=$($image.Length)"
    }
    Write-Output "Resource #1 level=$($elevation.level) uiAccess=$($elevation.uiAccess) DPI=$($dpi.InnerText)"
    $files = [ordered]@{
        'diag-ui.exe' = "$release\diag-ui.exe"
        'docs\windows-qa.md' = 'docs\windows-qa.md'
        'docs\storage-benchmark.md' = 'docs\storage-benchmark.md'
        'docs\kernel-sensors.md' = 'docs\kernel-sensors.md'
        'docs\cpu-diagnostics.md' = 'docs\cpu-diagnostics.md'
        'docs\ram-test.md' = 'docs\ram-test.md'
        'docs\ram-import-example.xml' = 'docs\ram-import-example.xml'
        'docs\devices-drivers.md' = 'docs\devices-drivers.md'
        'docs\updater.md' = 'docs\updater.md'
        'LICENSE' = 'LICENSE'
        'docs\audit-safety.md' = 'docs\audit-safety.md'
        'docs\audit-diagnostics.md' = 'docs\audit-diagnostics.md'
        'docs\phase6.md' = 'docs\phase6.md'
        'docs\phase6-catalog.md' = 'docs\phase6-catalog.md'
        'docs\phase6-review.md' = 'docs\phase6-review.md'
        'docs\readiness.md' = 'crates\diag-platform\READINESS.md'
        'docs\phase5-audit.md' = 'docs\phase5-audit.md'
        'docs\phase5-tests.md' = 'docs\phase5-tests.md'
        'diag-cli.exe' = "$release\diag-cli.exe"
        'README.md' = 'README.md'
        'config.toml' = 'config.example.toml'
    }
    # Freeze and verify the driver-free payload before adding any optional files.
    New-Item -ItemType Directory -Path "$stage\data\scans","$stage\data\snapshots","$stage\data\sessions" | Out-Null
    foreach ($name in $files.Keys) {
        if ($name -match '\.(sys|bin|dll)$') { throw "UnexpectedUserModePayload $name" }
        Copy-Item -LiteralPath $files[$name] -Destination (Join-Path $stage $name)
    }
    $portable = $zip
    if ($PawnioKit) {
        $portable = Join-Path $work 'pc-diag-windows-x64-user-mode.zip'
        Compress-Archive -LiteralPath $stage -DestinationPath $portable
        Test-PortablePayload $portable (Join-Path $work 'verify-user-mode') $files
        # Explicit, offline opt-in. Never discover drivers from PATH or a live installation.
        New-Item -ItemType Directory -Path "$stage\drivers\pawnio" | Out-Null
        foreach ($leaf in 'PawnIOLib.dll','PawnIO.sys','IntelMSR.bin','AMDFamily17.bin','RyzenSMU.bin','LpcIO.bin','SmbusI801.bin','SmbusPIIX4.bin','COPYING-Modules.txt','COPYING-PawnIO.txt') {
            $files["drivers\pawnio\$leaf"] = Join-Path $PawnioKit $leaf
            Copy-Item -LiteralPath $files["drivers\pawnio\$leaf"] -Destination "$stage\drivers\pawnio\$leaf"
        }
    }
    Compress-Archive -LiteralPath $stage -DestinationPath $zip
    Test-PortablePayload $zip $check $files
    $verified = Join-Path $check 'pc-diag'
    & (Join-Path $verified 'diag-cli.exe') --no-elevate storage report --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'PortableCliFailed' }
    & (Join-Path $verified 'diag-cli.exe') --no-elevate storage bench --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'PortableBenchmarkFailed' }
    $plan = & (Join-Path $verified 'diag-cli.exe') --no-elevate cpu-diag --dry-run --preset quick --cores p-cores --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $plan.topology.logical_count -lt 1 -or $plan.verified_kernels -ne 0) { throw 'PortableCpuPlanFailed' }
    $ram = & (Join-Path $verified 'diag-cli.exe') --no-elevate ram-test --suite extended --passes 1 --mib 16 --dry-run --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or !$ram.dry_run -or $ram.patterns.Count -ne 14 -or $ram.config.enable_row_hammer) { throw 'PortableRamPlanFailed' }
    & (Join-Path $verified 'diag-cli.exe') ram-import --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'PortableRamImportFailed' }
    $sample = & (Join-Path $verified 'diag-cli.exe') --no-elevate ram-import docs/ram-import-example.xml --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $sample.total_errors -ne 2 -or $sample.failing_dimms[0] -ne 'EXAMPLE_B2' -or $sample.recent_error_samples.Count -ne 2) { throw 'PortableRamXmlFixtureFailed' }
    $deployment = & (Join-Path $verified 'diag-cli.exe') --no-elevate cpu-diag --only win-setup --preset quick --dry-run --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $deployment.config.stages.Count -ne 1 -or $deployment.config.stages[0].kind -cne 'WindowsSetupSimulation' -or $deployment.config.stages[0].allow_smt -or $deployment.estimated_duration_secs -ne 50) { throw 'PortableDeploymentPlanFailed' }
    $sensors = & (Join-Path $verified 'diag-cli.exe') --no-elevate sensors --pawnio off --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $sensors.pawnio_status -cne 'Disabled' -or $sensors.nodes.Count -lt 3) { throw 'PortableSensorDefaultFailed' }
    if ($PawnioKit) {
        & (Join-Path $verified 'diag-cli.exe') --no-elevate sensors --check-files | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'PortableSensorSignatureFailed' }
    }
    & (Join-Path $verified 'diag-cli.exe') session record --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'PortableSessionFailed' }
    foreach ($command in 'gpu', 'platform', 'devices', 'events', 'snapshot', 'diff', 'timeline', 'lookup', 'valorant', 'open-event') {
        & (Join-Path $verified 'diag-cli.exe') $command --help | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "PortableCliFailed $command" }
    }

    $entry = & (Join-Path $verified 'diag-cli.exe') --no-elevate lookup 0x124 --p1 4 --format json | Out-String | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or @($entry)[0].decoded_params[0].symbol -cne 'PCI Express') { throw 'PortableDecodeFailed' }

    $dist = 'dist\pc-diag'
    if ($PawnioKit) {
        New-Item -ItemType Directory -Path "$dist\drivers\pawnio" -Force | Out-Null
    }
    New-Item -ItemType Directory -Path "$dist\docs","$dist\data\scans","$dist\data\snapshots","$dist\data\sessions" -Force | Out-Null
    foreach ($name in $files.Keys) {
        $path = Join-Path $dist $name
        if ($name -eq 'config.toml' -and (Test-Path -LiteralPath $path)) { continue }
        if ($name.StartsWith('drivers\') -and (Test-Path -LiteralPath $path) -and
            ((Get-FileHash -LiteralPath $path).Hash -eq (Get-FileHash -LiteralPath (Join-Path $verified $name)).Hash)) { continue }
        $payload = Join-Path $verified $name
        try {
            Copy-Item -LiteralPath $payload -Destination $path -ErrorAction Stop
        } catch {
            # An active Windows image may allow rename but not overwrite.
            # Keep its original bytes and process alive, and never rename data or settings.
            if ($name -notin 'diag-ui.exe','diag-cli.exe' -or ($_.Exception.HResult -band 0xffff) -ne 32) { throw }
            $old = Get-Item -LiteralPath $path -Force
            if ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw }
            $backupName = $name + '.previous-' + (Get-FileHash -LiteralPath $path).Hash.Substring(0,12) + '.bak'
            $backupPath = Join-Path $dist $backupName
            if (Test-Path -LiteralPath $backupPath) { throw }
            Rename-Item -LiteralPath $path -NewName $backupName -ErrorAction Stop
            try {
                [IO.File]::Copy((Resolve-Path -LiteralPath $payload).Path, $old.FullName, $false)
            } catch {
                if (-not (Test-Path -LiteralPath $path)) {
                    Rename-Item -LiteralPath $backupPath -NewName $name -ErrorAction Stop
                }
                throw
            }
            Write-Output "Previous image retained: $backupPath"
        }
        if ((Get-FileHash -LiteralPath $path).Hash -ne (Get-FileHash -LiteralPath $payload).Hash) {
            throw "PublishedHashMismatch $name"
        }
    }
    Publish-PortableArchive $portable 'pc-diag-windows-x64-user-mode.zip'
    Publish-PortableArchive $zip 'pc-diag-windows-x64.zip'
} finally {
    Pop-Location
}
