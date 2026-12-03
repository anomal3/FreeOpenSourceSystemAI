# The real mstsc of this Windows PC against an RDP server (xtask scenario
# `rdp-mstsc`, 03.12; also by hand: tools\rdp-mstsc.cmd). Saves the account
# for TERMSRV/<host>, writes an .rdp file, starts mstsc, presses "Connect" in
# its security dialogs, runs the actions, closes mstsc, deletes the account.
#
# Actions, one per line: `sleep S`, `shot NAME` (the session picture ->
# <ShotPrefix>NAME.png), `click X Y` / `move X Y` (session coordinates),
# `type TEXT`, `key SENDKEYS` (^s = Ctrl+S, {ENTER}...), `close`; from
# -Actions (text) or -ActionsFile.
# Output: lines `mstsc: ...`; an error dialog of mstsc -> `mstsc: ERROR ...`.
param(
  [string]$Server = '127.0.0.1', [int]$Port = 3389, [string]$User = 'test', [string]$Password = '',
  [int]$CredSsp = 1, [string]$Actions = '', [string]$ActionsFile = '', [string]$Work = '.', [string]$ShotPrefix = '',
  [int]$Width = 0, [int]$Height = 0, [int]$Seconds = 120
)
$ErrorActionPreference = 'Continue'
if ($ActionsFile) { $Actions = Get-Content -Raw -Path $ActionsFile }
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type @'
using System; using System.Runtime.InteropServices;
public class MstscW32 {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint f);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  public struct RECT { public int L, T, R, B; } public struct POINT { public int X, Y; }
}
'@
function Say($text) { [Console]::Out.WriteLine("mstsc: $text"); [Console]::Out.Flush() }

$target = "TERMSRV/$Server"
& cmdkey "/generic:$target" "/user:$User" "/pass:$Password" | Out-Null
$rdp = Join-Path $Work 'fossai-mstsc.rdp'
$lines = @(
  "full address:s:${Server}:$Port", "username:s:$User", 'prompt for credentials:i:0',
  'authentication level:i:0', "enablecredsspsupport:i:$CredSsp", 'screen mode id:i:1',
  'session bpp:i:32', 'redirectclipboard:i:1', 'audiomode:i:2', 'autoreconnection enabled:i:0',
  'redirectprinters:i:0', 'redirectsmartcards:i:0', 'drivestoredirect:s:'
)
# The window must hold the whole session (else scrollbars and a cut shot):
# mstsc keeps its own window size otherwise, 800x600 here.
if ($Width -gt 0) {
  $lines += "desktopwidth:i:$Width"; $lines += "desktopheight:i:$Height"; $lines += 'smart sizing:i:0'
  $lines += "winposstr:s:0,1,40,40,$(40 + $Width + 16),$(40 + $Height + 39)"
}
Set-Content -Path $rdp -Value $lines -Encoding Unicode
$started = Get-Date
$m = Start-Process mstsc -ArgumentList "`"$rdp`"" -PassThru
Say "started pid $($m.Id) -> ${Server}:$Port as '$User' (CredSSP $CredSsp)"
$cond = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $m.Id)
$script:failed = $false
$script:reported = @{}

# Dialogs of this mstsc: press Connect/Yes, report the others (errors).
function Dialogs {
  $wins = [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $cond)
  foreach ($win in $wins) {
    if ($win.Current.ClassName -ne '#32770') { continue }
    $all = $win.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    $press = $null; $texts = @()
    foreach ($e in $all) {
      $n = $e.Current.Name
      if (-not $n) { continue }
      if ($n -in @('Подключить', 'Connect', 'Да', 'Yes')) { $press = $e } else { $texts += $n }
    }
    if ($press) {
      Say "dialog '$($win.Current.Name)': pressing '$($press.Current.Name)'"
      $ip = $null
      if ($press.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$ip)) { $ip.Invoke() }
      else {
        Focus ([IntPtr]$win.Current.NativeWindowHandle)
        $r = $press.Current.BoundingRectangle
        [void][MstscW32]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
        [MstscW32]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); [MstscW32]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
      }
      Start-Sleep -Milliseconds 800
    } else {
      $key = $win.Current.NativeWindowHandle
      if (-not $script:reported.ContainsKey($key)) {
        $script:reported[$key] = 1
        $script:failed = $true
        Say ("ERROR dialog '" + $win.Current.Name + "': " + (($texts | Where-Object { $_ -notin @('OK', 'ОК', 'Справка', 'Help') }) -join ' | '))
      }
    }
  }
}

function Session {
  $m.Refresh()
  if ($m.HasExited) { return [IntPtr]::Zero }
  $wins = [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $cond)
  foreach ($win in $wins) { if ($win.Current.ClassName -eq 'TscShellContainerClass') { return [IntPtr]$win.Current.NativeWindowHandle } }
  return [IntPtr]::Zero
}

# Windows lets a background process take the foreground after a key event.
function Focus([IntPtr]$h) {
  if ([MstscW32]::GetForegroundWindow() -eq $h) { return }
  [MstscW32]::keybd_event(0x12, 0, 0, [IntPtr]::Zero); [MstscW32]::keybd_event(0x12, 0, 2, [IntPtr]::Zero)
  [void][MstscW32]::ShowWindow($h, 9)
  [void][MstscW32]::SetForegroundWindow($h)
  Start-Sleep -Milliseconds 400
  if ([MstscW32]::GetForegroundWindow() -ne $h) { Say "warning: could not bring window $h to the front" }
}

# The session picture: the client area of the session window, from below it
# (the window is put on top first). TscShellContainerClass holds the output
# window; its client area is the remote desktop when no scrollbars are shown.
function Origin([IntPtr]$h) {
  $c = New-Object MstscW32+RECT; [void][MstscW32]::GetClientRect($h, [ref]$c)
  $p = New-Object MstscW32+POINT; [void][MstscW32]::ClientToScreen($h, [ref]$p)
  return @($p.X, $p.Y, $c.R, $c.B)
}

function Wait-Seconds([double]$s) {
  $until = (Get-Date).AddSeconds($s)
  while ((Get-Date) -lt $until) { Dialogs; Start-Sleep -Milliseconds 300 }
}

# Up to 40 s for the session window (dialogs pressed meanwhile).
$deadline = (Get-Date).AddSeconds(40)
$h = [IntPtr]::Zero
while ((Get-Date) -lt $deadline -and -not $script:failed) {
  Dialogs
  $h = Session
  if ($h -ne [IntPtr]::Zero -and -not $m.HasExited) { break }
  if ($m.HasExited) { break }
  Start-Sleep -Milliseconds 300
}
if ($h -eq [IntPtr]::Zero) { Say 'ERROR no session window' ; $script:failed = $true }
else { Say "session window $h" }

$end = $started.AddSeconds($Seconds)
foreach ($line in ($Actions -split "`n")) {
  $line = $line.Trim()
  if (-not $line -or $script:failed) { continue }
  if ((Get-Date) -gt $end) { Say 'ERROR out of time'; $script:failed = $true; break }
  $verb, $rest = $line -split ' ', 2
  $h = Session
  if ($h -eq [IntPtr]::Zero -and $verb -ne 'sleep') { Say "ERROR the session window is gone before '$line'"; $script:failed = $true; break }
  switch ($verb) {
    'sleep' { Wait-Seconds ([double]$rest) }
    'shot' {
      $o = Origin $h
      $w = $o[2]; $hh = $o[3]
      if ($Width -gt 0) { $w = [Math]::Min($w, $Width); $hh = [Math]::Min($hh, $Height) }
      # PrintWindow (PW_RENDERFULLCONTENT): the window as it draws itself,
      # even when another window of the desktop is over it.
      $wr = New-Object MstscW32+RECT; [void][MstscW32]::GetWindowRect($h, [ref]$wr)
      $full = New-Object Drawing.Bitmap ($wr.R - $wr.L), ($wr.B - $wr.T)
      $fg = [Drawing.Graphics]::FromImage($full); $hdc = $fg.GetHdc()
      $printed = [MstscW32]::PrintWindow($h, $hdc, 2)
      $fg.ReleaseHdc($hdc); $fg.Dispose()
      $bmp = New-Object Drawing.Bitmap $w, $hh
      $g = [Drawing.Graphics]::FromImage($bmp)
      if ($printed) { $g.DrawImage($full, (New-Object Drawing.Rectangle 0, 0, $w, $hh), (New-Object Drawing.Rectangle ($o[0] - $wr.L), ($o[1] - $wr.T), $w, $hh), [Drawing.GraphicsUnit]::Pixel) }
      else { $g.CopyFromScreen($o[0], $o[1], 0, 0, $bmp.Size) }
      $png = "$ShotPrefix$rest.png"
      $bmp.Save($png, [Drawing.Imaging.ImageFormat]::Png)
      Say "shot $png ${w}x$hh (client area $($o[2])x$($o[3]))"
    }
    { $_ -in 'click', 'move' } {
      Focus $h
      $o = Origin $h
      $x, $y = $rest -split ' '
      [void][MstscW32]::SetCursorPos($o[0] + [int]$x, $o[1] + [int]$y)
      if ($verb -eq 'click') { Start-Sleep -Milliseconds 150; [MstscW32]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 80; [MstscW32]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero) }
      Say "$verb $x $y"
    }
    'type' {
      Focus $h
      $escaped = ($rest -replace '([+^%~(){}\[\]])', '{$1}')
      [Windows.Forms.SendKeys]::SendWait($escaped)
      Say "typed '$rest'"
    }
    'key' { Focus $h; [Windows.Forms.SendKeys]::SendWait($rest); Say "key $rest" }
    'close' { Stop-Process -Id $m.Id -Force -ErrorAction SilentlyContinue; Say 'closed' }
    default { Say "ERROR unknown action '$line'"; $script:failed = $true }
  }
  Dialogs
}

$m.Refresh()
if (-not $m.HasExited) { Stop-Process -Id $m.Id -Force -ErrorAction SilentlyContinue; Say 'mstsc closed' }
& cmdkey "/delete:$target" | Out-Null
Remove-Item $rdp -ErrorAction SilentlyContinue
# Why mstsc disconnected, from its own log (event 1026: reason code).
try {
  Get-WinEvent -LogName 'Microsoft-Windows-TerminalServices-RDPClient/Operational' -MaxEvents 40 -ErrorAction Stop |
    Where-Object { $_.TimeCreated -ge $started -and $_.Id -in 1026, 1105, 226, 1027, 1024 } |
    Sort-Object TimeCreated | ForEach-Object { Say ("event {0}: {1}" -f $_.Id, ($_.Message -replace '\s+', ' ')) }
} catch { }
if ($script:failed) { Say 'FAILED'; exit 1 }
Say 'done'
exit 0
