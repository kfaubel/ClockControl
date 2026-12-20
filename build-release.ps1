param(
    [string]$Output = "clock-control.bin"
)

$ErrorActionPreference = "Stop"
$repoRoot = $PSScriptRoot
Set-Location $repoRoot

$elf = Join-Path $repoRoot "target\xtensa-esp32s3-espidf\release\clock-control"

Write-Host "Building ESP32-S3 release firmware..."
& cargo build --release
if ($LASTEXITCODE -ne 0) {
    throw "The release build failed. On Windows, build from a short path such as C:\s2 or in WSL2."
}

$bootloader = Get-ChildItem `
    -Path (Join-Path $repoRoot "target\xtensa-esp32s3-espidf\release") `
    -Recurse -Filter bootloader.bin -ErrorAction SilentlyContinue |
    Select-Object -First 1
$partitionTable = Get-ChildItem `
    -Path (Join-Path $repoRoot "target\xtensa-esp32s3-espidf\release") `
    -Recurse -Filter partition-table.bin -ErrorAction SilentlyContinue |
    Select-Object -First 1

if (-not (Test-Path $elf)) {
    throw "Application ELF not found: $elf"
}
if ($null -eq $bootloader) {
    throw "Bootloader binary not found under target\xtensa-esp32s3-espidf\release"
}
if ($null -eq $partitionTable) {
    throw "Partition table not found under target\xtensa-esp32s3-espidf\release"
}

$outputPath = if ([IO.Path]::IsPathRooted($Output)) {
    $Output
} else {
    Join-Path $repoRoot $Output
}

& espflash save-image `
    --merge `
    --chip esp32s3 `
    --flash-size 4mb `
    --flash-mode qio `
    --flash-freq 80mhz `
    --bootloader $bootloader.FullName `
    --partition-table $partitionTable.FullName `
    $elf `
    $outputPath

if ($LASTEXITCODE -ne 0) {
    throw "espflash failed to generate the merged image."
}

Write-Host "Merged firmware image: $outputPath"
