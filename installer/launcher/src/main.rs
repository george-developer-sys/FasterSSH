//! FasterSSH Setup.exe —— 内嵌 MSI 的安装向导。
//!
//! 流程对标常规 Windows 安装程序：欢迎 → 选目录 + 可选桌面快捷方式 → 点「安装」
//! 才触发 UAC 提权并开始安装 → 自带进度条 → 完成后自选「运行 / 关闭」。
//! 卸载入口仍然只有「设置 → 应用」里的 FasterSSH 一项（MSI 自己注册）。
//!
//! 为什么不是 Burn：WiX v5 配套的 WixToolset.UI.wixext 在本机离线装不上（见
//! ../README.md）。于是向导用 eframe 自绘，MSI 通过 in-process 的 MsiInstallProduct
//! 驱动，进度从 MsiSetExternalUIRecord 回调拿。
//!
//! 提权模型：向导本体以普通权限运行（浏览对话框等 UI 都在非提权上下文里），
//! 点「安装」后用 ShellExecuteExW(runas) 重启自己并带 --install-internal，
//! 提权后的子进程负责释放 MSI、驱动安装、显示进度与完成页。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use eframe::egui::{self, vec2};

const MSI: &[u8] = include_bytes!("../../FasterSSH-0.1.0-win-x64.msi");
const MSI_NAME: &str = "FasterSSH-0.1.0-win-x64.msi";
const PRODUCT_VERSION: &str = "0.1.0";
const MAX_PATH: usize = 260;

// ---------------------------------------------------------------- 安装状态（MSI 回调 → UI）

static MSI_TOTAL: AtomicU32 = AtomicU32::new(0);
static MSI_TICKS: AtomicU32 = AtomicU32::new(0);
static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
/// MsiInstallProduct 的返回码；u32::MAX = 还没结束。
static INSTALL_RESULT: AtomicU32 = AtomicU32::new(u32::MAX);
static MSI_ERRORS: Mutex<String> = Mutex::new(String::new());
/// 当前 Windows Installer 动作名（INSTALLMESSAGE_ACTIONSTART）。
static CURRENT_ACTION: Mutex<String> = Mutex::new(String::new());
/// 探针用：回调被调用的次数与收到的消息类型位图（bit n = INSTALLMESSAGE_*>>24 == n+1）。
/// 探针用：安装过程中出现过的最高进度（百万分比）。
static MSI_PROGRESS_MAX_PPM: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------- Win32 FFI

// msi.h：`typedef DWORD MSIHANDLE` —— 32 位句柄，不是指针。
// 声明成 64 位指针时回调一被触发，句柄高位就是垃圾，直接 AV。
type MsiHandle = u32;

const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;

/// INSTALLMESSAGE_* 消息号（Msi.h，注意高位字节不是从 1 开始的小整数）。
const MSG_ERROR: u32 = 0x0100_0000;
const MSG_ACTIONSTART: u32 = 0x0800_0000;
const MSG_PROGRESS: u32 = 0x0A00_0000;

/// INSTALLLOGMODE_* = (1 << (INSTALLMESSAGE_* >> 24))：ERROR=0x2，ACTIONSTART=0x100，PROGRESS=0x400。
const LOG_ERROR: u32 = 0x2;
const LOG_ACTIONSTART: u32 = 0x100;
const LOG_PROGRESS: u32 = 0x400;

const MSUILEVEL_NONE: u32 = 0;
const SW_SHOW: i32 = 5;
const ERROR_CANCELLED: u32 = 1223;

/// SHELLEXECUTEINFOW —— 字段顺序与 x64 sizeof=112 以 SDK shellapi.h 原文为准：
/// cbSize,fMask,hwnd,verb,file,params,dir,nShow | hInstApp,lpIDList,lpClass,
/// hkeyClass,dwHotKey | union{hIcon,hMonitor} | hProcess。
/// 凭记忆排字段（比如把 hInstApp 排到 hkeyClass 后面）会让 API 直接 FALSE+5。
#[repr(C)]
struct ShellExecuteInfoW {
    cb_size: u32,
    f_flags: u32,
    hwnd: *mut c_void,
    lp_verb: *const u16,
    lp_file: *const u16,
    lp_parameters: *const u16,
    lp_directory: *const u16,
    n_show: i32,
    _pad: u32,
    h_instapp: *mut c_void,
    lp_idlist: *mut c_void,
    lp_class: *const u16,
    hkey_class: *mut c_void,
    dw_hotkey: u32,
    _pad2: u32,
    h_icon_or_monitor: *mut c_void,
    h_process: *mut c_void,
}

#[repr(C)]
struct BrowseInfoW {
    hwnd_owner: *mut c_void,
    pidl_root: *const c_void,
    display_name: *mut u16,
    title: *const u16,
    flags: u32,
    callback: Option<extern "system" fn() -> i32>,
    lparam: isize,
    image: i32,
}

/// BIF_EDITBOX(0x10) | BIF_NEWDIALOGSTYLE(0x40) | BIF_RETURNONLYFSDIRS(0x1)
const BIF_FLAGS: u32 = 0x1 | 0x10 | 0x40;
const COINIT_APARTMENTTHREADED: u32 = 0x2;
const MB_OK: u32 = 0x0;
const MB_ICONERROR: u32 = 0x10;
const MB_ICONINFORMATION: u32 = 0x40;

#[link(name = "shell32")]
extern "system" {
    fn SHBrowseForFolderW(info: *mut BrowseInfoW) -> *mut c_void;
    fn SHGetPathFromIDListW(pidl: *const c_void, path: *mut u16) -> i32;
    fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *const c_void, model: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(ptr: *const c_void);
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLastError() -> u32;
}

#[link(name = "msi")]
extern "system" {
    // 原型（Msi.h）：
    //   INSTALLUILEVEL MsiSetInternalUI(INSTALLUILEVEL dwUILevel, HWND* phWnd)
    //   UINT MsiSetExternalUIRecord(INSTALLUI_HANDLER_RECORD puiHandler,
    //       DWORD dwMessageFilter, LPVOID pvContext, PINSTALLUI_HANDLER_RECORD ppuiPrevHandler)
    //   typedef int (WINAPI *INSTALLUI_HANDLER_RECORD)(LPVOID ctx, UINT iMessageType, MSIHANDLE hRecord)
    // 两者缺一不可：NONE 关掉进程内所有内置 UI（含系统进度框），回调只收过滤位内的消息；
    // 注册的第 4 个出参不能省（传 3 个参数时 r9 是垃圾寄存器值，引擎写回直接 AV）。
    fn MsiSetInternalUI(level: u32, hwnd: *mut *mut c_void) -> u32;
    fn MsiSetExternalUIRecord(
        handler: Option<InstallUiHandlerRecord>,
        filter: u32,
        context: *mut c_void,
        prev: *mut Option<InstallUiHandlerRecord>,
    ) -> u32;
    fn MsiInstallProductW(package: *const u16, property: *const u16) -> u32;
    fn MsiRecordGetInteger(record: MsiHandle, field: u32) -> i32;
    fn MsiRecordGetStringW(record: MsiHandle, field: u32, buf: *mut u16, cch: *mut u32) -> u32;
    fn MsiFormatRecordW(record: MsiHandle, format: *const u16, ...) -> *mut u16;
}

type InstallUiHandlerRecord = extern "system" fn(context: *mut c_void, msg: u32, record: MsiHandle) -> i32;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 展开记录自带的格式化消息（format 传 NULL 时用记录的字段做参数）。
unsafe fn take_formatted(record: MsiHandle) -> String {
    let ptr = unsafe { MsiFormatRecordW(record, std::ptr::null(), 0u32) };
    if ptr.is_null() {
        return String::new();
    }
    let len = (0..2048).take_while(|&i| *ptr.add(i) != 0).count();
    let s = unsafe { String::from_utf16_lossy(&std::slice::from_raw_parts(ptr, len)) };
    unsafe { CoTaskMemFree(ptr as *const c_void) };
    s
}

/// 读记录的字符串字段（失败返回空）。
unsafe fn record_string(record: MsiHandle, field: u32) -> String {
    let mut buf = [0u16; 256];
    let mut cch: u32 = buf.len() as u32 - 1;
    if unsafe { MsiRecordGetStringW(record, field, buf.as_mut_ptr(), &mut cch) } == 0 {
        let n = (cch as usize).min(buf.len() - 1);
        String::from_utf16_lossy(&buf[..n])
    } else {
        String::new()
    }
}

/// MSI 引擎回调，运行在 MsiInstallProduct 所在线程；这里绝不允许 panic，
/// 所以一律用 saturating 运算与 poison-safe 锁。
extern "system" fn msi_handler(_context: *mut c_void, msg: u32, record: MsiHandle) -> i32 {
    if CANCEL_REQUESTED.load(Ordering::Relaxed) {
        return IDCANCEL;
    }
    match msg {
        MSG_PROGRESS => {
            // 字段 1 是子类型（不是位标志）：0=Reset(字段2=总刻度)，1=ActionInfo，
            // 2=ProgressReport(字段2=本次移动的刻度)，3=ProgressAddition(字段2=总刻度增量)。
            let kind = unsafe { MsiRecordGetInteger(record, 1) };
            let value = unsafe { MsiRecordGetInteger(record, 2) };
            match kind {
                0 => {
                    MSI_TOTAL.store(value.max(1) as u32, Ordering::Relaxed);
                    MSI_TICKS.store(0, Ordering::Relaxed);
                }
                2 => {
                    // Reset 之前收到的 tick 一律忽略（官方文档明确要求），且数值可能很大。
                    let total = MSI_TOTAL.load(Ordering::Relaxed);
                    if total > 0 && value > 0 {
                        let cur = MSI_TICKS.fetch_add(value as u32, Ordering::Relaxed) + value as u32;
                        let ppm = ((cur.min(total) as u64 * 1_000_000) / total as u64) as u32;
                        MSI_PROGRESS_MAX_PPM.fetch_max(ppm, Ordering::Relaxed);
                    }
                }
                3 => {
                    if value > 0 {
                        MSI_TOTAL.fetch_add(value as u32, Ordering::Relaxed);
                    }
                }
                _ => {}
            }
        }
        MSG_ACTIONSTART => {
            // 字段 1 = 时间，字段 2 = 动作名
            if let Ok(mut a) = CURRENT_ACTION.lock() {
                *a = unsafe { record_string(record, 2) };
            }
        }
        MSG_ERROR => {
            let text = unsafe { take_formatted(record) };
            if !text.trim().is_empty() {
                if let Ok(mut buf) = MSI_ERRORS.lock() {
                    let mut s = std::mem::take(&mut *buf);
                    if !s.is_empty() {
                        s.push('\n');
                    }
                    s.push_str(text.trim());
                    *buf = s;
                }
            }
        }
        _ => {}
    }
    IDOK
}

// ---------------------------------------------------------------- 目录选择

fn pick_folder(owner: *mut c_void, title: &str) -> Option<PathBuf> {
    let mut display = [0u16; MAX_PATH];
    let title_w = wide(title);
    let mut info = BrowseInfoW {
        hwnd_owner: owner,
        pidl_root: std::ptr::null(),
        display_name: display.as_mut_ptr(),
        title: title_w.as_ptr(),
        flags: BIF_FLAGS,
        callback: None,
        lparam: 0,
        image: 0,
    };
    let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED) };
    let pidl = unsafe { SHBrowseForFolderW(&mut info) };
    if hr == 0 {
        unsafe { CoUninitialize() };
    }
    if pidl.is_null() {
        return None;
    }
    let mut buf = [0u16; MAX_PATH];
    let ok = unsafe { SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) };
    unsafe { CoTaskMemFree(pidl) };
    if ok == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

fn message(text: &str, info: bool) {
    let t = wide(text);
    let c = wide("FasterSSH 安装");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), if info { MB_ICONINFORMATION } else { MB_ICONERROR } | MB_OK);
    }
}

// ---------------------------------------------------------------- MSI 属性与提权

fn default_install_dir() -> String {
    match std::env::var("ProgramFiles") {
        Ok(pf) => format!("{pf}\\FasterSSH"),
        Err(_) => "C:\\Program Files\\FasterSSH".to_string(),
    }
}

/// MSI 目录属性必须以反斜杠结尾，否则被当成相对路径拼接。
fn normalize_dir(p: &Path) -> String {
    let mut s = p.to_string_lossy().trim_matches('"').trim().to_string();
    while s.ends_with('\\') || s.ends_with('/') {
        s.pop();
    }
    s.push('\\');
    s
}

fn build_props(dir: &str, desktop: bool, startmenu: bool) -> String {
    // ADDLOCAL 一旦给出，只有列出的功能会装——所以开始菜单要显式带上或省略。
    let mut addlocal = vec!["Main"];
    if startmenu {
        addlocal.push("StartMenuLink");
    }
    if desktop {
        addlocal.push("DesktopLink");
    }
    format!("INSTALLFOLDER=\"{dir}\" ADDLOCAL={}", addlocal.join(","))
}

/// 从属性串里查 ADDLOCAL 是否包含某功能；没有 ADDLOCAL 时按 MSI 默认级别推断。
fn props_has_feature(props: &str, feature: &str, default: bool) -> bool {
    match props.split_whitespace().find_map(|t| t.strip_prefix("ADDLOCAL=")) {
        Some(v) => v.split(',').any(|f| f == feature),
        None => default,
    }
}

fn props_dir(props: &str) -> String {
    // INSTALLFOLDER="X:\..." 形式；找引号对，找不到再退到空白切分。
    if let Some(rest) = props.split_once("INSTALLFOLDER=\"").map(|x| x.1) {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    for tok in props.split_whitespace() {
        if let Some(v) = tok.strip_prefix("INSTALLFOLDER=") {
            return v.to_string();
        }
    }
    default_install_dir()
}

// ---------------------------------------------------------------- 提权参数编码
//
// 属性串形如 INSTALLFOLDER="C:\Program Files\FasterSSH\" ADDLOCAL=Main,DesktopLink。
// 直接塞进命令行会被 Windows 的 argv 引号规则毁掉（值尾的反斜杠会把闭引号转义成
// 字面量），而且回退路径还要把它拆成 msiexec 的独立参数。所以跨进程只传十六进制，
// 零转义、零歧义。

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Option<String> {
    if s.len() % 2 != 0 {
        return None;
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i < b.len() {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
        i += 2;
    }
    String::from_utf8(out).ok()
}

/// 把带引号的属性串拆成 key=value 数组（引号内的空格不分词，引号剥掉）。
fn prop_entries(props: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in props.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// 用 runas 重启自身执行安装。Ok(()) 表示子进程已启动（本进程随即退出）；
/// Err(lasterr)：1223 = 用户在 UAC 里点了「否」，其余为真实失败码。
fn relaunch_elevated(props: &str) -> Result<(), u32> {
    let exe = std::env::current_exe().map_err(|_| 0u32)?;
    let params = wide(&format!("--install-internal {}", hex_encode(props.as_bytes())));
    let file = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let mut sei = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_flags: 0,
        hwnd: std::ptr::null_mut(),
        lp_verb: verb.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: params.as_ptr(),
        lp_directory: std::ptr::null(),
        n_show: SW_SHOW,
        _pad: 0,
        h_instapp: std::ptr::null_mut(),
        lp_idlist: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: std::ptr::null_mut(),
        dw_hotkey: 0,
        _pad2: 0,
        h_icon_or_monitor: std::ptr::null_mut(),
        h_process: std::ptr::null_mut(),
    };
    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok != 0 {
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

// ---------------------------------------------------------------- 安装线程

fn staged() -> PathBuf {
    std::env::temp_dir().join("FasterSSH-setup").join(MSI_NAME)
}

fn write_msi(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(MSI)?;
    f.flush()
}

fn cleanup_staged(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

fn spawn_install(msi: PathBuf, props: String) {
    std::thread::spawn(move || {
        // NONE：本进程后续 Msi* 调用一律无内置 UI；进度消息靠外部回调自绘。
        unsafe { MsiSetInternalUI(MSUILEVEL_NONE, std::ptr::null_mut()) };
        let mut prev: Option<InstallUiHandlerRecord> = None;
        let reg = unsafe {
            MsiSetExternalUIRecord(Some(msi_handler), LOG_ERROR | LOG_ACTIONSTART | LOG_PROGRESS, std::ptr::null_mut(), &mut prev)
        };
        let code = if reg != 0 {
            // 外部 UI 注册失败（极少见）：退回系统进度条的 msiexec /qb。
            run_msiexec_basic(&msi, &props)
        } else {
            let p = wide(&msi.to_string_lossy());
            let s = wide(&props);
            unsafe { MsiInstallProductW(p.as_ptr(), s.as_ptr()) }
        };
        INSTALL_RESULT.store(code, Ordering::Release);
    });
}

fn run_msiexec_basic(msi: &Path, props: &str) -> u32 {
    let mut args: Vec<String> = vec!["/i".into(), msi.to_string_lossy().into_owned(), "/qb".into()];
    args.extend(prop_entries(props));
    match std::process::Command::new("msiexec.exe").args(&args).status() {
        Ok(s) => s.code().unwrap_or(1) as u32,
        Err(_) => 1,
    }
}

/// 完成页「运行 FasterSSH」：从提权进程里经 explorer 中转，让应用以普通权限启动。
fn launch_app(install_dir: &str) {
    let exe = format!("{}FasterSSH.exe", install_dir);
    if !Path::new(&exe).exists() {
        message(&format!("找不到 {exe}"), false);
        return;
    }
    let _ = std::process::Command::new("explorer.exe").arg(&exe).spawn();
}

// ---------------------------------------------------------------- 向导 UI

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Welcome,
    Options,
    Installing,
    Finished,
    Failed,
}

struct Wizard {
    page: Page,
    dir: String,
    desktop: bool,
    startmenu: bool,
    /// 提权子进程收到的属性串（欢迎/选项页为空）。
    props: String,
    msi_path: PathBuf,
    /// msi_path 是不是本进程释放的临时副本（测试钩子指向外部包时不删别人的文件）。
    owned_msi: bool,
    open_app: bool,
    /// 选项页内联提示（校验失败、UAC 被拒等）。
    notice: Option<String>,
    install_started: bool,
}

/// 测试钩子：FASTERSSH_SETUP_MSI 非空时直接安装该路径的 MSI，跳过内嵌释放。
/// 与主程序 FASTERSSH_TEST_PTY 同一惯例，用于打包链路验证。
fn msi_override() -> Option<PathBuf> {
    std::env::var("FASTERSSH_SETUP_MSI").ok().filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Wizard {
    fn new_interactive() -> Self {
        Self {
            page: Page::Welcome,
            dir: default_install_dir(),
            desktop: false,
            startmenu: true,
            props: String::new(),
            msi_path: PathBuf::new(),
            owned_msi: true,
            open_app: true,
            notice: None,
            install_started: false,
        }
    }

    fn new_installer(props: String) -> Self {
        let msi = staged();
        let desktop = props_has_feature(&props, "DesktopLink", false);
        let startmenu = props_has_feature(&props, "StartMenuLink", true);
        Self {
            page: Page::Installing,
            dir: props_dir(&props),
            desktop,
            startmenu,
            props,
            msi_path: msi,
            owned_msi: true,
            open_app: true,
            notice: None,
            install_started: false,
        }
    }

    fn progress(&self) -> (f32, String) {
        let total = MSI_TOTAL.load(Ordering::Relaxed).max(1);
        let ticks = MSI_TICKS.load(Ordering::Relaxed).min(total);
        let p = (ticks as f32 / total as f32).clamp(0.0, 1.0);
        let action = CURRENT_ACTION.lock().map(|a| a.clone()).unwrap_or_default();
        let phase: &str = match action.as_str() {
            "" => "准备安装…",
            "CostInitialize" | "FileCost" | "CostFinalize" => "计算所需空间…",
            "InstallValidate" => "校验安装条件…",
            "InstallInitialize" | "ProcessComponents" | "MsiUnpublishAssemblies" => "准备安装…",
            "InstallFiles" | "CreateFolders" | "FlattenProductImage" => "复制程序文件…",
            "RegisterProduct" | "RegisterUser" | "PublishFeatures" | "PublishProduct" => "写入注册信息…",
            "InstallFinalize" => "收尾…",
            other => return (p, format!("{other}…")),
        };
        (p, phase.to_string())
    }

    fn result_text(&self) -> String {
        let code = INSTALL_RESULT.load(Ordering::Acquire);
        let detail = MSI_ERRORS.lock().map(|e| e.clone()).unwrap_or_default();
        let label = match code {
            0 => "安装成功。".to_string(),
            1602 => "安装已取消，Windows 安装程序完成了回滚。".to_string(),
            1603 => "安装失败（错误 1603：安装被回滚）。".to_string(),
            5 => "安装失败（错误 5：需要管理员权限）。".to_string(),
            other => format!("安装未完成，Windows 安装程序返回代码 {other}。"),
        };
        if detail.is_empty() {
            label
        } else {
            format!("{label}\n详细信息：\n{detail}")
        }
    }

    fn start_install(&mut self) {
        if self.install_started {
            return;
        }
        let msi = match msi_override() {
            Some(p) => {
                self.owned_msi = false;
                p
            }
            None => {
                self.owned_msi = true;
                if let Err(e) = write_msi(&self.msi_path) {
                    self.page = Page::Failed;
                    self.notice = Some(format!("释放安装数据失败：{e}"));
                    INSTALL_RESULT.store(1, Ordering::Release);
                    return;
                }
                self.msi_path.clone()
            }
        };
        self.install_started = true;
        spawn_install(msi, self.props.clone());
    }
}

fn button_row(ui: &mut egui::Ui, right_to_left: &[(&str, bool)], on_click: &mut dyn FnMut(usize)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        // 声明顺序即视觉从右到左；egui 右到左布局先放的在最右。
        for (i, (label, primary)) in right_to_left.iter().enumerate().rev() {
            let resp = if *primary {
                ui.add(egui::Button::new(egui::RichText::new(*label).strong()).min_size(vec2(96.0, 30.0)))
            } else {
                ui.add(egui::Button::new(*label).min_size(vec2(96.0, 30.0)))
            };
            if resp.clicked() {
                on_click(i);
            }
            ui.add_space(8.0);
        }
    });
}

impl Wizard {
    fn draw_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.page {
            Page::Welcome => button_row(ui, &[("取消", false), ("下一步", true)], &mut |i| match i {
                0 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                1 => self.page = Page::Options,
                _ => {}
            }),
            Page::Options => button_row(ui, &[("上一步", false), ("取消", false), ("安装", true)], &mut |i| match i {
                0 => self.page = Page::Welcome,
                1 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                2 => {
                    let dir = self.dir.trim().trim_matches('"').to_string();
                    if dir.len() < 3 || dir.as_bytes()[1] != b':' {
                        self.notice = Some("请填写有效的绝对路径，例如 D:\\Apps\\FasterSSH".into());
                        return;
                    }
                    if dir.chars().any(|c| c == '"' || c == '<' || c == '>' || c == '|') {
                        self.notice = Some("安装路径包含非法字符。".into());
                        return;
                    }
                    let props = build_props(&normalize_dir(Path::new(&dir)), self.desktop, self.startmenu);
                    match relaunch_elevated(&props) {
                        Ok(()) => std::process::exit(0),
                        Err(ERROR_CANCELLED) => self.notice = Some("需要管理员权限才能安装，已取消。".into()),
                        Err(code) => self.notice = Some(format!("无法启动安装程序（ShellExecute 失败，错误 {code}）。")),
                    }
                }
                _ => {}
            }),
            Page::Installing => {
                let cancel_now = CANCEL_REQUESTED.load(Ordering::Relaxed);
                let resp = ui.add_enabled(!cancel_now, egui::Button::new(if cancel_now { "正在取消…" } else { "取消" }).min_size(vec2(96.0, 30.0)));
                if resp.clicked() {
                    CANCEL_REQUESTED.store(true, Ordering::Relaxed);
                }
            }
            Page::Finished | Page::Failed => {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.page == Page::Failed {
                        let retry = ui.add(egui::Button::new("重试").min_size(vec2(96.0, 30.0)));
                        if retry.clicked() {
                            self.retry_install();
                        }
                        ui.add_space(8.0);
                    }
                    let done = ui.add(egui::Button::new(if self.page == Page::Finished { "完成" } else { "关闭" }).min_size(vec2(96.0, 30.0)));
                    if done.clicked() {
                        if self.owned_msi {
                            cleanup_staged(&self.msi_path);
                        }
                        if self.page == Page::Finished && self.open_app {
                            Self::finish_and_exit(&self.dir);
                        }
                        std::process::exit(0);
                    }
                });
            }
        }
    }

    fn retry_install(&mut self) {
        MSI_TOTAL.store(0, Ordering::Relaxed);
        MSI_TICKS.store(0, Ordering::Relaxed);
        MSI_PROGRESS_MAX_PPM.store(0, Ordering::Relaxed);
        CANCEL_REQUESTED.store(false, Ordering::Relaxed);
        *CURRENT_ACTION.lock().unwrap_or_else(|p| p.into_inner()) = String::new();
        *MSI_ERRORS.lock().unwrap_or_else(|p| p.into_inner()) = String::new();
        INSTALL_RESULT.store(u32::MAX, Ordering::Release);
        if self.owned_msi {
            cleanup_staged(&self.msi_path);
        }
        self.install_started = false;
        self.page = Page::Installing;
    }

    /// 完成页：先以普通权限拉起应用，再退出（返回值仅用于满足表达式类型）。
    fn finish_and_exit(dir: &str) -> ! {
        launch_app(dir);
        std::process::exit(0)
    }

    fn draw_content(&mut self, ui: &mut egui::Ui) {
        match self.page {
            Page::Welcome => {
                ui.add_space(18.0);
                ui.label(egui::RichText::new(format!("欢迎使用 FasterSSH {PRODUCT_VERSION} 安装向导")).size(19.0).strong());
                ui.add_space(12.0);
                ui.label("纯 Rust 编写的 Windows SSH 客户端与本机终端。");
                ui.add_space(8.0);
                ui.label("本向导将引导你完成安装。安装过程需要你授权管理员权限。");
            }
            Page::Options => {
                ui.add_space(18.0);
                ui.label(egui::RichText::new("选择安装位置与选项").size(19.0).strong());
                ui.add_space(14.0);
                ui.label("安装到：");
                let mut picked: Option<PathBuf> = None;
                ui.horizontal(|ui| {
                    let te = egui::TextEdit::singleline(&mut self.dir).desired_width(360.0);
                    ui.add(te);
                    if ui.button("浏览…").clicked() {
                        picked = pick_folder(std::ptr::null_mut(), "选择安装位置");
                    }
                });
                if let Some(p) = picked {
                    self.dir = p.to_string_lossy().into_owned();
                    self.notice = None;
                }
                ui.add_space(10.0);
                ui.checkbox(&mut self.startmenu, "创建开始菜单快捷方式");
                ui.add_space(4.0);
                ui.checkbox(&mut self.desktop, "创建桌面快捷方式");
                if let Some(n) = self.notice.clone() {
                    ui.add_space(10.0);
                    ui.colored_label(egui::Color32::from_rgb(196, 43, 28), n);
                }
            }
            Page::Installing => {
                ui.add_space(24.0);
                ui.label(egui::RichText::new("正在安装 FasterSSH…").size(17.0).strong());
                ui.add_space(16.0);
                let (p, phase) = self.progress();
                ui.add(egui::ProgressBar::new(p).text(format!("{} %", (p * 100.0).round() as i32)));
                ui.add_space(8.0);
                ui.label(egui::RichText::new(phase).weak());
            }
            Page::Finished => {
                ui.add_space(24.0);
                ui.label(egui::RichText::new("FasterSSH 已成功安装").size(19.0).strong());
                ui.add_space(12.0);
                ui.label("安装到：");
                ui.label(egui::RichText::new(self.dir.trim_end_matches('\\')).weak().size(13.0));
                ui.add_space(6.0);
                ui.label(format!("开始菜单快捷方式：{}", if self.startmenu { "已创建" } else { "未创建" }));
                ui.label(format!("桌面快捷方式：{}", if self.desktop { "已创建" } else { "未创建" }));
                ui.add_space(10.0);
                ui.checkbox(&mut self.open_app, "运行 FasterSSH");
                ui.add_space(10.0);
                ui.label(egui::RichText::new("卸载请前往「设置 → 应用 → 已安装的应用」中的 FasterSSH。").weak().size(12.5));
            }
            Page::Failed => {
                ui.add_space(24.0);
                ui.label(egui::RichText::new("安装未完成").size(19.0).strong());
                ui.add_space(12.0);
                let text = match self.notice.clone() {
                    Some(n) => n,
                    None => self.result_text(),
                };
                for line in text.lines().take(8) {
                    ui.label(line);
                }
            }
        }
    }
}

impl eframe::App for Wizard {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // 安装页需要持续轮询进度。
        if self.page == Page::Installing {
            ctx.request_repaint_after(Duration::from_millis(80));
            if !self.install_started {
                self.start_install();
            } else if INSTALL_RESULT.load(Ordering::Acquire) != u32::MAX {
                self.page = if INSTALL_RESULT.load(Ordering::Acquire) == 0 { Page::Finished } else { Page::Failed };
            }
        }

        egui::Panel::bottom("buttons").exact_size(52.0).show(ui, |ui| self.draw_buttons(ui, &ctx));
        egui::CentralPanel::default().show(ui, |ui| self.draw_content(ui));
    }
}

// ---------------------------------------------------------------- 入口

fn main() -> eframe::Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--extract-only" if i + 1 < argv.len() => {
                let dst = Path::new(&argv[i + 1]);
                if let Err(e) = write_msi(dst) {
                    eprintln!("释放 {MSI_NAME} 失败: {e}");
                    std::process::exit(1);
                }
                println!("已释放 {}", dst.display());
                return Ok(());
            }
            "--install-internal" => {
                let props = argv
                    .get(i + 1)
                    .and_then(|h| hex_decode(h))
                    .unwrap_or_default();
                return run_installer_app(props);
            }
            "--silent" | "/q" => {
                let dir = next_flag(&argv, "--dir").unwrap_or_else(|| normalize_dir(Path::new(&default_install_dir())));
                let desktop = argv.iter().any(|a| a == "--desktop");
                let startmenu = !argv.iter().any(|a| a == "--no-startmenu");
                return legacy_silent_install(&dir, desktop, startmenu);
            }
            "--help" | "-h" => {
                eprintln!(
                    "用法: FasterSSH-Setup.exe\n\
                     \x20 不带参数        打开安装向导\n\
                     \x20 --silent [--dir <路径>] [--desktop] [--no-startmenu]  不弹向导，直接提权安装\n\
                     \x20 --extract-only <路径>               仅释放内嵌 MSI（验证用）"
                );
                return Ok(());
            }
            _ => {}
        }
        i += 1;
    }
    run_wizard_app(Wizard::new_interactive())
}

fn next_flag(argv: &[String], name: &str) -> Option<String> {
    argv.iter().position(|a| a == name).and_then(|j| argv.get(j + 1)).cloned()
}

/// 旧脚本路径：保持 --silent --dir X 行为（msiexec 自己弹 UAC，无自绘进度）。
fn legacy_silent_install(dir: &str, desktop: bool, startmenu: bool) -> eframe::Result<()> {
    let path = staged();
    if let Err(e) = write_msi(&path) {
        message(&format!("释放安装数据失败：{e}"), false);
        std::process::exit(1);
    }
    let mut args: Vec<String> = vec!["/i".into(), path.to_string_lossy().into_owned(), "/qn".into()];
    args.extend(prop_entries(&build_props(dir, desktop, startmenu)));
    let code = match std::process::Command::new("msiexec.exe").args(&args).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            message(&format!("无法启动 Windows 安装程序 (msiexec)：{e}"), false);
            1
        }
    };
    cleanup_staged(&path);
    if code == 0 {
        message(&format!("FasterSSH 已安装到\n\n{dir}"), true);
    } else if code != 1602 && code != 1603 {
        message(&format!("安装未完成，Windows 安装程序返回代码 {code}。"), false);
    }
    std::process::exit(code);
}

fn run_wizard_app(app: Wizard) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FasterSSH 安装向导")
            .with_inner_size([580.0, 380.0])
            .with_resizable(false)
            .with_icon(egui::IconData {
                rgba: include_bytes!("../../../source/icons/icon64.rgba").to_vec(),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    eframe::run_native("FasterSSH 安装向导", options, Box::new(move |cc| {
        install_cjk_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        Ok(Box::new(app))
    }))
}

fn run_installer_app(props: String) -> eframe::Result<()> {
    if props.trim().is_empty() {
        message("--install-internal 缺少安装参数。", false);
        std::process::exit(1);
    }
    let app = Wizard::new_installer(props);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FasterSSH 安装向导")
            .with_inner_size([560.0, 340.0])
            .with_resizable(false)
            .with_icon(egui::IconData {
                rgba: include_bytes!("../../../source/icons/icon64.rgba").to_vec(),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    eframe::run_native("FasterSSH 安装向导", options, Box::new(move |cc| {
        install_cjk_fonts(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::light());
        Ok(Box::new(app))
    }))
}

/// 向导是中文界面，eframe 的默认字体不含 CJK，直接注册系统雅黑。
fn install_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];
    for path in candidates {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("zh".to_owned(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().insert(0, "zh".to_owned());
        }
        ctx.set_fonts(fonts);
        return;
    }
}

// ---------------------------------------------------------------- 测试

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_dir_ends_with_single_backslash() {
        assert_eq!(normalize_dir(Path::new("D:\\Apps\\FasterSSH")), "D:\\Apps\\FasterSSH\\");
        assert_eq!(normalize_dir(Path::new("D:\\Apps\\FasterSSH\\")), "D:\\Apps\\FasterSSH\\");
        assert_eq!(normalize_dir(Path::new("D:\\Apps\\FasterSSH///")), "D:\\Apps\\FasterSSH\\");
    }

    #[test]
    fn props_quote_folder_and_flag_shortcuts() {
        let p = build_props("C:\\Program Files\\FasterSSH\\", true, true);
        assert_eq!(p, "INSTALLFOLDER=\"C:\\Program Files\\FasterSSH\\\" ADDLOCAL=Main,StartMenuLink,DesktopLink");
        let p = build_props("C:\\Program Files\\FasterSSH\\", false, true);
        assert_eq!(p, "INSTALLFOLDER=\"C:\\Program Files\\FasterSSH\\\" ADDLOCAL=Main,StartMenuLink");
        let p = build_props("C:\\Program Files\\FasterSSH\\", false, false);
        assert_eq!(p, "INSTALLFOLDER=\"C:\\Program Files\\FasterSSH\\\" ADDLOCAL=Main");
    }

    #[test]
    fn props_dir_roundtrip_with_spaces() {
        let p = build_props("C:\\Program Files\\FasterSSH\\", true, true);
        assert_eq!(props_dir(&p), "C:\\Program Files\\FasterSSH\\");
        let bare = "INSTALLFOLDER=D:\\x\\ ADDLOCAL=Main,StartMenuLink,DesktopLink";
        assert_eq!(props_dir(bare), "D:\\x\\");
    }

    #[test]
    fn addlocal_membership_parsed() {
        let both = build_props("D:\\x\\", true, true);
        assert!(props_has_feature(&both, "DesktopLink", false));
        assert!(props_has_feature(&both, "StartMenuLink", true));
        let no_sm = build_props("D:\\x\\", true, false);
        assert!(props_has_feature(&no_sm, "DesktopLink", false));
        assert!(!props_has_feature(&no_sm, "StartMenuLink", true), "ADDLOCAL 里没有 StartMenuLink 必须判为否");
        let only_desktop = build_props("D:\\x\\", true, false);
        assert!(!props_has_feature(&only_desktop, "StartMenuLink", true));
        // 老式无 ADDLOCAL 的属性串按默认级别推断
        assert!(props_has_feature("INSTALLFOLDER=D:\\x\\", "StartMenuLink", true));
        assert!(!props_has_feature("INSTALLFOLDER=D:\\x\\", "DesktopLink", false));
    }

    #[test]
    fn msi_external_ui_registration_succeeds() {
        unsafe {
            let mut prev: Option<InstallUiHandlerRecord> = None;
            let reg = MsiSetExternalUIRecord(Some(msi_handler), LOG_ERROR | LOG_ACTIONSTART | LOG_PROGRESS, std::ptr::null_mut(), &mut prev);
            // 0 = ERROR_SUCCESS；非 0 会静默退到 msiexec /qb，进度条就废了
            assert_eq!(reg, 0);
        }
    }

    /// 探针：对 perUser 大包做一次真实 INSTALL（装进临时目录）+ 卸载，
    /// 验证进度回调真的推进（ADMIN 序列几乎不报 tick，必须用 INSTALL 验）。
    /// 仅当 FASTERSSH_SETUP_MSI 指向测试包时手动执行（不进默认测试集）。
    #[test]
    #[ignore]
    fn probe_progress_callback_with_big_package() {
        let msi = msi_override().expect("需要 FASTERSSH_SETUP_MSI");
        let target = std::env::temp_dir().join("fssh-probe-target");
        let _ = std::fs::remove_dir_all(&target);
        let props = format!("INSTALLFOLDER=\"{}\\\"", target.to_string_lossy());
        let code = unsafe {
            MsiSetInternalUI(MSUILEVEL_NONE, std::ptr::null_mut());
            let mut prev: Option<InstallUiHandlerRecord> = None;
            let reg = MsiSetExternalUIRecord(Some(msi_handler), LOG_ERROR | LOG_ACTIONSTART | LOG_PROGRESS, std::ptr::null_mut(), &mut prev);
            assert_eq!(reg, 0);
            let p = wide(&msi.to_string_lossy());
            let s = wide(&props);
            MsiInstallProductW(p.as_ptr(), s.as_ptr())
        };
        let total = MSI_TOTAL.load(Ordering::Relaxed);
        let ticks = MSI_TICKS.load(Ordering::Relaxed);
        let max_ppm = MSI_PROGRESS_MAX_PPM.load(Ordering::Relaxed);
        let extracted = std::fs::read_dir(&target).map(|d| d.count()).unwrap_or(usize::MAX);
        println!("install code={code} progress total={total} ticks={ticks} max_ppm={max_ppm} target_entries={extracted}");
        assert_eq!(code, 0);
        assert!(max_ppm > 0, "进度回调从未推进");
        assert_eq!(extracted, 1, "文件应已解包到目标目录");

        // 卸载清理：绝不能在用户机器上留下测试产品（msiexec 支持按包路径卸载）
        let st = std::process::Command::new("msiexec.exe")
            .args(["/x", &msi.to_string_lossy(), "/qb", "/norestart"])
            .status()
            .expect("无法启动 msiexec 卸载");
        println!("uninstall exit={:?}", st.code());
        assert!(st.success(), "卸载失败，测试产品残留！");
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn shellexecutew_struct_matches_sdk_layout() {
        // x64 sizeof(SHELLEXECUTEINFOW) = 112（shellapi.h）。字段错一个，
        // ShellExecuteExW 就 FALSE+ERROR_ACCESS_DENIED，且不会弹 UAC。
        assert_eq!(std::mem::size_of::<ShellExecuteInfoW>(), 112);
    }

    #[test]
    fn progress_handles_zero_total() {
        let w = Wizard::new_interactive();
        let (p, _) = w.progress();
        assert!((0.0..=1.0).contains(&p));
    }

    /// 无头渲染每个向导页，断言所有控件都落在窗口内——只断言彼此关系会把共同的
    /// 越界也当成正确（主程序 tests_audit 同款纪律）。
    #[test]
    fn wizard_pages_render_inside_window() {
        let size = egui::vec2(560.0, 340.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for page in [Page::Welcome, Page::Options, Page::Installing, Page::Finished, Page::Failed] {
            let ctx = egui::Context::default();
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(screen);
            let mut w = Wizard::new_interactive();
            w.page = page;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::Panel::bottom("buttons").exact_size(52.0).show(ui, |ui| w.draw_buttons(ui, &ctx));
                egui::CentralPanel::default().show(ui, |ui| w.draw_content(ui));
            });
            out.textures_delta.clear(); // FullOutput 的纹理增量必须消费掉（debug_assert）
            assert!(!out.shapes.is_empty(), "{page:?} 没画出任何东西");
            for sh in &out.shapes {
                let r = sh.shape.visual_bounding_rect();
                assert!(
                    r.min.x >= screen.min.x - 2.0 && r.max.x <= screen.max.x + 2.0 && r.min.y >= screen.min.y - 2.0 && r.max.y <= screen.max.y + 2.0,
                    "{page:?} 有控件越界: {r:?}"
                );
            }
        }
    }

    #[test]
    fn hex_roundtrips_every_nasty_char() {
        let props = build_props("C:\\Program Files\\FasterSSH\\", true, true);
        let enc = hex_encode(props.as_bytes());
        assert!(enc.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(hex_decode(&enc).as_deref(), Some(props.as_str()));
        assert_eq!(hex_decode("abc"), None);
        assert_eq!(hex_decode("zz"), None);
    }

    #[test]
    fn prop_entries_keep_quoted_space_and_strip_quotes() {
        let props = build_props("C:\\Program Files\\FasterSSH\\", true, true);
        assert_eq!(
            prop_entries(&props),
            vec![
                "INSTALLFOLDER=C:\\Program Files\\FasterSSH\\".to_string(),
                "ADDLOCAL=Main,StartMenuLink,DesktopLink".to_string()
            ]
        );
        assert_eq!(prop_entries(""), Vec::<String>::new());
    }
}
