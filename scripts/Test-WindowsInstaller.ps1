#requires -Version 7.2
param([Parameter(Mandatory)][string]$Installer, [string]$IsccPath = $env:ISCC_PATH, [string]$UpgradeFrom)
$ErrorActionPreference = "Stop"
if (!$IsccPath) {
    $IsccPath = @("./target/installer-tools/inno/ISCC.exe", (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source, "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe", "$env:ProgramFiles\Inno Setup 7\ISCC.exe", "C:\Program Files (x86)\Inno Setup 7\ISCC.exe") | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
}
if (!$IsccPath) { throw "Supply -IsccPath pointing to Inno Setup 7 ISCC.exe" }
$setup = Get-Item -LiteralPath $Installer
$version = $setup.VersionInfo.ProductVersion.TrimEnd()
$reg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{3C0D946E-A413-48A4-884E-6D68D080FA68}_is1"
if (Test-Path -LiteralPath $reg) { throw 'Please run smoke tests in a clean Windows account without installed MyNote' }
$base = (New-Item -ItemType Directory -Path "target/test-setup-$([guid]::NewGuid())").FullName
$dir = Join-Path $base "测试 MyNote"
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
            if ((Get-FileHash "$dir/$file").Hash -ne (Get-FileHash "target/release/$file").Hash) {throw "Binary mismatch"}
        }
        if ($label -eq 'install' -and !$UpgradeFrom) {Set-Content "$dir/user.md" "keep this file"}
        if ((Get-Content "$dir/user.md") -ne 'keep this file') {throw 'User data not preserved'}
    }
    & $IsccPath "/Q" "/O$base" "/DReleaseVersion=0.0.1" "/DFileVersion=0.0.1.0" "scripts/windows.iss"
    if ($LASTEXITCODE) {throw 'Test compilation failed'}
    $code = Invoke-TestSetup "$base/MyNote-0.0.1-windows-x64-Setup.exe" "downgrade"
    if ($code -eq 0 -or !(Select-String -LiteralPath "$base/downgrade.log" -Pattern '无法直接降级' -Quiet)) {throw "Downgrade guard failed, see $base"}
} finally {
    if ((Test-Path "$dir/unins000.exe") -and (Test-Path $reg) -and ((Get-ItemProperty $reg).InstallLocation.TrimEnd('\') -eq $dir)) {
        if ((Invoke-TestSetup "$dir/unins000.exe" "uninstall") -ne 0) {throw "Uninstall failed"}
    }
}
if ((Test-Path $reg) -or (Test-Path "$dir/mynote.exe") -or (Test-Path "$dir/mynote-mcp.exe") -or (Get-Content "$dir/user.md") -ne 'keep this file') {throw "Uninstall verification failed"}
Write-Output "Installer verified. Logs in $base"