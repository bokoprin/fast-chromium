#Requires -Version 5.1
param(
    [Parameter(Mandatory = $true)][string]$ChromiumSrc,
    [string]$OutName = "FastRelease",
    [int]$Jobs = 0,
    [switch]$RaptorLake
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $RootDir "rust\fast_adblock\Cargo.toml"
$ApplyPatches = Join-Path $RootDir "scripts\apply_patches.py"
$UpdateFilters = Join-Path $RootDir "scripts\update_filters.ps1"
$ArgsTemplate = Join-Path $RootDir "config\args.win.gn"

Write-Host "[1/6] Building fast_adblock_compiler.exe ..."
& cargo build --locked --release --bin fast_adblock_compiler --manifest-path $CargoToml
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
}

Write-Host "[2/6] Applying Fast-Chromium patches to $ChromiumSrc ..."
$PatchArgs = @($ApplyPatches, $ChromiumSrc)
if ($RaptorLake) {
    $PatchArgs += "--raptorlake"
}
& python @PatchArgs
if ($LASTEXITCODE -ne 0) {
    throw "apply_patches.py failed with exit code $LASTEXITCODE"
}

Write-Host "[3/6] Updating filter lists and compiling filters.bin ..."
& $UpdateFilters

$OutDir = Join-Path $ChromiumSrc "out\$OutName"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$ArgsGn = Join-Path $OutDir "args.gn"
if (-not (Test-Path $ArgsGn)) {
    Write-Host "[4/6] Copying default Windows args.gn to $ArgsGn ..."
    Copy-Item -Path $ArgsTemplate -Destination $ArgsGn
} else {
    Write-Host "[4/6] Keeping existing $ArgsGn ..."
}

Write-Host "[5/6] Running gn gen ..."
Push-Location $ChromiumSrc
try {
    & gn gen "out\$OutName" --fail-on-unused-args
    if ($LASTEXITCODE -ne 0) {
        throw "gn gen failed with exit code $LASTEXITCODE"
    }

    Write-Host "[6/6] Running autoninja chrome ..."
    $NinjaArgs = @("-C", "out\$OutName")
    if ($Jobs -gt 0) {
        $NinjaArgs += @("-j", "$Jobs")
    }
    $NinjaArgs += "chrome"
    & autoninja @NinjaArgs
    if ($LASTEXITCODE -ne 0) {
        throw "autoninja failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$ChromeExe = Join-Path $OutDir "chrome.exe"
Write-Host "[Fast-Chromium] Build complete: $ChromeExe"
