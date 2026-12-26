<#
.SYNOPSIS
    ClashGate 本机构建与 GitHub Release 直传发布脚本（默认便携单文件 .exe）。
.EXAMPLE
    .\scripts\publish-release.ps1 -Tag v0.2.0
    .\scripts\publish-release.ps1 -Tag v0.2.0 -WithInstaller
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,
    [string]$Repo = 'booeq/ClashGate',
    [string]$ProjectName = 'ClashGate',
    [string]$Notes = '',
    [switch]$WithInstaller,
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$Draft
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$version = $Tag.TrimStart('v', 'V')

function Get-GitHubToken {
    if ($env:GH_TOKEN) { return $env:GH_TOKEN.Trim() }
    if ($env:GITHUB_TOKEN) { return $env:GITHUB_TOKEN.Trim() }
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        if (Get-Command gh -ErrorAction SilentlyContinue) {
            $ghToken = (& gh auth token 2>$null | Select-Object -First 1) -as [string]
            if ($ghToken -and $ghToken.Trim()) { return $ghToken.Trim() }
        }
        $credOutput = ("protocol=https`nhost=github.com`n" | git credential fill 2>$null) -join "`n"
        foreach ($line in ($credOutput -split "`r?`n")) {
            if ($line -like 'password=*') {
                return ($line -replace '^password=', '').Trim()
            }
        }
    } finally {
        $ErrorActionPreference = $prev
    }
    throw '未找到 GitHub Token：请设置 GH_TOKEN 环境变量或先通过 gh auth login / git credential 登录 GitHub。'
}

if (-not $SkipBuild) {
    $buildArgs = @{ Version = $version }
    if ($WithInstaller) { $buildArgs['Installer'] = $true }
    if ($SkipTests) { $buildArgs['SkipTests'] = $true }
    & (Join-Path $PSScriptRoot 'build-windows.ps1') @buildArgs
}

$distDir = Join-Path $root 'dist'
$portableLocal = Join-Path $distDir "$ProjectName.exe"
if (-not (Test-Path -LiteralPath $portableLocal)) {
    throw "未找到便携版可执行文件: $portableLocal"
}

$uploadList = New-Object System.Collections.Generic.List[object]
$uploadList.Add([PSCustomObject]@{
    LocalPath  = $portableLocal
    RemoteName = "$ProjectName-Windows-v$version.exe"
})

$setupName = "$ProjectName-Windows-v$version-setup.exe"
$setupLocal = Join-Path $distDir $setupName
if ($WithInstaller -and (Test-Path -LiteralPath $setupLocal)) {
    $uploadList.Add([PSCustomObject]@{
        LocalPath  = $setupLocal
        RemoteName = $setupName
    })
}

$sumLines = foreach ($item in $uploadList) {
    $h = (Get-FileHash -LiteralPath $item.LocalPath -Algorithm SHA256).Hash.ToLowerInvariant()
    "$h  $($item.RemoteName)"
}
$sumPath = Join-Path $distDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($sumPath, (($sumLines -join "`n") + "`n"), [System.Text.UTF8Encoding]::new($false))
[System.IO.File]::WriteAllText(
    (Join-Path $distDir 'VERSION.txt'),
    ("version=$Tag`nbuiltAt=$((Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))`n" + ($sumLines -join "`n") + "`n"),
    [System.Text.UTF8Encoding]::new($false)
)
$uploadList.Add([PSCustomObject]@{ LocalPath = $sumPath; RemoteName = 'SHA256SUMS.txt' })

$token = Get-GitHubToken
$headers = @{
    Authorization = "Bearer $token"
    Accept        = 'application/vnd.github+json'
    'User-Agent'  = "$ProjectName-Release-Script"
}

$release = $null
try {
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Tag" -Headers $headers -Method Get
    Write-Output "复用已有 Release: $($release.html_url)"
} catch {
    $bodyObj = @{
        tag_name               = $Tag
        name                   = "$ProjectName $Tag"
        draft                  = [bool]$Draft
        prerelease             = $false
        generate_release_notes = [string]::IsNullOrWhiteSpace($Notes)
    }
    if (-not [string]::IsNullOrWhiteSpace($Notes)) {
        $bodyObj['body'] = $Notes
    }
    $bodyJson = $bodyObj | ConvertTo-Json -Depth 4
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases" -Headers $headers -Method Post -ContentType 'application/json; charset=utf-8' -Body ([System.Text.Encoding]::UTF8.GetBytes($bodyJson))
    Write-Output "已创建 Release: $($release.html_url)"
}

$uploadBase = ($release.upload_url -replace '\{\?.*\}$', '')
$existingAssets = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/$($release.id)/assets" -Headers $headers -Method Get

foreach ($item in $uploadList) {
    $fileName = $item.RemoteName
    $dup = $existingAssets | Where-Object { $_.name -eq $fileName }
    foreach ($d in $dup) {
        Write-Output "删除同名旧资产: $fileName (id=$($d.id))"
        Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/assets/$($d.id)" -Headers $headers -Method Delete | Out-Null
    }
    $contentType = if ($fileName.EndsWith('.exe')) {
        'application/octet-stream'
    } else {
        'text/plain; charset=utf-8'
    }
    $encodedName = [System.Uri]::EscapeDataString($fileName)
    $uploadUri = "${uploadBase}?name=${encodedName}"
    Write-Output "正在上传: $fileName ..."
    $uploaded = Invoke-RestMethod -Uri $uploadUri -Headers $headers -Method Post -ContentType $contentType -InFile $item.LocalPath
    Write-Output "上传完成: $($uploaded.browser_download_url)"
}

Write-Output "Release 发布完成: $($release.html_url)"
