# Makes vulkan-1.dll unloadable on this machine, as on a PC without a GPU driver, and checks it.
# Needs an administrator. Renames every copy it finds to vulkan-1.dll.off.
$ErrorActionPreference = 'Stop'

Add-Type -Namespace Native -Name Loader -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, SetLastError = true)]
public static extern System.IntPtr LoadLibraryW(string name);
'@

$dirs = @((Join-Path $env:SystemRoot 'System32'), (Join-Path $env:SystemRoot 'SysWOW64')) + ($env:PATH -split ';' | Where-Object { $_ -and (Test-Path $_) })
$found = @($dirs | ForEach-Object { Get-ChildItem $_ -Filter vulkan-1.dll -ErrorAction SilentlyContinue })
if (Test-Path 'C:\VulkanSDK') { $found += Get-ChildItem 'C:\VulkanSDK' -Filter vulkan-1.dll -Recurse -ErrorAction SilentlyContinue }
foreach ($file in ($found | Sort-Object FullName -Unique)) {
    try {
        Rename-Item $file.FullName "$($file.Name).off"
    } catch {
        takeown /f $file.FullName | Out-Null
        icacls $file.FullName /grant 'Administrators:F' | Out-Null
        Rename-Item $file.FullName "$($file.Name).off"
    }
    Write-Host "hid $($file.FullName)"
}

if ([Native.Loader]::LoadLibraryW('vulkan-1.dll') -ne [System.IntPtr]::Zero) { throw 'vulkan-1.dll still loads' }
Write-Host 'vulkan-1.dll does not load'
