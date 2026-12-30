#Requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
$ConfigRoot = Join-Path $env:LOCALAPPDATA "fast-chromium"
$FilterDir = Join-Path $ConfigRoot "filters"
$BinOut = Join-Path $ConfigRoot "filters.bin"
$AllowJsDst = Join-Path $ConfigRoot "allow_js.txt"
$AllowJsSrc = Join-Path $RootDir "config\allow_js.txt"

New-Item -ItemType Directory -Force -Path $FilterDir | Out-Null

# Seed allow_js.txt if missing.
if (-not (Test-Path $AllowJsDst) -and (Test-Path $AllowJsSrc)) {
    Copy-Item -Path $AllowJsSrc -Destination $AllowJsDst
    Write-Host "[Fast-Chromium] Seeded $AllowJsDst"
}

Write-Host "[Fast-Chromium] Downloading filter lists into $FilterDir ..."

function Download-Filter {
    param(
        [Parameter(Mandatory = $true)][string]$Url,
        [Parameter(Mandatory = $true)][string]$OutFile,
        [switch]$Optional
    )
    for ($i = 1; $i -le 3; $i++) {
        try {
            Invoke-WebRequest -Uri $Url -OutFile $OutFile -UseBasicParsing -ErrorAction Stop
            return $true
        } catch {
            if ($i -eq 3) {
                if ($Optional) {
                    Write-Warning "Could not fetch $Url (URL may vary by month); continuing."
                    return $false
                }
                throw
            }
            Start-Sleep -Seconds 2
        }
    }
    return $false
}

Download-Filter -Url "https://easylist.to/easylist/easylist.txt" -OutFile (Join-Path $FilterDir "01-easylist.txt") | Out-Null
Download-Filter -Url "https://easylist.to/easylist/easyprivacy.txt" -OutFile (Join-Path $FilterDir "02-easyprivacy.txt") | Out-Null
Download-Filter -Url "https://280blocker.net/files/280blocker_adblock.txt" -OutFile (Join-Path $FilterDir "03-280blocker-jp.txt") -Optional | Out-Null

$Compiler = Join-Path $RootDir "rust\fast_adblock\target\release\fast_adblock_compiler.exe"
$CargoToml = Join-Path $RootDir "rust\fast_adblock\Cargo.toml"

if (-not (Test-Path $Compiler)) {
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        Write-Host "[Fast-Chromium] Building fast_adblock_compiler.exe..."
        & cargo build --locked --release --bin fast_adblock_compiler --manifest-path $CargoToml
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    } else {
        throw "Filter compiler unavailable. Install Cargo and rerun."
    }
}

$TxtFiles = Get-ChildItem -Path $FilterDir -Filter "*.txt" -File | Sort-Object Name | ForEach-Object { $_.FullName }
if (-not $TxtFiles -or $TxtFiles.Count -eq 0) {
    throw "No filter *.txt files found in $FilterDir"
}

$BinTmp = "$BinOut.$([System.Guid]::NewGuid().ToString('N')).tmp"
try {
    & $Compiler $BinTmp @TxtFiles
    if ($LASTEXITCODE -ne 0) {
        throw "fast_adblock_compiler failed with exit code $LASTEXITCODE"
    }
    Move-Item -Force -Path $BinTmp -Destination $BinOut
} finally {
    if (Test-Path $BinTmp) {
        Remove-Item -Force -Path $BinTmp -ErrorAction SilentlyContinue
    }
}

Get-ChildItem -Path $FilterDir, $BinOut | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize
Write-Host "[Fast-Chromium] Filter update & mmap binary compilation complete."
