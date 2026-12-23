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
$tag = "v$Version"
$platforms = @('windows-x64','macos-arm64','macos-x86_64')
$modern = [version]$Version -ge [version]'0.4.4'
if ($modern) { $platforms += 'windows-arm64' }
$limited = Get-Content -LiteralPath "$PSScriptRoot/release-targets.json" -Raw | ConvertFrom-Json -AsHashtable
if ($limited.ContainsKey($Version)) { $platforms = $limited[$Version] }
$suffixes = foreach ($platform in $platforms) {
    if ($platform.StartsWith('windows-')) { "$platform-Setup.exe" } else { "$platform.pkg" }
    if ($modern) { "$platform-portable.zip" }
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
        $result = python -I -X utf8 -u scripts/build_all.py --tag $tag --release-only
        if ($LASTEXITCODE) { throw "构建或校验失败，请检查 Actions。" }
        $result | Write-Host
        $runId = $result[-1]
        if ($runId -notmatch '^[0-9]+$') { throw '无法确认构建编号' }
        $dir = (Resolve-Path -LiteralPath "dist/$tag/$runId").Path
    }
    foreach ($suffix in $suffixes) {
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
