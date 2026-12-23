//! FasterSSH Setup.exe —— 内嵌 MSI 的安装向导启动器。
//!
//! 交付物是一个可以直接双击的 exe；卸载入口仍然只有“应用和功能”里的 FasterSSH 一项
//! （MSI 自己注册，不额外造第二套卸载器）。
//!
//! 为什么需要这个启动器：WiX v5 的 UI 扩展（WixToolset.UI.wixext）在离线环境里只能解析到
//! 7.0.1 的包，装不上，所以编不出原生安装向导。安装路径的选择因此由这里做——
//! 弹一个目录选择框，把结果作为 INSTALLFOLDER 目录属性交给 msiexec。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};

const MSI: &[u8] = include_bytes!("../../FasterSSH-0.1.0-win-x64.msi");
const MSI_NAME: &str = "FasterSSH-0.1.0-win-x64.msi";
const MAX_PATH: usize = 260;

// ---------------------------------------------------------------- Win32 FFI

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
/// —— 可调整大小、带路径编辑框的浏览对话框。
const BIF_FLAGS: u32 = 0x1 | 0x10 | 0x40;
const COINIT_APARTMENTTHREADED: u32 = 0x2;
const MB_OK: u32 = 0x0;
const MB_ICONERROR: u32 = 0x10;
const MB_ICONINFORMATION: u32 = 0x40;
const MB_YESNO: u32 = 0x4;
const IDYES: i32 = 6;

#[link(name = "shell32")]
extern "system" {
    fn SHBrowseForFolderW(info: *mut BrowseInfoW) -> *mut c_void;
    fn SHGetPathFromIDListW(pidl: *const c_void, path: *mut u16) -> i32;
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn message(text: &str, info: bool) {
    let t = wide(text);
    let c = wide("FasterSSH 安装");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), if info { MB_ICONINFORMATION } else { MB_ICONERROR } | MB_OK);
    }
}

fn confirm(text: &str) -> bool {
    let t = wide(text);
    let c = wide("FasterSSH 安装");
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_YESNO | MB_ICONINFORMATION) == IDYES
    }
}

/// 弹出目录选择框。取消返回 None。
fn pick_folder(title: &str) -> Option<PathBuf> {
    let mut display = [0u16; MAX_PATH];
    let title_w = wide(title);
    let mut info = BrowseInfoW {
        hwnd_owner: std::ptr::null_mut(),
        pidl_root: std::ptr::null(),
        display_name: display.as_mut_ptr(),
        title: title_w.as_ptr(),
        flags: BIF_FLAGS,
        callback: None,
        lparam: 0,
        image: 0,
    };
    // SHBrowseForFolder 需要 STA；CoInitialize 失败时（已按别的模型初始化过）照样尝试，
    // 只有真正返回 S_FALSE/RPC_E_CHANGED_MODE 时不重复 CoUninitialize。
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

// ---------------------------------------------------------------- 安装流程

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

/// MSI 的目录属性必须以反斜杠结尾，否则会被当成相对路径拼接出意外结果。
fn normalize_dir(p: &Path) -> String {
    let mut s = p.to_string_lossy().trim_matches('"').to_string();
    while s.ends_with('\\') || s.ends_with('/') {
        s.pop();
    }
    s.push('\\');
    s
}

fn run_msiexec(args: &[String]) -> i32 {
    let status = std::process::Command::new("msiexec.exe")
        .args(args)
        .status();
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            message(&format!("无法启动 Windows 安装程序 (msiexec)：{e}"), false);
            1
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let mut dir: Option<String> = None;
    let mut silent = false;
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
                return;
            }
            "--dir" if i + 1 < argv.len() => {
                dir = Some(argv[i + 1].clone());
                i += 1;
            }
            "--silent" | "/q" => silent = true,
            "--help" | "-h" => {
                eprintln!(
                    "用法: FasterSSH-Setup.exe [--dir <安装目录>] [--silent]\n\
                     \x20 --dir <路径>  指定安装目录（默认 %ProgramFiles%\\FasterSSH）\n\
                     \x20 --silent      不弹目录选择框，直接静默安装"
                );
                return;
            }
            _ => {}
        }
        i += 1;
    }

    let path = staged();
    if let Err(e) = write_msi(&path) {
        message(&format!("释放安装数据失败：{e}"), false);
        std::process::exit(1);
    }

    // 决定安装目录
    let target: Option<String> = if silent {
        dir.as_deref().map(|d| normalize_dir(Path::new(d)))
    } else if let Some(d) = dir.as_deref() {
        Some(normalize_dir(Path::new(d)))
    } else {
        let hint = match std::env::var("ProgramFiles") {
            Ok(pf) => format!("选择安装位置（默认 {pf}\\FasterSSH）"),
            Err(_) => "选择安装位置".to_string(),
        };
        match pick_folder(&hint) {
            Some(p) => Some(normalize_dir(&p)),
            None => {
                // 用户没选目录：确认是否按默认位置继续，而不是直接取消
                if !confirm("未选择安装目录。\n\n按“是”安装到默认的 Program Files\\FasterSSH，\n按“否”取消安装。") {
                    let _ = std::fs::remove_file(&path);
                    std::process::exit(0);
                }
                None
            }
        }
    };

    // msiexec 只有在拿到绝对路径时才会等待安装结束，相对路径会立刻返回
    let mut args: Vec<String> = vec!["/i".into(), path.to_string_lossy().into_owned()];
    if silent {
        args.push("/qn".into());
    }
    if let Some(t) = &target {
        args.push(format!("INSTALLFOLDER={t}"));
    }

    let code = run_msiexec(&args);

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(path.parent().unwrap_or(Path::new(".")));

    if code == 0 {
        if let Some(t) = &target {
            message(&format!("FasterSSH 已安装到\n\n{t}"), true);
        }
    } else if code != 1602 && code != 1603 {
        // 1602 = 用户取消，1603 = 安装被回滚，这两种 msiexec 自己已经提示过
        message(&format!("安装未完成，Windows 安装程序返回代码 {code}。"), false);
    }
    std::process::exit(code);
}
