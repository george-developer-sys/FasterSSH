//! 本机终端（ConPTY）的真实端到端验证。
//!
//! 这些用例会在机器上真的起 shell 进程，所以只跑最小必要的几个；
//! 界面侧的批量用例由 `FASTERSSH_TEST_PTY` 关掉进程启动（见 app::open_default_local）。

use crate::app::GlassSshApp;
use crate::config::*;
use crate::local;
use crate::shells::{self, LocalShell, ShellKind};
use crate::ssh::{ConnState, SshEvent};
use crate::tests_ui::{click_at, idle, step};
use egui::Context;
use std::time::{Duration, Instant};

fn cmd_shell(args: Vec<String>) -> Option<LocalShell> {
    let live = shells::live_path();
    let path = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()))
        .join("System32")
        .join("cmd.exe");
    if !path.is_file() {
        let _ = live;
        return None;
    }
    Some(LocalShell { kind: ShellKind::Cmd, path, args })
}

fn pump_output(rx: &crate::ssh::EventReceiver, want: &str, secs: u64) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut acc = String::new();
    while Instant::now() < deadline {
        let mut buf = Vec::new();
        let mut more = false;
        let events = rx.poll(&mut buf, 1 << 20, &mut more);
        acc.push_str(&String::from_utf8_lossy(&buf));
        for ev in events {
            if matches!(ev, SshEvent::Closed(_)) {
                return Some(acc);
            }
        }
        if acc.contains(want) {
            return Some(acc);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(acc)
}

/// PowerShell 的 `-Command` 会把后续多个参数用空格拼成一行，两条语句之间没有分号
/// 就是 ParserError —— 引导语句必须是**一个**参数。
#[test]
fn powershell_bootstrap_is_a_single_command_argument() {
    for kind in [ShellKind::Pwsh, ShellKind::WindowsPowerShell] {
        let args = crate::shells::bootstrap(kind);
        let at = args.iter().position(|a| a == "-Command").expect("应带 -Command");
        let tail = &args[at + 1..];
        assert_eq!(tail.len(), 1, "{kind:?} 的 -Command 只能跟一个参数，实际 {tail:?}");
        assert!(tail[0].contains("[Console]::OutputEncoding"), "缺少 UTF-8 引导：{tail:?}");
        assert_eq!(tail[0].contains("$PSStyle"), kind == ShellKind::Pwsh, "$PSStyle 只属于 7.x");
    }
}

/// 至少得找到 cmd；这台机器上还应找到 PowerShell。
#[test]
fn detects_installed_shells() {
    let found = shells::detect();
    assert!(found.iter().any(|s| s.kind == ShellKind::Cmd), "应检测到 cmd.exe，实际 {}/{}", found.len(), 4);
    assert!(
        found.iter().any(|s| matches!(s.kind, ShellKind::Pwsh | ShellKind::WindowsPowerShell)),
        "Windows 上应至少检测到一个 PowerShell"
    );
    // 默认值必须是「最新版 PowerShell 优先」，这是用户指定的启动页
    let expect = [ShellKind::Pwsh, ShellKind::WindowsPowerShell, ShellKind::Cmd, ShellKind::GitBash]
        .into_iter()
        .find(|k| found.iter().any(|s| s.kind == *k))
        .expect("至少应有一个可用 shell");
    assert_eq!(found.first().map(|s| s.kind), Some(expect), "detect() 的排序就是默认 shell 的优先级");
    assert_eq!(shells::default_kind(), expect);
    for s in &found {
        assert!(s.path.is_file(), "{} 指向的文件不存在：{}", s.kind.label(), s.path.display());
    }
}

/// 起始目录绝不能落到程序自己的安装目录，否则一开终端就在 Program Files 里。
#[test]
fn start_dir_is_user_home_not_install_dir() {
    let dir = shells::start_dir();
    assert!(dir.is_dir(), "起始目录应存在：{}", dir.display());
    let s = dir.to_string_lossy().to_lowercase();
    assert!(!s.contains("program files"), "起始目录不该是 Program Files：{s}");
    assert!(!s.contains("system32"), "起始目录不该是 System32：{s}");
}

#[test]
fn conpty_runs_command_and_reports_exit() {
    let Some(sh) = cmd_shell(vec!["/c".into(), "echo hello-fasterssh".into()]) else {
        eprintln!("跳过：没有 cmd.exe");
        return;
    };
    let (_control, rx) = local::spawn(&sh, 80, 24, None).expect("ConPTY 应能起 cmd.exe");
    let out = pump_output(&rx, "hello-fasterssh", 20).expect("应读到输出");
    assert!(out.contains("hello-fasterssh"), "没拿到命令回显，实际：{out:?}");
}

/// 中文 Windows 默认 GBK，不做 UTF-8 引导的话这里会是乱码。
#[test]
fn conpty_decodes_cjk_output() {
    let Some(sh) = cmd_shell(vec!["/c".into(), "chcp 65001>nul && echo 终端中文输出".into()]) else {
        eprintln!("跳过：没有 cmd.exe");
        return;
    };
    let (_control, rx) = local::spawn(&sh, 80, 24, None).expect("ConPTY 应能起 cmd.exe");
    let out = pump_output(&rx, "终端中文输出", 20).expect("应读到输出");
    assert!(out.contains("终端中文输出"), "中文输出被解码成了乱码：{out:?}");
}

/// PowerShell 会把窗口标题设成自己的 exe 路径，这个路径既不该当标签名，
/// 也不该顶掉配置文件名。
#[test]
fn shell_self_path_title_does_not_become_the_tab_name() {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    // 用占位标签：不启进程，标题完全由本用例控制
    app.open_blank("命令提示符");
    let tab = app.active;
    let self_path = r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.7.1.0_x64__8wekyb3d8bbwe\pwsh.exe";
    app.tabs[tab].term.vt.grid.title = self_path.to_string();
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tab_title(tab), "命令提示符", "自路径标题不该当标签名");

    // 真正的动态标题（shell 自己改的）仍然要生效
    app.tabs[tab].term.vt.grid.title = "vim ~/notes.md".into();
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tab_title(tab), "vim ~/notes.md");
}

/// 侧栏「本机终端」一节必须真的能点开。
#[test]
fn sidebar_local_row_opens_a_shell() {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    cfg.settings.ui.sidebar_visible = true;
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    idle(&ctx, &mut app, 2);
    let rect = app
        .local_row_rects
        .iter()
        .find(|(k, _)| k == "cmd")
        .map(|(_, r)| *r)
        .expect("侧栏应列出本机终端条目");
    click_at(&ctx, &mut app, rect.center());
    idle(&ctx, &mut app, 3);
    let opened = app.tabs.iter().any(|t| {
        !t.preview && t.session.host.is_empty() && ShellKind::from_id(&t.session.local_shell) == Some(ShellKind::Cmd)
    });
    assert!(opened, "点侧栏的本机终端条目应起一个 cmd 标签");
}

/// 真实启动 PowerShell（带 UTF-8 引导参数），确认引导语句本身不报 ParserError，
/// 并且中文回显能正确解码。这条直接覆盖「-Command 参数被拆成两条语句」那个坑。
#[test]
fn powershell_boots_without_parser_error() {
    let found = shells::detect();
    let Some(sh) = found.iter().find(|s| s.kind == ShellKind::Pwsh).or_else(|| found.iter().find(|s| s.kind == ShellKind::WindowsPowerShell)) else {
        eprintln!("跳过：没有 PowerShell");
        return;
    };
    let (control, rx) = local::spawn(sh, 100, 30, None).expect("应能起 PowerShell");
    let _ = pump_output(&rx, "PS ", 25);
    control.send_bytes(b"echo ping-zi-test\r");
    let out = pump_output(&rx, "ping-zi-test", 25).expect("应读到回显");
    assert!(!out.contains("ParserError"), "启动参数让 PowerShell 报错了：{out}");
    assert!(out.contains("ping-zi-test"), "命令没有执行：{out}");
    drop(control);
}

/// 起一个交互式 cmd，敲命令回车，看它真的执行——这条覆盖了输入通路。
#[test]
fn interactive_input_reaches_the_shell() {
    let Some(sh) = cmd_shell(vec!["/k".into(), "chcp 65001>nul".into()]) else {
        eprintln!("跳过：没有 cmd.exe");
        return;
    };
    let (control, rx) = local::spawn(&sh, 80, 24, None).expect("ConPTY 应能起 cmd.exe");
    let _ = pump_output(&rx, "C:\\", 20);
    control.send_bytes(b"echo typed-into-pty\r");
    let out = pump_output(&rx, "typed-into-pty", 20).expect("应读到命令回显");
    assert!(out.contains("typed-into-pty"), "键入没有送进 shell：{out:?}");
    drop(control);
}

/// 关掉控制对象（等价于关标签）后，读线程要能自己收工，不留悬线程。
#[test]
fn dropping_control_closes_the_session() {
    let Some(sh) = cmd_shell(vec!["/c".into(), "ping -n 3 127.0.0.1 >nul".into()]) else {
        eprintln!("跳过：没有 cmd.exe");
        return;
    };
    let (control, rx) = local::spawn(&sh, 80, 24, None).expect("ConPTY 应能起 cmd.exe");
    drop(control);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let mut buf = Vec::new();
        let mut more = false;
        let events = rx.poll(&mut buf, 1 << 20, &mut more);
        if events.iter().any(|e| matches!(e, SshEvent::Closed(_))) {
            break;
        }
        if Instant::now() > deadline {
            panic!("关掉控制对象后 20 秒内没等到会话结束");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 应用侧接线：本机终端标签连上后，终端画面里能看到 shell 的提示符。
#[test]
fn app_local_tab_connects_and_renders() {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    app.open_local(ShellKind::Cmd);
    idle(&ctx, &mut app, 3);
    let tab = app.active;
    assert!(app.tabs[tab].session.host.is_empty(), "本机标签不该有主机");
    assert!(!app.tabs[tab].preview, "本机终端是真实会话，不是占位预览");

    let deadline = Instant::now() + Duration::from_secs(25);
    let mut saw = false;
    while Instant::now() < deadline {
        step(&ctx, &mut app, vec![]);
        if app.tabs[tab].term.state == ConnState::Connected {
            let text = app.tabs[tab]
                .term
                .vt
                .grid
                .text_lines(200)
                .into_iter()
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains("C:\\") || text.contains(">") {
                saw = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(saw, "本机终端标签没有渲染出 shell 画面");
    app.disconnect(tab);
}

/// 右键菜单的「清屏」对本地 shell 必须用对方式：
/// cmd.exe 不认 Ctrl+L（那是 readline/PSReadLine 的绑定），必须发 `cls` + 回车。
#[test]
fn clear_sequence_matches_the_local_shell() {
    let (ctx, mut app) = crate::tests_ui::new_app();
    if crate::shells::detect().iter().all(|s| s.kind != ShellKind::Cmd) {
        eprintln!("SKIP 没有 cmd.exe");
        return;
    }
    app.open_local(ShellKind::Cmd);
    let tab = app.active;
    crate::tests_ui::idle(&ctx, &mut app, 3);
    assert_eq!(app.tabs[tab].term.clear_sequence.as_deref(), Some(&b"cls\r"[..]), "cmd 应发 cls + 回车");
    let bytes = app.tabs[tab].term.clear_via_remote().expect("已连接的终端应走远端清屏");
    assert_eq!(bytes, b"cls\r");

    let pwsh_present = crate::shells::detect().iter().any(|s| s.kind == ShellKind::Pwsh);
    if pwsh_present {
        app.open_local(ShellKind::Pwsh);
        let t2 = app.active;
        crate::tests_ui::idle(&ctx, &mut app, 3);
        assert_eq!(app.tabs[t2].term.clear_sequence.as_deref(), Some(&[0x0cu8][..]), "PowerShell 用 Ctrl+L");
    }
}

/// 端到端：真的在 cmd 里清屏，确认画面被抹掉。
#[test]
fn cmd_clear_actually_clears_the_screen() {
    let (ctx, mut app) = crate::tests_ui::new_app();
    if crate::shells::detect().iter().all(|s| s.kind != ShellKind::Cmd) {
        eprintln!("SKIP 没有 cmd.exe");
        return;
    }
    app.open_local(ShellKind::Cmd);
    let tab = app.active;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        crate::tests_ui::step(&ctx, &mut app, vec![]);
        if app.tabs[tab].term.state == ConnState::Connected {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    app.tabs[tab].term.send(b"echo MARKER-BEFORE-CLEAR\r");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut seen = false;
    while std::time::Instant::now() < deadline {
        crate::tests_ui::step(&ctx, &mut app, vec![]);
        let t: String = app.tabs[tab]
            .term
            .vt
            .grid
            .text_lines(200)
            .into_iter()
            .map(|(_, x)| x)
            .collect::<Vec<_>>()
            .join("\n");
        if t.contains("MARKER-BEFORE-CLEAR") {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    assert!(seen, "cmd 里没看到回显");
    let bytes = app.tabs[tab].term.clear_via_remote().expect("cmd 已连接");
    app.tabs[tab].term.send(&bytes);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut gone = false;
    while std::time::Instant::now() < deadline {
        crate::tests_ui::step(&ctx, &mut app, vec![]);
        let t: String = app.tabs[tab]
            .term
            .vt
            .grid
            .text_lines(200)
            .into_iter()
            .map(|(_, x)| x)
            .collect::<Vec<_>>()
            .join("\n");
        if !t.contains("MARKER-BEFORE-CLEAR") {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    assert!(gone, "cmd 清屏后标记仍在画面里");
}

/// 本机 shell 的「起始目录 + 启动命令」必须用各自语法，
/// 不能套用 SSH 那份 POSIX 的 `cd -- '<path>'`。
#[test]
fn local_startup_input_uses_each_shell_syntax() {
    use crate::shells::startup_input as si;
    let cmd = String::from("C:\\Program Files\\Tool");
    let c = si(ShellKind::Cmd, &cmd, "dir");
    let t = String::from_utf8(c).unwrap();
    assert!(t.starts_with("cd /d \"C:\\Program Files\\Tool\"\r"), "cmd 用 cd /d，实际 {t:?}");
    assert!(t.ends_with("dir\r"), "启动命令要跟着发送");

    let ps = String::from_utf8(si(ShellKind::Pwsh, r"C:\Users\lindu", "ls")).unwrap();
    assert!(ps.starts_with("Set-Location -LiteralPath 'C:\\Users\\lindu'\r"), "PowerShell 用 Set-Location，实际 {ps:?}");
    assert!(!ps.contains("cd -- "), "PowerShell 不能套用 POSIX 写法");

    let gb = String::from_utf8(si(ShellKind::GitBash, "/c/Users/lindu", "ls -la")).unwrap();
    assert!(gb.starts_with("cd -- '/c/Users/lindu'\r"), "Git Bash 用 POSIX cd，实际 {gb:?}");

    // 单引号路径不能把命令截断
    let q = String::from_utf8(si(ShellKind::Pwsh, r"C:\it's here", "")).unwrap();
    assert!(q.contains("'' it''s here''") || q.contains("'C:\\it''s here'"), "单引号要转义：{q:?}");

    // 两项都空时不该发任何东西
    assert!(si(ShellKind::Cmd, "", "").is_empty(), "空设置不该发字节");
}

/// 配置文件里填的启动命令必须真的送进本机 shell。
#[test]
fn local_tab_sends_the_startup_command() {
    let (ctx, mut app) = crate::tests_ui::new_app();
    let found = crate::shells::detect();
    let Some(cmd) = found.iter().find(|s| s.kind == ShellKind::Cmd) else {
        eprintln!("SKIP 没有 cmd.exe");
        return;
    };
    let mut sess = crate::config::Session {
        name: "启动命令测试".into(),
        host: String::new(),
        local_shell: "cmd".into(),
        startup_command: "echo ZZ-STARTUP-CMD".into(),
        ..Default::default()
    };
    sess.cwd = String::new();
    app.open_local_for(&sess);
    let tab = app.active;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    let mut seen = false;
    while std::time::Instant::now() < deadline {
        crate::tests_ui::step(&ctx, &mut app, vec![]);
        let t: String = app.tabs[tab]
            .term
            .vt
            .grid
            .text_lines(300)
            .into_iter()
            .map(|(_, x)| x)
            .collect::<Vec<_>>()
            .join("\n");
        if t.contains("ZZ-STARTUP-CMD") {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = cmd;
    assert!(seen, "本机终端没有执行配置文件里的启动命令");
}
