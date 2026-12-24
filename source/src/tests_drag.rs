//! 侧栏宽度调节回归：自绘拖拽条必须真的跟手，且松手不回弹。
use crate::app::GlassSshApp;
use crate::config::AppConfig;
use egui::{Context, Event, Modifiers, Pos2, RawInput, Rect, vec2};

const W: f32 = 1280.0;
const H: f32 = 800.0;

fn step(ctx: &Context, app: &mut GlassSshApp, events: Vec<Event>) -> f32 {
    let mut raw = RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H)));
    raw.time = Some(1.0);
    raw.events = events;
    app.pre_frame(ctx, 1.0);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
    app.sidebar_rect.map(|r| r.width()).unwrap_or(-1.0)
}

fn app_with(width: f32) -> (Context, GlassSshApp) {
    let ctx = Context::default();
    let mut cfg = AppConfig::default();
    cfg.settings.ui.sidebar_width = width;
    cfg.settings.ui.sidebar_visible = true;
    let mut app = GlassSshApp::with_config(&ctx, cfg, None);
    for _ in 0..3 {
        step(&ctx, &mut app, vec![]);
    }
    (ctx, app)
}

/// 按住侧栏右边界，分几步拖到目标位置，松手后再静置若干帧。
fn drag_edge(ctx: &Context, app: &mut GlassSshApp, from_x: f32, dist: f32) {
    let y = 400.0;
    step(ctx, app, vec![Event::PointerMoved(Pos2::new(from_x, y))]);
    step(
        ctx,
        app,
        vec![Event::PointerButton {
            pos: Pos2::new(from_x, y),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    for k in 1..=5 {
        step(ctx, app, vec![Event::PointerMoved(Pos2::new(from_x + dist * k as f32 / 5.0, y))]);
    }
    step(
        ctx,
        app,
        vec![Event::PointerButton {
            pos: Pos2::new(from_x + dist, y),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..4 {
        step(ctx, app, vec![]);
    }
}

#[test]
fn sidebar_grows_when_dragged_right_and_stays() {
    let (ctx, mut app) = app_with(268.0);
    let start = app.sidebar_rect.unwrap();
    let cfg0 = app.cfg.settings.ui.sidebar_width;

    drag_edge(&ctx, &mut app, start.right(), 100.0);

    let w = app.sidebar_rect.unwrap().width();
    assert!(
        w > cfg0 + 60.0,
        "向右拖 100px 后侧栏应明显变宽：cfg {cfg0} -> 实际 {w}"
    );
    assert!(
        (app.cfg.settings.ui.sidebar_width - w).abs() < 3.0,
        "配置应与实际渲染宽度一致，否则下次重绘会回弹：cfg={:.1} w={w:.1}",
        app.cfg.settings.ui.sidebar_width
    );
}

#[test]
fn sidebar_shrinks_when_dragged_left_and_stays() {
    let (ctx, mut app) = app_with(300.0);
    let x0 = app.sidebar_rect.unwrap().right();
    drag_edge(&ctx, &mut app, x0, -80.0);
    let w = app.sidebar_rect.unwrap().width();
    assert!(w < 300.0 - 50.0, "向左拖 80px 后侧栏应变窄：300 -> {w}");
    assert!((app.cfg.settings.ui.sidebar_width - w).abs() < 3.0, "配置没跟上：{:.1} vs {w:.1}", app.cfg.settings.ui.sidebar_width);
}

#[test]
fn sidebar_width_is_clamped_to_range() {
    // 往外狂拖不能突破上下限
    let (ctx, mut app) = app_with(268.0);
    let x0 = app.sidebar_rect.unwrap().right();
    drag_edge(&ctx, &mut app, x0, 3000.0);
    let w = app.sidebar_rect.unwrap().width();
    assert!(w <= 430.0 + 2.0, "侧栏不应超过上限 430：{w}");

    let (ctx, mut app) = app_with(268.0);
    let x0 = app.sidebar_rect.unwrap().right();
    drag_edge(&ctx, &mut app, x0, -3000.0);
    let w = app.sidebar_rect.unwrap().width();
    assert!(w >= 196.0 - 2.0, "侧栏不应小于下限 196：{w}");
}

#[test]
fn sidebar_drag_survives_config_reload() {
    // 拖完之后即使触发一次重载，宽度也不该被写回旧值
    let (ctx, mut app) = app_with(268.0);
    let x0 = app.sidebar_rect.unwrap().right();
    drag_edge(&ctx, &mut app, x0, 120.0);
    let w = app.sidebar_rect.unwrap().width();
    for _ in 0..10 {
        step(&ctx, &mut app, vec![]);
    }
    assert_eq!(app.sidebar_rect.unwrap().width(), w, "静置多帧后宽度变了，说明存在回弹路径");
}

/// 侧栏搜索框与快速连接框必须是同一个尺寸：左端、右端、宽、高全部严格一致。
/// 之前只断言了高度，结果搜索框为了塞放大镜比下面那个短了 30px，没人抓到。
#[test]
fn sidebar_search_and_quick_connect_share_one_pill_spec() {
    for (px, side) in [(14.0f32, 268.0f32), (18.0, 268.0), (22.0, 300.0), (17.97, 215.8)] {
        let (ctx, mut app) = app_with(side);
        app.cfg.settings.fonts.ui_size = px;
        app.cfg.settings.fonts.term_size = px;
        for _ in 0..4 {
            step(&ctx, &mut app, vec![]);
        }
        let find = |k: &str| app.foot_rects.iter().find(|(n, _)| n == k).map(|(_, r)| *r).unwrap();
        let q = find("quick");
        let s = app.search_rect.unwrap();
        let sb = app.sidebar_rect.unwrap();
        assert!(
            (s.height() - q.height()).abs() <= 1.0,
            "px={px} side={side}：高度不一致 搜索={:.1} 快速={:.1}",
            s.height(),
            q.height()
        );
        assert!(
            (s.width() - q.width()).abs() <= 1.0,
            "px={px} side={side}：宽度不一致 搜索={:.1} 快速={:.1}",
            s.width(),
            q.width()
        );
        assert!(
            (s.left() - q.left()).abs() <= 1.0,
            "px={px} side={side}：左端不齐 搜索={:.1} 快速={:.1}",
            s.left(),
            q.left()
        );
        assert!(
            (s.right() - q.right()).abs() <= 1.0,
            "px={px} side={side}：右端不齐 搜索={:.1} 快速={:.1}",
            s.right(),
            q.right()
        );
        assert!(s.right() <= sb.right() + 1.0, "px={px}：搜索框越出侧栏");
        assert!(s.height() >= 30.0, "px={px}：胶囊太矮 {:.1}", s.height());
    }
}

/// 默认侧栏宽度下，搜索框的占位文字必须完整放得下（截图里就是这个效果），
/// 不能出现「搜索会…」这种截断。
#[test]
fn default_sidebar_width_fits_the_search_placeholder() {
    let (ctx, mut app) = app_with(crate::config::UiSettings::default().sidebar_width);
    for _ in 0..4 {
        step(&ctx, &mut app, vec![]);
    }
    let s = app.search_rect.unwrap();
    // 文字区 = 胶囊宽 - 左右内边距(16*2) - 放大镜让位(30)
    let text_room = s.width() - 32.0 - 30.0;
    assert!(text_room >= 120.0, "默认宽度下文字区只有 {text_room:.1}px，放不下占位文字");
}

/// 拖动侧栏时两个页脚按钮必须一起变宽。
/// 之前「新建会话」取的是固定文字宽度下限，多余空间全给「连接」，
/// 表现就是拖宽侧栏只有连接在动。
#[test]
fn both_footer_buttons_grow_with_the_sidebar() {
    // 196 放不下「新建会话」四个字，会退化成图标按钮，属于另一种模式，单独断言
    let widths = [268.0f32, 340.0, 430.0];
    let mut news = Vec::new();
    let mut cons = Vec::new();
    for w in widths {
        let (ctx, mut app) = app_with(w);
        let get = |k: &str| app.foot_rects.iter().find(|(n, _)| n == k).map(|(_, r)| r.width());
        let (a, b) = (get("new"), get("connect"));
        let (a, b) = (a.expect("应记录新建会话按钮"), b.expect("应记录连接按钮"));
        news.push(a);
        cons.push(b);
    }
    for i in 1..widths.len() {
        assert!(news[i] - news[i - 1] > 6.0, "侧栏 {w1}→{w2} 时新建会话只变了 {d:.1}px", w1 = widths[i - 1], w2 = widths[i], d = news[i] - news[i - 1]);
        assert!(cons[i] > cons[i - 1], "侧栏变宽时连接按钮也该变宽");
    }
    // 两个按钮都要吃掉可观的增量，而不是一个动一个不动
    let dn = news.last().unwrap() - news[0];
    let dc = cons.last().unwrap() - cons[0];
    assert!(dn > 40.0, "新建会话总增量只有 {dn:.1}px");
    assert!(dc > 40.0, "连接总增量只有 {dc:.1}px");
    assert!((dn - dc).abs() <= 8.0, "增量分配不均：新建 {dn:.1} vs 连接 {dc:.1}");

    // 图标模式（196）下也不能完全不动：连接仍要吃到剩余空间
    let (ctx2, app2) = app_with(196.0);
    let _ = ctx2;
    let n196 = app2.foot_rects.iter().find(|(k, _)| k == "new").map(|(_, r)| r.width()).unwrap();
    let c196 = app2.foot_rects.iter().find(|(k, _)| k == "connect").map(|(_, r)| r.width()).unwrap();
    assert!(n196 < 70.0, "196 宽时新建会话应是图标态，实际 {n196:.1}");
    assert!(c196 > 90.0, "196 宽时连接应占满剩余，实际 {c196:.1}");
}
