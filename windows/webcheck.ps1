# Runs the web view check several times, each time with a web view profile that has never been used,
# and fails if any run leaked a request or broke a rule. One result file per run goes to -Out.
# Run with Windows PowerShell 5.1.
#   powershell windows/webcheck.ps1 -Exe <path to LazyMail.WebCheck.exe> -Out <folder> [-Runs 5]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Out,
    [int] $Runs = 5
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$profiles = Join-Path ([IO.Path]::GetTempPath()) ("alazy-webcheck-profiles-" + [guid]::NewGuid())
$failed = 0

try {
    for ($i = 1; $i -le $Runs; $i++) {
        $userData = Join-Path $profiles "run$i"
        $result = Join-Path $Out "run$i.txt"
        Remove-Item $result -ErrorAction SilentlyContinue
        $env:WEBVIEW2_USER_DATA_FOLDER = $userData
        $process = Start-Process $Exe -ArgumentList "`"$result`"" -PassThru
        if (-not $process.WaitForExit(180000)) {
            $process.Kill()
            Set-Content $result 'timed out'
        }
        Start-Sleep -Seconds 1
        Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" |
            Where-Object { $_.CommandLine -like "*$userData*" } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

        if (-not (Test-Path $result)) { Set-Content $result 'no result file'; $failed++ }
        elseif ($process.ExitCode -ne 0) { $failed++ }
        $lines = Get-Content $result
        $bad = @($lines | Where-Object { $_ -like 'not ok: *' -or $_ -like 'FAIL: *' -or $_ -in 'timed out', 'no result file' })
        Write-Host "run ${i}: $(@($lines | Where-Object { $_ -like 'ok: *' }).Count) checks held"
        $bad | ForEach-Object { Write-Host "  $_" }
    }
} finally {
    Remove-Item $profiles -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failed -gt 0) { throw "$failed of $Runs runs failed; see the result files in $Out" }
Write-Host "all $Runs runs passed"
