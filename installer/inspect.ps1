param([string]$Msi = "FasterSSH-0.1.0-win-x64.msi")
$si = New-Object -ComObject WindowsInstaller.Installer
$db = $si.GetType().InvokeMember("OpenDatabase","InvokeMethod",$null,$si,@((Resolve-Path $Msi).Path,0))
function Sum($i){ $s=$db.GetType().InvokeMember("SummaryInformation","GetProperty",$null,$db,@($i)); return $s.GetType().InvokeMember("String","GetProperty",$null,$s,@()) }
Write-Output ("Template(7) = " + (Sum 7))
Write-Output ("Title(2)    = " + (Sum 2))
Write-Output ("Author(4)   = " + (Sum 4))
function Q($sql,$cols){
  $v = $db.GetType().InvokeMember("CreateView","InvokeMethod",$null,$db,$sql)
  $v.GetType().InvokeMember("Execute","InvokeMethod",$null,$v,@()) | Out-Null
  while ($true) {
    $r = $v.GetType().InvokeMember("Fetch","InvokeMethod",$null,$v,@())
    if ($null -eq $r) { break }
    $vals = @()
    foreach ($c in $cols) { $vals += $r.GetType().InvokeMember("StringData","GetProperty",$null,$r,@($c)) }
    Write-Output ($vals -join " | ")
  }
  $v.GetType().InvokeMember("Close","InvokeMethod",$null,$v,@()) | Out-Null
}
Write-Output "--- Property ---"
Q "SELECT Value, Property FROM Property WHERE Property='ALLUSERS' OR Property='ProductCode' OR Property='ProductName' OR Property='ProductVersion' OR Property='Manufacturer'" @(2,1)
Write-Output "--- File ---"
Q "SELECT FileName, Directory_ FROM File" @(1,2)
Write-Output "--- Shortcut ---"
Q "SELECT Name, Directory_, Target FROM Shortcut" @(1,2,3)
Write-Output "--- Directory ---"
Q "SELECT Directory, DefaultDir FROM Directory" @(1,2)
Write-Output "--- Feature ---"
Q "SELECT Feature, Title, Level FROM Feature" @(1,2,3)
Write-Output "--- Component ---"
Q "SELECT Component, Directory_, Attributes FROM Component" @(1,2,3)
