# Prints the folder cargo built ggml into: bin holds llama.dll and ggml.dll, backends holds
# the CPU variants and ggml-vulkan.dll. The place under the target folder differs between
# cargo versions, so it is looked up.
#   windows/find-ggml.ps1 -Root <target>\release\build
param([Parameter(Mandatory)] [string] $Root)

$dll = Get-ChildItem $Root -Recurse -Filter ggml-vulkan.dll |
    Where-Object { $_.Directory.Name -eq 'backends' } |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $dll) { throw "no ggml-vulkan.dll was built under $Root" }
$dll.Directory.Parent.FullName
