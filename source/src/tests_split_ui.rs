//! 分屏的应用层 / 无头 UI 行为测试：真实按键走 root()，断言面板几何与焦点。

use crate::app::GlassSshApp;
use crate::config::AppConfig;
use crate::split::{Resize, Side};
use egui::{Context, Modifiers, Pos2, Rect, vec2};

pub(crate) const W: f32 = 1280.0;
pub(crate) const H: f32 = 800.0;

thread_local! {
    static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

fn step(ctx: &Context, app: &mut GlassSshApp, events: Vec<egui::Event>) {
    let t = CLOCK.with(|c| {
        let v = c.get();
        c.set(v + 1.0 / 60.0);
        v
    });
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H)));
    raw.time = Some(t);
    raw.events = events;
    app.pre_frame(ctx, t);
    let mut out = ctx.run_ui(raw, |ui| app.root(ui));
    out.textures_delta.clear();
}

fn idle(ctx: &Context, app: &mut GlassSshApp, n: usize) {
    for _ in 0..n {
        step(ctx, app, vec![]);
    }
}

fn new_app() -> (Context, GlassSshApp) {
    let ctx = Context::default();
    let app = GlassSshApp::with_config(&ctx, AppConfig::default(), None);
    (ctx, app)
}

fn mods(ctrl: bool, alt: bool, shift: bool) -> Modifiers {
    Modifiers { ctrl, alt, shift, ..Default::default() }
}

fn key(ctx: &Context, app: &mut GlassSshApp, k: egui::Key, m: Modifiers) {
    step(
        ctx,
        app,
        vec![
            egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m },
            egui::Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: m },
        ],
    );
}

fn click_at(ctx: &Context, app: &mut GlassSshApp, at: Pos2) {
    step(
        ctx,
        app,
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    step(
        ctx,
        app,
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
}

/// 用真实快捷键拆一刀（Ctrl-Shift-S = Tabby 的 split-right）。
fn split_right(ctx: &Context, app: &mut GlassSshApp) {
    key(ctx, app, egui::Key::S, mods(true, false, true));
    idle(ctx, app, 2);
}

fn split_bottom(ctx: &Context, app: &mut GlassSshApp) {
    key(ctx, app, egui::Key::D, mods(true, false, true));
    idle(ctx, app, 2);
}

#[test]
fn split_right_renders_two_panes_but_keeps_one_tab() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let before = app.tabs.len();
    assert_eq!(app.pane_rects.len(), 1, "没分屏时只应有一块面板");
    split_right(&ctx, &mut app);
    assert_eq!(app.tabs.len(), before + 1, "拆右应多出一个面板");
    assert_eq!(app.visible_tabs().len(), 1, "面板不应在标签栏里各占一格");
    assert_eq!(app.pane_rects.len(), 2, "两块面板都要被绘制");
    let a = app.pane_rects[0].1;
    let b = app.pane_rects[1].1;
    assert!(b.min.x > a.min.x + 40.0, "第二块面板应排在右侧：{:?} {:?}", a, b);
    assert!(a.width() > 100.0 && b.width() > 100.0, "两块都应有实际宽度：{:?} {:?}", a, b);
    // Tabby 的 splitTab 是复制当前标签：新面板用同一个配置文件
    assert_eq!(app.tabs[app.active].session.id, app.tabs[0].session.id);
}

#[test]
fn split_bottom_stacks_the_new_pane_below() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_bottom(&ctx, &mut app);
    assert_eq!(app.pane_rects.len(), 2);
    let a = app.pane_rects[0].1;
    let b = app.pane_rects[1].1;
    assert!(b.min.y > a.min.y + 40.0, "拆下应排在下方：{:?} {:?}", a, b);
    assert!((b.min.x - a.min.x).abs() < 1.0, "纵向拆分不应错位");
}

#[test]
fn ctrl_alt_arrow_moves_focus_between_panes() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let first = app.active;
    split_right(&ctx, &mut app);
    let second = app.active;
    assert_ne!(first, second, "拆屏后焦点应落在新面板");
    let right_focus = ctx.memory(|m| m.focused());
    key(&ctx, &mut app, egui::Key::ArrowLeft, mods(true, true, false));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.active, first, "Ctrl-Alt-Left 应把焦点送回左侧面板");
    let left_focus = ctx.memory(|m| m.focused());
    assert_ne!(left_focus, right_focus, "键盘焦点要真的换到另一个面板的终端");
    assert!(left_focus.is_some());
    key(&ctx, &mut app, egui::Key::ArrowRight, mods(true, true, false));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.active, second, "Ctrl-Alt-Right 应切回右侧面板");

    // 反证：单面板时方向导航无处可去
    let (ctx2, mut app2) = new_app();
    idle(&ctx2, &mut app2, 2);
    key(&ctx2, &mut app2, egui::Key::ArrowRight, mods(true, true, false));
    idle(&ctx2, &mut app2, 1);
    assert_eq!(app2.active, 0, "没有分屏时不应乱切焦点");
}

#[test]
fn pane_nav_brackets_cycle_and_goto_targets_a_specific_pane() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_right(&ctx, &mut app);
    key(&ctx, &mut app, egui::Key::D, mods(true, false, true));
    idle(&ctx, &mut app, 2);
    let panes = app.panes(app.active);
    assert_eq!(panes.len(), 3, "应为三个面板");
    // 从第 3 个往前跳
    key(&ctx, &mut app, egui::Key::OpenBracket, mods(true, true, false));
    idle(&ctx, &mut app, 1);
    assert_eq!(app.tabs[app.active].id, panes[1], "Ctrl-Alt-[ 应切到上一个面板");
    key(&ctx, &mut app, egui::Key::CloseBracket, mods(true, true, false));
    idle(&ctx, &mut app, 1);
    assert_eq!(app.tabs[app.active].id, panes[2], "Ctrl-Alt-] 应切回下一个面板");
    key(&ctx, &mut app, egui::Key::Num1, mods(true, true, false));
    idle(&ctx, &mut app, 1);
    assert_eq!(app.tabs[app.active].id, panes[0], "Ctrl-Alt-1 应直达第 1 个面板");
}

#[test]
fn maximize_pane_fills_the_center_and_restores_afterwards() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_right(&ctx, &mut app);
    let two = app.pane_rects.clone();
    assert_eq!(two.len(), 2);
    key(&ctx, &mut app, egui::Key::Enter, mods(true, true, false));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.pane_rects.len(), 1, "最大化后只画当前面板");
    assert!(
        app.pane_rects[0].1.width() > two[0].1.width() + 1.0,
        "最大化应占满整块区域：{:?}",
        app.pane_rects[0].1
    );
    key(&ctx, &mut app, egui::Key::Enter, mods(true, true, false));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.pane_rects.len(), 2, "再按一次应恢复分屏");
}

#[test]
fn pane_resize_step_changes_widths_and_equalize_resets_them() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_right(&ctx, &mut app);
    // Tabby 的 resizePane 调的是“当前聚焦面板”的占比
    let focused = app.tabs[app.active].id;
    let w0 = app.pane_rects.iter().find(|(i, _)| *i == app.active).map(|(_, r)| r.width()).unwrap();
    key(&ctx, &mut app, egui::Key::ArrowRight, mods(true, true, true));
    idle(&ctx, &mut app, 2);
    let w1 = app.pane_rects.iter().find(|(i, _)| *i == app.active).map(|(_, r)| r.width()).unwrap();
    assert!(app.tab_index(focused).is_some());
    assert!(w1 > w0 + 1.0, "Ctrl-Alt-Shift-Right 应把聚焦面板加宽：{w0} -> {w1}");
    let inner = 1280.0 - 8.0 - 16.0;
    // 占比加 0.1 后总和不等于 1，实际宽度增幅约为 9%（Tabby 同样不重新归一化）
    assert!(w1 - w0 > inner * 0.03, "步长应按 paneResizeStep=0.1 生效：{:?}", w1 - w0);
    assert!(app.resize_pane(Resize::H), "再加宽一次仍应有效");
    app.equalize_panes();
    idle(&ctx, &mut app, 2);
    let a = app.pane_rects[0].1.width();
    let b = app.pane_rects[1].1.width();
    assert!((a - b).abs() < 1.5, "等分后两块宽度应一致：{a} vs {b}");
}

#[test]
fn closing_panes_dissolves_the_group() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    let host_id = app.tabs[0].id;
    split_right(&ctx, &mut app);
    key(&ctx, &mut app, egui::Key::ArrowLeft, mods(true, true, false));
    idle(&ctx, &mut app, 1);
    key(&ctx, &mut app, egui::Key::D, mods(true, false, true));
    idle(&ctx, &mut app, 2);
    assert_eq!(app.pane_rects.len(), 3, "两刀之后应有三块面板");
    for _ in 0..2 {
        // 每次都挑一个“面板”（非宿主）来关，避免整组被关掉
        let victim = app
            .panes(app.active)
            .into_iter()
            .filter(|id| *id != host_id)
            .next()
            .and_then(|id| app.tab_index(id))
            .expect("应还剩面板可关");
        app.close_tab(&ctx, victim);
        idle(&ctx, &mut app, 2);
    }
    let left = app.tab_index(host_id).expect("宿主应还在");
    assert!(app.tabs[left].split.is_none(), "只剩一个面板时应退回普通标签");
    assert!(app.tabs[left].in_group.is_none());
    assert_eq!(app.visible_tabs().len(), 1);
    assert_eq!(app.pane_rects.len(), 1, "不应留下空面板");
    assert!(app.pane_rects[0].1.width() > 400.0, "还原后应占满区域");
    // 反证：组里不该再残留隐藏标签
    assert!(app.tabs.iter().all(|t| t.in_group.is_none()), "所有残留标签都应回到标签栏");
}

#[test]
fn closing_the_tab_closes_every_pane_in_its_group() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_right(&ctx, &mut app);
    split_bottom(&ctx, &mut app);
    assert_eq!(app.tabs.len(), 3, "预览标签 + 两块面板");
    app.close_tab(&ctx, 0);
    idle(&ctx, &mut app, 2);
    // 关掉分屏标签本身 = 整组关掉；最后一个标签消失时会回落成一个新的预览标签
    assert_eq!(app.tabs.len(), 1, "整组应一起关闭");
    assert!(app.tabs[0].in_group.is_none() && app.tabs[0].split.is_none());
    assert!(app.tabs[0].preview);
}

#[test]
fn split_menu_items_are_clickable_in_the_tab_menu() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.tab_menu = Some(0);
    app.tab_menu_anchor = Some(Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    idle(&ctx, &mut app, 2);
    // 与 ui.rs 一致：菜单矩形 top = anchor.bottom + 2
    // 菜单高度会随条目数自适应，直接用上一帧记录的真实矩形，不再硬编码
    let menu = app.menu_rect.unwrap_or_else(|| Rect::from_min_size(Pos2::new(300.0, 72.0), egui::vec2(232.0, 604.0)));
    // “拆到右边”是第 9 行（前 8 行是原有项，8px 内边距 + 每行 24px + 分隔线）
    let mut hit = false;
    let mut y = menu.top() + 12.0;
    while y < menu.bottom() - 6.0 && !hit {
        app.tab_menu = Some(0);
        app.tab_menu_anchor = Some(Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
        app.tab_menu_fresh = 3;
        idle(&ctx, &mut app, 1);
        click_at(&ctx, &mut app, Pos2::new(menu.center().x, y));
        idle(&ctx, &mut app, 1);
        // 点到别的项会弹出对应面板，清掉再继续扫下一行
        app.renaming = None;
        app.paste_confirm = None;
        app.close_confirm = None;
        // 只认“确实分了屏”的行（复制标签也会加标签数，不能当命中）
        hit = app.pane_host_index(app.active).is_some() && app.panes(app.active).len() >= 2;
        if hit {
            break;
        }
        y += 6.0;
    }
    assert!(hit, "标签菜单里应能点到分屏项");
    assert_eq!(app.pane_rects.len(), 2);
}

#[test]
fn saved_layout_profile_reopens_the_same_number_of_panes() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    split_right(&ctx, &mut app);
    split_bottom(&ctx, &mut app);
    assert_eq!(app.panes(app.active).len(), 3);
    // 走一遍命名框
    app.tab_menu = Some(0);
    app.tab_menu_anchor = Some(Rect::from_min_size(Pos2::new(300.0, 40.0), egui::vec2(160.0, 30.0)));
    app.tab_menu_fresh = 3;
    idle(&ctx, &mut app, 1);
    app.tab_action(&ctx, crate::app::TabAct::SaveLayout);
    idle(&ctx, &mut app, 1);
    assert!(app.layout_naming, "菜单项应弹出命名框");
    app.layout_draft = "三屏布局".into();
    idle(&ctx, &mut app, 1);
    // 命名框里按回车即提交（Tabby 的 save-layout 弹窗）
    app.save_layout_as_profile(&app.layout_draft.clone());
    assert!(app.layout_naming, "命名框应仍在（未被自动关闭）");
    let idx = app.cfg.sessions.iter().position(|s| s.name == "三屏布局").expect("应生成配置文件");
    assert!(!app.cfg.sessions[idx].layout.is_empty(), "布局形状要写进配置");
    let shape = app.cfg.sessions[idx].layout.clone();
    // 用它重新打开：应还原成三个面板
    app.open_session(idx);
    idle(&ctx, &mut app, 3);
    let host = app.pane_host_index(app.active).expect("新开的标签应在分屏组里");
    assert_eq!(app.tabs[host].split.as_ref().unwrap().root.count(), 3, "应按存的布局铺三个面板：{shape}");
    assert_eq!(app.pane_rects.len(), 3);
}

#[test]
fn split_pane_without_a_session_still_duplicates_the_preview() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    // 预览标签没有连接：拆屏后两块都是预览，不应报错也不应发起连接
    let idx = app.split_pane(Side::Right).expect("应拆出面板");
    idle(&ctx, &mut app, 2);
    assert!(app.tabs[idx].preview, "预览的分屏面板仍是预览");
    assert_eq!(app.pane_rects.len(), 2);
}

// -------------------------------------------------- 分隔条鼠标拖动

/// 在 (x,y) 按住，然后按 `path` 依次移动，最后松开。
fn drag(ctx: &Context, app: &mut GlassSshApp, from: egui::Pos2, path: &[f32], vertical: bool) {
    step(ctx, app, vec![egui::Event::PointerMoved(from)]);
    step(
        ctx,
        app,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
    );
    for d in path {
        let p = if vertical { egui::Pos2::new(from.x, from.y + d) } else { egui::Pos2::new(from.x + d, from.y) };
        step(ctx, app, vec![egui::Event::PointerMoved(p)]);
    }
    step(
        ctx,
        app,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    idle(ctx, app, 2);
}

#[test]
fn dragging_the_vertical_spanner_widens_the_left_pane() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.split_pane(Side::Right);
    idle(&ctx, &mut app, 3);
    let before: Vec<f32> = app.pane_rects.iter().map(|(_, r)| r.width()).collect();
    assert_eq!(before.len(), 2, "应已左右拆成两块面板");
    let (_, a) = app.pane_rects[0];
    let (_, b) = app.pane_rects[1];
    let x = (a.right() + b.left()) * 0.5;
    let y = a.center().y;

    drag(&ctx, &mut app, egui::Pos2::new(x, y), &[10.0, 40.0, 90.0, 140.0], false);

    let after: Vec<f32> = app.pane_rects.iter().map(|(_, r)| r.width()).collect();
    assert!(
        after[0] > before[0] + 40.0,
        "向右拖分隔条应把左侧面板加宽：before={before:?} after={after:?}"
    );
    assert!(after[1] < before[1] - 20.0, "右侧面板应相应变窄：before={before:?} after={after:?}");
}

#[test]
fn dragging_the_horizontal_spanner_heightens_the_top_pane() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.split_pane(Side::Bottom);
    idle(&ctx, &mut app, 3);
    let before: Vec<f32> = app.pane_rects.iter().map(|(_, r)| r.height()).collect();
    assert_eq!(before.len(), 2);
    let (_, a) = app.pane_rects[0];
    let (_, b) = app.pane_rects[1];
    let y = (a.bottom() + b.top()) * 0.5;

    drag(&ctx, &mut app, egui::Pos2::new(a.center().x, y), &[12.0, 50.0, 110.0], true);

    let after: Vec<f32> = app.pane_rects.iter().map(|(_, r)| r.height()).collect();
    assert!(
        after[0] > before[0] + 40.0,
        "向下拖分隔条应把上方面板加高：before={before:?} after={after:?}"
    );
}

#[test]
fn spanner_drag_is_reversible_and_keeps_ratios_in_range() {
    let (ctx, mut app) = new_app();
    idle(&ctx, &mut app, 2);
    app.split_pane(Side::Right);
    idle(&ctx, &mut app, 3);
    let (_, a) = app.pane_rects[0];
    let (_, b) = app.pane_rects[1];
    let x0 = (a.right() + b.left()) * 0.5;
    let y = a.center().y;
    let start = app.pane_rects[0].1.width();

    drag(&ctx, &mut app, egui::Pos2::new(x0, y), &[60.0, 60.0], false);
    let widened = app.pane_rects[0].1.width();
    // 反向拖回去
    let (_, a2) = app.pane_rects[0];
    let (_, b2) = app.pane_rects[1];
    let x1 = (a2.right() + b2.left()) * 0.5;
    drag(&ctx, &mut app, egui::Pos2::new(x1, y), &[-60.0, -60.0], false);
    let back = app.pane_rects[0].1.width();

    assert!(widened > start, "拖动应生效：start={start} widened={widened}");
    assert!((back - start).abs() < 30.0, "反向拖动应能拖回来：start={start} back={back}");
    for (_, r) in &app.pane_rects {
        assert!(r.width() > 1.0 && r.width().is_finite(), "占比不能拖出非法宽度：{:?}", app.pane_rects);
    }
}
