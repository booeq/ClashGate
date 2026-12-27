param(
    [string]$Version = '',
    [switch]$Installer,
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
$ProjectRoot = Split-Path -Parent $PSScriptRoot
$TauriDir = Join-Path $ProjectRoot 'src-tauri'
$DistDir = Join-Path $ProjectRoot 'dist'
$ExeTarget = Join-Path $DistDir 'ClashGate.exe'

$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) {
    $env:PATH = "$cargoBin;$env:PATH"
}

if (-not $Version) {
    $confPath = Join-Path $TauriDir 'tauri.conf.json'
    if (Test-Path -LiteralPath $confPath) {
        $conf = Get-Content -Raw -Encoding UTF8 $confPath | ConvertFrom-Json
        $Version = $conf.version
    }
    if (-not $Version) { $Version = '0.3.2' }
}
$Version = $Version.TrimStart('v', 'V')

Push-Location $TauriDir
try {
    if (-not $SkipTests) {
        Write-Host '[1/3] Running Rust unit tests...' -ForegroundColor Cyan
        cargo test
        if ($LASTEXITCODE -ne 0) { throw 'cargo test failed' }
    }

    Write-Host '[2/3] Building release binary...' -ForegroundColor Cyan
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed' }
} finally {
    Pop-Location
}

Write-Host '[3/3] Staging portable executable into shallow dist/...' -ForegroundColor Cyan
if (Test-Path -LiteralPath $DistDir) {
    Get-ChildItem -Path $DistDir -Force | Remove-Item -Recurse -Force
} else {
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
}

$ReleaseExe = Join-Path $TauriDir 'target\release\clash-gate.exe'
if (-not (Test-Path -LiteralPath $ReleaseExe)) {
    throw "Release binary not found: $ReleaseExe"
}

Copy-Item -LiteralPath $ReleaseExe -Destination $ExeTarget -Force
$Hash = (Get-FileHash -Algorithm SHA256 -Path $ExeTarget).Hash.ToLowerInvariant()
$VersionInfo = @(
    "version=v$Version",
    "file=ClashGate.exe",
    "sha256=$Hash",
    "builtAt=$((Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))"
) -join "`n"
[System.IO.File]::WriteAllText((Join-Path $DistDir 'VERSION.txt'), "$VersionInfo`n", [System.Text.UTF8Encoding]::new($false))

if ($Installer) {
    Write-Host '[Optional] Packaging Windows installer with Inno Setup...' -ForegroundColor Cyan
    $IsccCandidates = @(
        'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
        'C:\Program Files\Inno Setup 6\ISCC.exe',
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )
    $Iscc = $IsccCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $Iscc) {
        throw 'Inno Setup 6 (ISCC.exe) not found.'
    }
    & $Iscc "/DMyAppVersion=$Version" (Join-Path $PSScriptRoot 'installer.iss')
    if ($LASTEXITCODE -ne 0) { throw 'ISCC.exe failed' }
}

Write-Host 'Build complete!' -ForegroundColor Green
Write-Host "  Portable : $ExeTarget"
Write-Host "  SHA256   : $Hash"
