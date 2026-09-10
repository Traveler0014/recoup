<#
  inspect-windows.ps1 —— 诊断用：打印 Z 序前 N 个顶层窗口，以及目标进程的窗口细节。
  用法: powershell -File inspect-windows.ps1 -Proc recoup-spike-webview
#>
param([string]$Proc = 'recoup-spike-webview', [int]$Top = 15)

Add-Type -Namespace N -Name W -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr GetTopWindow(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern int GetClassNameW(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
[DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int idx);
[StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
'@

function Describe([IntPtr]$h) {
  $sb = New-Object System.Text.StringBuilder 256
  [void][N.W]::GetClassNameW($h, $sb, 256)
  $cls = $sb.ToString()
  $tb = New-Object System.Text.StringBuilder 256
  [void][N.W]::GetWindowTextW($h, $tb, 256)
  $title = $tb.ToString()
  $pid2 = 0
  [void][N.W]::GetWindowThreadProcessId($h, [ref]$pid2)
  $pn = (Get-Process -Id $pid2 -ErrorAction SilentlyContinue).ProcessName
  $r = New-Object N.W+RECT
  [void][N.W]::GetWindowRect($h, [ref]$r)
  $ex = [N.W]::GetWindowLongPtrW($h, -20).ToInt64()
  $vis = [N.W]::IsWindowVisible($h)
  "  hwnd=0x{0:X} vis={1} ex=0x{2:X8} proc={3} cls={4} rect={5},{6}-{7},{8} title='{9}'" -f `
    $h.ToInt64(), $vis, $ex, $pn, $cls, $r.L, $r.T, $r.R, $r.B, $title
}

Write-Output "== Z order (top first) =="
$h = [N.W]::GetTopWindow([IntPtr]::Zero)
$i = 0
while ($h -ne [IntPtr]::Zero -and $i -lt $Top) {
  Describe $h
  $h = [N.W]::GetWindow($h, 2)  # GW_HWNDNEXT
  $i++
}

if (Get-Process -Name $Proc -ErrorAction SilentlyContinue) {
  Write-Output "== $Proc windows =="
  Get-Process -Name $Proc | ForEach-Object {
    Write-Output ("  pid=" + $_.Id)
    $_.MainWindowHandle | ForEach-Object { if ($_ -ne 0) { Describe $_ } }
  }
  Write-Output "(MainWindowHandle 只给一个；更多子窗口见 Z 序列表)"
}
