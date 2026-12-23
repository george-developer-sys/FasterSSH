param([string]$Msi = "FasterSSH-0.1.0-win-x64.msi")
# PowerShell 5.1 里读 MSI 表的唯一可靠写法：
#   $type = [Type]::GetTypeFromProgID("WindowsInstaller.Installer")   # Type 带 COM 标识
#   $si   = [Activator]::CreateInstance($type)
#   $type.InvokeMember(...)                                           # 必须在 $type 上调用
# 用 $si.GetType().InvokeMember 会退化成 System.__ComObject，报 DISP_E_UNKNOWNNAME；
# 用 New-Object -ComObject 再 InvokeMember 同样失败。
$type = [Type]::GetTypeFromProgID("WindowsInstaller.Installer")
$si = [Activator]::CreateInstance($type)
$db = $type.InvokeMember("OpenDatabase", "InvokeMethod", $null, $si, @(,(Resolve-Path $Msi).Path, 0))

function Sum($i) {
    $s = $db.GetType()  # 子对象同样需要在其 Type 上调用，但 SummaryInformation 返回的是带标识的 COM 对象
    $sum = $db.GetType().InvokeMember("SummaryInformation", "GetProperty", $null, $db, @($i))
    return $sum.GetType().InvokeMember("String", "GetProperty", $null, $sum, @(0))
}
function Q($sql, $cols) {
    $v = $db.GetType().InvokeMember("CreateView", "InvokeMethod", $null, $db, @(,$sql))
    $null = $v.GetType().InvokeMember("Execute", "InvokeMethod", $null, $v, $null)
    while ($true) {
        $r = $v.GetType().InvokeMember("Fetch", "InvokeMethod", $null, $v, $null)
        if ($null -eq $r) { break }
        $vals = @()
        foreach ($c in $cols) { $vals += $r.GetType().InvokeMember("StringData", "GetProperty", $null, $r, @($c)) }
        Write-Output ($vals -join " | ")
    }
    $null = $v.GetType().InvokeMember("Close", "InvokeMethod", $null, $v, $null)
}
try {
    Write-Output ("Template(7) = " + (Sum 7))
    Write-Output ("Title(2)    = " + (Sum 2))
} catch { Write-Output ("summary unavailable: " + $_.Exception.Message) }
Write-Output "--- Property ---"
Q "SELECT `Property`, `Value` FROM `Property`" @(1, 2)
Write-Output "--- Directory ---"
Q "SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`" @(1, 2, 3)
Write-Output "--- Component ---"
Q "SELECT `Component`, `Directory_`, `Attributes`, `KeyPath` FROM `Component`" @(1, 2, 3, 4)
Write-Output "--- Control ---"
Q "SELECT `Dialog_`, `Control`, `Type` FROM `Control`" @(1, 2, 3)
Write-Output "--- Icon ---"
Q "SELECT `Name` FROM `Icon`" @(1)
