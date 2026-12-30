#Requires -Version 5.1
param(
    [Parameter(Mandatory = $true)][string]$ChromiumSrc,
    [string]$OutName = "FastRelease",
    [int]$Jobs = 0,
    [switch]$RaptorLake,
    [switch]$Ultra,
    [switch]$Pgo
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $RootDir "rust\fast_adblock\Cargo.toml"
$ApplyPatches = Join-Path $RootDir "scripts\apply_patches.py"
$UpdateFilters = Join-Path $RootDir "scripts\update_filters.ps1"
$ArgsTemplate = if ($Ultra) {
    Join-Path $RootDir "config\args.win.ultra.gn"
} else {
    Join-Path $RootDir "config\args.win.gn"
}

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
if (-not (Test-Path $ArgsGn) -or $Ultra) {
    Write-Host "[4/6] Writing args.gn from $ArgsTemplate to $ArgsGn ..."
    Copy-Item -Path $ArgsTemplate -Destination $ArgsGn -Force
} else {
    Write-Host "[4/6] Keeping existing $ArgsGn ..."
}

if ($Pgo) {
    $PgoDir = Join-Path $ChromiumSrc "chrome\build\pgo_profiles"
    $ProfData = if (Test-Path $PgoDir) {
        @(Get-ChildItem -Path $PgoDir -Filter "*.profdata" -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending)
    } else {
        @()
    }
    if ($ProfData.Count -gt 0) {
        $PgoPath = ($ProfData[0].FullName -replace "\\", "/")
        Write-Host "[Fast-Chromium] PGO profile found ($PgoPath); enabling chrome_pgo_phase = 2"
        $Content = Get-Content -Path $ArgsGn -Raw
        if ($Content -match "chrome_pgo_phase\s*=") {
            $Content = $Content -replace "chrome_pgo_phase\s*=\s*\d+", "chrome_pgo_phase = 2"
        } else {
            $Content += "`r`nchrome_pgo_phase = 2`r`n"
        }
        if ($Content -match "pgo_data_path\s*=") {
            $Content = $Content -replace 'pgo_data_path\s*=\s*"[^"]*"', "pgo_data_path = `"$PgoPath`""
        } else {
            $Content += "pgo_data_path = `"$PgoPath`"`r`n"
        }
        [System.IO.File]::WriteAllText($ArgsGn, $Content, [System.Text.UTF8Encoding]::new($false))
    } else {
        Write-Warning "No .profdata found under $PgoDir; keeping chrome_pgo_phase = 0."
    }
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
$ChromeDll = Join-Path $OutDir "chrome.dll"
Write-Host "[Fast-Chromium] Build complete:"
foreach ($Artifact in @($ChromeExe, $ChromeDll)) {
    if (Test-Path $Artifact) {
        $SizeMB = [math]::Round((Get-Item $Artifact).Length / 1MB, 2)
        Write-Host ("  {0} ({1} MB)" -f $Artifact, $SizeMB)
    }
}
