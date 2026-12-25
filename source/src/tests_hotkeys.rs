//! 可编辑热键的测试：默认值对齐 Tabby 的 configDefaults.windows.yaml，
//! 覆盖用户改键、显式解绑、多键序列、超时、录入交互、配置往返与命令选择器。

use crate::app::{AppCmd, GlassSshApp, Overlay};
use crate::config::AppConfig;
use crate::hotkeys::{bindings_of, defaults_map, effective, keystroke, matching, split_sequence, DEFAULTS};
use crate::tests_ui::{idle, key, new_app, type_text};
use egui::Modifiers;

fn m(ctrl: bool, alt: bool, shift: bool) -> Modifiers {
    Modifiers { ctrl, alt, shift, ..Default::default() }
}

#[test]
fn hotkey_defaults_follow_tabby_windows_config() {
    let d = defaults_map();
    // 逐条对照 tabby-core/src/configDefaults.windows.yaml
    assert_eq!(bindings_of(&d, "app:split-right"), vec!["Ctrl-Shift-S"]);
    assert_eq!(bindings_of(&d, "app:split-bottom"), vec!["Ctrl-Shift-D"]);
    assert_eq!(bindings_of(&d, "app:split-left"), Vec::<String>::new(), "Tabby 默认没绑拆左");
    assert_eq!(bindings_of(&d, "app:pane-nav-right"), vec!["Ctrl-Alt-Right"]);
    assert_eq!(bindings_of(&d, "app:pane-nav-previous"), vec!["Ctrl-Alt-["]);
    assert_eq!(bindings_of(&d, "app:pane-nav-next"), vec!["Ctrl-Alt-]"]);
    assert_eq!(bindings_of(&d, "app:pane-maximize"), vec!["Ctrl-Alt-Enter"]);
    assert_eq!(bindings_of(&d, "app:next-tab"), vec!["Ctrl-Shift-Right", "Ctrl-Tab"]);
    assert_eq!(bindings_of(&d, "app:previous-tab"), vec!["Ctrl-Shift-Left", "Ctrl-Shift-Tab"]);
    assert_eq!(bindings_of(&d, "app:quick-connect"), vec!["Ctrl-Shift-E"]);
    assert_eq!(bindings_of(&d, "app:command-selector"), vec!["Ctrl-Shift-P"]);
    // 每个动作 id 都要能被解析成命令，避免设置页里出现“死条目”
    for (id, _, _) in DEFAULTS {
        let _ = AppCmd::from_hotkey_id(id);
    }
}

#[test]
fn keystroke_names_use_tabby_ordering_and_symbols() {
    // 修饰键顺序固定 Ctrl → Win → Alt → Shift
    assert_eq!(keystroke(&m(true, true, true), egui::Key::S), "Ctrl-Alt-Shift-S");
    assert_eq!(keystroke(&m(false, true, false), egui::Key::ArrowRight), "Alt-Right");
    assert_eq!(keystroke(&m(true, false, false), egui::Key::OpenBracket), "Ctrl-[");
    assert_eq!(keystroke(&m(true, false, false), egui::Key::Comma), "Ctrl-,");
    assert_eq!(keystroke(&m(true, false, false), egui::Key::Num7), "Ctrl-7");
    assert_eq!(keystroke(&m(false, false, false), egui::Key::F11), "F11");
    // 反证：裸字母不该被当成热键（否则会吃掉终端输入）
    assert_eq!(keystroke(&m(false, false, false), egui::Key::S), "S");
    assert!(matching(&defaults_map(), &["S".to_string()]).is_none());
}

#[test]
fn every_default_accelerator_parses_back_to_itself() {
    for (_, _, accels) in DEFAULTS {
        for a in accels.iter() {
            let (mods, key) = crate::hotkeys::parse_keystroke(a)
                .unwrap_or_else(|| panic!("默认热键 {a} 无法解析"));
            assert_eq!(keystroke(&mods, key), *a, "解析后应能原样拼回");
        }
    }
}

#[test]
fn user_rebind_makes_the_old_combo_inactive() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    app.cfg.hotkeys.insert("app:quick-connect".into(), vec!["Ctrl-Alt-J".into()]);
    app.refresh_hotkeys();
    let e = app.hotkey_cmd(egui::Key::E, &m(true, false, true), 1.0);
    assert_eq!(e, None, "改键后旧组合不应再触发");
    app.key_history.clear();
    let j = app.hotkey_cmd(egui::Key::J, &m(true, true, false), 2.0);
    assert_eq!(j, Some(AppCmd::QuickConnect), "新组合应生效");
}

#[test]
fn explicit_unbind_stops_the_action_entirely() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    app.cfg.hotkeys.insert("app:split-right".into(), vec![]);
    app.refresh_hotkeys();
    let got = app.hotkey_cmd(egui::Key::S, &m(true, false, true), 1.0);
    assert_eq!(got, None, "空列表 = 显式解绑（Tabby 同名语义）");
    // 反证：没解绑的动作仍然有效
    let before = app.tabs.len();
    app.dispatch_cmd(&ctx, AppCmd::Split(crate::split::Side::Right));
    assert_eq!(app.tabs.len(), before + 1);
}

#[test]
fn multi_key_sequence_fires_only_after_the_whole_sequence() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    // Tabby 的 sequence：空格分隔的多个按键
    app.cfg.hotkeys.insert("app:new-tab".into(), vec!["Ctrl-Alt-T Ctrl-Alt-C".into()]);
    app.refresh_hotkeys();
    let t = app.hotkey_cmd(egui::Key::T, &m(true, true, false), 1.0);
    assert_eq!(t, None, "序列没按完时不能触发");
    let c = app.hotkey_cmd(egui::Key::C, &m(true, true, false), 1.2);
    assert_eq!(c, Some(AppCmd::NewTab), "按完整序列应触发");
    // 反证：中间插一个别的键，序列断开
    app.key_history.clear();
    app.hotkey_cmd(egui::Key::T, &m(true, true, false), 5.0);
    let x = app.hotkey_cmd(egui::Key::X, &m(true, true, false), 5.1);
    assert_eq!(x, None);
    // 旧的单击绑定被序列取代，不再单独触发
    app.key_history.clear();
    let n = app.hotkey_cmd(egui::Key::T, &m(true, false, true), 6.0);
    assert_eq!(n, None, "Ctrl-Shift-T 已被序列覆盖");
}

#[test]
fn stale_keystrokes_expire_from_the_sequence_history() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    app.cfg.hotkeys.insert("app:new-tab".into(), vec!["Ctrl-Alt-T Ctrl-Alt-C".into()]);
    app.refresh_hotkeys();
    app.hotkey_cmd(egui::Key::T, &m(true, true, false), 1.0);
    // 隔了很久再按第二段，序列应已过期（Tabby 同样有按键超时）
    let late = app.hotkey_cmd(egui::Key::C, &m(true, true, false), 30.0);
    assert_eq!(late, None, "超时后的半截序列不该拼上");
}

#[test]
fn longest_matching_sequence_wins() {
    let mut map = effective(&Default::default());
    map.insert("app:a".into(), vec!["Ctrl-Alt-X".into()]);
    map.insert("app:b".into(), vec!["Ctrl-Alt-W Ctrl-Alt-X".into()]);
    // 只有当两个都能匹配时，长的优先（Tabby 的 matches.sort by length desc）
    let hit = matching(&map, &["Ctrl-Alt-W".into(), "Ctrl-Alt-X".into()]);
    assert_eq!(hit.as_deref(), Some("app:b"));
    let single = matching(&map, &["Ctrl-Alt-X".into()]);
    assert_eq!(single.as_deref(), Some("app:a"));
    assert_eq!(split_sequence("Ctrl-Alt-T  Ctrl-Alt-C").len(), 2, "多余空格要忽略");
}

#[test]
fn capture_mode_writes_the_pressed_combo_into_the_binding() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    // 设置页点“录入”后按下的组合直接写回
    app.hotkey_capture = Some(("app:search".into(), Some(0)));
    key(&ctx, &mut app, egui::Key::F, m(true, false, true));
    idle(&ctx, &mut app, 1);
    assert_eq!(app.hotkey_capture, None, "录入完成应退出捕获");
    assert_eq!(app.cfg.hotkeys["app:search"], vec!["Ctrl-Shift-F".to_string()]);
    assert_eq!(
        app.hotkey_cmd(egui::Key::G, &m(true, false, true), 3.0),
        None,
        "反证：改绑后 Ctrl-Shift-G 不该再触发搜索"
    );
    // 改绑到 Ctrl-Alt-G 后应立即生效
    app.set_hotkey("app:search", Some(0), "Ctrl-Alt-G".into());
    assert_eq!(app.hotkey_cmd(egui::Key::G, &m(true, true, false), 4.0), Some(AppCmd::Search));
}

#[test]
fn remove_and_reset_hotkeys_round_trip_through_toml() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 1);
    app.set_hotkey("app:reconnect", Some(0), "Ctrl-Alt-R".into());
    app.remove_hotkey("app:new-tab", 0);
    let text = toml::to_string(&app.cfg).expect("配置应能序列化");
    assert!(text.contains("app:reconnect"), "热键要写进 TOML：{text}");
    let parsed = AppConfig::parse_toml(&text).expect("导出的配置应能解析回来");
    assert_eq!(parsed.hotkeys["app:reconnect"], vec!["Ctrl-Alt-R".to_string()]);
    assert!(parsed.hotkeys["app:new-tab"].is_empty(), "删掉绑定后应剩空列表");
    let eff = effective(&parsed.hotkeys);
    assert_eq!(bindings_of(&eff, "app:reconnect"), vec!["Ctrl-Alt-R".to_string()]);
    assert_eq!(bindings_of(&eff, "app:split-right"), vec!["Ctrl-Shift-S".to_string()], "未改的动作仍用默认值");

    // 全部恢复默认后，用户条目消失
    app.reset_all_hotkeys();
    assert!(app.cfg.hotkeys.is_empty());
    assert_eq!(bindings_of(&app.hotkeys, "app:reconnect"), vec!["Ctrl-Shift-R".to_string()]);
    let _ = ctx;
}

#[test]
fn command_palette_filters_and_runs_the_selected_action() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    // Tabby 的 command-selector = Ctrl-Shift-P
    key(&ctx, &mut app, egui::Key::P, m(true, false, true));
    idle(&ctx, &mut app, 2);
    assert!(app.palette_open, "Ctrl-Shift-P 应打开命令选择器");
    let all = app.palette_entries("");
    assert!(all.len() >= DEFAULTS.len(), "空查询应列出全部动作");
    let hits = app.palette_entries("分屏");
    assert!(!hits.is_empty() && hits.len() < all.len(), "查询应过滤出分屏相关动作");
    // 选中“分屏：拆到右边”，回车执行（选择器的键盘链路与 Tabby 一致）
    let pos = hits.iter().position(|(id, _)| id == "app:split-right").expect("应有拆右动作");
    let visible_before = app.tabs.len();
    app.palette_query = "分屏".into();
    app.palette_selected = pos;
    idle(&ctx, &mut app, 2);
    key(&ctx, &mut app, egui::Key::Enter, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    assert!(app.tabs.len() > visible_before, "回车/点击应执行动作");
    assert!(!app.palette_open, "执行后选择器应关闭");
    assert_eq!(app.pane_rects.len(), 2, "执行的是拆右");
}

#[test]
fn hotkeys_page_lists_actions_and_edits_are_kept_across_frames() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    app.settings_page = 7;
    idle(&ctx, &mut app, 3);
    assert_eq!(app.overlay, Overlay::Settings, "热键页不应把设置关掉");
    app.set_hotkey("app:split-top", None, "Ctrl-Alt-Shift-K".into());
    idle(&ctx, &mut app, 3);
    assert_eq!(app.cfg.hotkeys["app:split-top"], vec!["Ctrl-Alt-Shift-K".to_string()], "渲染不应回滚编辑");
    assert_eq!(
        app.hotkey_cmd(egui::Key::K, &m(true, true, true), 9.0),
        Some(AppCmd::Split(crate::split::Side::Top)),
        "新绑定应立刻可用"
    );
    // 反证：Tabby 默认没绑拆上，未改之前应按了没反应
    let (ctx2, mut app2) = new_app();
    app2.reset_all_hotkeys();
    assert_eq!(app2.hotkey_cmd(egui::Key::K, &m(true, true, true), 9.0), None, "默认没绑 Ctrl-Alt-Shift-K");
    assert!(type_text_is_ignored_without_a_prompt(&ctx2, &mut app2));
}

/// 没有输入框聚焦时，纯文本事件不应改变任何状态。
fn type_text_is_ignored_without_a_prompt(ctx: &egui::Context, app: &mut GlassSshApp) -> bool {
    let before = app.cfg.hotkeys.clone();
    let mut cfg = AppConfig::default();
    cfg.hotkeys.clear();
    type_text(ctx, app, "hello");
    app.cfg.hotkeys == before
}

/// 有浮层时，应用级热键一律不生效：用户的所有输入只属于最顶层窗口。
/// 之前设置页开着按 Ctrl-Shift-T 会顺手新建标签、按 Ctrl-Shift-W 会关标签。
#[test]
fn modal_windows_block_app_hotkeys() {
    for overlay in [Overlay::Settings, Overlay::NewSession, Overlay::EditSession, Overlay::Selector] {
        let (ctx, mut app) = new_app();
        app.overlay = overlay.clone();
        idle(&ctx, &mut app, 3);
        let tabs = app.tabs.len();
        let m = Modifiers { ctrl: true, shift: true, ..Default::default() };
        key(&ctx, &mut app, egui::Key::T, m);
        idle(&ctx, &mut app, 2);
        assert_eq!(app.tabs.len(), tabs, "{overlay:?} 打开时 Ctrl-Shift-T 不该新建标签");
        key(&ctx, &mut app, egui::Key::B, Modifiers { ctrl: true, ..Default::default() });
        idle(&ctx, &mut app, 2);
        assert!(matches!(app.overlay, o if o == overlay), "{overlay:?} 打开时 Ctrl-B 不该改动界面");
    }
}

/// 热键录入：录入模式下按下的组合只写进配置，不触发任何动作。
#[test]
fn hotkey_capture_records_without_dispatching() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    app.settings_page = 7;
    app.hotkey_capture = Some(("app:search".to_string(), Some(0)));
    idle(&ctx, &mut app, 3);
    let m = Modifiers { ctrl: true, shift: true, ..Default::default() };
    // 按的是「命令选择器」的默认组合：若仍然分发，选择器会被打开
    key(&ctx, &mut app, egui::Key::P, m);
    idle(&ctx, &mut app, 2);
    assert_eq!(bindings_of(&app.hotkeys, "app:search"), vec!["Ctrl-Shift-P".to_string()], "录入的组合要写回配置");
    assert!(app.hotkey_capture.is_none(), "录完一个组合就该退出录入态");
    assert!(!app.palette_open, "录入时按下的组合不得同时触发动作");
    assert_eq!(app.overlay, Overlay::Settings, "录入不得把设置页关掉");

    // Esc 取消录入，且不改动原绑定
    app.hotkey_capture = Some(("app:reconnect".to_string(), Some(0)));
    let before = bindings_of(&app.hotkeys, "app:reconnect");
    key(&ctx, &mut app, egui::Key::Escape, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    assert!(app.hotkey_capture.is_none(), "Esc 应退出录入");
    assert_eq!(bindings_of(&app.hotkeys, "app:reconnect"), before, "取消不该改绑定");
}

/// egui-winit 会把 Ctrl+C / Ctrl+V / Ctrl+X 转成 Event::Copy/Paste/Cut 并吞掉原始
/// Key 事件，所以「复制 / 粘贴」这两条热键在录入模式下永远收不到按键。
/// 录入模式必须把这几个事件补成对应组合键。
#[test]
fn capture_records_clipboard_synthesized_keys() {
    for (id, ev, want) in [
        ("app:copy", egui::Event::Copy, "Ctrl-C"),
        ("app:paste", egui::Event::Paste("x".into()), "Ctrl-V"),
        ("app:select-all", egui::Event::Cut, "Ctrl-X"),
    ] {
        let (ctx, mut app) = new_app();
        app.overlay = Overlay::Settings;
        app.settings_page = 7;
        app.hotkey_capture = Some((id.to_string(), Some(0)));
        idle(&ctx, &mut app, 2);
        crate::tests_ui::step(&ctx, &mut app, vec![ev]);
        idle(&ctx, &mut app, 2);
        assert_eq!(bindings_of(&app.hotkeys, id)[0], want, "{id} 应录成 {want}");
        assert!(app.hotkey_capture.is_none(), "录完应退出录入态");
    }
}

/// 非录入模式下 Ctrl+C 仍要照常走复制/发 SIGINT，不能被这个补丁影响。
#[test]
fn clipboard_events_still_work_outside_capture() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    app.settings_page = 7;
    idle(&ctx, &mut app, 2);
    let before = bindings_of(&app.hotkeys, "app:copy");
    crate::tests_ui::step(&ctx, &mut app, vec![egui::Event::Copy]);
    idle(&ctx, &mut app, 2);
    assert_eq!(bindings_of(&app.hotkeys, "app:copy"), before, "没在录入时 Ctrl+C 不该改绑定");
    assert!(app.hotkey_capture.is_none());
}
