#requires -Version 7.2
# Run only in a Windows graphical session. No installed MyNote instance is used.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
$prior = $env:MYNOTE_WORKSPACE_STRESS
try {
    $build = cargo test --release --locked -p mynote --no-run --message-format json
    if ($LASTEXITCODE) { throw 'Could not compile the workspace test' }
    $artifact = $build | ForEach-Object { ConvertFrom-Json -InputObject $_ } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'mynote' -and $_.profile.test -and $_.executable } |
        Select-Object -Last 1
    if (!$artifact) { throw 'Workspace test executable not found' }
    $dir = (New-Item -ItemType Directory -Path "target/workspace-perf-$([guid]::NewGuid())").FullName
    $out = Join-Path $dir 'stdout.log'
    $err = Join-Path $dir 'stderr.log'
    $env:MYNOTE_WORKSPACE_STRESS = '1'
    $test = Start-Process -FilePath $artifact.executable -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError $err -ArgumentList @(
        '--ignored', '--nocapture', '--exact', 'ui::smoke::native_workspace_smoke'
    )
    $samples = while (!$test.WaitForExit(500)) {
        $test.Refresh()
        [pscustomobject]@{
            Seconds = [math]::Round(((Get-Date) - $test.StartTime).TotalSeconds, 2)
            PrivateMiB = [math]::Round($test.PrivateMemorySize64 / 1MB, 1)
            WorkingSetMiB = [math]::Round($test.WorkingSet64 / 1MB, 1)
        }
    }
    $test.WaitForExit()
    $samples | Export-Csv -NoTypeInformation -LiteralPath (Join-Path $dir 'memory.csv')
    Get-Content -LiteralPath $out
    Get-Content -LiteralPath $err
    Write-Output "Performance logs in $dir"
    if ($test.ExitCode) { throw "Workspace benchmark failed with code $($test.ExitCode)" }
} finally {
    $env:MYNOTE_WORKSPACE_STRESS = $prior
    Pop-Location
}
