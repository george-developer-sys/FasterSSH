//! 本机 shell 的探测与启动参数。
//!
//! 候选路径与「绝不回退到裸 bash.exe」这类教训参照 atlas-terminal（MIT）的
//! `src/discovery.rs`；PowerShell 7 的多版本目录扫描（`%ProgramFiles%\PowerShell\7\`、
//! `7-hpreview\`）是这里补的，因为安装器会按版本号建目录。
//!
//! Windows 上 GUI 进程继承的 PATH 是登录时的快照，之后新装的 shell 看不见，
//! 所以探测和子进程环境都走 `live_path()` 现读注册表。

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShellKind {
    /// PowerShell 7+（pwsh.exe）
    Pwsh,
    /// 系统自带的 Windows PowerShell 5.1
    WindowsPowerShell,
    Cmd,
    GitBash,
}

impl ShellKind {
    pub fn id(self) -> &'static str {
        match self {
            ShellKind::Pwsh => "pwsh",
            ShellKind::WindowsPowerShell => "powershell",
            ShellKind::Cmd => "cmd",
            ShellKind::GitBash => "gitbash",
        }
    }

    pub fn from_id(s: &str) -> Option<ShellKind> {
        match s.trim().to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
            "pwsh" | "powershell7" | "powershellcore" => Some(ShellKind::Pwsh),
            "powershell" | "windowspowershell" | "powershell5" => Some(ShellKind::WindowsPowerShell),
            "cmd" | "commandprompt" => Some(ShellKind::Cmd),
            "gitbash" | "bash" => Some(ShellKind::GitBash),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShellKind::Pwsh => "PowerShell 7",
            ShellKind::WindowsPowerShell => "Windows PowerShell",
            ShellKind::Cmd => "命令提示符",
            ShellKind::GitBash => "Git Bash",
        }
    }

    pub fn all() -> [ShellKind; 4] {
        [ShellKind::Pwsh, ShellKind::WindowsPowerShell, ShellKind::Cmd, ShellKind::GitBash]
    }
}

#[derive(Clone)]
pub struct LocalShell {
    pub kind: ShellKind,
    pub path: PathBuf,
    pub args: Vec<String>,
}

impl LocalShell {
    pub fn label(&self) -> String {
        self.kind.label().to_string()
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn system_root() -> PathBuf {
    env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn exists(p: &Path) -> bool {
    p.is_file()
}

/// 在 PATH 里找可执行文件。按 `.exe` → `.cmd` → `.bat` 的顺序，
/// 避免命中同名的 WSL 转发器。
fn on_path(stem: &str, path: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        for ext in ["exe", "cmd", "bat"] {
            let cand = dir.join(format!("{stem}.{ext}"));
            if exists(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// `%ProgramFiles%\PowerShell\<ver>\pwsh.exe` 里挑最新的一个稳定版。
/// 目录名形如 `7`、`7.4`、`7.5-preview`；预发布排在同版本稳定版之后。
fn newest_pwsh(root: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(root).ok()?;
    let mut best: Option<((u32, u32, bool), PathBuf)> = None;
    for entry in rd.flatten() {
        let dir = entry.path();
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        let exe = dir.join("pwsh.exe");
        if !exists(&exe) {
            continue;
        }
        // 目录名形如 `7`、`7.4`、`7.5-preview`；带 -preview/-rc 的排在同版本稳定版之后
        let (head, stable) = match name.split_once('-') {
            Some((h, t)) => (h, !(t.eq_ignore_ascii_case("preview") || t.eq_ignore_ascii_case("rc"))),
            None => (name.as_str(), true),
        };
        let mut seg = head.split('.').map(str::trim);
        let num = |s: Option<&str>| s.filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit())).map(|v| v.parse::<u32>().unwrap_or(0));
        let Some(major) = num(seg.next()) else { continue };
        let minor = num(seg.next()).unwrap_or(0);
        if major == 0 {
            continue;
        }
        let key = (major, minor, stable);
        if best.as_ref().is_none_or(|(k, _)| key > *k) {
            best = Some((key, exe));
        }
    }
    best.map(|(_, p)| p)
}

fn pwsh_path(live_path: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(pf) = env_path(var) {
            roots.push(pf.join("PowerShell"));
        }
    }
    if let Some(local) = env_path("LOCALAPPDATA") {
        roots.push(local.join("Programs").join("PowerShell"));
    }
    for root in roots.iter().map(|r| r.as_path()) {
        if let Some(p) = newest_pwsh(root) {
            return Some(p);
        }
    }
    // 没有版本目录布局（msix / 手动安装）就退回 PATH
    on_path("pwsh", live_path)
}

fn windows_powershell_path(live_path: &str) -> Option<PathBuf> {
    let sr = system_root();
    for cand in [
        sr.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"),
        sr.join("Sysnative").join("WindowsPowerShell").join("v1.0").join("powershell.exe"),
    ] {
        if exists(&cand) {
            return Some(cand);
        }
    }
    on_path("powershell", live_path)
}

fn cmd_path(live_path: &str) -> Option<PathBuf> {
    let cand = system_root().join("System32").join("cmd.exe");
    if exists(&cand) {
        return Some(cand);
    }
    if let Some(c) = env_path("ComSpec") {
        if exists(&c) {
            return Some(c);
        }
    }
    on_path("cmd", live_path)
}

/// Git Bash 只认 Git 安装目录下的那两份 bash.exe。
/// 从 PATH 里裸找 `bash.exe` 会命中 WindowsApps 的 WSL 转发器，
/// 那个在 ConPTY 下直接退出，看起来就像「点了没反应」。
fn git_bash_path(live_path: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(pf) = env_path(var) {
            roots.push(pf.join("Git"));
        }
    }
    if let Some(local) = env_path("LOCALAPPDATA") {
        roots.push(local.join("Programs").join("Git"));
    }
    if let Some(home) = env_path("USERPROFILE") {
        roots.push(home.join("scoop").join("apps").join("git").join("current"));
    }
    // PATH 里能定位到 git.exe 的，它的父目录的上一级就是 Git 根
    if let Some(git) = on_path("git", live_path) {
        if let Some(bin) = git.parent() {
            if let Some(root) = bin.parent() {
                roots.push(root.to_path_buf());
            }
        }
    }
    for root in roots.iter().map(|r| r.as_path()) {
        for sub in ["bin\\bash.exe", "usr\\bin\\bash.exe"] {
            let cand = root.join(sub);
            if exists(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// 本机 shell 登录后要自动送进去的输入。
///
/// 不能复用 `config::startup_input`：那里是 POSIX 写法 `cd -- '<path>'`，
/// cmd.exe 会把 `--` 当成路径，PowerShell 也不认这个分隔符。
/// 每个 shell 用它自己的语法。
pub fn startup_input(kind: ShellKind, cwd: &str, command: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let dir = cwd.trim();
    if !dir.is_empty() {
        let line = match kind {
            ShellKind::Cmd => format!("cd /d \"{}\"", dir.replace('"', "")),
            ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
                format!("Set-Location -LiteralPath '{}'", dir.replace("'", "''"))
            }
            ShellKind::GitBash => format!("cd -- '{}'", dir.replace("'", "'\\''")),
        };
        out.extend_from_slice(line.as_bytes());
        out.push(b'\r');
    }
    let cmd = command.trim();
    if !cmd.is_empty() {
        out.extend_from_slice(cmd.as_bytes());
        out.push(b'\r');
    }
    out
}

/// 让 shell 输出 UTF-8。中文 Windows 上默认是 GBK 代码页，
/// 不处理的话 `dir` / `Get-ChildItem` 的中文直接变问号。
pub fn bootstrap(kind: ShellKind) -> Vec<String> {
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            // 整段必须是**一个**参数：PowerShell 会把 -Command 后面的多个参数用空格拼成
            // 一行，两条语句之间没有分号就是 ParserError。
            let mut boot = String::from("[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;$OutputEncoding=[System.Text.Encoding]::UTF8");
            // $PSStyle 是 7.x 才有的，5.1 下引用它会红字报错；进度条重绘在 ConPTY 下会刷屏
            if kind == ShellKind::Pwsh {
                boot.push_str(";$PSStyle.Progress.View='Classic'");
            }
            vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), boot]
        }
        ShellKind::Cmd => vec!["/K".into(), "chcp 65001>nul".into()],
        ShellKind::GitBash => vec!["--login".into(), "-i".into()],
    }
}

/// 按偏好顺序返回探测到的 shell：PowerShell 7 → Windows PowerShell → cmd → Git Bash。
pub fn detect() -> Vec<LocalShell> {
    let live = live_path();
    let mut out = Vec::new();
    for (kind, found) in [
        (ShellKind::Pwsh, pwsh_path(&live)),
        (ShellKind::WindowsPowerShell, windows_powershell_path(&live)),
        (ShellKind::Cmd, cmd_path(&live)),
        (ShellKind::GitBash, git_bash_path(&live)),
    ] {
        if let Some(path) = found {
            out.push(LocalShell { kind, path, args: bootstrap(kind) });
        }
    }
    out
}

/// 默认本机终端：装了就优先最新版 PowerShell，其次系统自带 PowerShell、cmd、Git Bash。
pub fn default_kind() -> ShellKind {
    let shells = detect();
    ShellKind::all()
        .into_iter()
        .find(|k| shells.iter().any(|s| s.kind == *k))
        .unwrap_or(ShellKind::WindowsPowerShell)
}

/// 新标签的起始目录。用户主目录，拿不到就退回当前目录——
/// 绝不能是程序自己的安装目录，那样一开终端就掉进 Program Files。
pub fn start_dir() -> PathBuf {
    env_path("USERPROFILE").or_else(|| env_path("HOME")).unwrap_or_else(|| PathBuf::from("."))
}

/// 交给子进程的 PATH：注册表里的系统段 + 用户段 + 当前进程段，按大小写不敏感去重。
#[cfg(windows)]
pub fn live_path() -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in [reg_path(reg::HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"), reg_path(reg::HKEY_CURRENT_USER, r"Environment")] {
        if let Some(v) = raw {
            push_path_list(&mut parts, &mut seen, &v);
        }
    }
    if let Some(cur) = std::env::var_os("PATH") {
        push_path_list(&mut parts, &mut seen, &cur.to_string_lossy());
    }
    if let Some(exe) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_string_lossy().to_string())) {
        push_path_list(&mut parts, &mut seen, &exe);
    }
    if parts.is_empty() {
        return std::env::var("PATH").unwrap_or_default();
    }
    parts.join(";")
}

#[cfg(not(windows))]
pub fn live_path() -> String {
    std::env::var("PATH").unwrap_or_default()
}

fn push_path_list(parts: &mut Vec<String>, seen: &mut Vec<String>, list: &str) {
    for p in list.split(';') {
        let p = p.trim_matches('"');
        if p.is_empty() {
            continue;
        }
        let key = p.to_ascii_lowercase().trim_end_matches(['\\', '/']).to_string();
        if key.is_empty() || seen.iter().any(|s| *s == key) {
            continue;
        }
        seen.push(key);
        parts.push(p.to_string());
    }
}

// ---------------------------------------------------------------- 注册表 PATH

#[cfg(windows)]
mod reg {
    pub type Hkey = isize;
    pub const HKEY_LOCAL_MACHINE: Hkey = -2147483646;
    pub const HKEY_CURRENT_USER: Hkey = -2147483647;
    const KEY_READ: u32 = 0x20019;
    const ERROR_SUCCESS: i32 = 0;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(key: Hkey, sub: *const u16, options: u32, sam: u32, out: *mut Hkey) -> i32;
        fn RegCloseKey(key: Hkey) -> i32;
        fn RegQueryValueExW(key: Hkey, name: *const u16, reserved: *const u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32;
        fn ExpandEnvironmentStringsW(src: *const u16, dst: *mut u16, len: u32) -> u32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 读一个 REG_SZ / REG_EXPAND_SZ 值；两次调用先探长度再取值。
    pub fn value(hive: Hkey, sub: &str, name: &str) -> Option<String> {
        let sub_w = wide(sub);
        let name_w = wide(name);
        let mut hkey: Hkey = 0;
        unsafe {
            if RegOpenKeyExW(hive, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
                return None;
            }
            let mut kind = 0u32;
            let mut size = 0u32;
            let rc = RegQueryValueExW(hkey, name_w.as_ptr(), std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut size);
            if rc != ERROR_SUCCESS || size == 0 || size as usize > 128 * 1024 {
                RegCloseKey(hkey);
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            let rc = RegQueryValueExW(hkey, name_w.as_ptr(), std::ptr::null(), &mut kind, buf.as_mut_ptr(), &mut size);
            RegCloseKey(hkey);
            if rc != ERROR_SUCCESS {
                return None;
            }
            let units = std::slice::from_raw_parts(buf.as_ptr() as *const u16, (size as usize).saturating_sub(2) / 2);
            let mut s = String::from_utf16_lossy(units);
            while s.ends_with('\0') {
                s.pop();
            }
            // %SystemRoot% 这类占位符要展开，否则拼出来的目录不存在
            let src = wide(&s);
            let need = ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0);
            if need == 0 || need as usize > 64 * 1024 {
                return Some(s);
            }
            let mut out = vec![0u16; need as usize];
            if ExpandEnvironmentStringsW(src.as_ptr(), out.as_mut_ptr(), need) == 0 {
                return Some(s);
            }
            let len = out.iter().position(|&c| c == 0).unwrap_or(out.len());
            Some(String::from_utf16_lossy(&out[..len]))
        }
    }
}

#[cfg(windows)]
fn reg_path(hive: reg::Hkey, sub: &str) -> Option<String> {
    reg::value(hive, sub, "PATH")
}
