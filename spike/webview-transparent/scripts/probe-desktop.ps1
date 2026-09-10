<#
  probe-desktop.ps1 —— 判定「屏幕截图能否看到本进程所在桌面的窗口」。

  背景：本机当前处于锁屏（LockApp 在前台）。Win32 的桌面是可切换对象：
  锁屏时显示的是 WinSta0\Winlogon，而我们的进程在 WinSta0\Default。
  GetDC(NULL) 取的是「调用线程所在桌面」的屏幕 DC，因此有可能在锁屏时
  依然拍到自己桌面的合成结果（DWM 会持续合成 Default 桌面）。

  做法：在本进程桌面放一个纯色（洋红 255,0,255）无边框窗口，
  截屏取该点像素；命中说明「锁屏状态下也能做视觉验证」。
#>
param(
  [int]$X = 1200,
  [int]$Y = 200,
  [int]$W = 200,
  [int]$H = 200
)

Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$form = New-Object System.Windows.Forms.Form
$form.FormBorderStyle = 'None'
$form.StartPosition = 'Manual'
$form.Location = New-Object System.Drawing.Point($X, $Y)
$form.Size = New-Object System.Drawing.Size($W, $H)
$form.BackColor = [System.Drawing.Color]::FromArgb(255, 0, 255)
$form.TopMost = $true
$form.ShowInTaskbar = $false
$form.Show()
[System.Windows.Forms.Application]::DoEvents()
Start-Sleep -Milliseconds 1200
[System.Windows.Forms.Application]::DoEvents()

$bmp = New-Object System.Drawing.Bitmap 1, 1
$g = [System.Drawing.Graphics]::FromImage($bmp)
$cx = $X + [int]($W / 2)
$cy = $Y + [int]($H / 2)
$g.CopyFromScreen($cx, $cy, 0, 0, (New-Object System.Drawing.Size 1, 1))
$c = $bmp.GetPixel(0, 0)
Write-Output ("probe_point={0},{1}" -f $cx, $cy)
Write-Output ("pixel=R{0} G{1} B{2}" -f $c.R, $c.G, $c.B)
Write-Output ("desktop_visible=" + ($(if ($c.R -gt 200 -and $c.G -lt 60 -and $c.B -gt 200) { 'YES' } else { 'NO' })))

$g.Dispose(); $bmp.Dispose()
$form.Close(); $form.Dispose()
