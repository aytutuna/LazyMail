# Runs the built-in engine from a folder holding lazymail-cli.exe and the published libraries,
# and fails unless every ggml and llama library in the process came from that folder.
#   windows/check-engine.ps1 -Dir <folder> -Model <gguf> [-NoVulkan] [-CpuOnly]
# -NoVulkan is for a machine whose vulkan-1.dll is hidden: ggml-vulkan.dll is in the folder, yet the
# registry must have no Vulkan backend and the model must run on the CPU.
param(
    [Parameter(Mandatory)] [string] $Dir,
    [Parameter(Mandatory)] [string] $Model,
    [switch] $NoVulkan,
    [switch] $CpuOnly
)

$ErrorActionPreference = 'Stop'
$Dir = (Resolve-Path $Dir).Path.TrimEnd('\')
$here = New-Item -ItemType Directory -Force (Join-Path ([IO.Path]::GetTempPath()) 'engine-check-cwd')
$cli = @('engine-check', $Model)
if ($CpuOnly -or $NoVulkan) { $cli += '--cpu-only' }

# From an empty folder, so the current directory cannot help either
Push-Location $here
$ErrorActionPreference = 'Continue'
try { $lines = & (Join-Path $Dir 'lazymail-cli.exe') @cli 2>&1 | ForEach-Object { "$_" } } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
if ($LASTEXITCODE -ne 0) { $lines | Write-Host; throw "lazymail-cli exited with $LASTEXITCODE" }
$lines | Write-Host

function Field([string] $name) { $lines | Where-Object { $_ -like "${name}: *" } | ForEach-Object { $_.Substring($name.Length + 2) } }
function Same([string] $a, [string] $b) { [IO.Path]::GetFullPath($a).TrimEnd('\') -ieq [IO.Path]::GetFullPath($b).TrimEnd('\') }

$from = Field 'backends from'
if (-not (Same $from $Dir)) { throw "the backends came from '$from', not '$Dir'" }

$modules = @(Field 'module')
if (-not ($modules | Where-Object { $_ -like '*\ggml.dll' })) { throw 'ggml.dll is not among the loaded modules' }
if (-not ($modules | Where-Object { $_ -like '*\ggml-cpu*.dll' })) { throw 'no CPU backend library was loaded' }
foreach ($m in $modules) {
    if (-not (Same (Split-Path $m -Parent) $Dir)) { throw "$m was loaded from outside the published folder" }
}

$backends = @(Field 'backend')
if ($NoVulkan) {
    if (-not (Test-Path (Join-Path $Dir 'ggml-vulkan.dll'))) { throw 'ggml-vulkan.dll is not in the folder' }
    if ($backends -contains 'Vulkan' -or ($modules | Where-Object { $_ -like '*\ggml-vulkan.dll' })) { throw 'the Vulkan backend loaded without a loader' }
    if ((Field 'on gpu') -ne 'false') { throw 'the model did not run on the CPU' }
}
Write-Host "engine check passed: $($modules.Count) libraries, all from $Dir"
