# Checks the core library for the exports only the test fixture build has: the demo mailbox, the demo
# settings state and the call that points the AI engines at a test server. A release build must
# have none of them.
#   powershell windows/check-fixture.ps1 -Dll <lazymail_core.dll> -Expect none|present
param(
    [Parameter(Mandatory)] [string] $Dll,
    [Parameter(Mandatory)] [ValidateSet('none', 'present')] [string] $Expect
)

$ErrorActionPreference = 'Stop'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$dumpbin = & $vswhere -latest -products * -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if (-not $dumpbin) { throw 'dumpbin not found' }

$exports = (& $dumpbin /nologo /exports $Dll) -join "`n"
# A library that exports nothing at all would pass the check for the wrong reason.
if ($exports -notmatch 'uniffi_lazymail_core_fn_method_core_folders') { throw "$Dll exports no core calls" }

$wrong = @()
foreach ($name in 'seed_demo_mailbox', 'set_ai_address_override', 'set_demo_settings_state', 'join_demo_settings_of', 'grow_demo_trash', 'emit_demo_event') {
    $has = $exports -match "uniffi_lazymail_core_fn_method_core_$name\b"
    Write-Host ("{0}: {1}" -f $name, $(if ($has) { 'exported' } else { 'not exported' }))
    if ($has -ne ($Expect -eq 'present')) { $wrong += $name }
}
if ($wrong) { throw "$Dll with expectation '$Expect' differs for: $($wrong -join ', ')" }
