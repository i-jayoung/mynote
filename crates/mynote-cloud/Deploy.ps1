#requires -Version 7.2
param(
    [ValidateSet("staging","production")][string]$Mode="staging",
    [switch]$FirstInstall,
    [switch]$DryRun
)
$ErrorActionPreference="Stop"
if (!$IsWindows -and $FirstInstall) {throw "FirstInstall requires Windows DPAPI. On macOS use cf deploy --secrets-file as documented."}
Push-Location $PSScriptRoot
$secretFile=$null
try {
    $cf=Join-Path $PSScriptRoot "node_modules/.bin/cf.cmd"
    if (!(Test-Path $cf)) { throw "Run npm ci first." }
    node package-worker.mjs $Mode
    if ($LASTEXITCODE -ne 0) { throw "Worker build failed." }
    $flags=@("deploy","--prebuilt","--mode",$Mode)
    if ($DryRun) { $flags+="--dry-run" }
    elseif ($FirstInstall) {
        $name=if ($Mode -eq "staging") {"mynote-sync-staging"} else {"mynote-sync"}
        $rows=& $cf workers scripts search --name $name
        if ($LASTEXITCODE -ne 0) {throw "Worker preflight failed."}
        $workers=$rows | ConvertFrom-Json
        if ($workers | Where-Object {$_.name -eq $name -or $_.id -eq $name}) {throw "Worker already exists."}
        $base=Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'mynote'
        [void][IO.Directory]::CreateDirectory($base)
        $file=Join-Path $base "bootstrap-$Mode.dpapi"
        if (Test-Path -LiteralPath $file) {
            $secured=Get-Content -LiteralPath $file | ConvertTo-SecureString
            $bootstrap=[Net.NetworkCredential]::new("",$secured).Password
        } else {
            $bootstrap=[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
            ConvertTo-SecureString $bootstrap -AsPlainText -Force | ConvertFrom-SecureString | Set-Content -LiteralPath $file
        }
        $secretFile=Join-Path ([IO.Path]::GetTempPath()) ("mynote-"+[guid]::NewGuid().ToString("N")+".json")
        @{BOOTSTRAP=$bootstrap} | ConvertTo-Json -Compress | Set-Content -LiteralPath $secretFile -Encoding utf8NoBOM
        $flags+=@("--secrets-file",$secretFile)
    }
    $result=& $cf @flags 2>&1
    $exit=$LASTEXITCODE
    $result | Write-Output
    if($exit -ne 0){throw "Deployment failed."}
}finally{
    if ($secretFile -and (Test-Path -LiteralPath $secretFile)) {Remove-Item -LiteralPath $secretFile}
    Pop-Location
}
