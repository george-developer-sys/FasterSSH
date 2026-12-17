param([string]$Exe)
$p = Start-Process -FilePath $Exe -PassThru
Start-Sleep -Seconds 4
$p.Refresh()
$alive = -not $p.HasExited
$title = $p.MainWindowTitle
Write-Output ("alive=" + $alive + " title=" + $title)
if ($alive) { Stop-Process -Id $p.Id -Force }
