# test-lv1-prefs.ps1 - installer/lv1-prefs.ps1 against LV1-style preferences in a temp
# folder (never LV1's own file), in the Windows PowerShell the installer runs it with.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File test-lv1-prefs.ps1 [-Script <lv1-prefs.ps1>]
#
# Prints one ok/FAIL line per check; exit 0 = every check passed. LV1 may be running: the
# script under test skips its "LV1 is running" refusal when TUNESYNC_TEST is set.
param([string]$Script = (Join-Path $PSScriptRoot '..\..\installer\lv1-prefs.ps1'))
$ErrorActionPreference = 'Stop'
$env:TUNESYNC_TEST = '1'
$T = Join-Path $env:TEMP ('ts-prefs-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $T | Out-Null
$F = Join-Path $T 'LV1.Mixer SoundGrid.preferences'
$script:fail = 0
# Each check is a script block, so one that throws (an entry missing) is a FAIL, not the end.
function Check([string]$name, [scriptblock]$cond) {
    $ok = try { [bool](& $cond) } catch { $false }
    if ($ok) { "ok   $name" } else { "FAIL $name"; $script:fail = 1 }
}
function Drv($dll, $idx, $type) {
    "        <SurfaceDriver>`n            <RelativePathFromApp>Modules\$dll</RelativePathFromApp>`n            <AssignIndex>$idx</AssignIndex>`n" +
    "            <IsActive>true</IsActive>`n            <ControllerType>$type</ControllerType>`n        </SurfaceDriver>`n"
}
# LV1 16.5's file: its own GUI driver has no slot (2147483647), as on Flavius' workstation.
function Prefs([string]$extra) {
    $x = "<?xml version=`"1.0`" encoding=`"UTF-8`"?>`n<Mixer>`n    <Version>16</Version>`n    <SurfaceDrivers>`n" +
         (Drv 'SurfaceDriver_App.dll' 2147483647 'LV1') + $extra + "    </SurfaceDrivers>`n</Mixer>`n"
    [IO.File]::WriteAllText($F, $x)
    Remove-Item "$F.before-tunesync" -EA SilentlyContinue
}
function Run([string]$mode) { (& powershell -NoProfile -ExecutionPolicy Bypass -File $Script $mode -Prefs $F) -join "`n" }
# The leading comma keeps a one-entry array an array: unrolled, .Count and [0] on an XmlElement
# would look for child elements of those names.
function Ours { [xml]$x = Get-Content -Raw $F; , @($x.SelectNodes('/Mixer/SurfaceDrivers/SurfaceDriver') | Where-Object { $_.RelativePathFromApp -eq 'Modules\TuneSync_Control.dll' }) }
$myremote = Drv 'MixerController_MyMon_Control.dll' 0 'MyRemote'

# AssignIndex is TuneSync's slot in System Inventory > CONTROLS, 0-based. The installer used
# to copy LV1's own 4294967295 ("none"): TuneSync ran but sat in no slot, and was greyed out
# in the slots' lists (LV1 16.5, 2026-12-01).
Prefs ''
$out = Run '-Add'
Check 'add: one entry' { (Ours).Count -eq 1 }
Check 'add: the first slot (0) next to LV1''s own slotless entry' { (Ours)[0].AssignIndex -eq '0' }
Check 'add: the preset LV1 would write' { (Ours)[0].Surfaces.Surface.Preset -eq '54 53 30 31 00 00 00 00' }
Check 'add: backup kept' { Test-Path "$F.before-tunesync" }
$out = Run '-Add'
Check 'add twice: once' { $out -eq 'TuneSync is already in LV1 preferences' -and (Ours).Count -eq 1 }
$out = Run '-Remove'; $rc = $LASTEXITCODE
Check 'remove: gone' { (Ours).Count -eq 0 -and $rc -eq 0 }

Prefs $myremote; $null = Run '-Add'
Check 'add: the next free slot (1) after MyRemote''s 0' { (Ours)[0].AssignIndex -eq '1' }
Prefs ($myremote + (Drv 'WingNative_Control.dll' 2 'WingNative')); $null = Run '-Add'
Check 'add: a gap is used (1 between 0 and 2)' { (Ours)[0].AssignIndex -eq '1' }
Prefs ($myremote + (Drv 'WingNative_Control.dll' 1 'WingNative')); $null = Run '-Add'
Check 'add: every surface counts (2 after 0 and 1)' { (Ours)[0].AssignIndex -eq '2' }

foreach ($none in '4294967295', '2147483647') {
    Prefs ($myremote + (Drv 'TuneSync_Control.dll' $none 'TuneSync'))
    $out = Run '-Add'
    Check "repair: an entry with no slot ($none) gets slot 1" { (Ours).Count -eq 1 -and (Ours)[0].AssignIndex -eq '1' -and $out -like 'gave TuneSync slot 2*' }
    Check "repair ($none): backup first" { (Test-Path "$F.before-tunesync") -and ((Get-Content -Raw "$F.before-tunesync") -match "<AssignIndex>$none</AssignIndex>") }
}
Prefs ($myremote + (Drv 'TuneSync_Control.dll' 3 'TuneSync'))
$before = Get-Content -Raw $F
$out = Run '-Add'
Check 'an entry with a slot is left alone' { $out -eq 'TuneSync is already in LV1 preferences' -and (Get-Content -Raw $F) -eq $before }

Remove-Item -Recurse -Force $T
if ($script:fail -eq 0) { 'all checks passed'; exit 0 } else { 'SOME CHECKS FAILED'; exit 1 }
