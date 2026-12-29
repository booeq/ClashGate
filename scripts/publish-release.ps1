<#
.SYNOPSIS
    ClashGate 本机构建并推送至自建更新源（https://update.booeq.xyz/ClashGate/）。
.EXAMPLE
    .\scripts\publish-release.ps1 -Tag v1.0.0 -Notes "更新说明"
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$ProjectName = 'ClashGate',
    [string]$Notes = '',
    [string]$SshHost = 'gcp',
    [string]$UpdatesDir = '/var/www/updates',
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$SkipIndexRefresh
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$distDir = Join-Path $root 'dist'
$version = $Tag.Trim().TrimStart('v', 'V')
$normTag = "v$version"

if (-not $SkipBuild) {
    $winArgs = @{ Version = $version }
    if ($SkipTests) { $winArgs['SkipTests'] = $true }
    & (Join-Path $PSScriptRoot 'build-windows.ps1') @winArgs
    if ($LASTEXITCODE -ne 0) { throw '构建 Windows 便携版 EXE 失败' }
}

$items = New-Object System.Collections.Generic.List[object]
$exeLocal = Join-Path $distDir "$ProjectName.exe"
if (-not (Test-Path -LiteralPath $exeLocal)) {
    throw "未找到 Windows 便携版 EXE: $exeLocal"
}
$items.Add([PSCustomObject]@{ Key = 'windows'; LocalPath = $exeLocal; RemoteName = "$ProjectName-Windows-v$version.exe" })
if ($items.Count -eq 0) {
    throw '没有可发布的产物文件'
}

$sumLines = New-Object System.Collections.Generic.List[string]
$assetsMap = [ordered]@{}
$baseUrl = 'https://update.booeq.xyz'

foreach ($it in $items) {
    $fi = Get-Item -LiteralPath $it.LocalPath
    $hash = (Get-FileHash -LiteralPath $it.LocalPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumLines.Add("$hash  $($it.RemoteName)")
    $assetsMap[$it.Key] = [ordered]@{
        filename = $it.RemoteName
        url      = "$baseUrl/$ProjectName/$($it.RemoteName)"
        sha256   = $hash
        size     = [int64]$fi.Length
    }
}

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$sumPath = Join-Path $distDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($sumPath, (($sumLines -join "`n") + "`n"), $utf8NoBom)
[System.IO.File]::WriteAllText(
    (Join-Path $distDir 'VERSION.txt'),
    ("version=$normTag`nbuiltAt=$((Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))`n" + ($sumLines -join "`n") + "`n"),
    $utf8NoBom
)

$sumItem = Get-Item -LiteralPath $sumPath
$sumHash = (Get-FileHash -LiteralPath $sumPath -Algorithm SHA256).Hash.ToLowerInvariant()
$assetsMap['checksum'] = [ordered]@{
    filename = 'SHA256SUMS.txt'
    url      = "$baseUrl/$ProjectName/SHA256SUMS.txt"
    sha256   = $sumHash
    size     = [int64]$sumItem.Length
}

$latestObj = [ordered]@{
    project     = $ProjectName
    version     = $version
    tag         = $normTag
    publishedAt = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    notes       = $Notes.Trim()
    assets      = $assetsMap
}

$stageDir = Join-Path ([System.IO.Path]::GetTempPath()) ("publish-$ProjectName-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
try {
    $uploadFiles = New-Object System.Collections.Generic.List[string]
    $keepNames = New-Object System.Collections.Generic.List[string]
    foreach ($it in $items) {
        $staged = Join-Path $stageDir $it.RemoteName
        Copy-Item -LiteralPath $it.LocalPath -Destination $staged -Force
        $uploadFiles.Add($staged)
        $keepNames.Add($it.RemoteName)
    }
    $stagedSum = Join-Path $stageDir 'SHA256SUMS.txt'
    Copy-Item -LiteralPath $sumPath -Destination $stagedSum -Force
    $uploadFiles.Add($stagedSum)
    $keepNames.Add('SHA256SUMS.txt')

    $latestLocal = Join-Path $stageDir 'latest.json'
    [System.IO.File]::WriteAllText($latestLocal, (($latestObj | ConvertTo-Json -Depth 6) + "`n"), $utf8NoBom)
    $uploadFiles.Add($latestLocal)
    $keepNames.Add('latest.json')

    $remoteProjDir = "$UpdatesDir/$ProjectName"
    $keepExpr = ($keepNames | ForEach-Object { "! -name '$_'" }) -join ' '
    Write-Host "[1/3] 准备远端目录 $remoteProjDir 并清理旧版产物..." -ForegroundColor Cyan
    & ssh $SshHost "mkdir -p '$remoteProjDir' && find '$remoteProjDir' -maxdepth 1 -type f $keepExpr -delete"
    if ($LASTEXITCODE -ne 0) { throw '远端目录准备失败' }

    Write-Host "[2/3] 上传最新产物、SHA256SUMS.txt 与 latest.json..." -ForegroundColor Cyan
    & scp @uploadFiles "${SshHost}:${remoteProjDir}/"
    if ($LASTEXITCODE -ne 0) { throw '上传产物失败' }

    if (-not $SkipIndexRefresh) {
        Write-Host "[3/3] 刷新根目录 index.json..." -ForegroundColor Cyan
        $rebuildPy = @"
import json, os, datetime
root = '$UpdatesDir'
projects = []
for entry in sorted(os.scandir(root), key=lambda e: e.name.lower()):
    if not entry.is_dir():
        continue
    lp = os.path.join(entry.path, 'latest.json')
    if os.path.isfile(lp):
        with open(lp, 'r', encoding='utf-8') as f:
            projects.append(json.load(f))
idx = {
    'updatedAt': datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
    'count': len(projects),
    'projects': projects,
}
tmp = os.path.join(root, 'index.json.tmp')
with open(tmp, 'w', encoding='utf-8') as f:
    json.dump(idx, f, ensure_ascii=False, indent=2)
    f.write('\n')
os.replace(tmp, os.path.join(root, 'index.json'))
"@
        $rebuildPy | & ssh $SshHost 'python3 -'
        if ($LASTEXITCODE -ne 0) { throw '刷新 index.json 失败' }
    }
} finally {
    Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "已发布至 $baseUrl/$ProjectName/latest.json ($normTag)" -ForegroundColor Green
