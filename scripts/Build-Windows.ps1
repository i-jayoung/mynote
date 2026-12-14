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
    $hostLine = rustc -vV | Select-String '^host: '
    $arch, $machine = switch ($hostLine.ToString().Trim()) {
        'host: x86_64-pc-windows-msvc' { 'x64'; 0x8664 }
        'host: aarch64-pc-windows-msvc' { 'arm64'; 0xaa64 }
        default { throw "Expected a Windows x64 or ARM64 MSVC toolchain" }
    }
    $id = cargo pkgid --locked -p mynote
    if ($LASTEXITCODE -or $id -notmatch '#mynote@(.+)$') { throw "Cannot determine version" }
    $version = $Matches[1]
    $target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR, $PWD.Path) } else { Join-Path $PWD 'target' }
    $bin = Join-Path $target 'release'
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
        $file = Get-Item -LiteralPath "$bin/$name.exe"
        $info = $file.VersionInfo
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($file.FullName))
        try {
            $reader.BaseStream.Position = 0x3c
            $reader.BaseStream.Position = $reader.ReadUInt32()
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
                throw "Expected $arch executable: $name"
            }
        } finally { $reader.Dispose() }
        if ($info.ProductVersion -ne $version -or $info.FileVersion -ne $fileVersion) {
            throw "Inconsistent version in $name.exe"
        }
    }
    & $compiler "/DReleaseVersion=$version" "/DFileVersion=$fileVersion" "/DTargetArch=$arch" "/DBinDir=$bin" "scripts/windows.iss"
    if ($LASTEXITCODE) { throw "Installer compilation failed" }
    $out = Get-Item "dist/MyNote-$version-windows-$arch-Setup.exe"
    if ($out.VersionInfo.ProductVersion.TrimEnd() -ne $version -or $out.VersionInfo.FileVersion.TrimEnd() -ne $fileVersion) { throw "Inconsistent installer version" }
    $hash = (Get-FileHash -Algorithm SHA256 $out.FullName).Hash.ToLowerInvariant()
    "$hash  $($out.Name)" | Set-Content -Encoding ascii "$($out.FullName).sha256"
    Write-Output "$($out.FullName)  SHA-256 $hash"
    $stage = New-Item -ItemType Directory -Path "target/installer-tools/portable-$([guid]::NewGuid())"
    Copy-Item -LiteralPath "$bin/mynote.exe","$bin/mynote-mcp.exe" -Destination $stage.FullName
    Set-Content -LiteralPath "$stage/MyNote.portable" -Value "$version windows-$arch" -Encoding ascii
    $docs = New-Item -ItemType Directory -Path "$stage/docs"
    foreach ($doc in 'SECURITY','API_AND_MCP','SYNC_PROTOCOL','CLOUD_DEPLOYMENT','VALIDATION','V0.4.0','UPDATES') {
        Copy-Item -LiteralPath "docs/$doc.md" -Destination $docs.FullName
    }
    $portable = "MyNote-$version-windows-$arch-portable.zip"
    $destination = Join-Path (Resolve-Path dist) $portable
    [IO.Compression.ZipFile]::CreateFromDirectory($stage.FullName, "$stage.zip")
    Move-Item -LiteralPath "$stage.zip" -Destination $destination -Force
    $hash = (Get-FileHash -LiteralPath $destination).Hash.ToLowerInvariant()
    "$hash  $portable" | Set-Content -Encoding ascii "$destination.sha256"
    Write-Output "$destination  SHA-256 $hash"
    if ($stage.Parent.FullName -eq (Resolve-Path 'target/installer-tools').Path -and !$stage.LinkType) {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
} finally {
    Pop-Location
}
