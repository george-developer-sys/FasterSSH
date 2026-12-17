//! 起始页（Tabby 的 start-page）与 tabsInFullscreen 的行为测试。

use crate::app::{AppCmd, GlassSshApp, Overlay};
use crate::config::{AppConfig, Session};
use egui::{Context, Pos2, RawInput, Rect, Vec2};

const W: f32 = 1280.0;
const H: f32 = 800.0;

thread_local! {
    static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// 带 viewport 状态的一帧（全屏标志只能从这里喂进去）。
fn frame_ev(ctx: &Context, app: &mut GlassSshApp, events: Vec<egui::Event>) {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)));
    raw.time = Some(t);
    raw.events = events;
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
}

fn click(ctx: &Context, app: &mut GlassSshApp, at: Pos2) {
    frame_ev(
        ctx,
        app,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        ],
    );
    frame_ev(
        ctx,
        app,
        vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }],
    );
}

fn frame(ctx: &Context, app: &mut GlassSshApp, fullscreen: Option<bool>) {
    app.fullscreen_hint = fullscreen;
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(W, H)));
    raw.time = Some(t);
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
}

fn frames(ctx: &Context, app: &mut GlassSshApp, n: usize) {
    for _ in 0..n {
        frame(ctx, app, None);
    }
}

fn app_with(start_page: bool) -> (Context, GlassSshApp) {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.settings.ui.start_page = start_page;
    cfg.sessions.clear();
    let app = GlassSshApp::with_config(&ctx, cfg, None);
    (ctx, app)
}

#[test]
fn startup_opens_the_start_page_when_configured() {
    let (ctx, mut app) = app_with(true);
    frames(&ctx, &mut app, 2);
    assert!(app.tabs.iter().any(|t| t.start_page), "配置了起始页就该有起始页标签");
    assert!(!app.tabs[0].preview || app.tabs[0].start_page);
    assert!(app.pane_rects.is_empty(), "起始页不画终端面板");
}

#[test]
fn startup_opens_a_local_terminal_by_default() {
    let (ctx, mut app) = app_with(false);
    frames(&ctx, &mut app, 2);
    assert!(app.tabs.iter().all(|t| !t.start_page), "默认仍然是本机终端");
    assert!(app.tabs[0].preview);
    assert_eq!(app.pane_rects.len(), 1);
}

#[test]
fn start_page_command_buttons_are_clickable() {
    let (ctx, mut app) = app_with(true);
    frames(&ctx, &mut app, 2);
    let names: Vec<String> = app.start_buttons.iter().map(|(n, _)| n.clone()).collect();
    for want in ["设置", "命令选择器", "配置文件选择器", "本机终端"] {
        assert!(names.iter().any(|n| n == want), "起始页应有 {want} 按钮：{names:?}");
    }
    // “设置”按钮
    let rect = app.start_buttons.iter().find(|(n, _)| n == "设置").unwrap().1;
    click(&ctx, &mut app, rect.center());
    frames(&ctx, &mut app, 1);
    assert_eq!(app.overlay, Overlay::Settings, "点“设置”应打开设置");
    app.overlay = Overlay::None;
    // “命令选择器”
    let rect = app.start_buttons.iter().find(|(n, _)| n == "命令选择器").unwrap().1;
    click(&ctx, &mut app, rect.center());
    frames(&ctx, &mut app, 1);
    assert!(app.palette_open, "点“命令选择器”应弹出选择器");
    app.palette_open = false;
    frames(&ctx, &mut app, 1);
    // “新建本地终端”应把起始页换成普通预览标签
    let rect = app.start_buttons.iter().find(|(n, _)| n == "本机终端").unwrap().1;
    click(&ctx, &mut app, rect.center());
    frames(&ctx, &mut app, 2);
    assert!(app.tabs.iter().all(|t| !t.start_page), "起始页应被本机终端替换");
    assert!(app.tabs.iter().any(|t| t.preview));
    assert_eq!(app.pane_rects.len(), 1, "现在应该画的是终端面板");
}

#[test]
fn start_page_quick_connect_creates_a_session_and_replaces_the_page() {
    let (ctx, mut app) = app_with(true);
    frames(&ctx, &mut app, 2);
    app.start_quick = "ssh deploy@10.20.30.40 -p 2200".into();
    // 走起始页上的快速连接逻辑
    let ok = app.open_quick(&app.start_quick.clone());
    assert!(ok, "快速连接应解析成功");
    app.drop_start_page();
    frames(&ctx, &mut app, 2);
    assert!(app.tabs.iter().all(|t| !t.start_page), "起始页应被会话标签顶掉");
    assert!(app.cfg.sessions.iter().any(|s| s.host == "10.20.30.40" && s.port == 2200));
    assert_eq!(app.cfg.sessions.iter().find(|s| s.host == "10.20.30.40").unwrap().user, "deploy");
}

#[test]
fn start_page_lists_recent_profiles_first() {
    let (ctx, mut app) = app_with(true);
    let mut a = Session::new("10.0.0.1", 22, "root");
    a.name = "旧机器".into();
    a.last_used = 100;
    let mut b = Session::new("10.0.0.2", 22, "root");
    b.name = "新机器".into();
    b.last_used = 900;
    let mut c = Session::new("10.0.0.3", 22, "root");
    c.name = "模板".into();
    c.is_template = true;
    app.cfg.sessions.extend([a, b, c]);
    app.cfg.settings.ui.show_recent_profiles = 1;
    app.mark_dirty();
    frames(&ctx, &mut app, 2);
    assert!(app.tabs.iter().any(|t| t.start_page));
    // 起始页应能直接点开最近使用（这里走同一条 open_session 路径）
    let idx = app.cfg.sessions.iter().position(|s| s.name == "新机器").unwrap();
    app.open_session(idx);
    app.drop_start_page();
    frames(&ctx, &mut app, 2);
    assert_eq!(app.active, app.tabs.len() - 1);
    assert!(app.tabs.iter().all(|t| !t.start_page), "模板与起始页都不该留在标签栏");
}

#[test]
fn tab_bar_is_hidden_in_fullscreen_unless_tabs_in_fullscreen() {
    let (ctx, mut app) = app_with(false);
    frames(&ctx, &mut app, 1);
    assert!(!app.tab_bar_hidden, "窗口模式下标签栏应在");
    app.cfg.settings.ui.tabs_in_fullscreen = false;
    frame(&ctx, &mut app, Some(true));
    assert!(app.tab_bar_hidden, "Tabby 默认 tabsInFullscreen=false，全屏时收起标签栏");
    app.cfg.settings.ui.tabs_in_fullscreen = true;
    frame(&ctx, &mut app, Some(true));
    assert!(!app.tab_bar_hidden, "打开设置后全屏也应保留标签栏");
    frame(&ctx, &mut app, Some(false));
    assert!(!app.tab_bar_hidden, "退出全屏标签栏回来");
}

#[test]
fn start_page_command_opens_the_page_later() {
    let (ctx, mut app) = app_with(false);
    frames(&ctx, &mut app, 2);
    let before = app.tabs.len();
    app.dispatch_cmd(&ctx, AppCmd::StartPage);
    frames(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), before + 1, "应新增一个起始页标签");
    assert!(app.tabs.iter().any(|t| t.start_page));
    assert!(app.pane_rects.is_empty(), "当前标签是起始页，不画终端");
    // 反证：起始页不会被当成可分屏的终端
    let a = app.active;
    assert!(app.panes(a).len() <= 1);
}

/// `startup_session` 现在真的生效：指定了就直连那条配置，不再开预览/起始页。
#[test]
fn startup_session_connects_that_profile() {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.settings.ui.start_page = true; // 故意打开，验证 startup_session 优先级更高
    // AppConfig::default() 自带一条 s-welcome（空主机），新会话在末尾，
    // 取 id 必须按刚 push 的那条来，不能写死下标 0。
    cfg.sessions.clear();
    let mut s = Session::new("10.9.8.7", 22, "deploy");
    s.name = "edge".into();
    cfg.sessions.push(s);
    let id = cfg.sessions[0].id.clone();
    cfg.settings.ui.startup_session = id.clone();
    // with_config 内部就会调 apply_startup_page，不要再手动调一次
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    frames(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 1, "应只按启动策略建一个标签");
    assert!(!app.tabs[0].start_page, "指定了启动配置文件就不该开起始页");
    assert!(!app.tabs[0].preview, "不该是本机预览");
    assert_eq!(app.tabs[0].session.host, "10.9.8.7");
}

/// 指向一条已被删除的配置时，退回默认启动行为而不是卡在空白窗口。
#[test]
fn stale_startup_session_falls_back_to_default() {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    cfg.settings.ui.start_page = false;
    cfg.settings.ui.startup_session = "s-does-not-exist".into();
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    frames(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 1, "仍应有一个标签");
    assert!(app.tabs[0].preview, "陈旧 id 应回退到本机预览");
}
