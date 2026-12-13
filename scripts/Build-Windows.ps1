#requires -Version 7.2
param([string]$IsccPath = $env:ISCC_PATH)
$ErrorActionPreference = "Stop"
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $candidates = @(
        $IsccPath
        (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
        "./target/installer-tools/inno/ISCC.exe"
        "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe"
        "$env:ProgramFiles\Inno Setup 7\ISCC.exe"
        "C:\Program Files (x86)\Inno Setup 7\ISCC.exe"
    )
    $compiler = $candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
    if (!$compiler) { throw "Install Inno Setup 7 with ChineseSimplified.isl or supply -IsccPath pointing to ISCC.exe." }
    if (!(rustc -vV | Select-String '^host: x86_64-pc-windows-msvc$')) { throw "Expected a Windows x64 MSVC host" }
    $id = cargo pkgid --locked -p mynote
    if ($LASTEXITCODE -or $id -notmatch '#mynote@(.+)$') { throw "Cannot determine version" }
    $version = $Matches[1]
    New-Item -ItemType Directory -Path "target/installer-tools","dist" -Force | Out-Null
    rustc --edition=2024 --test scripts/installer_assets.rs -o target/installer-tools/version-tests.exe
    if ($LASTEXITCODE) { throw "Cannot compile version tests" }
    & ./target/installer-tools/version-tests.exe
    if ($LASTEXITCODE) { throw "Version comparison failed" }
    rustc --edition=2024 -O scripts/installer_assets.rs -o target/installer-tools/assets.exe
    if ($LASTEXITCODE) { throw "Cannot compile installer assets" }
    $fileVersion = & ./target/installer-tools/assets.exe $version target/installer-tools
    if ($LASTEXITCODE) { throw "Cannot generate installer assets" }
    cargo test --locked --workspace
    if ($LASTEXITCODE) { throw "Tests failed" }
    cargo build --locked --release -p mynote -p mynote-mcp
    if ($LASTEXITCODE) { throw "Build failed" }
    foreach ($name in "mynote","mynote-mcp") {
        $info = (Get-Item "target/release/$name.exe").VersionInfo
        if ($info.ProductVersion -ne $version -or $info.FileVersion -ne $fileVersion) {
            throw "Inconsistent version in $name.exe"
        }
    }
    & $compiler "/DReleaseVersion=$version" "/DFileVersion=$fileVersion" "scripts/windows.iss"
    if ($LASTEXITCODE) { throw "Installer compilation failed" }
    $out = Get-Item "dist/MyNote-$version-windows-x64-Setup.exe"
    if ($out.VersionInfo.ProductVersion.TrimEnd() -ne $version -or $out.VersionInfo.FileVersion.TrimEnd() -ne $fileVersion) { throw "Inconsistent installer version" }
    $hash = (Get-FileHash -Algorithm SHA256 $out.FullName).Hash.ToLowerInvariant()
    "$hash  $($out.Name)" | Set-Content -Encoding ascii "$($out.FullName).sha256"
    Write-Output "$($out.FullName)  SHA-256 $hash"
} finally {
    Pop-Location
}
