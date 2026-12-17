# 打包说明

两种交付物都在这里生成：

| 文件 | 说明 |
| --- | --- |
| `FasterSSH-0.1.0-win-x64.msi` | WiX 5 编出来的标准 Windows Installer（每机器安装，64 位） |
| `FasterSSH-0.1.0-win-x64-Setup.exe` | 双击即装的向导：把同一个 MSI 嵌在自己里面，运行时释放到 `%TEMP%\FasterSSH-setup\` 再交给 `msiexec /i` 绝对路径安装。卸载入口仍然只有 “应用和功能” 里的 FasterSSH 一项 |
| `..\FasterSSH-0.1.0-portable-win-x64.zip` | 便携版（`portable/FasterSSH/` 目录打包）。二进制与安装包都在 `.gitignore` 里，发布时挂 GitHub Releases，不进版本库 |

## 重建步骤

```sh
# 1) 先出 exe（MSVC 的 link.exe 目录要放 PATH 最前，版本号目录按你机器上的实际值填）
export PATH="/c/Program Files (x86)/Microsoft Visual Studio/<年份>/BuildTools/VC/Tools/MSVC/<版本>/bin/Hostx64/x64:$PATH"
(cd ../source && cargo build --release)
mkdir -p ../portable/FasterSSH
cp ../source/target/release/FasterSSH.exe ../portable/FasterSSH/FasterSSH.exe

# 2) MSI（dotnet 本地工具，清单在本目录 .config/ 下）
export PATH="/c/Program Files/dotnet:$PATH"
dotnet tool install wix --version 5.0.2
dotnet wix build product.wxs -o FasterSSH-0.1.0-win-x64.msi --nologo

# 3) Setup.exe（内嵌上一步的 MSI）
(cd launcher && cargo build --release)
cp launcher/target/release/fasterssh-setup.exe FasterSSH-0.1.0-win-x64-Setup.exe
```

改产品名 / 版本号时要一起改的地方：`product.wxs` 的 `Name`/`Version`/`INSTALLFOLDER`，
`launcher/src/main.rs` 的 `MSI_NAME` 与 `include_bytes!` 路径，
`launcher/Cargo.toml` 的 `[[bin]]`（默认跟随包名 `fasterssh-setup`，产出后重命名即可），
以及便携包里的 `使用说明.txt`。

## 验证过什么

```
Setup.exe --extract-only verify.msi     # 释放出的 MSI 与原 MSI SHA256 一致
msiexec /a verify.msi /qn TARGETDIR=…   # 管理性安装解出 PFiles64/FasterSSH/FasterSSH.exe
```

`/a`（管理性安装）只把包装到临时目录，不写注册表、不装程序，用来确认包结构完整。
真正的交互安装会弹 UAC，需要人在屏幕上点，所以没有在这里自动化。

## 为什么不是 Burn 的 Bundle

WiX v7 的 CLI 要求接受 Open Source Maintenance Fee 的 EULA（`error WIX7015`），
所以钉在 WiX v5.0.2；而 v5 配套的 `WixToolset.UI.wixext` 在离线环境里只能解析到 7.0.1
的包（`warning WIX6101`），装不上，Burn 的 `Setup.exe` 就编不出来。
IExpress 在这台机器上会卡在交互界面。因此 `Setup.exe` 用的是 `launcher/` 这个
40 行、零依赖的自研启动器 —— 行为等价（双击 → 装 MSI → 可卸载），但没有 Burn 的
进度合并与 “已安装则修复/卸载” 界面。要 Burn 的话，需要联网装对版本的 WiX UI 扩展。

## 辅助脚本

- `inspect.ps1` —— 用 WindowsInstaller COM 读 MSI 的 Property/File/Shortcut/Directory 表
- `smoke.ps1` —— 启动指定 exe、4 秒后确认窗口标题并结束进程
