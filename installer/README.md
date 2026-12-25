# 打包说明

两种交付物都在这里生成：

| 文件 | 说明 |
| --- | --- |
| `FasterSSH-0.1.0-win-x64.msi` | WiX 5 编出来的标准 Windows Installer（每机器安装，64 位） |
| `FasterSSH-0.1.0-win-x64-Setup.exe` | 安装向导（eframe 自绘，内嵌同一个 MSI）：欢迎 → 选安装目录 + 勾选「开始菜单快捷方式」（默认勾）与「桌面快捷方式」（默认不勾）→ 点「安装」才触发 UAC 提权 → 自绘进度条（in-process `MsiInstallProduct` + 外部 UI 回调）→ 完成页可选「运行 FasterSSH」。卸载入口仍是「设置 → 应用」里的 FasterSSH |
| `..\FasterSSH-0.1.0-portable-win-x64.zip` | 便携版（`portable/FasterSSH/` 目录打包）。二进制与安装包都在 `.gitignore` 里，发布时挂 GitHub Releases，不进版本库 |

## Setup.exe 命令行

```
FasterSSH-Setup.exe                          打开安装向导
FasterSSH-Setup.exe --silent [--dir X] [--desktop] [--no-startmenu]  不弹向导，直接提权静默安装（脚本用）
FasterSSH-Setup.exe --extract-only <绝对路径>        仅释放内嵌 MSI（验证用，必须给绝对路径）
FasterSSH-Setup.exe --install-internal <hex>         提权子进程内部模式（向导自己调用，勿手用）
```

两个快捷方式都是 MSI 可选功能，向导始终显式传 ADDLOCAL（列出的才装）：
默认 `ADDLOCAL=Main,StartMenuLink`；勾桌面加 `,DesktopLink`；取消开始菜单则从列表去掉。
四条实测硬坑（2026-12-25，perUser 镜像包五场景矩阵验证过）：

1. **`Level="0"` 的功能连 ADDLOCAL 都选不中**——「默认不装但可显式安装」要用
   `Level="2" Display="hidden"`（大于默认 INSTALLLEVEL=1）；「默认装但可摘除」用 `Level="1"`。
2. **WiX v5 会把 `Level="0"` 的顶层孤立功能整个从 Feature 表裁掉**，所以可选功能
   必须写成 `Main` 的子功能。
3. 快捷方式组件必须放在**独立的 ComponentGroup** 里——放进 `AppComponents` 会被
   Main 的 `ComponentGroupRef` 无条件带进去，勾选框形同虚设。
4. **`SHELLEXECUTEINFOW` 字段顺序以 SDK shellapi.h 为准**（x64 sizeof=112：nShow 之后是
   hInstApp、lpIDList、lpClass、hkeyClass、dwHotKey，再 hIcon/hMonitor 联合体、hProcess）。
   排错一个字段，`ShellExecuteExW(runas)` 直接 FALSE+`ERROR_ACCESS_DENIED`、UAC 根本不弹；
   `shellexecutew_struct_matches_sdk_layout` 单测盯着尺寸。

向导驱动 MSI 用的是 in-process API，三个签名陷阱（凭记忆写必翻车，全部以
`E:\Windows Kits\10\Include\10.0.28000.0\um\Msi.h` 为准）：

- `MSIHANDLE` 是 **32 位 DWORD**，不是指针；声明成指针回调一触发就 AV。
- `MsiSetExternalUIRecord` 有 **4 个参数**（第 4 个是出参 prev handler），
  回调签名是 `(LPVOID ctx, UINT iMessageType, MSIHANDLE hRecord)`。
- 消息号是高位字节形态（`INSTALLMESSAGE_PROGRESS = 0x0A000000`），
  `INSTALLLOGMODE_* = 1 << (消息号>>24)`；PROGRESS 记录字段 1 是**子类型**
  （0=Reset/字段2=总刻度，2=ProgressReport/字段2=本次增量，3=总数增加），不是位标志。
- 必须 `MsiSetInternalUI(INSTALLUILEVEL_NONE)` + 注册外部回调**两者都做**：
  只注册回调不关内置 UI，系统会另弹自己的进度框。

验证进度链路（不动系统）：造一个 perUser 大文件包，
`FASTERSSH_SETUP_MSI=<路径> cargo test -- --ignored --nocapture probe_progress`
——这是测试钩子，与主程序 `FASTERSSH_TEST_PTY` 同一惯例。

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
