param(
    [string]$Version = "0.1.0"
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $PSScriptRoot
$TauriDir = Join-Path $ProjectRoot "src-tauri"
$ArtifactsDir = Join-Path $ProjectRoot "artifacts\v$Version"

Write-Host "[1/3] Running Rust unit tests..." -ForegroundColor Cyan
Push-Location $TauriDir
try {
    cargo test
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

    Write-Host "[2/3] Building release binary..." -ForegroundColor Cyan
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
} finally {
    Pop-Location
}

Write-Host "[3/3] Packaging Windows installer with Inno Setup..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $ArtifactsDir | Out-Null

$IsccCandidates = @(
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
)
$Iscc = $IsccCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $Iscc) {
    throw "Inno Setup 6 (ISCC.exe) not found."
}

& $Iscc "/DMyAppVersion=$Version" (Join-Path $PSScriptRoot "installer.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC.exe failed" }

$SetupExe = Join-Path $ArtifactsDir "ClashGate-Windows-v$Version-setup.exe"
if (-not (Test-Path $SetupExe)) {
    throw "Expected installer not found: $SetupExe"
}

$Hash = (Get-FileHash -Algorithm SHA256 -Path $SetupExe).Hash.ToLowerInvariant()
$SumLine = "$Hash  ClashGate-Windows-v$Version-setup.exe"
[System.IO.File]::WriteAllText((Join-Path $ArtifactsDir "SHA256SUMS.txt"), "$SumLine`n", [System.Text.UTF8Encoding]::new($false))

Write-Host "Build complete!" -ForegroundColor Green
Write-Host "  Installer : $SetupExe"
Write-Host "  SHA256    : $Hash"
