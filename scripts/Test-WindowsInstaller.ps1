#requires -Version 7.2
param([Parameter(Mandatory)][string]$Installer, [string]$IsccPath = $env:ISCC_PATH, [string]$UpgradeFrom,
    [switch]$Isolated, [string]$PreviousBinaries)
$ErrorActionPreference = "Stop"
if (!$IsccPath) {
    $IsccPath = @("./target/installer-tools/inno/ISCC.exe", (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source, "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe", "$env:ProgramFiles\Inno Setup 7\ISCC.exe", "C:\Program Files (x86)\Inno Setup 7\ISCC.exe") | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
}
if (!$IsccPath) { throw "Supply -IsccPath pointing to Inno Setup 7 ISCC.exe" }
$setup = Get-Item -LiteralPath $Installer
$version = $setup.VersionInfo.ProductVersion.TrimEnd()
$productId = '{3C0D946E-A413-48A4-884E-6D68D080FA68}'
if ($Isolated -and $UpgradeFrom) { throw 'Use -PreviousBinaries with -Isolated. A production installer cannot use a test AppId.' }
if ($PreviousBinaries -and !$Isolated) { throw 'Previous binaries require -Isolated' }
$testId = if ($Isolated) { [guid]::NewGuid().ToString('B') } else { $productId }
$reg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$($testId)_is1"
if (Test-Path -LiteralPath $reg) { throw 'Please run smoke tests in a clean Windows account without installed MyNote' }
$base = (New-Item -ItemType Directory -Path "target/test-setup-$([guid]::NewGuid())").FullName
$dir = Join-Path $base "测试 MyNote"
function New-IsolatedPackage([string]$binaryDir, [string]$release, [string]$numeric) {
    if (!$Isolated -or $testId -eq $productId) { throw 'Expected isolated installer identity' }
    if ($release -notmatch '^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.]+)?$' -or $numeric -notmatch '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$') {
        throw 'Invalid test version'
    }
    $root = (Resolve-Path -LiteralPath '.').Path
    $source = (Resolve-Path -LiteralPath $binaryDir).Path
    $script = Get-Content -Raw -Encoding utf8 -LiteralPath 'scripts/windows.iss'
    $script = $script.Replace($productId, $testId).Replace('CloseApplications=yes', 'CloseApplications=no')
    $script = $script.Replace('..\target\', "$root\target\").Replace('..\docs\', "$root\docs\")
    $script = $script.Replace('DefaultDirName={localappdata}\Programs\MyNote', "DefaultDirName=$dir")
    if (!$script.Contains("AppId={$testId") -or !$script.Contains("\Uninstall\$($testId)_is1") -or $script.Contains($productId)) {
        throw 'Could not isolate all installer identifiers'
    }
    $fixture = Join-Path $base "$release.iss"
    Set-Content -LiteralPath $fixture -Value $script -Encoding utf8BOM
    & $IsccPath "/Q" "/O$base" "/DBinDir=$source" "/DReleaseVersion=$release" "/DFileVersion=$numeric" $fixture | Out-Host
    if ($LASTEXITCODE) { throw 'Isolated installer compilation failed' }
    return Get-Item -LiteralPath "$base/MyNote-$release-windows-x64-Setup.exe"
}
$bin = if ($env:CARGO_TARGET_DIR) { Join-Path $env:CARGO_TARGET_DIR 'release' } else { 'target/release' }
if ($Isolated) {
    $setup = New-IsolatedPackage $bin $version $setup.VersionInfo.FileVersion.TrimEnd()
    if ($PreviousBinaries) {
        $old = (Get-Item -LiteralPath (Join-Path $PreviousBinaries 'mynote.exe')).VersionInfo
        $UpgradeFrom = (New-IsolatedPackage $PreviousBinaries $old.ProductVersion.TrimEnd() $old.FileVersion.TrimEnd()).FullName
    }
}
function Invoke-TestSetup([string]$path,[string]$label) {
    $arguments = '/SP- /VERYSILENT /NORESTART /SUPPRESSMSGBOXES /NOICONS /TASKS="" /DIR="'+$dir+'" /LOG="'+$base+'\'+$label+'.log"'
    $proc = Start-Process -FilePath $path -ArgumentList $arguments -PassThru -WindowStyle Hidden -Wait
    Write-Host "$label exited $($proc.ExitCode)"
    return $proc.ExitCode
}
try {
    if ($UpgradeFrom) {
        $previous = Get-Item -LiteralPath $UpgradeFrom
        if ((Invoke-TestSetup $previous.FullName 'previous') -ne 0) {throw 'Previous setup failed'}
        $prior = Get-ItemProperty -LiteralPath $reg
        if ($prior.DisplayVersion -ne $previous.VersionInfo.ProductVersion.TrimEnd() -or $prior.InstallLocation.TrimEnd('\') -ne $dir) {throw 'Previous registration mismatch'}
        Set-Content "$dir/user.md" "keep this file"
    }
    foreach ($label in 'install','repair') {
        if ((Invoke-TestSetup $setup.FullName $label) -ne 0) {throw "Install failed, see $base"}
        $record = Get-ItemProperty -LiteralPath $reg
        if ($record.DisplayVersion -ne $version -or $record.InstallLocation.TrimEnd('\') -ne $dir) {throw "Registration mismatch"}
        foreach ($file in "mynote.exe","mynote-mcp.exe") {
            if ((Get-FileHash "$dir/$file").Hash -ne (Get-FileHash "$bin/$file").Hash) {throw "Binary mismatch"}
        }
        if ($label -eq 'install' -and !$UpgradeFrom) {Set-Content "$dir/user.md" "keep this file"}
        if ((Get-Content "$dir/user.md") -ne 'keep this file') {throw 'User data not preserved'}
    }
    if ($Isolated) {
        $null = New-IsolatedPackage $bin '0.0.1' '0.0.1.0'
    } else {
        & $IsccPath "/Q" "/O$base" "/DBinDir=$((Resolve-Path $bin).Path)" "/DReleaseVersion=0.0.1" "/DFileVersion=0.0.1.0" "scripts/windows.iss"
        if ($LASTEXITCODE) {throw 'Test compilation failed'}
    }
    $code = Invoke-TestSetup "$base/MyNote-0.0.1-windows-x64-Setup.exe" "downgrade"
    if ($code -eq 0 -or !(Select-String -LiteralPath "$base/downgrade.log" -Pattern '无法直接降级' -Quiet)) {throw "Downgrade guard failed, see $base"}
} finally {
    if ((Test-Path "$dir/unins000.exe") -and (Test-Path $reg) -and ((Get-ItemProperty $reg).InstallLocation.TrimEnd('\') -eq $dir)) {
        if ((Invoke-TestSetup "$dir/unins000.exe" "uninstall") -ne 0) {throw "Uninstall failed"}
    }
}
if ((Test-Path $reg) -or (Test-Path "$dir/mynote.exe") -or (Test-Path "$dir/mynote-mcp.exe") -or (Get-Content "$dir/user.md") -ne 'keep this file') {throw "Uninstall verification failed"}
Write-Output "Installer verified. Logs in $base"
