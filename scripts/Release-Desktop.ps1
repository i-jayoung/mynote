#requires -Version 7.4
# Only the explicit -Publish switch writes to production. Never launches MyNote.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^(0|[1-9]\d?)\.(0|[1-9]\d?)\.(0|[1-9]\d?)$')][string]$Version,
    [string]$Notes,
    [string]$PackageDir,
    [switch]$Publish
)
$ErrorActionPreference = 'Stop'
$repo = 'i-jayoung/mynote'
$tag = "v$Version"

function Get-ReleaseJson([string]$Endpoint) {
    foreach ($attempt in 1..3) {
        $json = gh api "repos/$repo/$Endpoint" 2>$null
        if (!$LASTEXITCODE) { return $json | ConvertFrom-Json }
        if ($attempt -lt 3) { Start-Sleep -Seconds 2 }
    }
    throw "GitHub 请求失败，请检查 gh auth status 和网络。"
}

function Get-ReleasePackages([string]$Directory) {
    $commit = git rev-parse --verify "refs/tags/$tag^{commit}"
    if ($LASTEXITCODE) { throw "本地没有 $tag，请先拉取标签。" }
    $runs = Get-ReleaseJson "actions/workflows/build-desktop.yml/runs?event=push&head_sha=$commit"
    $run = $runs.workflow_runs | Where-Object {
        $_.head_branch -ceq $tag -and $_.head_sha -ceq $commit -and
        $_.path -ceq '.github/workflows/build-desktop.yml'
    } | Select-Object -First 1
    if (!$run -or $run.conclusion -ne 'success') {
        throw "请等待标签 $tag 的三个平台都构建成功，再重试。$($run.html_url)"
    }
    Write-Host "使用 $($run.html_url)  提交 $commit"
    $result = Get-ReleaseJson "actions/runs/$($run.id)/artifacts"
    foreach ($platform in 'windows-x64','macos-arm64','macos-x86_64') {
        $a = @($result.artifacts | Where-Object { $_.name -ceq "mynote-$platform" -and !$_.expired })
        if ($a.Count -ne 1 -or $a[0].workflow_run.head_sha -cne $commit -or $a[0].digest -notmatch '^sha256:[a-f0-9]{64}$') {
            throw "缺少可验证的构建产物 $platform"
        }
        $archive = Join-Path $Directory "$platform.zip"
        $digest = $a[0].digest.Substring(7)
        if (!(Test-Path -LiteralPath $archive) -or (Get-FileHash $archive).Hash -ne $digest) {
            # PowerShell 7.4+ preserves bytes on native stdout redirection.
            $part = "$archive.part"
            foreach ($attempt in 1..3) {
                gh api "repos/$repo/actions/artifacts/$($a[0].id)/zip" 2>$null > $part
                if (!$LASTEXITCODE -and (Get-FileHash $part).Hash -eq $digest) { break }
                if ($attempt -lt 3) { Start-Sleep -Seconds 2 }
            }
            if ($LASTEXITCODE -or (Get-FileHash $part).Hash -ne $digest) {
                throw "下载中断或归档校验失败 $platform。重试时将复用已经通过校验的归档。"
            }
            Move-Item -LiteralPath $part -Destination $archive -Force
        }
        $suffix = if ($platform -eq 'windows-x64') { "$platform-Setup.exe" } else { "$platform.pkg" }
        $name = "MyNote-$Version-$suffix"
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            foreach ($item in $name,"$name.sha256") {
                $entry = $zip.GetEntry($item)
                if (!$entry -or $entry.Length -le 0 -or $entry.Length -gt 256MB) { throw "无效的文件 $item" }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $Directory $item), $true)
            }
        } finally { $zip.Dispose() }
    }
}

Push-Location (Split-Path $PSScriptRoot -Parent)
$oldSource = $env:MYNOTE_UPDATE_KEY_FILE
try {
    if ($Publish -and (!$IsWindows -or !$Notes -or !(Test-Path -LiteralPath $Notes -PathType Leaf))) {
        throw '请在 Windows 发布机上用 -Notes 指定 UTF-8 更新说明文件。'
    }
    if ($PackageDir) {
        $dir = (Resolve-Path -LiteralPath $PackageDir).Path
    } else {
        $dir = (New-Item -ItemType Directory -Path "target/desktop-release/$tag" -Force).FullName
        Get-ReleasePackages $dir
    }
    foreach ($suffix in 'windows-x64-Setup.exe','macos-arm64.pkg','macos-x86_64.pkg') {
        $name = "MyNote-$Version-$suffix"
        $file = Get-Item -LiteralPath (Join-Path $dir $name)
        $checksum = (Get-Content -LiteralPath "$($file.FullName).sha256" -Raw).Trim()
        if ($file.Length -le 0 -or $file.Length -gt 256MB -or $checksum -ne "$((Get-FileHash $file.FullName).Hash)  $name") {
            throw "安装包校验失败 $name"
        }
        if ($IsWindows -and $suffix.EndsWith('.exe') -and $file.VersionInfo.ProductVersion.Trim() -ne $Version) {
            throw "Windows 安装包版本不匹配"
        }
        Write-Host "SHA-256 OK  $name"
    }
    if (!$Publish) { Write-Host "检查完成，未上传。文件位于 $dir"; return }
    $text = (Get-Content -LiteralPath $Notes -Raw -Encoding utf8)
    if ([string]::IsNullOrWhiteSpace($text)) { throw '更新说明不能为空。' }
    $keyFile = Join-Path $env:LOCALAPPDATA 'MyNote-Release/desktop-ed25519.dpapi'
    $key = Get-Content -LiteralPath $keyFile -Raw | ConvertTo-SecureString
    $env:MYNOTE_UPDATE_KEY_FILE = '-'
    [Net.NetworkCredential]::new('', $key).Password |
        node scripts/publish-updates.mjs production-cf $Version $Notes $dir
    if ($LASTEXITCODE) { throw '发布未完成。请先核对线上版本，使用相同产物和说明重试。' }
} finally {
    $env:MYNOTE_UPDATE_KEY_FILE = $oldSource
    Pop-Location
}
