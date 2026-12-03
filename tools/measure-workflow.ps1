<#
.SYNOPSIS
    Measures a repeated local workflow with the normal Windows release executable.
.EXAMPLE
    ./tools/measure-workflow.ps1 -Exe target/windows-release/x86_64-pc-windows-msvc/release/auler.exe -Backup C:/Temp/finalized.auler-backup
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Backup,
    [ValidateRange(15, 3600)][int]$Seconds = 180,
    [string]$OutDir = (Join-Path $PSScriptRoot 'out')
)

$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'AulerMeasure.psm1') -Force
$executable = Get-Item -LiteralPath $Exe
$fixture = Get-Item -LiteralPath $Backup
if ($fixture.PSIsContainer -or $fixture.Extension -ne '.auler-backup') {
    throw 'Use a finalized .auler-backup file.'
}
$run = Join-Path $OutDir ('workflow-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$stderr = Join-Path $run 'stderr.log'
$stdout = Join-Path $run 'stdout.log'
$binaryHash = (Get-FileHash -LiteralPath $executable.FullName).Hash
$original = (Get-FileHash -LiteralPath $fixture.FullName).Hash
$app = Start-MeasuredProcess -Exe $executable.FullName -ArgumentList ('"{0}"' -f $fixture.FullName) -StdOut $stdout -StdErr $stderr -Env @{
    AULER_BENCH = 'workflow'
    AULER_BENCH_SECONDS = "$Seconds"
    AULER_LANG = 'en'
}
try {
    if (-not $app.WaitForExit(($Seconds + 100) * 1000)) { throw 'Workflow benchmark timed out.' }
    if ($app.ExitCode -ne 0) { throw "Workflow failed. See $stderr" }
}
finally {
    Stop-ProcessTree -Process $app
}
if ((Get-FileHash -LiteralPath $fixture.FullName).Hash -ne $original) {
    throw 'Workflow changed its input backup.'
}
if ((Get-FileHash -LiteralPath $executable.FullName).Hash -ne $binaryHash) {
    throw 'The executable changed during measurement.'
}
Set-Content -LiteralPath (Join-Path $run 'executable.sha256') -Encoding ascii -Value "$binaryHash  $($executable.Name)"

$lines = Get-Content -LiteralPath $stderr
$summary = @($lines | Where-Object { $_ -match '^AULER_WORKFLOW ' })
$series = @($lines | Where-Object { $_ -match '^AULER_TIMES ' })
if ($summary.Count -ne 1 -or $series.Count -ne 5) { throw "Incomplete report. See $stderr" }
$summary[0]
foreach ($line in $series) {
    $name, $data = ($line -replace '^AULER_TIMES ', '') -split ' ', 2
    $sorted = @(ConvertFrom-Json -InputObject $data | Sort-Object)
    if ($sorted.Count -eq 0) { throw "No samples for $name in $stderr" }
    [pscustomobject]@{
        Action = $name
        Samples = $sorted.Count
        MedianMs = [math]::Round((($sorted[($sorted.Count - 1) -shr 1] + $sorted[$sorted.Count -shr 1]) / 2), 2)
        P95Ms = [math]::Round($sorted[[int][math]::Ceiling($sorted.Count * 0.95) - 1], 2)
        MaxMs = [math]::Round($sorted[-1], 2)
    }
}
"Raw measurements: $stderr"
