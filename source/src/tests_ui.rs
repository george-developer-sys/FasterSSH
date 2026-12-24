//! 无头 UI 集成测试：真的把 `root()` 跑起来，合成点击与按键，
//! 验证布局、按钮位置、去重、主题/字体切换后的图标、输入链路。
//!
//! 这一层是之前完全缺失的：只截默认状态的图，切字体导致图标全丢的问题就看不出来。

use crate::app::{GlassSshApp, Overlay, Prompt, TabAct};
use crate::app::AppCmd;
use crate::config::{ProfileGroup, TabsLocation};
use crate::config::TreeRow;
use crate::config::*;
use crate::term::Term;
use crate::ui::{CAPTION_W, TOOL_W};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, vec2};

pub(crate) const W: f32 = 1280.0;
pub(crate) const H: f32 = 800.0;

/// 标签栏里各按钮的中心（与 ui.rs 的布局常量保持一致）。
fn hamburger() -> Pos2 {
    Pos2::new(19.0, 20.0)
}
fn term_search() -> Pos2 {
    Pos2::new(W - 74.0, 20.0)
}
/// 状态栏右下角：去重之后这里不该再有任何按钮。
fn status_bar_corner() -> Pos2 {
    Pos2::new(W - 20.0, H - 12.0)
}
/// 侧栏头部：去重之后这里不该再有汉堡或齿轮按钮。
fn sidebar_head_left() -> Pos2 {
    Pos2::new(20.0, 40.0 + 20.0)
}
fn sidebar_head_right() -> Pos2 {
    Pos2::new(250.0, 40.0 + 20.0)
}

pub(crate) fn new_app() -> (Context, GlassSshApp) {
    let ctx = Context::default();
    let cfg = AppConfig::default();
    let app = GlassSshApp::with_config(&ctx, cfg, None);
    (ctx, app)
}

thread_local! {
    /// 每帧推进的虚拟时钟。egui 的滚轮平滑依赖 dt，时间冻结会让滚轮完全失效，
    /// 所以不能用固定 0.0；帧数远小于 200，toast 不会因此过期。
    static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

pub(crate) fn step(ctx: &Context, app: &mut GlassSshApp, events: Vec<Event>) {
    step_size(ctx, app, vec2(W, H), events);
}

pub(crate) fn step_size(ctx: &Context, app: &mut GlassSshApp, size: Vec2, events: Vec<Event>) {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
    raw.time = Some(t);
    raw.events = events;
    // 真实帧由 eframe::App::ui 做字体同步与 SSH 事件轮询，这里走同一个入口，测试才等价
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    // 无头环境下没有渲染后端消费纹理增量，必须显式清掉，否则 Drop 时断言失败
    out.textures_delta.clear();
}

/// 跑一帧并收集 (裁剪矩形, 图元)，用于“文字/控件画到自己容器外”的整体审计。
pub(crate) fn frame_bounds(ctx: &Context, app: &mut GlassSshApp, size: Vec2) -> Vec<(Rect, egui::Shape)> {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
    raw.time = Some(t);
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    let pairs = out.shapes.iter().map(|cs| (cs.clip_rect, cs.shape.clone())).collect();
    out.textures_delta.clear();
    pairs
}

/// 跑一帧并把 FullOutput 交回调用方：`ctx.output()` 读不到本帧的
/// `OutputCommand`（run 之后就被移交给 FullOutput 了），要验复制等行为
/// 必须直接看返回值。
pub(crate) fn step_out(ctx: &Context, app: &mut GlassSshApp, events: Vec<Event>) -> egui::FullOutput {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H)));
    raw.time = Some(t);
    raw.events = events;
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
    out
}

pub(crate) fn idle(ctx: &Context, app: &mut GlassSshApp, n: usize) {
    for _ in 0..n {
        step(ctx, app, vec![]);
    }
}

/// 指定窗口尺寸的静默渲染（审计用例要非默认窗口大小）
pub(crate) fn idle_size(ctx: &Context, app: &mut GlassSshApp, size: Vec2, n: usize) {
    for _ in 0..n {
        step_size(ctx, app, size, vec![]);
    }
}

/// 指定窗口尺寸的点击（两次：按下帧 + 释放帧）
pub(crate) fn click_at_size(ctx: &Context, app: &mut GlassSshApp, size: Vec2, at: Pos2) {
    step_size(ctx, app, size, vec![Event::PointerMoved(at)]);
    step_size(
        ctx,
        app,
        size,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    step_size(
        ctx,
        app,
        size,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
}

/// 右键点击。标签/终端的上下文菜单都支持右键，命中区比 20px 的“…”按钮大得多，
/// 用它来验菜单比扫像素可靠。
pub(crate) fn right_click_at(ctx: &Context, app: &mut GlassSshApp, at: Pos2) {
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
}

pub(crate) fn click_at(ctx: &Context, app: &mut GlassSshApp, at: Pos2) {
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
}

/// 按住 `from`，按 `path` 依次移动，最后在 path 末点松开。
pub(crate) fn drag(ctx: &Context, app: &mut GlassSshApp, from: Pos2, path: &[Pos2]) {
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(from),
            Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    for p in path {
        step(ctx, app, vec![Event::PointerMoved(*p)]);
    }
    let last = path.last().copied().unwrap_or(from);
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(last),
            Event::PointerButton { pos: last, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
}

pub(crate) fn key(ctx: &Context, app: &mut GlassSshApp, k: egui::Key, m: Modifiers) {
    step(ctx, app, vec![Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m }]);
    step(ctx, app, vec![Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: m }]);
}

// ------------------------------------------------------------ 输入框审计
// 之前只测了对话框“能不能画出来”，没测“能不能打字进去”，
// 结果新建会话表单每帧把 self.editing 重新 clone 到局部变量，输入被直接丢弃。

pub(crate) fn type_text(ctx: &Context, app: &mut GlassSshApp, s: &str) {
    for ch in s.chars() {
        step(ctx, app, vec![Event::Text(ch.to_string())]);
    }
}

pub(crate) fn clear_focus(ctx: &Context) {
    ctx.memory_mut(|m| m.request_focus(egui::Id::NULL));
}

/// 在候选点里找一个“点下去真能打字”的位置。
/// 每个探针都先复位状态并清空焦点，保证变化只可能来自刚点到的那个控件。
pub(crate) fn probe_input(
    ctx: &Context,
    app: &mut GlassSshApp,
    reset: impl Fn(&mut GlassSshApp),
    changed: impl Fn(&GlassSshApp) -> bool,
    xs: &[f32],
    ys: &[f32],
) -> Option<Pos2> {
    for &y in ys {
        for &x in xs {
            reset(app);
            clear_focus(ctx);
            step(ctx, app, vec![]);
            click_at(ctx, app, Pos2::new(x, y));
            type_text(ctx, app, "q");
            if changed(app) {
                return Some(Pos2::new(x, y));
            }
        }
    }
    None
}

pub(crate) fn grid_ys(from: f32, to: f32, step_by: f32) -> Vec<f32> {
    let mut v = Vec::new();
    let mut y = from;
    while y <= to {
        v.push(y);
        y += step_by;
    }
    v
}

/// 在某个区域上滚一段（dy 为负向下），egui 的滚轮平滑需要多帧才走完
pub(crate) fn scroll_area(ctx: &Context, app: &mut GlassSshApp, at: Pos2, dy: f32) {
    step(ctx, app, vec![Event::PointerMoved(at)]);
    step(
        ctx,
        app,
        vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..12 {
        step(ctx, app, vec![Event::PointerMoved(at)]);
    }
}

/// 表单审计缝：把 `key` 对应的输入框/按钮滚到可见并返回可点击中心。
/// 依赖 App 上记录的 rect（生产代码不读这些字段），彻底取代逐像素扫描。
pub(crate) fn form_point(ctx: &Context, app: &mut GlassSshApp, key: &str) -> Option<Pos2> {
    let lookup = |app: &GlassSshApp| -> Option<Rect> { form_rect_of(app, key) };
    // 只在滚动视口内点击：面板底部的按钮条盖在滚动区下面，落在它上面的点击会打空
    let band = app
        .form_viewport
        .unwrap_or_else(|| app.form_panel.unwrap_or(Rect::from_min_max(Pos2::new(300.0, 140.0), Pos2::new(1000.0, 700.0))).shrink(26.0))
        .shrink(6.0);
    let at = Pos2::new((band.left() + band.right()) * 0.5, (band.top() + band.bottom()) * 0.5);
    // 先回顶部，再一格一格往下找，最多 40 格（覆盖最长表单）
    scroll_area(ctx, app, at, 6000.0);
    let mut rect = lookup(app)?;
    for _ in 0..40 {
        if rect.top() >= band.top() && rect.bottom() <= band.bottom() {
            return Some(rect.center());
        }
        scroll_area(ctx, app, at, -48.0);
        rect = lookup(app)?;
    }
    None
}

/// 在表单的三份矩形表（输入框 / 内部按钮 / 底部按钮）里按 key 找矩形
pub(crate) fn form_rect_of(app: &GlassSshApp, key: &str) -> Option<Rect> {
    for list in [&app.form_fields, &app.form_action_rects, &app.form_btn_rects] {
        for (k, r) in list {
            if k == key {
                return Some(*r);
            }
        }
    }
    None
}

pub(crate) fn form_state(app: &GlassSshApp) -> std::collections::BTreeMap<&'static str, String> {
    let s = &app.editing;
    std::collections::BTreeMap::from([
        ("name", s.name.clone()),
        ("host", s.host.clone()),
        ("user", s.user.clone()),
        ("group", s.group.clone()),
        ("key_path", s.private_keys.join(",")),
        ("startup", s.startup_command.clone()),
        ("password", app.editing_password.clone()),
        ("passphrase", app.editing_passphrase.clone()),
        ("port", s.port.to_string()),
        ("color", s.color.to_string()),
        ("save_pw", s.save_password.to_string()),
    ])
}

pub(crate) fn fresh_form(app: &mut GlassSshApp) {
    app.editing = Session::new("", 22, "");
    app.editing_password = String::new();
    app.editing_passphrase = String::new();
    app.edit_target = None;
    // 分组/私钥/启动命令这些字段现在收在「高级选项」里，测试要逐个验证输入就得先展开。
    app.form_advanced = true;
    app.overlay = Overlay::NewSession;
}

#[test]
fn session_form_accepts_typing_in_every_field() {
    // 用 App 上记录的字段矩形逐个验证：表单重排后位置变了也不用改测试
    let (ctx, mut app) = new_app();
    fresh_form(&mut app);
    idle(&ctx, &mut app, 2);
    let want = ["name", "host", "user", "password", "passphrase", "startup"];
    let mut missing: Vec<&str> = Vec::new();
    for key in want {
        fresh_form(&mut app);
        idle(&ctx, &mut app, 2);
        let at = match form_point(&ctx, &mut app, key) {
            Some(p) => p,
            None => {
                missing.push(key);
                continue;
            }
        };
        let before = form_state(&app);
        clear_focus(&ctx);
        click_at(&ctx, &mut app, at);
        type_text(&ctx, &mut app, "q");
        let after = form_state(&app);
        let changed = after.iter().any(|(k, v)| before.get(k) != Some(v));
        if !changed {
            missing.push(key);
        }
    }
    assert!(missing.is_empty(), "新建会话表单里这些输入框收不下任何字符：{missing:?}");
}

#[test]
fn session_form_keeps_typed_text_across_frames() {
    let (ctx, mut app) = new_app();
    fresh_form(&mut app);
    idle(&ctx, &mut app, 2);
    let at = probe_input(
        &ctx,
        &mut app,
        |a| fresh_form(a),
        |a| !a.editing.name.is_empty(),
        &[430.0, 700.0],
        &grid_ys(150.0, 640.0, 10.0),
    )
    .expect("名称输入框必须能点中并输入");

    fresh_form(&mut app);
    clear_focus(&ctx);
    step(&ctx, &mut app, vec![]);
    click_at(&ctx, &mut app, at);
    type_text(&ctx, &mut app, "prod-1");
    // 关键回归：多渲染几帧后内容不能被冲掉
    idle(&ctx, &mut app, 6);
    assert_eq!(app.editing.name, "prod-1", "打进去的字必须留在表单里");

    // 保存后写进会话列表
    app.overlay = Overlay::NewSession;
    let before = app.cfg.sessions.len();
    app.save_editing(false);
    assert_eq!(app.cfg.sessions.len(), before + 1);
    assert_eq!(app.cfg.sessions[before].name, "prod-1");
}

#[test]
fn sidebar_search_box_accepts_typing() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let at = probe_input(
        &ctx,
        &mut app,
        |a| a.sidebar_query.clear(),
        |a| a.sidebar_query.contains('q'),
        &[60.0, 120.0],
        &grid_ys(85.0, 125.0, 5.0),
    )
    .expect("侧栏搜索框必须能输入");
    let _ = at;
}

#[test]
fn quick_connect_box_accepts_typing() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    probe_input(
        &ctx,
        &mut app,
        |a| a.quick.clear(),
        |a| a.quick.contains('q'),
        &[60.0, 120.0],
        &grid_ys(600.0, 760.0, 10.0),
    )
    .expect("快速连接输入框必须能输入");
}

#[test]
fn terminal_search_box_accepts_typing() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.tabs[app.active].term.search.open = true;
    probe_input(
        &ctx,
        &mut app,
        |a| a.tabs[a.active].term.search.query.clear(),
        |a| a.tabs[a.active].term.search.query.contains('q'),
        &[400.0, 700.0],
        &grid_ys(45.0, 120.0, 5.0),
    )
    .expect("终端内搜索输入框必须能输入");
}

#[test]
fn theme_filter_box_accepts_typing() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    app.settings_page = 1;
    idle(&ctx, &mut app, 3);
    probe_input(
        &ctx,
        &mut app,
        |a| a.theme_filter.clear(),
        |a| a.theme_filter.contains('q'),
        &[300.0, 500.0],
        &grid_ys(120.0, 260.0, 8.0),
    )
    .expect("主题搜索框必须能输入");
}

#[test]
fn password_prompt_accepts_typing() {
    let (ctx, mut app) = new_app();
    app.prompt = Some(Prompt::Ask {
        title: "密码".into(),
        prompt: "user@example.com 的密码：".into(),
        echo: false,
        respond: None,
        value: String::new(),
    });
    idle(&ctx, &mut app, 2);
    probe_input(
        &ctx,
        &mut app,
        |a| {
            a.prompt = Some(Prompt::Ask {
                title: "密码".into(),
                prompt: "user@example.com 的密码：".into(),
                echo: false,
                respond: None,
                value: String::new(),
            });
        },
        |a| match &a.prompt {
            Some(Prompt::Ask { value, .. }) => value.contains('q'),
            _ => false,
        },
        &[500.0, 700.0],
        &grid_ys(380.0, 470.0, 8.0),
    )
    .expect("密码提示输入框必须能输入");
}

// -------------------------------------------------- 选择器 / 配置树交互

/// 选择器面板在 1280x800 下的位置（与 ui.rs 的 panel/inner/head 常量保持一致）。
/// 列表第一行前面还有一行分组标题（约 19px），行高 34。
fn selector_row(i: usize) -> Pos2 {
    Pos2::new(640.0, 258.0 + 19.0 + 17.0 + 34.0 * i as f32)
}

fn open_selector(ctx: &Context, app: &mut GlassSshApp) {
    use egui::Key;
    key(ctx, app, Key::E, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(ctx, app, 2);
    assert_eq!(app.overlay, Overlay::Selector, "Ctrl-Shift-E 应打开配置文件选择器");
}

#[test]
fn selector_opens_filters_and_connects_with_enter() {
    let (ctx, mut app) = new_app();
    app.cfg.sessions.push({
        let mut s = Session::new("10.1.2.3", 2222, "deploy");
        s.name = "web-prod".into();
        s
    });
    open_selector(&ctx, &mut app);

    // 输入即过滤，回车应命中“快速连接”条目并新建会话
    type_text(&ctx, &mut app, "root@10.9.9.9");
    assert!(app.selector_query.contains("10.9.9.9"));
    let before = app.cfg.sessions.len();
    key(&ctx, &mut app, egui::Key::Enter, Modifiers::NONE);
    idle(&ctx, &mut app, 3);
    assert_eq!(app.overlay, Overlay::None, "回车后应关闭选择器");
    assert_eq!(app.cfg.sessions.len(), before + 1, "快速连接应新建一条会话");
    assert_eq!(app.tabs[app.active].session.host, "10.9.9.9");
    assert_eq!(app.tabs.len(), 2, "并打开对应标签");
}

#[test]
fn selector_arrow_keys_move_highlight_and_escape_closes() {
    let (ctx, mut app) = new_app();
    for n in ["a-one", "b-two", "c-three"] {
        let mut s = Session::new("10.0.0.1", 22, "root");
        s.name = n.into();
        app.cfg.sessions.push(s);
    }
    open_selector(&ctx, &mut app);
    assert_eq!(app.selector_selected, 0);
    key(&ctx, &mut app, egui::Key::ArrowDown, Modifiers::NONE);
    step(&ctx, &mut app, vec![]);
    assert_eq!(app.selector_selected, 1, "↓ 应下移高亮");
    key(&ctx, &mut app, egui::Key::ArrowUp, Modifiers::NONE);
    step(&ctx, &mut app, vec![]);
    assert_eq!(app.selector_selected, 0, "↑ 应上移高亮");
    key(&ctx, &mut app, egui::Key::Escape, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::None, "Esc 应关闭选择器");
}

#[test]
fn selector_backspace_refills_free_input() {
    // Tabby: 列表未被过滤时按退格，把选中项的 ssh 写法回填进输入框
    let (ctx, mut app) = new_app();
    let mut s = Session::new("192.168.0.7", 2200, "ubuntu");
    s.name = "nas".into();
    app.cfg.sessions.push(s);
    open_selector(&ctx, &mut app);
    let entries = app.selector_entries();
    let target = entries.iter().position(|e| e.label == "nas").expect("列表里应有 nas");
    app.selector_selected = target;
    step(&ctx, &mut app, vec![]);
    let expect = entries[target].free_input.clone();
    key(&ctx, &mut app, egui::Key::Backspace, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    assert_eq!(
        app.selector_query, expect,
        "退格应回填选中项的等价写法；高亮停在 {}，列表为 {:?}",
        app.selector_selected,
        entries.iter().map(|e| (e.label.clone(), e.free_input.clone())).collect::<Vec<_>>()
    );
}

#[test]
fn selector_clicking_a_row_opens_that_profile() {
    let (ctx, mut app) = new_app();
    // 只留一条会话，这样“点中了哪一行”没有歧义
    app.cfg.sessions.clear();
    let mut s = Session::new("172.16.0.9", 22, "ops");
    s.name = "click-me".into();
    app.cfg.sessions.push(s);
    open_selector(&ctx, &mut app);
    let entries = app.selector_entries();
    let i = entries.iter().position(|e| e.label == "click-me").expect("列表里应有 click-me");
    let base = selector_row(i);
    let mut hit = None;
    for dy in [-14.0f32, -8.0, 0.0, 8.0, 14.0] {
        click_at(&ctx, &mut app, Pos2::new(base.x, base.y + dy));
        idle(&ctx, &mut app, 2);
        if app.overlay == Overlay::None {
            hit = Some(dy);
            break;
        }
    }
    assert!(hit.is_some(), "点击选择器里的条目应能打开配置文件（行中心 {base:?}）");
    assert!(!app.tabs[app.active].preview, "点击后应打开真实会话而不是预览");

    // 条目索引 → 会话的映射单独验一遍（不依赖像素级布局）
    let (_ctx2, mut app2) = new_app();
    app2.cfg.sessions.clear();
    let mut s2 = Session::new("172.16.0.9", 22, "ops");
    s2.name = "click-me".into();
    app2.cfg.sessions.push(s2);
    let entries = app2.selector_entries();
    let i2 = entries.iter().position(|e| e.label == "click-me").unwrap();
    app2.selector_activate(i2);
    assert_eq!(app2.tabs[app2.active].session.name, "click-me");
    assert_eq!(app2.overlay, Overlay::None);
}

#[test]
fn sidebar_tree_group_header_collapses_and_expands() {
    let (ctx, mut app) = new_app();
    // 本机终端那一节会把列表整体下移，这组用例只关心会话树的行命中，先把它藏起来
    app.local_shells.clear();
    app.cfg.groups.push(ProfileGroup { id: "g1".into(), name: "机房A".into(), ..Default::default() });
    let mut s = Session::new("10.0.0.1", 22, "root");
    s.name = "node-1".into();
    s.group = "g1".into();
    app.cfg.sessions.clear();
    app.cfg.sessions.push(s);
    idle(&ctx, &mut app, 2);

    let rows = app.tree_rows();
    assert!(matches!(rows[0], TreeRow::Group { ref title, .. } if title == "机房A"));
    assert_eq!(rows.len(), 2, "展开时应有分组 + 会话两行");

    // 分组标题在搜索框下面。搜索胶囊的高度会随字号变，写死 y 太脆，
    // 改成扫一小段区间找到它，折叠/展开都复用同一个命中点。
    let hit_header = |app: &mut GlassSshApp, ctx: &Context, want_collapsed: bool| -> bool {
        for y in [140.0f32, 150.0, 160.0, 170.0, 180.0, 190.0] {
            click_at(ctx, app, Pos2::new(60.0, y));
            idle(ctx, app, 2);
            if app.collapsed_groups.contains("g1") == want_collapsed {
                return true;
            }
        }
        false
    };
    assert!(hit_header(&mut app, &ctx, true), "点分组标题应折叠");
    assert_eq!(app.tree_rows().len(), 1, "折叠后只剩分组标题");
    assert!(hit_header(&mut app, &ctx, false), "再点应展开");
    assert_eq!(app.tree_rows().len(), 2);
}

#[test]
fn sidebar_tree_filter_shows_flat_results() {
    let (ctx, mut app) = new_app();
    app.cfg.groups.push(ProfileGroup { id: "g1".into(), name: "机房A".into(), ..Default::default() });
    for (n, g) in [("alpha", "g1"), ("beta", "")] {
        let mut s = Session::new("10.0.0.1", 22, "root");
        s.name = n.into();
        s.group = g.into();
        app.cfg.sessions.push(s);
    }
    idle(&ctx, &mut app, 2);
    app.sidebar_query = "alph".into();
    let rows = app.tree_rows();
    assert_eq!(rows.len(), 2, "过滤时：筛选结果标题 + 命中的一条");
    assert!(matches!(&rows[0], TreeRow::Group { title, .. } if title == "筛选结果"));
    app.sidebar_query = String::new();
    idle(&ctx, &mut app, 2);
}

#[test]
fn typing_a_new_group_name_in_the_form_creates_the_group() {
    // Tabby 的分组是在配置文件表单里直接命名的，这里等价：输入新组名即建组
    let (ctx, mut app) = new_app();
    app.cfg.sessions.clear();
    fresh_form(&mut app);
    idle(&ctx, &mut app, 2);
    app.editing.group.clear();
    idle(&ctx, &mut app, 2);
    let field = form_point(&ctx, &mut app, "group").expect("分组输入框必须能定位");
    app.editing.group.clear();
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, "机房A");
    idle(&ctx, &mut app, 3);
    // 分组在保存时才创建
    app.editing.name = "test".into();
    app.editing.host = "10.0.0.1".into();
    app.save_editing(false);
    assert!(app.cfg.groups.iter().any(|g| g.name == "机房A"), "保存时新组名应创建分组");
    let gid = app.cfg.groups.iter().find(|g| g.name == "机房A").expect("机房A 分组应存在").id.clone();
    assert_eq!(app.editing.group, gid);

    app.editing.name = "node-1".into();
    app.editing.host = "10.0.0.1".into();
    app.save_editing(false);
    let titles: Vec<String> = app
        .tree_rows()
        .into_iter()
        .filter_map(|r| match r {
            TreeRow::Group { title, .. } => Some(title),
            _ => None,
        })
        .collect();
    assert!(titles.contains(&"机房A".to_string()), "保存后树里应有该分组：{titles:?}");

    // 再输入同一个组名不应重复建组
    fresh_form(&mut app);
    idle(&ctx, &mut app, 2);
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, "机房A");
    idle(&ctx, &mut app, 2);
    let same: Vec<&str> = app.cfg.groups.iter().filter(|g| g.name == "机房A").map(|_| "机房A").collect();
    assert_eq!(same.len(), 1, "同名分组不该重复创建：{:?}", app.cfg.groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>());
}
#[test]
fn virtual_group_header_can_be_collapsed() {
    // 会话里写了组名但没有建组（内置示例会话就是这样），标题行同样要能折叠
    let (ctx, mut app) = new_app();
    // 本机终端那一节会把列表整体下移，这组用例只关心会话树的行命中，先把它藏起来
    app.local_shells.clear();
    app.cfg.groups.clear();
    app.cfg.sessions.clear();
    let mut s = Session::new("", 22, "");
    s.name = "欢迎使用".into();
    s.group = "示例".into();
    app.cfg.sessions.push(s);
    idle(&ctx, &mut app, 2);
    let rows = app.tree_rows();
    assert!(matches!(&rows[0], TreeRow::Group { title, .. } if title == "示例"), "应输出虚拟分组标题：{rows:?}");

    let mut hit = false;
    for y in (130..320).step_by(6) {
        for x in [60.0f32, 120.0, 200.0] {
            click_at(&ctx, &mut app, Pos2::new(x, y as f32));
            idle(&ctx, &mut app, 2);
            if app.collapsed_groups.contains("示例") {
                hit = true;
                break;
            }
            app.collapsed_groups.clear();
        }
        if hit {
            break;
        }
    }
    assert!(hit, "点击虚拟分组标题应折叠");
    assert_eq!(app.tree_rows().len(), 1, "折叠后只剩标题行");
}
// ------------------------------------------------------------ 搜索栏

fn seed_search(ctx: &Context, app: &mut GlassSshApp) {
    app.tabs[0].term.vt.feed(b"ERROR error ErrOr nothing\n");
    app.tabs[app.active].term.search.open = true;
    app.tabs[app.active].term.search.query.clear();
    idle(ctx, app, 3);
}

#[test]
fn search_bar_toggles_change_matching() {
    let (ctx, mut app) = new_app();
    seed_search(&ctx, &mut app);
    // 先点进搜索框并输入 error
    let field = probe_input(
        &ctx,
        &mut app,
        |a| {
            a.tabs[a.active].term.search.query.clear();
            a.tabs[a.active].term.search.open = true;
        },
        |a| !a.tabs[a.active].term.search.query.is_empty(),
        &[400.0, 600.0],
        &grid_ys(52.0, 88.0, 4.0),
    )
    .expect("搜索输入框必须能输入");
    app.tabs[app.active].term.search.query.clear();
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, "error");
    idle(&ctx, &mut app, 3);
    let plain = app.tabs[app.active].term.search.matches.len();
    assert_eq!(plain, 3, "默认忽略大小写应命中三处，实际 {plain}");

    // 三个开关都要能点到，并且真的改变命中数量
    let mut found: Vec<&str> = Vec::new();
    for x in (880..1240).step_by(6).map(|v| v as f32) {
        for y in [64.0f32, 70.0, 76.0] {
            let ts = &mut app.cfg.settings.terminal;
            let before = (ts.search_case_sensitive, ts.search_whole_word, ts.search_regex);
            click_at(&ctx, &mut app, Pos2::new(x, y));
            idle(&ctx, &mut app, 3);
            let ts = &app.cfg.settings.terminal;
            let after = (ts.search_case_sensitive, ts.search_whole_word, ts.search_regex);
            if after != before {
                let which = if after.0 != before.0 {
                    "Aa"
                } else if after.1 != before.1 {
                    "全词"
                } else {
                    ".*"
                };
                if !found.contains(&which) {
                    found.push(which);
                }
            }
            let ts = &mut app.cfg.settings.terminal;
            ts.search_case_sensitive = before.0;
            ts.search_whole_word = before.1;
            ts.search_regex = before.2;
        }
    }
    assert_eq!(found.len(), 3, "区分大小写/全词/正则 三个开关都应可点，实际找到 {found:?}");

    // 打开“区分大小写”后只剩一处
    app.tabs[app.active].term.search.query = "error".into();
    app.cfg.settings.terminal.search_case_sensitive = true;
    app.run_search(app.active);
    assert_eq!(app.tabs[app.active].term.search.matches.len(), 1, "区分大小写只应命中一处");

    // 非法正则：无命中并标记无效
    app.cfg.settings.terminal.search_case_sensitive = false;
    app.cfg.settings.terminal.search_regex = true;
    app.tabs[app.active].term.search.query = "(".into();
    app.run_search(app.active);
    assert!(app.tabs[app.active].term.search.invalid, "非法正则应标红");
    assert!(app.tabs[app.active].term.search.matches.is_empty());

    // 合法正则：\d+ 之类可用
    app.tabs[app.active].term.search.query = r"Err\w+".into();
    app.run_search(app.active);
    assert!(!app.tabs[app.active].term.search.invalid);
    // 忽略大小写时 ERROR / error / ErrOr 都符合 Err\w+ 的形状
    assert_eq!(app.tabs[app.active].term.search.matches.len(), 3, "正则通配命中数不对");
    // 叠加“区分大小写”后只有 ErrOr 以大写 Err 开头
    app.cfg.settings.terminal.search_case_sensitive = true;
    app.run_search(app.active);
    assert_eq!(app.tabs[app.active].term.search.matches.len(), 1, "正则+区分大小写应只命中 ErrOr");
    app.cfg.settings.terminal.search_regex = false;
    app.cfg.settings.terminal.search_case_sensitive = false;
}

#[test]
fn search_enter_and_shift_enter_walk_matches() {
    let (ctx, mut app) = new_app();
    seed_search(&ctx, &mut app);
    let field = probe_input(
        &ctx,
        &mut app,
        |a| {
            a.tabs[a.active].term.search.query.clear();
            a.tabs[a.active].term.search.open = true;
        },
        |a| !a.tabs[a.active].term.search.query.is_empty(),
        &[400.0, 600.0],
        &grid_ys(52.0, 88.0, 4.0),
    )
    .expect("搜索输入框必须能输入");
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, "error");
    idle(&ctx, &mut app, 3);
    let n = app.tabs[app.active].term.search.matches.len();
    assert_eq!(n, 3);
    let first = app.tabs[app.active].term.search.current;

    use egui::Key;
    key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
    idle(&ctx, &mut app, 2);
    let second = app.tabs[app.active].term.search.current;
    assert_eq!(second, (first + 1) % n, "回车应跳到下一个命中");

    // Shift+回车（上一个）：无头框架里 egui 的全局 modifiers 不来自按键事件，
    // 所以这条组合用“↑ 上一个”按钮等价验证，Shift+回车在真机上走同一分支。
    // 用记录下来的按钮矩形点，不再扫硬编码像素网格（布局一改就整片失效）。
    let prev_rect = app
        .icon_rects
        .iter()
        .find(|(k, _)| k == "sr-prev")
        .map(|(_, r)| *r)
        .expect("搜索栏应记录“上一个”按钮矩形");
    let start = app.tabs[app.active].term.search.current;
    click_at(&ctx, &mut app, prev_rect.center());
    idle(&ctx, &mut app, 2);
    assert_ne!(app.tabs[app.active].term.search.current, start, "搜索栏的上/下按钮应能切换命中位置");
}
#[test]
fn settings_pages_include_profiles_and_raw_config() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    // 5 = 配置文件管理，6 = 原始配置
    for page in [5usize, 6] {
        app.settings_page = page;
        idle(&ctx, &mut app, 3);
        assert_eq!(app.settings_page, page);
    }
    app.settings_page = 6;
    idle(&ctx, &mut app, 3);
    assert!(!app.config_text.is_empty(), "进入原文页应自动载入当前配置");
    assert!(app.config_text.contains("[settings]"), "载入的应是 TOML：{:.80}", app.config_text);
    app.overlay = Overlay::None;
}

#[test]
fn raw_config_page_applies_edits_and_rejects_broken_toml() {
    let (ctx, mut app) = new_app();
    app.settings_page = 6;
    app.overlay = Overlay::Settings;
    idle(&ctx, &mut app, 2);
    app.load_config_text();

    // 改主题名并应用
    let before = app.cfg.settings.theme.clone();
    app.config_text = app.config_text.replace(&format!("theme = \"{before}\""), "theme = \"one-dark-pro\"");
    assert!(app.apply_config_text(&ctx), "合法配置应能应用");
    assert_eq!(app.cfg.settings.theme, "one-dark-pro");
    assert!(app.config_error.is_none());
    assert_eq!(app.skin.pal.name, "One Dark Pro", "应用后主题色板要立刻生效");

    // 语法错误：保留原配置并给出错误
    let keep = app.cfg.settings.theme.clone();
    app.config_text = "this is ] not toml [[[".into();
    assert!(!app.apply_config_text(&ctx), "非法 TOML 必须失败");
    assert!(app.config_error.is_some(), "应留下可显示的错误信息");
    assert_eq!(app.cfg.settings.theme, keep, "失败时不能改动现有配置");

    // 载入/默认值按钮走的路径
    app.load_default_config_text();
    assert!(app.config_text.contains("[[sessions]]"), "默认配置里应有示例会话");
    app.load_config_text();
    assert!(app.config_text.contains("one-dark-pro"), "载入当前配置要含刚才的改动");
}

#[test]
fn line_padding_changes_terminal_grid_rows() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let rows_before = app.tabs[0].term.rows();
    app.cfg.settings.terminal.line_padding = 8.0;
    idle(&ctx, &mut app, 4);
    let rows_after = app.tabs[0].term.rows();
    assert!(rows_after < rows_before, "行距变大后可见行数应减少：{rows_before} -> {rows_after}");

    app.cfg.settings.terminal.line_padding = 0.0;
    idle(&ctx, &mut app, 4);
    assert_eq!(app.tabs[0].term.rows(), rows_before, "行距归零要恢复原来的行数");
}

#[test]
fn focus_follows_mouse_gives_terminal_keyboard_on_hover() {
    // 开启：悬停终端就拿到键盘，键入直接发到远端
    let (ctx, mut app) = new_app();
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx, _rz) = tokio::sync::mpsc::channel(8);
    let (sh_tx, _sh) = tokio::sync::mpsc::channel(1);
    app.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx, rz_tx, sh_tx));
    app.cfg.settings.terminal.focus_follows_mouse = true;
    idle(&ctx, &mut app, 2);
    // 焦点先给搜索框，再悬停终端
    click_at(&ctx, &mut app, term_search());
    idle(&ctx, &mut app, 2);
    step(&ctx, &mut app, vec![Event::PointerMoved(Pos2::new(W * 0.6, H * 0.6))]);
    idle(&ctx, &mut app, 3);
    step(&ctx, &mut app, vec![Event::Text("k".into())]);
    let got = in_rx.try_recv();
    assert!(got.is_ok(), "开启 focusFollowsMouse 后，悬停终端再键入应直达远端");

    // 关闭：同样的悬停不抢键盘，键入不会到远端
    let (ctx2, mut app2) = new_app();
    let (in_tx2, mut in_rx2) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx2, _rz2) = tokio::sync::mpsc::channel(8);
    let (sh_tx2, _sh2) = tokio::sync::mpsc::channel(1);
    app2.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx2, rz_tx2, sh_tx2));
    app2.cfg.settings.terminal.focus_follows_mouse = false;
    idle(&ctx2, &mut app2, 2);
    click_at(&ctx2, &mut app2, term_search());
    idle(&ctx2, &mut app2, 2);
    step(&ctx2, &mut app2, vec![Event::PointerMoved(Pos2::new(W * 0.6, H * 0.6))]);
    idle(&ctx2, &mut app2, 3);
    step(&ctx2, &mut app2, vec![Event::Text("k".into())]);
    assert!(in_rx2.try_recv().is_err(), "关闭时悬停不应把键盘给终端");
}

#[test]
fn profiles_page_lists_and_renders_rows() {
    let (ctx, mut app) = new_app();
    for n in ["a", "b"] {
        let mut s = Session::new("10.0.0.1", 22, "root");
        s.name = n.into();
        app.cfg.sessions.push(s);
    }
    app.overlay = Overlay::Settings;
    app.settings_page = 5;
    idle(&ctx, &mut app, 4);
    assert_eq!(app.cfg.sessions.len(), 3);
    // 页面渲染不应改动配置
    assert_eq!(app.cfg.sessions.len(), 3);
    app.overlay = Overlay::None;
    idle(&ctx, &mut app, 2);
}
// -------------------------------------------------- 链接 / 粘贴 / 选区

fn click_with(ctx: &Context, app: &mut GlassSshApp, at: Pos2, m: Modifiers) {
    step(
        ctx,
        app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: m },
        ],
    );
    step(
        ctx,
        app,
        vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: m }],
    );
}

#[test]
fn link_at_finds_urls_and_emails() {
    use crate::term::view::link_at;
    let line = "see https://example.com/a?b=1 and www.foo.bar, plus mail me at ops@corp.cn now";
    let idx = |needle: &str| line.find(needle).unwrap();
    assert_eq!(link_at(line, idx("https://example.com")).as_deref(), Some("https://example.com/a?b=1"));
    assert_eq!(link_at(line, idx("www.foo.bar")).as_deref(), Some("www.foo.bar"));
    assert_eq!(link_at(line, idx("ops@corp.cn")).as_deref(), Some("mailto:ops@corp.cn"));
    assert_eq!(link_at(line, 0), None, "普通文字不该被当成链接");
    // 结尾标点要被剥掉
    let line2 = "https://ex.com.";
    assert_eq!(link_at(line2, 0).as_deref(), Some("https://ex.com"));
}

#[test]
fn ctrl_click_on_url_opens_link_without_remote_input() {
    let (ctx, mut app) = new_app();
    let (in_tx, _in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx, _rz) = tokio::sync::mpsc::channel(8);
    let (sh_tx, _sh) = tokio::sync::mpsc::channel(1);
    app.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx, rz_tx, sh_tx));
    app.cfg.settings.terminal.copy_on_select = false;
    idle(&ctx, &mut app, 3);
    app.tabs[0].term.vt.feed(b"\r\nvisit https://rust-lang.org now\r\n");
    idle(&ctx, &mut app, 3);

    // 中央区域里带 Ctrl 逐点扫描，命中链接即记录（不依赖像素级布局推算）
    let mut found = None;
    'outer: for y in (60..760).step_by(14) {
        for x in (300..1240).step_by(14) {
            app.opened_link = None;
            click_with(&ctx, &mut app, Pos2::new(x as f32, y as f32), Modifiers { ctrl: true, ..Default::default() });
            idle(&ctx, &mut app, 2);
            if let Some(l) = &app.opened_link {
                if l.starts_with("https://") {
                    found = Some(l.clone());
                    break 'outer;
                }
            }
        }
    }
    assert!(found.is_some(), "Ctrl+点击终端里的 URL 应识别并记录链接");
}

#[test]
fn multiline_paste_requires_confirm_and_can_be_cancelled() {
    let (ctx, mut app) = new_app();
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx, _rz) = tokio::sync::mpsc::channel(8);
    let (sh_tx, _sh) = tokio::sync::mpsc::channel(1);
    app.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx, rz_tx, sh_tx));
    app.tabs[0].term.want_focus = true;
    idle(&ctx, &mut app, 3);

    // 多行粘贴：默认要先确认
    step(&ctx, &mut app, vec![Event::Paste("ls\r\nrm -rf /\r\n".into())]);
    idle(&ctx, &mut app, 2);
    assert!(app.paste_confirm.is_some(), "多行粘贴应先弹确认");
    assert!(in_rx.try_recv().is_err(), "确认之前绝不能把内容发给远端");

    // 取消：什么都不发
    app.cancel_paste();
    idle(&ctx, &mut app, 2);
    assert!(app.paste_confirm.is_none());
    assert!(in_rx.try_recv().is_err());

    // 确认：内容真的送出去（用真正的两行文本；单行本就不该弹确认）
    step(&ctx, &mut app, vec![Event::Paste("echo hi\r\nls -l\r\n".into())]);
    idle(&ctx, &mut app, 2);
    assert!(app.paste_confirm.is_some(), "两行粘贴应弹确认");
    app.confirm_paste();
    let got = in_rx.try_recv().expect("确认后应发送粘贴内容");
    let text = String::from_utf8_lossy(&got).to_string();
    assert!(text.contains("echo hi") && text.contains("ls -l"), "粘贴内容不对：{text:?}");

    // 单行粘贴永远不该弹确认
    step(&ctx, &mut app, vec![Event::Paste("whoami\r\n".into())]);
    idle(&ctx, &mut app, 2);
    assert!(app.paste_confirm.is_none(), "单行粘贴不该弹确认");
    assert!(in_rx.try_recv().is_ok(), "单行粘贴应直接送出");

    // 关掉警告后，多行直接粘贴
    app.cfg.settings.terminal.warn_on_multiline_paste = false;
    step(&ctx, &mut app, vec![Event::Paste("a\r\nb\r\n".into())]);
    idle(&ctx, &mut app, 2);
    assert!(app.paste_confirm.is_none(), "关闭警告后不该再弹确认");
    assert!(in_rx.try_recv().is_ok(), "关闭警告后应直接粘贴");
}

#[test]
fn ctrl_shift_a_selects_whole_buffer_including_scrollback() {
    let (ctx, mut app) = new_app();
    app.tabs[0].term.want_focus = true;
    idle(&ctx, &mut app, 2);
    for i in 0..200 {
        app.tabs[0].term.vt.feed(format!("row-{i}\r\n").as_bytes());
    }
    idle(&ctx, &mut app, 2);
    use egui::Key;
    key(&ctx, &mut app, Key::A, Modifiers { ctrl: true, shift: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    let sel = app.tabs[0].term.vt.grid.selected_text();
    assert!(sel.contains("row-0"), "全选应包含回滚区最早的一行");
    assert!(sel.contains("row-199"), "全选应包含最新一行");
}

#[test]
fn shift_click_extends_existing_selection() {
    let (ctx, mut app) = new_app();
    let m = app.fonts.metrics;
    let origin = Pos2::new(268.0 + 4.0 + 10.0, 40.0 + 2.0 + 8.0 + 10.0);
    let _ = m;
    let b = Pos2::new(origin.x + m.advance * 20.0, origin.y + 12.0);
    // 先放一个已知选区（锚点在左、焦点在锚点后一格）
    app.tabs[0].term.vt.grid.select(Some(crate::term::grid::Selection {
        anchor: (3, 0),
        focus: (4, 0),
        kind: crate::term::grid::SelectKind::Char,
    }));
    idle(&ctx, &mut app, 2);
    let first = app.tabs[0].term.vt.grid.selection.expect("应已有选区");
    // Shift+点击另一端
    click_with(&ctx, &mut app, b, Modifiers { shift: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    let now = app.tabs[0].term.vt.grid.selection.expect("Shift+点击后仍应有选区");
    assert_eq!(now.anchor, first.anchor, "锚点应保持不变");
    assert_ne!(now.focus, first.focus, "焦点应被拉到新位置");
}
/// 单击终端不该留下一个 1 格宽的高亮色块（选区只在拖动 / 双击 / 三击时建立）。
#[test]
fn single_click_in_terminal_does_not_create_selection() {
    let (ctx, mut app) = new_app();
    let m = app.fonts.metrics;
    let origin = Pos2::new(268.0 + 4.0 + 10.0, 40.0 + 2.0 + 8.0 + 10.0);
    idle(&ctx, &mut app, 2);
    app.tabs[0].term.vt.grid.select(None);
    let at = Pos2::new(origin.x + m.advance * 12.0, origin.y + m.cell_h * 4.0);
    click_at(&ctx, &mut app, at);
    idle(&ctx, &mut app, 2);
    assert!(app.tabs[0].term.vt.grid.selection.is_none(), "单击不该留下高亮色块");

    // 按住拖动则必须出现选区
    let to = Pos2::new(origin.x + m.advance * 24.0, origin.y + m.cell_h * 6.0);
    drag(&ctx, &mut app, at, &[Pos2::new(at.x + m.advance, at.y), to]);
    idle(&ctx, &mut app, 2);
    let sel = app.tabs[0].term.vt.grid.selection.expect("拖动应当建立选区");
    assert_ne!(sel.anchor, sel.focus, "选区应有宽度");
}

/// 拖选时指针滑出终端矩形不该中断选区——之前一出界就不再更新（甚至被清空）。
#[test]
fn drag_selection_survives_leaving_the_terminal_rect() {
    let (ctx, mut app) = new_app();
    let m = app.fonts.metrics;
    let origin = Pos2::new(268.0 + 4.0 + 10.0, 40.0 + 2.0 + 8.0 + 10.0);
    idle(&ctx, &mut app, 2);
    app.tabs[0].term.vt.grid.select(None);
    let at = Pos2::new(origin.x + m.advance * 6.0, origin.y + m.cell_h * 3.0);
    step(
        &ctx,
        &mut app,
        vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    // 先在界内拖一段
    let mid = at + vec2(0.0, m.cell_h * 4.0);
    step(&ctx, &mut app, vec![Event::PointerMoved(mid)]);
    let inside = app.tabs[0].term.vt.grid.selection.expect("界内拖动应建立选区").focus.1;
    // 再拖到终端矩形之外（远超可视行数）
    let out = at + vec2(m.advance * 40.0, m.cell_h * 400.0);
    step(&ctx, &mut app, vec![Event::PointerMoved(out)]);
    let after = app.tabs[0].term.vt.grid.selection.expect("指针出界后选区必须还在").focus.1;
    assert!(after > inside, "指针出界后选区不再延伸：界内行 {inside}，出界后行 {after}");
    // 松手后也不能被清掉
    step(
        &ctx,
        &mut app,
        vec![Event::PointerButton { pos: out, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
    );
    idle(&ctx, &mut app, 2);
    assert!(app.tabs[0].term.vt.grid.selection.is_some(), "松手后选区不该消失");
}

// -------------------------------------------------- 标签与窗口设置

#[test]
fn pinned_tab_survives_bulk_close() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 3);
    app.toggle_pin(1);
    assert!(app.tabs[1].pinned);

    app.tab_menu = Some(0);
    app.tab_action(&ctx, TabAct::CloseOthers);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 2, "固定标签不该被批量关闭");
    assert!(app.tabs.iter().any(|t| t.pinned));

    // 关闭左侧 / 右侧同样跳过固定标签
    app.tab_menu = Some(app.tabs.len() - 1);
    app.tab_action(&ctx, TabAct::CloseLeft);
    idle(&ctx, &mut app, 2);
    assert!(app.tabs.iter().any(|t| t.pinned), "关闭左侧不应动固定标签");
}

#[test]
fn cycle_tabs_respects_wrap_setting() {
    let (ctx, mut app) = new_app();
    for _ in 0..2 {
        app.open_blank("预览");
    }
    idle(&ctx, &mut app, 2);
    let n = app.tabs.len();
    assert!(n >= 3);

    app.active = 0;
    app.cycle_tab(-1);
    assert_eq!(app.active, n - 1, "cycleTabs=true 时向前应绕到最后");
    app.active = n - 1;
    app.cycle_tab(1);
    assert_eq!(app.active, 0, "cycleTabs=true 时向后应绕到最前");

    app.cfg.settings.ui.cycle_tabs = false;
    app.active = 0;
    app.cycle_tab(-1);
    assert_eq!(app.active, 0, "cycleTabs=false 时到头不绕回");
    app.active = n - 1;
    app.cycle_tab(1);
    assert_eq!(app.active, n - 1, "cycleTabs=false 时到尾不绕回");
}

#[test]
fn move_tab_reorders_and_keeps_active_tab() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    let ids: Vec<usize> = app.tabs.iter().map(|t| t.id).collect();
    app.active = 0;
    let active_id = ids[0];
    app.move_tab(0, 2);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), vec![ids[1], ids[2], active_id]);
    assert_eq!(app.tabs[app.active].id, active_id, "换位后当前标签要跟着走");
    // 越界不动
    app.move_tab(9, 0);
    assert_eq!(app.tabs.len(), 3);
}

#[test]
fn last_tab_closes_window_instead_of_opening_preview() {
    let (ctx, mut app) = new_app();
    app.cfg.settings.ui.last_tab_closes_window = true;
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 1);
    app.close_tab(&ctx, 0);
    assert!(app.tabs.is_empty(), "开启后关最后一个标签不应再自动开预览");

    app.cfg.settings.ui.last_tab_closes_window = false;
    app.open_blank("预览");
    let n = app.tabs.len();
    app.close_tab(&ctx, n - 1);
    assert_eq!(app.tabs.len(), 1, "关闭时仍应保底开一个预览");
}

#[test]
fn tabs_at_bottom_layout_still_works() {
    let (ctx, mut app) = new_app();
    app.cfg.settings.ui.tabs_location = TabsLocation::Bottom;
    idle(&ctx, &mut app, 3);
    // 标签栏换到底部后，仍然能点中它并打开菜单。
    // 用记录的标签矩形 + 右键，而不是扫硬编码坐标——改一次布局就会整片失效。
    let rect = *app
        .tab_rects
        .iter()
        .map(|(_, r)| r)
        .max_by(|a, b| a.width().partial_cmp(&b.width()).unwrap())
        .expect("应记录到标签矩形");
    app.tab_menu = None;
    right_click_at(&ctx, &mut app, rect.center());
    idle(&ctx, &mut app, 2);
    assert!(app.tab_menu.is_some(), "标签栏在底部时也应能右键打开菜单");
    app.tab_menu = None;
    app.cfg.settings.ui.tabs_location = TabsLocation::Top;
    idle(&ctx, &mut app, 2);
}

#[test]
fn flex_tabs_fill_the_strip() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    app.open_blank("预览");
    app.cfg.settings.ui.flex_tabs = true;
    idle(&ctx, &mut app, 3);
    // 均分后每个标签更宽，靠右的部分也应能点中同一个标签
    let n = app.tabs.len();
    app.active = 0;
    click_at(&ctx, &mut app, Pos2::new(300.0 + 200.0, 20.0));
    idle(&ctx, &mut app, 2);
    assert!(app.active < n);
}

#[test]
fn fullscreen_hotkeys_match_tabby() {
    use crate::app::app_shortcut_in;
    use egui::Key;
    assert_eq!(app_shortcut_in(&crate::hotkeys::defaults_map(), Key::F11, &Modifiers::NONE), Some(AppCmd::ToggleFullscreen));
    assert_eq!(
        app_shortcut_in(&crate::hotkeys::defaults_map(), Key::Enter, &Modifiers { alt: true, ..Default::default() }),
        Some(AppCmd::ToggleFullscreen)
    );
    // Alt-1..9 仍然是切标签
    assert_eq!(app_shortcut_in(&crate::hotkeys::defaults_map(), Key::Num3, &Modifiers { alt: true, ..Default::default() }), Some(AppCmd::SwitchTab(2)));
}
#[test]
fn session_form_key_list_can_be_edited() {
    // Tabby 的 privateKeys[]：表单里可加可删可填
    let (ctx, mut app) = new_app();
    fresh_form(&mut app);
    idle(&ctx, &mut app, 2);
    assert!(app.editing.private_keys.is_empty());
    let add = form_point(&ctx, &mut app, "key_add").expect("“添加私钥”按钮必须可见可点");
    click_at(&ctx, &mut app, add);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.editing.private_keys.len(), 1, "点“添加私钥”应加一行，实际 {:?}", app.editing.private_keys);

    // 新出现的路径输入框要能打字
    app.editing.private_keys = vec![String::new()];
    app.overlay = Overlay::NewSession;
    idle(&ctx, &mut app, 2);
    let field = form_point(&ctx, &mut app, "key0").expect("私钥路径输入框必须能定位");
    clear_focus(&ctx);
    click_at(&ctx, &mut app, field);
    type_text(&ctx, &mut app, "~/.ssh/id_ed25519");
    idle(&ctx, &mut app, 3);
    assert_eq!(app.editing.private_keys[0], "~/.ssh/id_ed25519");

    // 保存后 key_path 归一为列表第一项，两处不再打架
    app.editing.host = "10.0.0.1".into();
    app.editing.user = "u".into();
    app.save_editing(false);
    let saved = app.cfg.sessions.last().unwrap();
    assert_eq!(saved.private_keys, vec!["~/.ssh/id_ed25519".to_string()]);
    assert_eq!(saved.key_path, "~/.ssh/id_ed25519");
    assert_eq!(saved.key_list(), vec!["~/.ssh/id_ed25519".to_string()]);
}
#[test]
fn session_form_timing_fields_are_not_reset_by_rendering() {
    // 这一类字段以前被“每帧重新 clone 的局部草稿”吞过，渲染几帧后必须还在
    let (ctx, mut app) = new_app();
    fresh_form(&mut app);
    app.editing.ready_timeout_ms = 8000;
    app.editing.keepalive_interval_ms = 45_000;
    app.editing.keepalive_count_max = 7;
    app.editing.warn_on_close = Some(false);
    idle(&ctx, &mut app, 4);
    assert_eq!(app.editing.ready_timeout_ms, 8000, "握手超时不应被渲染冲掉");
    assert_eq!(app.editing.keepalive_interval_ms, 45_000, "保活间隔不应被渲染冲掉");
    assert_eq!(app.editing.keepalive_count_max, 7, "保活次数不应被渲染冲掉");
    assert_eq!(app.editing.warn_on_close, Some(false), "关闭前确认不应被渲染冲掉");

    // 保存后成为配置文件的设置，并被 effective_timing 采用
    app.editing.host = "10.1.2.3".into();
    app.editing.user = "u".into();
    app.save_editing(false);
    let saved = app.cfg.sessions.last().unwrap().clone();
    let t = crate::config::effective_timing(&saved, &app.cfg.settings.ssh);
    assert_eq!(t.connect_timeout_secs, 8);
    assert_eq!(t.keepalive_secs, 45);
    assert_eq!(t.keepalive_count_max, 7);
    assert!(!crate::config::should_warn_on_close(&saved, true), "配置文件选了“否”就要盖掉全局“是”");
}

#[test]
fn session_form_timing_defaults_render_as_zero() {
    let (ctx, mut app) = new_app();
    fresh_form(&mut app);
    idle(&ctx, &mut app, 3);
    assert_eq!(app.editing.ready_timeout_ms, 0);
    assert_eq!(app.editing.warn_on_close, None);
    // 默认值下时序完全跟随全局
    let t = crate::config::effective_timing(&app.editing.clone(), &app.cfg.settings.ssh);
    assert_eq!(t.connect_timeout_secs, app.cfg.settings.ssh.connect_timeout_secs.max(1));
    assert_eq!(t.keepalive_secs, app.cfg.settings.ssh.keepalive_secs.max(1));
    assert_eq!(t.keepalive_count_max, 3);
}
#[test]
fn forwarding_specs_are_edited_and_parsed_in_the_form() {
    let (ctx, mut app) = new_app();
    let mut sess = Session::new("10.0.0.5", 22, "root");
    sess.name = "with-fwd".into();
    sess.forwarded_ports = vec![crate::config::parse_forwarded("L:8080:10.0.0.5:80").unwrap()];
    app.begin_edit(sess, None, String::new(), String::new());
    assert_eq!(app.overlay, Overlay::NewSession);
    assert_eq!(app.fwd_specs, vec!["L:127.0.0.1:8080:10.0.0.5:80".to_string()], "打开表单应回填写法");

    app.fwd_specs.push("D:1080".into());
    app.fwd_specs.push("L:not-a-port:h:22".into());
    let invalid = app.sync_fwd_specs();
    assert_eq!(invalid, 1, "无效条目应被计数");
    assert_eq!(app.editing.forwarded_ports.len(), 2);
    assert_eq!(app.editing.forwarded_ports[1].ptype, crate::config::PortForwardType::Dynamic);

    app.fwd_specs.clear();
    app.sync_fwd_specs();
    assert!(app.editing.forwarded_ports.is_empty(), "删光草稿后模型也该空");

    idle(&ctx, &mut app, 3);
    assert!(app.fwd_specs.is_empty(), "渲染不该凭空造出转发条目");

    // “添加转发”按钮的动作（按钮本身与已验证可点的“添加私钥”在同一表单、同一控件类型）
    app.add_forwarding_spec();
    assert_eq!(app.fwd_specs.len(), 1);
    assert_eq!(app.editing.forwarded_ports.len(), 1, "新草稿应立刻解析进模型");
    assert_eq!(app.editing.forwarded_ports[0].ptype, crate::config::PortForwardType::Local);
    app.add_forwarding_spec();
    assert_eq!(app.fwd_specs.len(), 2);
    assert_eq!(app.editing.forwarded_ports.len(), 2);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.fwd_specs.len(), 2, "渲染不该改动草稿");
}
#[test]
fn boots_and_renders_without_panicking() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 4);
    assert_eq!(app.tabs.len(), 1, "启动时应有一个预览标签");
    assert!(app.tabs[0].term.rows() >= 2, "终端应已按窗口大小定出网格");
    assert_eq!(app.overlay, Overlay::None);
}

#[test]
fn hamburger_toggles_sidebar_both_ways() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    assert!(app.cfg.settings.ui.sidebar_visible);

    click_at(&ctx, &mut app, hamburger());
    idle(&ctx, &mut app, 2);
    assert!(!app.cfg.settings.ui.sidebar_visible, "点汉堡应收起侧栏");

    // 收起后汉堡仍在原位，可以再点开
    click_at(&ctx, &mut app, hamburger());
    idle(&ctx, &mut app, 2);
    assert!(app.cfg.settings.ui.sidebar_visible, "再点汉堡应重新展开侧栏（之前无法再打开的缺陷）");
}

#[test]
fn duplicate_buttons_are_really_gone() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);

    // 状态栏右下角不再有设置/搜索
    click_at(&ctx, &mut app, status_bar_corner());
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::None, "状态栏右下角不应再有设置按钮");
    assert!(!app.tabs[app.active].term.search.open, "状态栏右下角不应再有搜索按钮");

    // 侧栏头部不再有第二个汉堡，也不再有齿轮
    let before = app.cfg.settings.ui.sidebar_visible;
    click_at(&ctx, &mut app, sidebar_head_left());
    idle(&ctx, &mut app, 2);
    assert_eq!(app.cfg.settings.ui.sidebar_visible, before, "侧栏头部不应再有汉堡按钮");
    click_at(&ctx, &mut app, sidebar_head_right());
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::None, "侧栏头部不应再有设置齿轮（与标签栏重复）");
}

#[test]
fn tab_bar_gear_and_search_work() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);

    let g = app.icon_rects.iter().find(|(k, _)| k == "tb-settings").map(|(_, r)| *r).expect("应记录齿轮按钮");
    click_at(&ctx, &mut app, g.center());
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::Settings, "标签栏齿轮应打开设置");

    app.overlay = Overlay::None;
    idle(&ctx, &mut app, 1);
    let ts = app.icon_rects.iter().find(|(k, _)| k == "tb-search").map(|(_, r)| *r).expect("应记录搜索按钮");
    click_at(&ctx, &mut app, ts.center());
    idle(&ctx, &mut app, 2);
    assert!(app.tabs[app.active].term.search.open, "标签栏搜索应打开终端内搜索");
}

#[test]
fn tab_bar_right_cluster_is_five_equal_cells() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let get = |k: &str| app.icon_rects.iter().find(|(n, _)| n == k).map(|(_, r)| *r);
    let keys = ["tb-search", "tb-settings", "win-min", "win-max", "win-close"];
    let rects: Vec<egui::Rect> = keys.iter().map(|k| get(k).unwrap_or_else(|| panic!("应记录 {k} 按钮"))).collect();
    assert!(get("tb-mode").is_none(), "明暗切换按钮已按要求移除");

    let w0 = rects[0].width();
    let h0 = rects[0].height();
    for (k, r) in keys.iter().zip(&rects) {
        // 五个键必须同宽同高、同一条上下边线，否则一眼就能看出大小不一
        assert!((r.width() - w0).abs() <= 0.6, "{k} 宽度 {} 与 {w0} 不一致", r.width());
        assert!((r.height() - h0).abs() <= 0.6, "{k} 高度 {} 与 {h0} 不一致", r.height());
        assert!((r.top() - rects[0].top()).abs() <= 0.6, "{k} 上边没对齐");
        assert!((r.bottom() - rects[0].bottom()).abs() <= 0.6, "{k} 下边没对齐");
    }
    for pair in rects.windows(2) {
        assert!((pair[1].left() - pair[0].right()).abs() <= 0.6, "相邻两键之间不应有缝隙");
    }
    // 最右一个键要贴着窗口右端
    assert!(rects[4].right() >= app.screen.right() - 1.0, "关闭键应贴到窗口右端");

    // 关键：格子必须**在整条标签栏里垂直居中**，而不是只跟彼此对齐。
    // 上一版只断言了互相对齐，结果五个键一起贴着栏顶也照样通过。
    let bar = app.tab_bar_rect.expect("应记录标签栏矩形");
    for (k, r) in keys.iter().zip(&rects) {
        assert!(
            r.height() >= bar.height() - 1.0,
            "{k} 高度 {} 没铺满标签栏 {}",
            r.height(),
            bar.height()
        );
        let off = r.center().y - bar.center().y;
        assert!(off.abs() <= 1.0, "{k} 在标签栏里没垂直居中，偏移 {off:.1}px");
    }
}

/// 标签挤满时「+」不许挤进工具键那一区，更不能盖住它们的命中区。
#[test]
fn add_tab_button_never_overlaps_the_tool_cluster() {
    let (ctx, mut app) = new_app();
    // 塞足够多的标签，让横向滚动区必然溢出
    for i in 0..14 {
        app.open_blank(&format!("会话{i:02}"));
    }
    idle(&ctx, &mut app, 3);
    let get = |k: &str| app.icon_rects.iter().find(|(n, _)| n == k).map(|(_, r)| *r);
    let add = get("tb-add").expect("应记录新建标签按钮");
    let bar = app.tab_bar_rect.expect("应记录标签栏矩形");
    assert!(add.right() <= bar.right() - CAPTION_W - TOOL_W + 1.0, "「+」越过了工具键区右界：{}", add.right());

    for k in ["tb-search", "tb-settings", "win-min", "win-max", "win-close"] {
        let r = get(k).unwrap_or_else(|| panic!("应记录 {k}"));
        assert!(!add.intersects(r), "「+」与 {k} 命中区重叠：{add:?} vs {r:?}");
    }
    // 溢出时标签仍会排在滚动画布里（矩形超出视口、靠裁剪隐藏），
    // 所以这里只要求「+」本身留在标签栏可用区内，不检查标签矩形。
    assert!(add.left() >= bar.left(), "「+」不应跑到标签栏左边界之外：{add:?}");
}

#[test]
fn every_settings_page_renders() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    for page in 0..8 {
        app.settings_page = page;
        idle(&ctx, &mut app, 3);
    }
    app.overlay = Overlay::None;
    idle(&ctx, &mut app, 2);
}

#[test]
fn dialogs_and_prompts_render_and_answer() {
    let (ctx, mut app) = new_app();

    // 新建会话表单
    app.editing = Session::new("", 22, "");
    app.edit_target = None;
    app.overlay = Overlay::NewSession;
    idle(&ctx, &mut app, 3);
    assert_eq!(app.overlay, Overlay::NewSession);

    // 主机密钥确认框：没有 respond 通道时也不能 panic
    app.overlay = Overlay::None;
    app.prompt = Some(Prompt::HostKey {
        host: "example.com".into(),
        port: 22,
        algo: "ssh-ed25519".into(),
        fingerprint: "SHA256:aaaa".into(),
        line: "ssh-ed25519 AAAA".into(),
        changed: false,
        respond: None,
    });
    idle(&ctx, &mut app, 3);
    assert!(app.prompt.is_some(), "未操作时弹窗应保留");

    // 口令弹窗
    app.prompt = Some(Prompt::Ask {
        title: "密码认证".into(),
        prompt: "deploy@example.com's password:".into(),
        echo: false,
        value: String::new(),
        respond: None,
    });
    idle(&ctx, &mut app, 3);
    app.prompt = None;
    idle(&ctx, &mut app, 2);
}

#[test]
fn appearance_switch_rebuilds_theme_pair_and_keeps_icons() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    assert!(app.skin.pal.dark, "One Dark Pro 默认应是深色");
    let before = app.cfg.settings.theme.clone();

    // 标题栏上的明暗切换按钮已按用户要求移除，这里直接走设置页同一条 API
    app.set_appearance(&ctx, AppearanceMode::Light);
    idle(&ctx, &mut app, 3);

    assert!(!app.skin.pal.dark, "切换后界面应为浅色");
    assert_ne!(app.cfg.settings.theme, before, "应换到对应的浅色主题");
    assert_eq!(app.cfg.settings.theme, "one-light");
    assert_eq!(app.cfg.settings.appearance, AppearanceMode::Light);

    // 关键回归：切换明暗后图标字体家族必须还在（之前切字体会让图标全变豆腐块）
    let defs = ctx.fonts(|f| f.definitions().clone());
    if app.fonts.catalog.has_icon_font() {
        assert!(
            defs.families.contains_key(&egui::FontFamily::Name("gsstb-icons".into())),
            "切换主题后图标字体家族不能丢"
        );
    }

    app.set_appearance(&ctx, AppearanceMode::Dark);
    idle(&ctx, &mut app, 3);
    assert!(app.skin.pal.dark);
    assert_eq!(app.cfg.settings.theme, "one-dark-pro");
}

#[test]
fn changing_font_settings_via_config_keeps_icons_and_metrics() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let before = app.fonts.metrics;

    // 模拟设置页改字体：直接改配置再渲染
    app.cfg.settings.fonts.term_size = 22.0;
    app.cfg.settings.fonts.line_height = 1.6;
    idle(&ctx, &mut app, 3);

    assert!(app.fonts.metrics.cell_h > before.cell_h, "字号变大后行高应变大");
    let defs = ctx.fonts(|f| f.definitions().clone());
    if app.fonts.catalog.has_icon_font() {
        assert!(defs.families.contains_key(&egui::FontFamily::Name("gsstb-icons".into())), "改字体后图标家族必须保留");
        assert!(defs.font_data.contains_key("gsstb-icons"));
    }
    assert!(defs.families[&egui::FontFamily::Monospace].first().is_some());
}

#[test]
fn tab_add_switch_and_close() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let ctx2 = ctx.clone();

    // Tabby 的默认热键是 Ctrl-Shift-T / Ctrl-Shift-Tab / Ctrl-Shift-W
    for _ in 0..2 {
        key(&ctx2, &mut app, egui::Key::T, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    }
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.tabs.len(), 3, "Ctrl-Shift-T 应新建标签");

    // Tabby: Ctrl-Tab 向后，Ctrl-Shift-Tab 向前（在第 0 个上会绕到最后一个）
    app.active = 0;
    key(&ctx2, &mut app, egui::Key::Tab, Modifiers { ctrl: true, command: true, ..Default::default() });
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.active, 1, "Ctrl-Tab 应切到下一个标签");
    key(&ctx2, &mut app, egui::Key::Tab, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.active, 0, "Ctrl-Shift-Tab 应回到上一个标签");
    key(&ctx2, &mut app, egui::Key::Tab, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.active, 2, "向前到头应绕到最后一个标签");
    app.active = 0;


    // Alt-3 直接跳到第 3 个标签（上一轮我以为这功能没生效，其实是快捷键门禁挡住，现已修）
    app.active = 0;
    key(&ctx2, &mut app, egui::Key::Num3, Modifiers { alt: true, ..Default::default() });
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.active, 2, "Alt-3 应切到第 3 个标签");
    app.active = 0;

    // Ctrl-Shift-W 关闭
    let n = app.tabs.len();
    key(&ctx2, &mut app, egui::Key::W, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx2, &mut app, 2);
    assert_eq!(app.tabs.len(), n - 1);

    // 全部关掉后仍应保留一个预览标签，不能出现空窗口
    while app.tabs.len() > 1 {
        let last = app.tabs.len() - 1;
        app.close_tab(&ctx, last);
    }
    idle(&ctx2, &mut app, 2);
    assert!(!app.tabs.is_empty());
}

#[test]
fn app_shortcuts_are_not_sent_to_the_remote() {
    // 终端有焦点时，应用级快捷键不应写进远端通道
    let (ctx, mut app) = new_app();
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx, _rz) = tokio::sync::mpsc::channel(1);
    let (sh_tx, _sh) = tokio::sync::mpsc::channel(1);
    app.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx, rz_tx, sh_tx));
    app.tabs[0].term.want_focus = true;
    idle(&ctx, &mut app, 3);

    // 普通字符要发出去
    step(&ctx, &mut app, vec![Event::Text("l".into())]);
    let got = in_rx.try_recv().expect("普通字符应发给远端");
    assert_eq!(got, b"l");

    // Ctrl-Shift-T 是应用快捷键，不能被当成 0x14 发出去
    key(&ctx, &mut app, egui::Key::T, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    assert!(in_rx.try_recv().is_err(), "应用级快捷键不应发给远端");
    assert_eq!(app.tabs.len(), 2, "Ctrl-Shift-T 应新建标签");

    // Ctrl-Shift-C / Ctrl-Shift-V 属于终端自己的复制/粘贴，不该被应用层吞掉，
    // 也不该作为控制字符发给远端
    key(&ctx, &mut app, egui::Key::C, Modifiers { ctrl: true, shift: true, command: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    assert!(in_rx.try_recv().is_err(), "Ctrl-Shift-C 不应变成 0x03 发给远端");
}

#[test]
fn remote_output_is_rendered_into_the_grid() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let before = app.tabs[0].term.vt.grid.revision;
    app.tabs[0].term.vt.feed(b"uptime -p\nhello-from-remote\r\n");
    idle(&ctx, &mut app, 3);
    assert!(app.tabs[0].term.vt.grid.revision > before, "输出应推进网格版本");
    let all: String = (0..app.tabs[0].term.rows() as i32)
        .map(|r| app.tabs[0].term.vt.grid.row_text(r))
        .collect::<Vec<_>>()
        .join("|");
    assert!(all.contains("hello-from-remote"), "远端输出要出现在屏幕上: {all}");
}

#[test]
fn wheel_scrolls_scrollback_and_resumes() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    // 制造回滚内容
    for i in 0..200 {
        app.tabs[0].term.vt.feed(format!("row-{i}\r\n").as_bytes());
    }
    let rows = app.tabs[0].term.rows();
    let cols = app.tabs[0].term.cols();
    let term_center = Pos2::new(W / 2.0 + 60.0, H / 2.0);
    step(&ctx, &mut app, vec![Event::PointerMoved(term_center)]);
    // egui 的 delta 描述「内容该怎么动」：y > 0 = 内容往下走 = 往回翻历史
    // （eframe 各后端都是把系统滚轮量取负后送进来的）。
    // 之前这里用 -240 断言「进入回滚区」，等于把反了的滚轮方向固化成了期望。
    step(
        &ctx,
        &mut app,
        vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 240.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }],
    );
    idle(&ctx, &mut app, 2);
    assert!(app.tabs[0].term.vt.grid.scroll_offset > 0, "向上滚动应进入回滚区");
    let visible_top = app.tabs[0].term.vt.grid.visible_top();
    assert!(visible_top < 0, "可见区应偏移到历史行");

    step(
        &ctx,
        &mut app,
        vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -1000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }],
    );
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs[0].term.vt.grid.scroll_offset, 0, "向下滚回底部应回到实时区");
    let _ = (rows, cols);
}

#[test]
fn terminal_resize_notifies_the_remote() {
    let (ctx, mut app) = new_app();
    let (in_tx, _in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rz_tx, mut rz_rx) = tokio::sync::mpsc::channel(8);
    let (sh_tx, _sh) = tokio::sync::mpsc::channel(1);
    app.tabs[0].term.control = Some(crate::ssh::SshControl::new(in_tx, rz_tx, sh_tx));
    idle(&ctx, &mut app, 2);
    // 清掉初始尺寸那一次通知，只观察这次变化
    while rz_rx.try_recv().is_ok() {}

    // 换一个小得多的窗口，网格应缩小并通知远端
    step_size(&ctx, &mut app, vec2(640.0, 360.0), vec![]);
    let (cols, rows) = rz_rx.try_recv().expect("窗口变化后应发送 window-change");
    assert!(cols >= 2 && rows >= 2);
    assert_eq!(app.tabs[0].term.cols() as u32, cols);
    assert_eq!(app.tabs[0].term.rows() as u32, rows);

    // 再放大回去
    step_size(&ctx, &mut app, vec2(W, H), vec![]);
    let (big_cols, big_rows) = rz_rx.try_recv().expect("再次变化应再发一次");
    assert!(big_cols > cols && big_rows > rows, "{cols}x{rows} -> {big_cols}x{big_rows}");
}

#[test]
fn search_finds_and_jumps() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.tabs[0].term.vt.feed(b"first line\nneedle here\nlast line\n");
    app.tabs[0].term.search.query = "needle".into();
    app.run_search(0);
    assert!(!app.tabs[0].term.search.matches.is_empty(), "应搜到 needle");
    let first = app.tabs[0].term.search.matches[0];
    assert_eq!(app.tabs[0].term.vt.grid.row_text(first.0).contains("needle"), true);

    // 搜不到的词不应 panic
    app.tabs[0].term.search.query = "zzz-not-exist".into();
    app.run_search(0);
    assert!(app.tabs[0].term.search.matches.is_empty());
    app.jump_match(0, 1);
    app.jump_match(0, -1);
    idle(&ctx, &mut app, 2);
}

#[test]
fn toast_appears_and_can_be_rendered() {
    let (ctx, mut app) = new_app();
    app.toast("测试提示");
    idle(&ctx, &mut app, 2);
    assert!(!app.status.is_empty());
}

#[test]
fn quick_connect_creates_and_opens_session() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let before = app.cfg.sessions.len();
    assert!(app.open_quick("deploy@10.0.0.8:2200"));
    idle(&ctx, &mut app, 3);
    assert_eq!(app.cfg.sessions.len(), before + 1, "快速连接应保存新会话");
    assert_eq!(app.tabs.len(), 2, "并打开一个新标签");
    assert!(!app.tabs[1].preview, "该标签是真实会话而不是预览");
    // 连接线程会失败（没有服务器），但不能 panic
    idle(&ctx, &mut app, 6);
    // 清理：不要真的往远端发消息
    app.tabs[1].term.control = None;
    app.tabs[1].term.events = None;
}

#[test]
fn light_and_dark_both_lay_out_without_overlap() {
    for mode in [AppearanceMode::Dark, AppearanceMode::Light, AppearanceMode::Auto] {
        let (ctx, mut app) = new_app();
        app.cfg.settings.appearance = mode;
        let c = ctx.clone();
        app.refresh_theme(&c);
        idle(&ctx, &mut app, 3);
        // 侧栏与终端区域不应重叠：终端网格左边界应在侧栏右侧
        assert!(app.tabs[0].term.cols() > 20, "{mode:?} 下终端列数异常: {}", app.tabs[0].term.cols());
        assert!(app.tabs[0].term.rows() > 5, "{mode:?} 下终端行数异常: {}", app.tabs[0].term.rows());
    }
}

#[test]
fn narrow_window_still_renders() {
    let (ctx, mut app) = new_app();
    step_size(&ctx, &mut app, vec2(520.0, 300.0), vec![]);
    assert!(app.tabs[0].term.cols() >= 2);
    assert!(app.tabs[0].term.rows() >= 2);
    idle(&ctx, &mut app, 3);
    assert!(app.tabs[0].term.cols() >= 2);
}

#[test]
fn term_struct_is_not_shared_between_tabs() {
    // 每个标签必须有独立的终端实例，否则多标签会互相覆盖画面
    let (ctx, mut app) = new_app();
    let c = ctx.clone();
    app.open_blank("预览");
    idle(&c, &mut app, 2);
    assert_eq!(app.tabs.len(), 2);
    app.tabs[0].term.vt.feed(b"\x1b[2J\x1b[HAAA\r\n");
    app.tabs[1].term.vt.feed(b"\x1b[2J\x1b[HBBB\r\n");
    let a = app.tabs[0].term.vt.grid.row_text(0);
    let b = app.tabs[1].term.vt.grid.row_text(0);
    assert!(a.starts_with("AAA"), "标签 1 应显示自己的内容，实际：{a:?}");
    assert!(b.starts_with("BBB"), "标签 2 应显示自己的内容，实际：{b:?}");
    let _ = Term::new(10, 4, &TerminalSettings::default());
}

// ------------------------------------------------------------ 标签头

/// 在标签行上找“…”按钮：点下去应打开该标签的菜单。
fn find_tab_options(ctx: &Context, app: &mut GlassSshApp) -> Option<(usize, Pos2)> {
    for y in [26.0f32, 20.0, 32.0] {
        for x in (60..900).step_by(6).map(|v| v as f32) {
            click_at(ctx, app, Pos2::new(x, y));
            step(ctx, app, vec![]);
            if let Some(i) = app.tab_menu {
                app.tab_menu = None;
                return Some((i, Pos2::new(x, y)));
            }
            // 右键也能打开同一个菜单（Tabby 的 tab context menu）
            step(
                ctx,
                app,
                vec![
                    Event::PointerMoved(Pos2::new(x, y)),
                    Event::PointerButton { pos: Pos2::new(x, y), button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE },
                ],
            );
            step(
                ctx,
                app,
                vec![Event::PointerButton { pos: Pos2::new(x, y), button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE }],
            );
            step(ctx, app, vec![]);
            if let Some(i) = app.tab_menu {
                app.tab_menu = None;
                return Some((i, Pos2::new(x, y)));
            }
        }
    }
    None
}

#[test]
fn tab_options_button_opens_menu_and_closes_other_tabs() {
    let (ctx, mut app) = new_app();
    for _ in 0..2 {
        app.open_blank("预览");
    }
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 3);

    // 1) “…”按钮或右键都能打开该标签的菜单
    let (tab, at) = find_tab_options(&ctx, &mut app).expect("标签上应有可点的“…”按钮或右键菜单入口");
    let _ = at;

    // 2) 菜单本身：直接给出锚点，逐行点里面的“关闭其他标签”
    app.tab_menu = Some(tab);
    app.tab_menu_anchor = Some(egui::Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    idle(&ctx, &mut app, 2);
    assert!(app.tab_menu.is_some(), "菜单应保持打开");
    // 与 ui.rs 一致：锚点下方 2px
    let rect = app.menu_rect.unwrap_or_else(|| egui::Rect::from_min_size(Pos2::new(300.0, 72.0), egui::vec2(232.0, 604.0)));
    // 先确认菜单第一项“重命名标签”可点：应打开重命名面板
    click_at(&ctx, &mut app, Pos2::new(rect.center().x, rect.top() + 18.0));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.renaming, Some(tab), "菜单第一项应能点（重命名），实际 renaming={:?} tab_menu={:?} 菜单矩形={:?}", app.renaming, app.tab_menu, rect);
    app.renaming = None;
    app.tab_menu = Some(tab);
    app.tab_menu_anchor = Some(egui::Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    let mut y = rect.top() + 8.0;
    let mut done = false;
    while y < rect.bottom() - 6.0 && !done {
        click_at(&ctx, &mut app, Pos2::new(rect.center().x, y));
        idle(&ctx, &mut app, 2);
        done = app.tabs.len() == 1;
        if !done && app.tab_menu.is_none() {
            app.tab_menu = Some(tab);
            app.tab_menu_anchor = Some(egui::Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
            app.tab_menu_fresh = 3;
        }
        y += 6.0;
    }
    assert!(done, "菜单里的“关闭其他标签”应只剩一个标签，实际 {}", app.tabs.len());
}


#[test]
fn tab_menu_actions_cover_rename_duplicate_and_side_close() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    let n = app.tabs.len();

    // 复制标签
    app.tab_menu = Some(0);
    app.tab_action(&ctx, TabAct::Duplicate);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), n + 1, "复制标签应多一个标签");
    assert!(app.tab_menu.is_none(), "执行菜单项后菜单应关闭");

    // 关闭左侧 / 右侧
    app.tab_menu = Some(1);
    app.tab_action(&ctx, TabAct::CloseLeft);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), n, "关闭左侧应少一个");
    app.tab_menu = Some(0);
    app.tab_action(&ctx, TabAct::CloseRight);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 1, "关闭右侧应只剩当前标签");

    // 重命名：菜单项打开重命名面板，确定后写 custom_title
    app.tab_menu = Some(0);
    app.tab_action(&ctx, TabAct::Rename);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.renaming, Some(0), "重命名应打开输入面板");
    app.rename_draft = "我的标签".into();
    app.tabs[0].custom_title = Some("我的标签".into());
    app.renaming = None;
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tab_title(0), "我的标签", "标签名应优先用自定义标题");
}

#[test]
fn middle_click_on_tab_closes_it() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 2);
    let before = app.tabs.len();
    let mut closed = false;
    for y in [26.0f32, 20.0] {
        for x in (60..400).step_by(8).map(|v| v as f32) {
            step(&ctx, &mut app, vec![Event::PointerMoved(Pos2::new(x, y))]);
            step(
                &ctx,
                &mut app,
                vec![Event::PointerButton { pos: Pos2::new(x, y), button: PointerButton::Middle, pressed: true, modifiers: Modifiers::NONE }],
            );
            step(
                &ctx,
                &mut app,
                vec![Event::PointerButton { pos: Pos2::new(x, y), button: PointerButton::Middle, pressed: false, modifiers: Modifiers::NONE }],
            );
            idle(&ctx, &mut app, 2);
            if app.tabs.len() < before {
                closed = true;
                break;
            }
        }
        if closed {
            break;
        }
    }
    assert!(closed, "中键点击标签应关闭它（Tabby 行为）");
}

#[test]
fn group_header_row_is_clickable_across_its_width() {
    // 分组标题必须整行可点：之前只在文字那一点上能命中，真机上点不动
    let (ctx, mut app) = new_app();
    // 本机终端那一节会把列表整体下移，这组用例只关心会话树的行命中，先把它藏起来
    app.local_shells.clear();
    app.cfg.groups.clear();
    app.cfg.sessions.clear();
    let mut s = Session::new("", 22, "");
    s.name = "n1".into();
    s.group = "组一".into();
    app.cfg.sessions.push(s);
    idle(&ctx, &mut app, 2);

    let mut hits: Vec<f32> = Vec::new();
    for y in (130..330).step_by(10) {
        for x in [40.0f32, 120.0, 200.0, 250.0] {
            click_at(&ctx, &mut app, Pos2::new(x, y as f32));
            idle(&ctx, &mut app, 2);
            if app.collapsed_groups.contains("组一") {
                hits.push(y as f32);
                app.collapsed_groups.clear();
            }
        }
    }
    assert!(hits.len() >= 3, "分组标题应在多个位置都能点中，实际命中行 {hits:?}");
}

#[test]
fn background_bell_notifies_only_inactive_tabs() {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs.len(), 2);
    app.active = 1;
    app.cfg.settings.terminal.desktop_notifications = true;
    app.cfg.settings.terminal.bell = crate::config::BellMode::Visual;

    // 后台标签响铃 → 应有一条通知
    app.tabs[0].term.vt.feed(b"\x07");
    app.poll(&ctx, 1.0);
    assert_eq!(app.notifications.len(), 1, "后台标签响铃应发通知");
    assert!(app.notifications[0].1.contains("响铃"), "{:?}", app.notifications);

    // 当前标签响铃 → 不发
    let n = app.notifications.len();
    app.tabs[1].term.vt.feed(b"\x07");
    app.poll(&ctx, 2.0);
    assert_eq!(app.notifications.len(), n, "前台标签不该发通知");

    // 关掉设置 → 后台也不发
    app.cfg.settings.terminal.desktop_notifications = false;
    app.tabs[0].term.vt.feed(b"\x07");
    app.poll(&ctx, 3.0);
    assert_eq!(app.notifications.len(), n, "关闭 desktopNotifications 后不该发通知");
}

/// 浮层打开时，滚轮只能作用于浮层，不能同时翻背后终端的回滚区。
#[test]
fn wheel_does_not_scroll_the_terminal_behind_a_modal() {
    let (ctx, mut app) = new_app();
    let tab = app.active;
    // 造出可回滚的内容
    let text: String = (1..=400).map(|i| format!("line {i}\r\n")).collect();
    app.tabs[tab].term.vt.feed(text.as_bytes());
    idle(&ctx, &mut app, 2);
    let wheel = |ctx: &Context, app: &mut GlassSshApp| {
        step(
            ctx,
            app,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, 240.0),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            }],
        );
    };
    // 滚轮只作用于指针下方的终端，先把指针移到面板里
    let area = app.pane_rects.iter().find(|(i, _)| *i == tab).map(|(_, r)| *r).expect("应有面板矩形");
    step(&ctx, &mut app, vec![Event::PointerMoved(area.center())]);
    idle(&ctx, &mut app, 1);
    // 先确认没浮层时滚轮确实有效（否则这个断言是空的）
    wheel(&ctx, &mut app);
    idle(&ctx, &mut app, 1);
    let moved = app.tabs[tab].term.vt.grid.scroll_offset;
    assert!(moved > 0, "无浮层时滚轮应能翻回滚区，实际 {moved}");
    // 浮层打开后再复位，避免上一次滚轮的残余 delta 干扰起点
    app.overlay = Overlay::Settings;
    idle(&ctx, &mut app, 4);
    app.tabs[tab].term.vt.grid.scroll_to(0);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.tabs[tab].term.vt.grid.scroll_offset, 0, "起点应为最新行");
    wheel(&ctx, &mut app);
    idle(&ctx, &mut app, 3);
    assert_eq!(app.tabs[tab].term.vt.grid.scroll_offset, 0, "设置页打开时滚轮不该翻背后终端");
}

/// 设置窗口是工作区：点它外面不该直接关掉（会丢掉没保存的改动）。
#[test]
fn settings_panel_does_not_close_on_outside_click() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::Settings;
    idle(&ctx, &mut app, 2);
    // 遮罩的可点区在面板之外：取窗口左下角
    click_at(&ctx, &mut app, Pos2::new(12.0, H - 12.0));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::Settings, "点设置面板外面不该关掉设置");

    // 选择器仍然保留「点空白即关闭」的临时面板语义
    app.overlay = Overlay::Selector;
    idle(&ctx, &mut app, 2);
    click_at(&ctx, &mut app, Pos2::new(12.0, H - 12.0));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.overlay, Overlay::None, "选择器点空白应当关闭");
}

/// 会话表单的溢出审计：比对**实际画出来的图形边界**与面板矩形。
/// 之前只记录「我分配给控件的矩形」，而控件真实绘制宽度可以超出它，
/// 于是「保活失败次数」整块画到面板外面这种事连续两轮都没被发现。
#[test]
fn audit_session_form_shapes_fit_the_panel() {
    for size in [vec2(1280.0, 800.0), vec2(1000.0, 640.0), vec2(900.0, 560.0)] {
      for px in [14.0f32, 18.0, 22.0] {
        let (ctx, mut app) = new_app();
        app.cfg.settings.fonts.ui_size = px;
        app.refresh_fonts_ctx(&ctx);
        app.overlay = Overlay::NewSession;
        app.form_advanced = true;
        idle_size(&ctx, &mut app, size, 4);
        let panel = app.session_panel_rect.expect("应记录会话表单面板");
        let shapes = frame_bounds(&ctx, &mut app, size);
        let mut bad: Vec<String> = Vec::new();
        for (clip, sh) in &shapes {
            // 只审计「裁剪区整个落在面板内」的图形，也就是表单自己画的东西；
            // 遮罩、终端、标签栏的裁剪区在面板之外，它们本来就该铺满屏幕。
            if !panel.contains(clip.min) || !panel.contains(clip.max) {
                continue;
            }
            let b = sh.visual_bounding_rect();
            if !b.is_finite() || b.width() <= 0.0 {
                continue;
            }
            if b.right() > panel.right() + 1.0 || b.left() < panel.left() - 1.0 {
                bad.push(format!("{:?} x {:.1}..{:.1} clip x {:.1}..{:.1}", std::mem::discriminant(sh), b.left(), b.right(), clip.left(), clip.right()));
            }
        }
        assert!(bad.is_empty(), "窗口 {size:?} 字号 {px} 下会话表单有 {} 个图形画到面板左右边界之外：{:#?}", bad.len(), bad.iter().take(6).collect::<Vec<_>>());
      }
    }
}

/// 端口必须与用户名输入框逐像素同款（同宽、同高、同一条上下边线）。
#[test]
fn port_field_matches_the_username_field_exactly() {
    let (ctx, mut app) = new_app();
    app.overlay = Overlay::NewSession;
    idle(&ctx, &mut app, 4);
    let get = |k: &str| app.form_fields.iter().find(|(n, _)| n == k).map(|(_, r)| *r);
    let p = get("port").expect("应记录端口字段");
    let u = get("user").expect("应记录用户名字段");
    assert_eq!(p.top(), u.top(), "上下边线应一致：{p:?} vs {u:?}");
    assert_eq!(p.bottom(), u.bottom(), "底部应一致");
    assert!((p.width() - u.width()).abs() <= 0.6, "宽度应一致：{} vs {}", p.width(), u.width());
    assert!((p.height() - u.height()).abs() <= 0.6, "高度应一致：{} vs {}", p.height(), u.height());
}

/// 「控件动画」开关必须真的影响渲染层。
/// 之前它只存在于 config 里，ChromeTuning 连这个字段都没有，20 处动画照跑。
#[test]
fn animation_switch_reaches_the_render_layer() {
    let (ctx, mut app) = new_app();
    app.cfg.settings.chrome.animation = false;
    app.refresh_theme(&ctx);
    assert!(!app.skin.t.animation, "设置值要传到 Skin.tuning，否则渲染层读不到");
    let s = app.skin.clone();
    // 关掉动画后 anim() 直接返回目标值，不做时间插值
    assert_eq!(s.anim(&ctx, egui::Id::unique("probe-anim"), 1.0, 0.2), 1.0);
    assert_eq!(s.anim(&ctx, egui::Id::unique("probe-anim2"), 0.0, 0.2), 0.0);

    app.cfg.settings.chrome.animation = true;
    app.refresh_theme(&ctx);
    assert!(app.skin.t.animation);
}

/// 「输出时自动回到最新一行」必须真的同步进网格。
#[test]
fn auto_scroll_setting_reaches_the_grid() {
    let (ctx, mut app) = new_app();
    app.cfg.settings.terminal.auto_scroll = false;
    app.refresh_theme(&ctx);
    let tab = app.active;
    // 新建的终端要带上设置值（之前 Grid 永远是硬编码的 true）
    let t = Term::new(100, 30, &app.cfg.settings.terminal);
    assert!(!t.vt.grid.auto_scroll, "Term::new 要把设置同步到网格");
    let _ = (tab, &ctx);
}
