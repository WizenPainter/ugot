# The package for the Microsoft Store, installed as the Store would: store.ps1 PACKAGE.msix PICTURES
# Only for a computer that is thrown away: it trusts a certificate made here, which stands in for Microsoft's.
param([string]$Package, [string]$Shots)
$ErrorActionPreference = 'Stop'; $script:bad = 0
$Family = 'Booschnie.Ugot_x1zr6w6ahnpj4'; $Id = "$Family!Ugot"
function Check($What, $Ok) { if ($Ok) { "ok   $What" } else { "FAIL $What"; $script:bad++ } }
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr w, int x, int y, int cx, int cy, bool paint);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr w, int what, out Rect r, int size);
}
'@
function Shot($Name, $Window) {
  if ($Window) { $r = New-Object Win+Rect; [void][Win]::DwmGetWindowAttribute($Window, 9, [ref]$r, 16) } else { $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds; $r = New-Object Win+Rect; $r.R = $b.Width; $r.B = $b.Height }
  $m = New-Object Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T); [Drawing.Graphics]::FromImage($m).CopyFromScreen($r.L, $r.T, 0, 0, $m.Size); $m.Save("$Shots\$Name.png"); $m.Dispose()
}
function Press($Keys, $Wait = 1200) { [Windows.Forms.SendKeys]::SendWait($Keys); Start-Sleep -Milliseconds $Wait }
# Who opened the browser, if anyone did: Ugot must not do so by itself. The part of Edge that draws mail is another program.
function Browser($When) {
  $all = @(Get-CimInstance Win32_Process); $e = @($all | Where-Object { $_.Name -eq 'msedge.exe' -and $_.CommandLine -notmatch '--type=' })
  if (-not $e) { return "     $When`: no browser" }
  foreach ($x in $e) { $by = $all | Where-Object ProcessId -eq $x.ParentProcessId; "     $When`: browser $($x.ProcessId) since $($x.CreationDate.ToString('HH:mm:ss')), by $($x.ParentProcessId) $($by.Name) [$($by.CommandLine)]: $($x.CommandLine)" }
}
function Ugots { @(Get-Process ugot -ErrorAction SilentlyContinue) }
New-Item -ItemType Directory -Force $Shots | Out-Null; $Shots = (Resolve-Path $Shots).Path
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force; Start-Sleep 3 } catch { "The screen stays as it is: $_" }

$signed = "$env:TEMP\signed.msix"; Copy-Item $Package $signed
$cert = New-SelfSignedCertificate -Type Custom -Subject 'CN=8936530B-5FF8-4FFF-A46D-C210562D8508' -KeyUsage DigitalSignature -CertStoreLocation Cert:\CurrentUser\My -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
Export-Certificate -Cert $cert -FilePath "$env:TEMP\t.cer" | Out-Null; Import-Certificate -FilePath "$env:TEMP\t.cer" -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
$sign = (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\signtool.exe' | Sort-Object FullName)[-1].FullName
& $sign sign /q /fd SHA256 /sha1 $cert.Thumbprint $signed; if ($LASTEXITCODE) { throw 'signing for the test failed' }
Add-AppxPackage -Path $signed; $p = Get-AppxPackage -Name Booschnie.Ugot
Check "it installs, as $($p.PackageFamilyName) $($p.Version)" ($p.PackageFamilyName -eq $Family)

# As a click in the Start menu does.
Browser 'before the start'
Start-Process "shell:AppsFolder\$Id"; Start-Sleep 12
$one = Ugots; Check 'it starts from the Start menu' ($one.Count -eq 1 -and $one[0].Path -like '*WindowsApps*')
Shot 'first'; Browser 'after the start'
$found = @(Get-ChildItem "$env:LOCALAPPDATA\Packages\$Family\LocalCache\Local", $env:LOCALAPPDATA -Filter 'Ugot App Store' -ErrorAction SilentlyContinue)
Check "its mailbox is there ($($found.FullName -join ', '))" ($found.Count -ge 1 -and (Test-Path "$($found[0].FullName)\mail.db"))
$alias = "$env:LOCALAPPDATA\Microsoft\WindowsApps\ugot.exe"; Check 'other programs can start it' (Test-Path $alias)
$ask = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}', '{"jsonrpc":"2.0","method":"notifications/initialized"}', '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
$said = ($ask | & $alias mcp 2>&1) -join "`n"; Check 'an AI app reaches it, with the same mailbox' ($said -match '"tools"'); Browser 'after the AI app'
if ($said -notmatch '"tools"') { $said }
$handlers = (Get-ItemProperty "HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\$($p.PackageFullName)\Ugot\Capabilities\URLAssociations" -ErrorAction SilentlyContinue).mailto
Check "Windows offers it for mail addresses ($handlers)" ($handlers -like 'AppX*')
Ugots | ForEach-Object { [void]$_.CloseMainWindow() }; Start-Sleep 4; Check 'closing the window ends it' ((Ugots).Count -eq 0)
Start-Process "shell:AppsFolder\$Id"; Start-Sleep 7; Check 'it opens the same mailbox again' ((Ugots).Count -eq 1); Shot 'again'; Browser 'after the second start'
Ugots | Stop-Process -Force; Start-Sleep 2

# The made-up mail, for the pictures in the Store. What draws the messages runs in the package too.
Start-Process $alias '--demo'; Start-Sleep 12; $w = (Ugots)[0].MainWindowHandle
[void][Win]::MoveWindow($w, 160, 40, 1600, 960, $true); [void][Win]::SetForegroundWindow($w); Start-Sleep 5; Browser 'with the made-up mail'; Shot 'screen'
$mine = @(Get-CimInstance Win32_Process | Where-Object Name -eq 'ugot.exe').ProcessId
Check 'it opens no browser by itself' (-not (Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'msedge.exe' -and $_.ParentProcessId -in $mine }))
# The welcome of a browser that something else opened would cover the pictures.
Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 2; [void][Win]::SetForegroundWindow($w); Start-Sleep 1; Shot 'store-1' $w
Press '^k'; Shot 'store-2' $w; Press '{ESC}'
Press 'r' 2500; Shot 'store-3' $w; Press '{ESC}'
Press '?'; Shot 'store-4' $w; Press '{ESC}'
Press '^,'; Shot 'store-5' $w; Press '{ESC}'
Browser 'at the end'; Ugots | Stop-Process -Force; Start-Sleep 2
Remove-AppxPackage -Package $p.PackageFullName; Check 'it can be removed' (-not (Get-AppxPackage -Name Booschnie.Ugot))
exit $script:bad
