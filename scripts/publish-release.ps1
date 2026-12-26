param(
    [string]$Version = "0.2.0",
    [string]$Owner = "booeq",
    [string]$Repo = "ClashGate"
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$ProjectRoot = Split-Path -Parent $PSScriptRoot
$Tag = "v$Version"
$ArtifactsDir = Join-Path $ProjectRoot "artifacts\$Tag"
$SetupExe = Join-Path $ArtifactsDir "ClashGate-Windows-$Tag-setup.exe"
$ShaFile = Join-Path $ArtifactsDir "SHA256SUMS.txt"

if (-not (Test-Path $SetupExe)) { throw "Installer not found: $SetupExe" }
if (-not (Test-Path $ShaFile)) { throw "SHA256SUMS.txt not found: $ShaFile" }

# Resolve GitHub token (GH_TOKEN / GITHUB_TOKEN / git credential fill)
$Token = if ($env:GH_TOKEN) { $env:GH_TOKEN } elseif ($env:GITHUB_TOKEN) { $env:GITHUB_TOKEN } else { "" }
if (-not $Token) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $cred = "protocol=https`nhost=github.com`n`n" | git credential fill 2>$null
    $ErrorActionPreference = $prevEap
    foreach ($line in $cred) {
        if ($line -match '^password=(.+)$') {
            $Token = $Matches[1].Trim()
            break
        }
    }
}
if (-not $Token) { throw "GitHub token not found in environment or git credential manager." }

$Headers = @{
    Authorization = "Bearer $Token"
    Accept        = "application/vnd.github+json"
    "User-Agent"  = "ClashGate-Release-Script"
}

# 1. Ensure repository exists
try {
    Invoke-RestMethod -Uri "https://api.github.com/repos/$Owner/$Repo" -Headers $Headers -Method Get | Out-Null
    Write-Host "Repo $Owner/$Repo exists." -ForegroundColor Cyan
} catch {
    Write-Host "Creating GitHub repo $Owner/$Repo..." -ForegroundColor Cyan
    $repoBody = @{
        name        = $Repo
        description = "ClashGate - Lightweight app-whitelist routing & traffic statistics companion for Clash Verge Rev (Windows)"
        private     = $false
        auto_init   = $false
    } | ConvertTo-Json -Compress
    Invoke-RestMethod -Uri "https://api.github.com/user/repos" -Headers $Headers -Method Post -ContentType "application/json; charset=utf-8" -Body ([System.Text.Encoding]::UTF8.GetBytes($repoBody)) | Out-Null
}

# 2. Ensure GitHub Release exists for tag
$Release = $null
try {
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Owner/$Repo/releases/tags/$Tag" -Headers $Headers -Method Get
    Write-Host "Found existing release $Tag (id=$($Release.id))." -ForegroundColor Cyan
} catch {
    Write-Host "Creating GitHub Release $Tag..." -ForegroundColor Cyan
    $notes = @"
## ClashGate $Tag

Clash Verge Rev 轻量级应用白名单分流与流量统计伴侣（Windows）。

### 本次更新
- 应用级白名单分流：未勾选程序 100% 直连，支持「全代理」与「智能分流（国内直连）」双档模式
- 自动对接 Clash Verge 2.6.0 全局扩展脚本，并通过 Mihomo 管道 `payload` 接口秒级热重载
- 新增「流量统计」模块：支持今日（24 小时）/ 近 7 天 / 近 30 天汇总、梯子与直连双色柱状图及分软件排行下钻
- 支持系统托盘最小化后台轻量记账（可在设置中关闭）

### 下载说明
- **推荐**：下载 `ClashGate-Windows-$Tag-setup.exe` 直接安装（免管理员弹窗，自动创建桌面快捷方式，支持覆盖升级）。
"@
    $relBody = @{
        tag_name   = $Tag
        name       = "ClashGate $Tag"
        body       = $notes
        draft      = $false
        prerelease = $false
    } | ConvertTo-Json -Compress
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Owner/$Repo/releases" -Headers $Headers -Method Post -ContentType "application/json; charset=utf-8" -Body ([System.Text.Encoding]::UTF8.GetBytes($relBody))
}

# 3. Upload assets (delete existing asset with same name first if present)
$UploadBase = $Release.upload_url -replace '\{\?name,label\}$', ''
$ExistingAssets = Invoke-RestMethod -Uri "https://api.github.com/repos/$Owner/$Repo/releases/$($Release.id)/assets" -Headers $Headers -Method Get

foreach ($filePath in @($SetupExe, $ShaFile)) {
    $fileName = Split-Path -Leaf $filePath
    $old = $ExistingAssets | Where-Object { $_.name -eq $fileName } | Select-Object -First 1
    if ($old) {
        Invoke-RestMethod -Uri "https://api.github.com/repos/$Owner/$Repo/releases/assets/$($old.id)" -Headers $Headers -Method Delete | Out-Null
    }
    $contentType = if ($fileName.EndsWith(".exe")) { "application/octet-stream" } else { "text/plain; charset=utf-8" }
    Write-Host "Uploading $fileName..." -ForegroundColor Cyan
    $uploadUri = "${UploadBase}?name=$([uri]::EscapeDataString($fileName))"
    Invoke-RestMethod -Uri $uploadUri -Headers $Headers -Method Post -ContentType $contentType -InFile $filePath | Out-Null
}

Write-Host "Release published: $($Release.html_url)" -ForegroundColor Green
