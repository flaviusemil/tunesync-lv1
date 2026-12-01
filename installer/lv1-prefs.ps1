# lv1-prefs.ps1 - add TuneSync to eMotion LV1's control surfaces, or take it out again,
# by editing LV1's preferences while LV1 is closed (LV1 rewrites the file when it closes).
#
#   lv1-prefs.ps1 -Add [-Prefs FILE]      add the <SurfaceDriver> entry in the first free
#                                         slot (once; a backup is kept first), or give an
#                                         entry that has no slot one
#   lv1-prefs.ps1 -Remove [-Prefs FILE]   remove exactly that entry
#
# Exit codes: 0 done, 2 LV1 is running, 3 no LV1 preferences yet, 4 the file is not what
# this script knows. Adding TuneSync in LV1's Setup > Control Surfaces does the same.
param([switch]$Add, [switch]$Remove, [string]$Prefs)
$ErrorActionPreference = 'Stop'

$rel    = 'Modules\TuneSync_Control.dll'
$prefs  = if ($Prefs) { $Prefs } else { Join-Path $env:APPDATA 'Waves Audio\Preferences\LV1.Mixer SoundGrid.preferences' }
$backup = "$prefs.before-tunesync"

# TUNESYNC_TEST: tools/rig/test-lv1-prefs.ps1 edits a scratch file while LV1 may be running.
if (-not $env:TUNESYNC_TEST -and (Get-Process -Name 'eMotion LV1' -ErrorAction SilentlyContinue)) { 'eMotion LV1 is running: close it first'; exit 2 }
if (-not (Test-Path $prefs)) { "no LV1 preferences at $prefs (start LV1 once, or add TuneSync in Setup > Control Surfaces)"; exit 3 }

# LV1 writes the file without a BOM, LF line ends and 4-space indent: keep it that way.
function Save-Prefs([xml]$doc) {
    $ws = New-Object System.Xml.XmlWriterSettings
    $ws.Encoding = New-Object System.Text.UTF8Encoding($false)
    $ws.Indent = $true; $ws.IndentChars = '    '; $ws.NewLineChars = "`n"
    $w = [System.Xml.XmlWriter]::Create($prefs, $ws); $doc.Save($w); $w.Close()
}

[xml]$x = Get-Content -Raw $prefs
$drivers = $x.SelectSingleNode('/Mixer/SurfaceDrivers')
if (-not $drivers) { 'LV1 preferences have no <SurfaceDrivers>: not changed'; exit 4 }
$ours = @($drivers.SelectNodes('SurfaceDriver') | Where-Object { $_.RelativePathFromApp -eq $rel })

if ($Remove) {
    if ($ours.Count -eq 0) { 'TuneSync was not in LV1 preferences'; exit 0 }
    foreach ($n in $ours) { [void]$drivers.RemoveChild($n) }
    Save-Prefs $x
    "removed TuneSync from LV1 preferences"
    exit 0
}

# AssignIndex is the surface's slot in System Inventory > CONTROLS, 0-based. LV1's own GUI
# driver has 4294967295 (2147483647 once LV1 saves the file again): no slot, which suits a
# surface nobody should see. TuneSync needs a real one: with none, LV1 16.5 runs it in no
# slot and greys it out in the slots' lists, so it can neither be seen nor added (2026-12-01).
function Get-Slot($n) {
    $v = 0L
    if ([int64]::TryParse([string]$n.AssignIndex, [ref]$v) -and $v -ge 0 -and $v -lt 2147483647) { $v } else { $null }
}
function Get-FreeSlot {
    $used = @($drivers.SelectNodes('SurfaceDriver') | Where-Object { $_.RelativePathFromApp -ne $rel } | ForEach-Object { Get-Slot $_ } | Where-Object { $null -ne $_ })
    $i = 0L
    while ($used -contains $i) { $i++ }
    $i
}

if ($ours.Count -gt 0) {
    # An entry with no slot (what this script wrote up to 0.1.14) gets one; one LV1 wrote
    # itself, or one with a slot, is left alone.
    $lost = @($ours | Where-Object { $_.SelectSingleNode('AssignIndex') -and $null -eq (Get-Slot $_) })
    if ($lost.Count -eq 0) { 'TuneSync is already in LV1 preferences'; exit 0 }
    if (-not (Test-Path $backup)) { Copy-Item $prefs $backup }
    $slot = Get-FreeSlot
    foreach ($n in $lost) { $n.AssignIndex = [string]$slot }
    Save-Prefs $x
    "gave TuneSync slot $($slot + 1) in System Inventory > CONTROLS (it had none; backup: $backup)"
    exit 0
}
if (-not (Test-Path $backup)) { Copy-Item $prefs $backup }
$slot = Get-FreeSlot
$e = $x.CreateElement('SurfaceDriver')
foreach ($kv in @(@('RelativePathFromApp', $rel), @('AssignIndex', [string]$slot),
                  @('IsActive', 'true'), @('ControllerType', 'TuneSync'))) {
    $c = $x.CreateElement($kv[0]); $c.InnerText = $kv[1]; [void]$e.AppendChild($c)
}
$ss = $x.CreateElement('Surfaces'); $s = $x.CreateElement('Surface')
# The same 8 bytes WMSD_GetPreset returns ("TS01"), so LV1 sees a preset it could have written.
foreach ($kv in @(@('PresetSize', '8'), @('PresetVersion', '1.0'), @('Preset', '54 53 30 31 00 00 00 00'))) {
    $c = $x.CreateElement($kv[0]); $c.InnerText = $kv[1]; [void]$s.AppendChild($c)
}
[void]$ss.AppendChild($s); [void]$e.AppendChild($ss); [void]$drivers.AppendChild($e)
Save-Prefs $x
"added TuneSync to LV1 preferences in slot $($slot + 1) of System Inventory > CONTROLS (backup: $backup)"
exit 0
