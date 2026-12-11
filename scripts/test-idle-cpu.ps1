param(
    [Parameter(Mandatory = $true)]
    [string]$ExecutablePath,
    [double]$MaximumCpuPercent = 1.0,
    [int]$RunSeconds = 30
)

$ErrorActionPreference = "Stop"
$diagnosticPath = Join-Path $env:TEMP "sim-display-cpu-diagnostic.log"
Remove-Item -LiteralPath $diagnosticPath -Force -ErrorAction SilentlyContinue
$env:SIM_DISPLAY_CPU_DIAGNOSTICS = "1"

$process = Start-Process -FilePath $ExecutablePath -ArgumentList "--tray" -PassThru
try {
    Start-Sleep -Seconds $RunSeconds
    if ($process.HasExited) {
        throw "Sim Display exited during the idle CPU test with code $($process.ExitCode)."
    }
}
finally {
    if (!$process.HasExited) {
        Stop-Process -Id $process.Id -Force
    }
}

if (!(Test-Path -LiteralPath $diagnosticPath)) {
    throw "CPU diagnostic did not create its log at $diagnosticPath."
}

$log = Get-Content -LiteralPath $diagnosticPath
$log
$samples = @(
    $log |
        Select-String -Pattern "^process_total_cpu=([0-9.]+)%$" |
        ForEach-Object { [double]$_.Matches[0].Groups[1].Value }
)
if ($samples.Count -lt 3) {
    throw "Expected at least 3 CPU samples, found $($samples.Count)."
}

$steadyState = @($samples | Select-Object -Last 3)
$average = ($steadyState | Measure-Object -Average).Average
if ($average -gt $MaximumCpuPercent) {
    throw "Hidden idle CPU averaged $([math]::Round($average, 2))%, above the $MaximumCpuPercent% limit."
}

Write-Host "Hidden idle CPU averaged $([math]::Round($average, 2))% across the final $($steadyState.Count) samples."
