# Fails when a program or library next to the app imports vulkan-1.dll at load time. Only
# ggml-vulkan.dll may, because ggml loads it when it can and goes on without it otherwise.
#   powershell windows/check-imports.ps1 -Dir <publish folder>
param([Parameter(Mandatory)] [string] $Dir)

$ErrorActionPreference = 'Stop'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$dumpbin = & $vswhere -latest -products * -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if (-not $dumpbin) { throw 'dumpbin not found' }

function Get-Imports([string] $file) {
    $lines = & $dumpbin /nologo /dependents $file
    $names = @()
    $inImports = $false
    foreach ($line in $lines) {
        if ($line -match 'Image has the following dependencies') { $inImports = $true; continue }
        if ($line -match 'Image has the following delay load dependencies') { $inImports = $false; continue }
        if ($line -match 'Summary') { $inImports = $false }
        if ($inImports -and $line -match '^\s+(\S+\.dll)\s*$') { $names += $Matches[1].ToLower() }
    }
    $names
}

$bad = @()
foreach ($file in Get-ChildItem $Dir -Filter *.dll) {
    if ($file.Name -ne 'lazymail_core.dll' -and $file.Name -notlike 'llama*.dll' -and $file.Name -notlike 'ggml*.dll') { continue }
    $imports = Get-Imports $file.FullName
    $hard = $imports -contains 'vulkan-1.dll'
    Write-Host ("{0}: {1}" -f $file.Name, $(if ($hard) { 'imports vulkan-1.dll' } else { 'no vulkan-1.dll import' }))
    if ($hard -and $file.Name -ne 'ggml-vulkan.dll') { $bad += $file.Name }
    # llama.cpp's HTTPS support would import the OpenSSL libraries, which a PC does not have
    $ssl = $imports | Where-Object { $_ -like 'libssl*' -or $_ -like 'libcrypto*' }
    if ($ssl) { $bad += "$($file.Name) (imports $($ssl -join ', '))" }
}
if ($bad) { throw "imports a library the app does not ship: $($bad -join ', ')" }
if (-not (Test-Path (Join-Path $Dir 'ggml-vulkan.dll'))) { throw 'ggml-vulkan.dll is not in the folder; the Vulkan backend is not a separate library' }
