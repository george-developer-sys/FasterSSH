//! 布局回归：汉堡按钮垂直居中、快速连接两端对齐、标签菜单不溢出。

use crate::app::GlassSshApp;
use crate::config::AppConfig;
use crate::tests_ui::{idle, key, new_app, step_size, H};
use egui::{Context, Modifiers, Rect, Vec2};

fn covers(outer: Rect, inner: Rect) -> bool {
    inner.left() >= outer.left() - 0.6
        && inner.right() <= outer.right() + 0.6
        && inner.top() >= outer.top() - 0.6
        && inner.bottom() <= outer.bottom() + 0.6
}

#[test]
fn hamburger_button_is_vertically_centered_in_the_tab_strip() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 3);
    let strip = app.tab_bar_rect.expect("标签条矩形应被记录");
    let btn = app.hamburger_rect.expect("汉堡按钮矩形应被记录");
    let off = (btn.center().y - strip.center().y).abs();
    assert!(off <= 1.0, "汉堡按钮应垂直居中于标签条，偏差 {off:.1} px（按钮 {:?} / 条 {:?}）", btn, strip);
    // 反证：贴顶的话偏差会是 (条高-按钮高)/2 ≈ 6 px
    assert!(off < (strip.height() - btn.height()) * 0.5 - 1.0, "不应仍贴着上边：偏差 {off:.1}");
}

#[test]
fn quick_connect_box_aligns_with_the_buttons_below_it() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 3);
    let g = |n: &str| app.foot_rects.iter().find(|(k, _)| k == n).map(|(_, r)| *r).expect("控件矩形应在");
    let quick = g("quick");
    let connect = g("connect");
    let newb = g("new");
    assert!((quick.left() - connect.left()).abs() <= 1.0, "左端应齐平：{} vs {}", quick.left(), connect.left());
    assert!(newb.width() >= 50.0, "新建会话按钮文字被截断：{newb:?}");
    assert!((connect.top() - newb.top()).abs() < 1.0, "两个按钮应排在同一行：{connect:?} {newb:?}");
    assert!(quick.width() >= connect.width() + newb.width(), "输入框应铺满整行宽度");
    assert!(connect.right() <= newb.left() + 1.0, "两个按钮不应重叠：{connect:?} {newb:?}");
    // 底部区不得超出侧栏（118 固定高度在字号变大时会把按钮挤到框外）
    let side = app.sidebar_rect.expect("侧栏矩形应被记录");
    assert!(newb.bottom() <= side.bottom() + 1.0, "新建会话按钮溢出侧栏底部：{newb:?} vs {side:?}");
}

#[test]
fn tab_menu_items_all_fit_inside_the_panel() {
    let (ctx, mut app) = new_app();
    // 用真实快捷键新建几个标签，再打开“…”菜单
    key(&ctx, &mut app, egui::Key::T, Modifiers { ctrl: true, shift: true, ..Default::default() });
    idle(&ctx, &mut app, 2);
    app.tab_menu = Some(0);
    app.tab_menu_anchor = Some(Rect::from_min_size(egui::Pos2::new(120.0, 40.0), Vec2::new(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    idle(&ctx, &mut app, 2);
    let panel = app.menu_rect.expect("菜单矩形应被记录");
    assert!(!app.menu_item_rects.is_empty(), "菜单项应被渲染");
    let outside: Vec<&String> = app
        .menu_item_rects
        .iter()
        .filter(|(_, r)| !covers(panel, *r))
        .map(|(n, _)| n)
        .collect();
    assert!(outside.is_empty(), "有菜单项画到框外：{:?}（面板 {:?}）", outside, panel);
    assert!(panel.bottom() <= H + 0.5, "菜单不应超出窗口底部：{:?}", panel);
    assert!(panel.top() >= -0.5, "菜单不应超出窗口顶部：{:?}", panel);
}

#[test]
fn tab_menu_stays_on_screen_in_a_short_window() {
    let ctx = Context::default();
    let mut app = GlassSshApp::with_config(&ctx, AppConfig::default(), None);
    let small = Vec2::new(900.0, 420.0);
    step_size(&ctx, &mut app, small, vec![]);
    step_size(&ctx, &mut app, small, vec![]);
    app.tab_menu = Some(0);
    app.tab_menu_anchor = Some(Rect::from_min_size(egui::Pos2::new(80.0, 380.0), Vec2::new(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    for _ in 0..2 {
        step_size(&ctx, &mut app, small, vec![]);
    }
    let panel = app.menu_rect.expect("菜单矩形应被记录");
    assert!(panel.bottom() <= 420.0 + 0.5, "矮窗口里菜单必须收进可视区：{:?}", panel);
    assert!(panel.top() >= -0.5, "菜单位置应被夹紧在屏幕内：{:?}", panel);
    assert!(panel.height() >= 200.0, "菜单至少应能显示若干项，剩下的靠滚动到达：{:?}", panel);
    assert!(!app.menu_item_rects.is_empty(), "菜单项应被渲染");
    // 第一项必须在面板内（超出部分由 ScrollArea 裁剪，可滚动到达）
    let first = app.menu_item_rects[0].1;
    assert!(covers(panel, first), "首项就溢出说明没有正确裁剪：{:?} vs {:?}", first, panel);
    let inside = app.menu_item_rects.iter().filter(|(_, r)| covers(panel, *r)).count();
    assert!(inside >= 5, "一屏至少能直接点到 5 项，实测 {inside} 项（面板 {:?}）", panel);
}
