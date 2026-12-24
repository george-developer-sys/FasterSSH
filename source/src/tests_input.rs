//! 按键/鼠标编码测试：与 xterm 约定逐条对齐，避免远端程序收到错误序列。

use crate::term::input::{self as ti, KeyModes};
use egui::{Key, Modifiers};

fn mods(ctrl: bool, alt: bool, shift: bool) -> Modifiers {
    Modifiers { ctrl, alt, shift, mac_cmd: false, command: ctrl }
}

fn none() -> Modifiers {
    Modifiers::NONE
}

fn s(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn enc(key: Key, m: Modifiers, modes: KeyModes) -> String {
    s(&ti::key_bytes(key, &m, modes).unwrap_or_default())
}

#[test]
fn arrows_normal_application_and_modified() {
    for (key, expect) in [
        (Key::ArrowUp, "\x1b[A"),
        (Key::ArrowDown, "\x1b[B"),
        (Key::ArrowRight, "\x1b[C"),
        (Key::ArrowLeft, "\x1b[D"),
    ] {
        assert_eq!(enc(key, none(), KeyModes::default()), expect, "{key:?}");
    }

    // DECCKM 应用光标键：ESC O A/B/C/D
    let app = KeyModes { app_cursor: true, ..Default::default() };
    assert_eq!(enc(Key::ArrowUp, none(), app), "\x1bOA");
    assert_eq!(enc(Key::ArrowLeft, none(), app), "\x1bOD");

    // 带修饰键统一用 CSI 1;mX，m = 1 + shift + alt*2 + ctrl*4
    assert_eq!(enc(Key::ArrowUp, none(), app), "\x1bOA");
    assert_eq!(enc(Key::ArrowDown, none(), app), "\x1bOB");
    assert_eq!(enc(Key::ArrowRight, none(), app), "\x1bOC");
    assert_eq!(enc(Key::ArrowLeft, none(), app), "\x1bOD");
    assert_eq!(enc(Key::Home, none(), app), "\x1bOH", "应用光标模式下 Home 用 ESC O H");
    assert_eq!(enc(Key::End, none(), app), "\x1bOF", "应用光标模式下 End 用 ESC O F");
    assert_eq!(enc(Key::ArrowRight, mods(true, false, false), app), "\x1b[1;5C");
    assert_eq!(enc(Key::ArrowUp, mods(false, false, true), KeyModes::default()), "\x1b[1;2A");
    assert_eq!(enc(Key::ArrowDown, mods(false, true, false), KeyModes::default()), "\x1b[1;3B");
}

#[test]
fn control_keys_and_function_keys() {
    assert_eq!(enc(Key::Enter, none(), KeyModes::default()), "\r");
    assert_eq!(enc(Key::Enter, mods(false, false, true), KeyModes::default()), "\n", "Shift+Enter 应插入换行");
    assert_eq!(enc(Key::Tab, none(), KeyModes::default()), "\t");
    assert_eq!(enc(Key::Tab, mods(false, false, true), KeyModes::default()), "\x1b[Z");
    assert_eq!(enc(Key::Backspace, none(), KeyModes::default()), "\x7f");
    assert_eq!(enc(Key::Escape, none(), KeyModes::default()), "\x1b");

    for (key, expect) in [
        (Key::Home, "\x1b[H"),
        (Key::End, "\x1b[F"),
        (Key::PageUp, "\x1b[5~"),
        (Key::PageDown, "\x1b[6~"),
        (Key::Insert, "\x1b[2~"),
        (Key::Delete, "\x1b[3~"),
        (Key::F1, "\x1bOP"),
        (Key::F2, "\x1bOQ"),
        (Key::F3, "\x1bOR"),
        (Key::F4, "\x1bOS"),
        (Key::F5, "\x1b[15~"),
        (Key::F12, "\x1b[24~"),
    ] {
        assert_eq!(enc(key, none(), KeyModes::default()), expect, "{key:?}");
    }
    assert_eq!(enc(Key::F5, mods(true, false, false), KeyModes::default()), "\x1b[15;5~");
    assert_eq!(enc(Key::Home, mods(false, false, true), KeyModes::default()), "\x1b[1;2H");
}

#[test]
fn ctrl_letters_map_to_c0() {
    for (key, code) in [
        (Key::A, 0x01u8),
        (Key::C, 0x03),
        (Key::D, 0x04),
        (Key::M, 0x0d),
        (Key::Z, 0x1a),
        (Key::Space, 0x00),
    ] {
        let out = ti::key_bytes(key, &mods(true, false, false), KeyModes::default()).unwrap();
        assert_eq!(out, vec![code], "{key:?}");
    }
    // Ctrl+Shift+字母仍按控制字符发送；应用级组合由 app_shortcut 先行拦截（见 tests_ui）
    assert_eq!(ti::key_bytes(Key::A, &mods(true, false, true), KeyModes::default()), Some(vec![0x01]));
}

#[test]
fn alt_prefixes_escape() {
    // Alt+F1 -> ESC + F1 序列；普通字母由 text_bytes 负责加 ESC 前缀
    assert_eq!(enc(Key::F1, mods(false, true, false), KeyModes::default()), "\x1b\x1bOP");
    let out = ti::text_bytes("x", &mods(false, true, false));
    assert_eq!(s(&out), "\x1bx");
    // Windows AltGr（Ctrl+Alt）不加 ESC 前缀
    // Windows AltGr（Ctrl+Alt）是布局切换键，不应被解释成 Ctrl+E
    let out = ti::text_bytes("e", &mods(true, true, false));
    assert_eq!(s(&out), "e");
}

#[test]
fn text_bytes_handles_unicode_and_newlines() {
    assert_eq!(s(&ti::text_bytes("ls -la", &none())), "ls -la");
    assert_eq!(s(&ti::text_bytes("中文", &none())), "中文");
    assert_eq!(s(&ti::text_bytes("a\nb", &none())), "a\rb", "文本里的 LF 要转成 CR 再发送");
    assert_eq!(s(&ti::text_bytes("", &none())), "");
}

#[test]
fn bracketed_paste_wraps_only_when_enabled() {
    let off = KeyModes::default();
    assert_eq!(s(&ti::paste_bytes("a\rb\nc", off)), "a\rb\rc", "粘贴里的换行统一成 CR");

    let on = KeyModes { bracketed_paste: true, ..Default::default() };
    let wrapped = ti::paste_bytes("a\nb", on);
    assert!(wrapped.starts_with(b"\x1b[200~"), "开启括号粘贴时必须有起始序列");
    assert!(wrapped.ends_with(b"\x1b[201~"), "开启括号粘贴时必须有结束序列");
    assert_eq!(s(&wrapped), "\x1b[200~a\rb\x1b[201~");
    // 统一换行符
    assert_eq!(s(&ti::paste_bytes("line1\r\nline2", off)), "line1\rline2");
}

#[test]
fn mouse_reporting_encodings() {
    let legacy = KeyModes { mouse: true, ..Default::default() };
    let out = ti::mouse_bytes(0, (0, 0), legacy, false, false, &Modifiers::NONE);
    assert_eq!(out, vec![0x1b, b'[', b'M', 32, 33, 33], "左上角单元格应为 (1,1) 的 1 基坐标");

    let sgr = KeyModes { mouse: true, sgr_mouse: true, ..Default::default() };
    assert_eq!(s(&ti::mouse_bytes(0, (9, 4), sgr, false, false, &Modifiers::NONE)), "\x1b[<0;10;5M", "左键按钮码为 0");
    assert_eq!(s(&ti::mouse_bytes(0, (9, 4), sgr, false, true, &Modifiers::NONE)), "\x1b[<0;10;5m", "SGR 松开：按钮码不变，结尾用 m");
    assert_eq!(s(&ti::mouse_bytes(0, (9, 4), sgr, true, false, &Modifiers::NONE)), "\x1b[<32;10;5M", "拖拽 +32");
    // 传统 X10 编码：松开用按钮码 +3 表示
    assert_eq!(ti::mouse_bytes(0, (9, 4), legacy, false, true, &Modifiers::NONE), vec![0x1b, b'[', b'M', 35, 42, 37]);

    // 修饰键位：shift=+4 alt=+8 ctrl=+16
    let with_shift = ti::mouse_bytes(0, (0, 0), sgr, false, false, &mods(false, false, true));
    assert_eq!(s(&with_shift), "\x1b[<4;1;1M");
    let with_ctrl = ti::mouse_bytes(2, (0, 0), sgr, false, false, &mods(true, false, false));
    assert_eq!(s(&with_ctrl), "\x1b[<18;1;1M", "右键 2 + ctrl 16");

    // 超出 legacy 编码范围时不发垃圾
    assert!(ti::mouse_bytes(0, (500, 500), legacy, false, false, &Modifiers::NONE).is_empty());
}

#[test]
fn wheel_reporting() {
    let off = ti::wheel_bytes(true, (0, 0), KeyModes::default(), &Modifiers::NONE);
    assert!(off.is_empty(), "未开启鼠标上报时滚轮不应发送序列");

    let on = KeyModes { mouse: true, sgr_mouse: true, ..Default::default() };
    assert_eq!(s(&ti::wheel_bytes(true, (4, 9), on, &Modifiers::NONE)), "\x1b[<64;5;10M");
    assert_eq!(s(&ti::wheel_bytes(false, (4, 9), on, &Modifiers::NONE)), "\x1b[<65;5;10M");
}

#[test]
fn focus_events() {
    assert_eq!(s(&ti::focus_bytes(true)), "\x1b[I");
    assert_eq!(s(&ti::focus_bytes(false)), "\x1b[O");
}

#[test]
fn cell_hit_testing() {
    let origin = egui::pos2(10.0, 20.0);
    let cell = (8.0, 18.0);
    assert_eq!(ti::cell_of(egui::pos2(10.0, 20.0), origin, cell), (0, 0));
    assert_eq!(ti::cell_of(egui::pos2(17.0, 38.0), origin, cell), (0, 1));
    assert_eq!(ti::cell_of(egui::pos2(34.0, 56.0), origin, cell), (3, 2));
    // 左上角之外不能变成负数下标
    assert_eq!(ti::cell_of(egui::pos2(0.0, 0.0), origin, cell), (0, 0));
    let _ = egui::vec2(1.0, 1.0);
}

#[test]
fn key_modes_are_derived_from_grid_modes() {
    let mut m = crate::term::grid::Modes::NONE;
    m.set(crate::term::grid::Modes::APP_CURSOR, true);
    m.set(crate::term::grid::Modes::BRACKETED_PASTE, true);
    m.set(crate::term::grid::Modes::MOUSE_SGR, true);
    m.set(crate::term::grid::Modes::MOUSE_CLICK, true);
    m.set(crate::term::grid::Modes::MOUSE_FOCUS, true);
    let km = KeyModes::from(&m);
    assert!(km.app_cursor && km.bracketed_paste && km.sgr_mouse && km.mouse && km.focus_events);
}

/// Tab 必须**原样发一个 0x09** 给 shell（本地 ConPTY 或远端 bash 的补全都靠它），
/// 而且不能被 egui 抢去做焦点切换。这里挂一个假连接，直接收发出的字节。
#[test]
fn tab_is_sent_exactly_once_for_completion() {
    use crate::ssh::{self, SshControl};
    use crate::tests_ui::{idle, key, new_app};
    use egui::Modifiers;
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let tab = app.active;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz, _rzr) = tokio::sync::mpsc::channel::<(u32, u32)>(4);
    let (sd, _sdr) = tokio::sync::mpsc::channel::<()>(1);
    let (_ev, recv) = ssh::EventReceiver::new();
    app.tabs[tab].term.attach(SshControl::new(tx, rz, sd), recv);
    // 用点击拿焦点，和真实用户一样
    let area = app.pane_rects.iter().find(|(i, _)| *i == tab).map(|(_, r)| *r).expect("应有面板矩形");
    crate::tests_ui::click_at(&ctx, &mut app, area.center());
    idle(&ctx, &mut app, 2);
    let mut got: Vec<u8> = Vec::new();
    while let Ok(b) = rx.try_recv() {
        got.extend(b);
    }
    key(&ctx, &mut app, egui::Key::Tab, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    while let Ok(b) = rx.try_recv() {
        got.extend(b);
    }
    assert_eq!(got, b"\t", "Tab 应当且只应当发一个 0x09，实际 {got:?}");
}
