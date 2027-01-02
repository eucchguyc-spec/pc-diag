# Embedded in the application. Never load a script from the source or destination.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-StrictMode -Version Latest
Import-Module (Join-Path $env:RMA_SYSTEM32 'WindowsPowerShell\v1.0\Modules\Storage\Storage.psd1') -ErrorAction Stop
$number = [uint32]::Parse($env:RMA_NUMBER)
$efiLetter = [char]$env:RMA_EFI
$winLetter = [char]$env:RMA_WIN
$espType = '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
$basicType = '{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}'
$mountvol = Join-Path $env:RMA_SYSTEM32 'mountvol.exe'
if (-not [IO.File]::Exists($mountvol)) {throw 'RMA:MissingMountvol'}
if ([string]$env:RMA_INTERNAL -cnotmatch '\A[01]\z') {throw 'RMA:InvalidTargetMode'}
function Get-RmaTarget {
    $found = @(Get-Disk -Number $number -ErrorAction Stop)
    if ($found.Count -ne 1) { throw 'RMA:AmbiguousTarget' }
    $d = $found[0]
    $comparison = [StringComparison]::OrdinalIgnoreCase
    if ($null -eq $d.IsBoot -or $null -eq $d.IsSystem -or $null -eq $d.IsOffline -or
        $null -eq $d.IsReadOnly -or $null -eq $d.IsClustered -or $null -eq $d.NumberOfPartitions -or
        [string]$d.PartitionStyle -notin 'RAW','MBR','GPT' -or
        $d.IsBoot -or $d.IsSystem -or $d.IsOffline -or $d.IsReadOnly -or $d.IsClustered -or
        [string]::IsNullOrWhiteSpace($d.UniqueId) -or [string]::IsNullOrWhiteSpace($d.FriendlyName) -or
        -not [string]::Equals($d.UniqueId.Trim(), $env:RMA_UID, $comparison) -or
        -not [string]::Equals(([string]$d.SerialNumber).Trim(), ([string]$env:RMA_SERIAL).Trim(), $comparison) -or
        -not [string]::Equals(([string]$d.FriendlyName).Trim(), $env:RMA_MODEL, $comparison) -or
        -not [string]::Equals([string]$d.BusType, $env:RMA_BUS, $comparison) -or
        $d.Number -ne $number -or $d.Size -ne [uint64]::Parse($env:RMA_SIZE)) { throw 'RMA:ProtectedOrChanged' }
    if ($env:RMA_INTERNAL -ceq '1') {
        if ([string]$d.BusType -notin 'NVMe','SATA','ATA','SAS','RAID','SCSI'){throw 'RMA:ExpectedInternalDisk'}
    } elseif ([string]$d.BusType -ine 'USB') {throw 'RMA:USBRequired'}
    return $d
}
function Assert-RmaPartitionMap($disk) {
    # An empty target is legitimate. Querying by disk number alone can raise
    # "not found" on a RAW disk, so verify the empty case from the full set.
    if ($disk.NumberOfPartitions -eq 0) {
        $parts = @(Get-Partition -ErrorAction Stop | Where-Object { $_.DiskNumber -eq $disk.Number })
    } else {
        $parts = @(Get-Partition -DiskNumber $disk.Number -ErrorAction Stop)
    }
    if ($parts.Count -ne $disk.NumberOfPartitions -or
        ($disk.PartitionStyle -eq 'RAW' -and $parts.Count -ne 0)) {throw 'RMA:PartitionCountChanged'}
    foreach ($part in $parts) {
        if ($part.DiskNumber -ne $disk.Number -or $null -eq $part.IsBoot -or $null -eq $part.IsSystem -or
            $part.DriveLetter -eq 'C' -or $part.IsBoot -or $part.IsSystem) {throw 'RMA:ProtectedPartition'}
    }
}
function Assert-RmaLetterFree([char]$letter) {
    if ([string]$letter -cnotmatch '^[D-Z]$' -or [IO.Directory]::GetLogicalDrives() -contains ([string]$letter + ':\')) {
        throw 'RMA:DriveLetterInUse'
    }
}
function Get-RmaGpt {
    $disk = Get-RmaTarget
    if ($disk.PartitionStyle -ne 'GPT' -or [guid]$disk.Guid -ne $layoutGuid) {throw 'RMA:DiskLayoutChanged'}
    return $disk
}
function Get-RmaPartition($created, [uint32]$expectedNumber, [guid]$type, [char]$letter) {
    # Resolve by hardware partition identity. A letter, number, GPT type
    # or offset alone can be recycled while the UI waits for storage I/O.
    if (@($created).Count -ne 1 -or $created.DiskNumber -ne $number -or
        $created.PartitionNumber -ne $expectedNumber -or [guid]$created.GptType -ne $type -or
        [string]::IsNullOrWhiteSpace($created.DiskId) -or [guid]$created.Guid -eq [guid]::Empty -or
        $created.Size -le 0 -or $created.Offset -le 0) { throw 'RMA:InvalidPartitionIdentity' }
    $rows = @(Get-Partition -DiskId $created.DiskId -Offset $created.Offset -ErrorAction Stop)
    if ($rows.Count -ne 1) { throw 'RMA:AmbiguousPartition' }
    $live = $rows[0]
    if ($live.DiskNumber -ne $number -or $live.PartitionNumber -ne $expectedNumber -or
        -not [string]::Equals($live.DiskId, $created.DiskId, [StringComparison]::OrdinalIgnoreCase) -or
        [guid]$live.Guid -ne [guid]$created.Guid -or [guid]$live.GptType -ne $type -or
        $live.Offset -ne $created.Offset -or $live.Size -ne $created.Size -or
        ($letter -ne [char]0 -and $live.DriveLetter -ne $letter) -or
        $null -eq $live.IsBoot -or $null -eq $live.IsSystem -or
        $live.DriveLetter -eq 'C' -or $live.IsBoot -or $live.IsSystem) { throw 'RMA:UnexpectedPartition' }
    $null = Get-RmaGpt
    return $live
}
function Get-RmaVolumePath($partition, [string]$filesystem) {
    $volumes = @(Get-Volume -Partition $partition -ErrorAction Stop)
    if ($volumes.Count -ne 1 -or $volumes[0].FileSystem -ne $filesystem) { throw 'RMA:FormatFailed' }
    # Accept exactly one volume GUID, never an arbitrary path, device name
    # or mountvol option supplied by metadata on removable storage.
    $prefix = '\\?\Volume'
    $path = [string]$volumes[0].Path
    if ($path.Length -ne ($prefix.Length + 39) -or
        -not $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -or
        -not $path.EndsWith('\')) { throw 'RMA:InvalidVolumePath' }
    $guid = [guid]::ParseExact($path.Substring($prefix.Length, 38), 'B')
    if ($guid -eq [guid]::Empty) {throw 'RMA:InvalidVolumeGuid'}
    return ($prefix + $guid.ToString('B') + '\')
}
function Assert-RmaMount([char]$letter, [string]$expected) {
    $actual = @(& $mountvol ([string]$letter + ':\') /L)
    if ($LASTEXITCODE -ne 0 -or $actual.Count -ne 1 -or
        -not [string]::Equals($actual[0].Trim(), $expected, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'RMA:MountChanged'
    }
}
function Assert-RmaEsp($created, [string]$volume) {
    $live = Get-RmaPartition $created 1 $espType ([char]0)
    if ((Get-RmaVolumePath $live 'FAT32') -cne $volume) {throw 'RMA:EfiVolumeChanged'}
    Assert-RmaMount $efiLetter $volume
}
function Confirm-RmaStart {
    [Console]::WriteLine('RMA:AwaitingConsent')
    [Console]::Out.Flush()
    if ([Console]::ReadLine() -cne 'PROCEED') { throw 'RMA:Cancelled' }
}
if ($efiLetter -eq $winLetter -or
    -not [string]::Equals($env:RMA_CONFIRM, ('WIPE DISK ' + $number), [StringComparison]::Ordinal)) {throw 'RMA:NoConsent'}
Assert-RmaLetterFree $efiLetter
Assert-RmaLetterFree $winLetter
Assert-RmaPartitionMap (Get-RmaTarget)
if ($env:RMA_ACTION -ceq 'inspect') {return}
if ($env:RMA_ACTION -cne 'rebuild') {throw 'RMA:NoAction'}
# Bind every mutation to a verified object. Never fall back to a disk or
# volume resolved by a display name, label, ordinal, or implicit selection.
$disk = Get-RmaTarget
Assert-RmaPartitionMap $disk
Assert-RmaLetterFree $efiLetter
Assert-RmaLetterFree $winLetter
Confirm-RmaStart
[Console]::WriteLine('RMA:LayoutStarted')
if ($disk.PartitionStyle -ne 'RAW') {
    Clear-Disk -InputObject $disk -RemoveData -RemoveOEM -Confirm:$false
}
$raw = Get-RmaTarget
if ($raw.PartitionStyle -ne 'RAW') {throw 'RMA:ClearFailed'}
Initialize-Disk -InputObject $raw -PartitionStyle GPT
$gpt = Get-RmaTarget
if ($gpt.PartitionStyle -ne 'GPT' -or [guid]$gpt.Guid -eq [guid]::Empty) {throw 'RMA:NotGPT'}
$layoutGuid = [guid]$gpt.Guid
# Some storage providers create a reserved partition during initialization.
# Only the newly initialized disk, and only the one reserved partition, qualifies.
if ($gpt.NumberOfPartitions -gt 0) {
    $parts = @(Get-Partition -DiskNumber $number)
    if ($gpt.NumberOfPartitions -ne 1 -or $parts.Count -ne 1 -or
        [guid]$parts[0].GptType -ne [guid]'{e3c9e316-0b5c-4db8-817d-f92df00215ae}' -or
        $null -eq $parts[0].IsBoot -or $null -eq $parts[0].IsSystem -or
        $parts[0].IsBoot -or $parts[0].IsSystem -or $parts[0].DriveLetter -eq 'C' -or
        $parts[0].DiskNumber -ne $gpt.Number) {throw 'RMA:UnexpectedLayout'}
    $reserved = Get-RmaPartition $parts[0] 1 ([guid]'{e3c9e316-0b5c-4db8-817d-f92df00215ae}') ([char]0)
    Remove-Partition -InputObject $reserved -Confirm:$false
}
Assert-RmaLetterFree $efiLetter
# ESPs do not support automatic drive-letter assignment on all providers.
# Keep the original typed CIM object and mount only the verified FAT32 volume.
$createdEsp = New-Partition -InputObject (Get-RmaGpt) -Size 260MB -GptType $espType
$esp = Get-RmaPartition $createdEsp 1 $espType ([char]0)
if ($esp.Size -ne 260MB) {throw 'RMA:EFILayout'}
Format-Volume -Partition $esp -FileSystem FAT32 -NewFileSystemLabel 'RMA-BOOT' -Force -Confirm:$false | Out-Null
$esp = Get-RmaPartition $createdEsp 1 $espType ([char]0)
$efiVolume = Get-RmaVolumePath $esp 'FAT32'
Assert-RmaLetterFree $efiLetter
[Console]::WriteLine('RMA:EFIVolume=' + $efiVolume)
& $mountvol ([string]$efiLetter + ':\') $efiVolume
if ($LASTEXITCODE -ne 0) {throw 'RMA:EfiMountFailed'}
try {
    Assert-RmaEsp $createdEsp $efiVolume
    [Console]::WriteLine('RMA:EFIReady')
    Assert-RmaLetterFree $winLetter
    $createdOs = New-Partition -InputObject (Get-RmaGpt) -UseMaximumSize -GptType $basicType -DriveLetter $winLetter
    $os = Get-RmaPartition $createdOs 2 $basicType $winLetter
    Format-Volume -Partition $os -FileSystem NTFS -NewFileSystemLabel $env:RMA_LABEL -Force -Confirm:$false | Out-Null
    Assert-RmaEsp $createdEsp $efiVolume
    $os = Get-RmaPartition $createdOs 2 $basicType $winLetter
    $winVolume = Get-RmaVolumePath $os 'NTFS'
    if ($winVolume -ceq $efiVolume) {throw 'RMA:VolumeCollision'}
    Assert-RmaMount $winLetter $winVolume
    [Console]::WriteLine('RMA:WinVolume=' + $winVolume)
    [Console]::WriteLine('RMA:LayoutReady')
} catch {
    $problem = $_
    Assert-RmaEsp $createdEsp $efiVolume
    & $mountvol ([string]$efiLetter + ':\') /D
    if ($LASTEXITCODE -ne 0) {throw 'RMA:EfiUnmountFailed'}
    throw $problem
}
