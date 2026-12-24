//! 标签拖出成窗（Tabby 的 tabDrag + hostWindow）的行为测试。

use crate::app::{DetachShare, GlassSshApp, Overlay};
use crate::tests_ui::{idle, new_app, step};
use egui::{Context, Event, Modifiers, PointerButton, Pos2};
use std::sync::{Arc, Mutex};

fn two_tabs() -> (Context, GlassSshApp) {
    let (ctx, mut app) = new_app();
    app.open_blank("预览");
    app.open_blank("预览");
    idle(&ctx, &mut app, 2);
    (ctx, app)
}

/// 模拟一次拖拽：按下 → 移动到目标点 → 松开。
fn drag_to(ctx: &Context, app: &mut GlassSshApp, from: Pos2, to: Pos2) {
    step(ctx, app, vec![Event::PointerMoved(from)]);
    step(ctx, app, vec![Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
    step(ctx, app, vec![Event::PointerMoved(to)]);
    step(ctx, app, vec![Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
    idle(ctx, app, 2);
}

#[test]
fn detaching_a_tab_creates_its_own_viewport_window() {
    let (ctx, mut app) = two_tabs();
    let id = app.tabs[1].id;
    app.tabs[1].term.vt.feed(b"detached-output-marker\n");
    idle(&ctx, &mut app, 2);
    assert!(app.detach_tab(1), "普通标签应能拖出成窗");
    assert!(app.is_detached(id));
    assert!(!app.visible_tabs().contains(&1), "拖出去的标签不该再占标签栏位置：{:?}", app.visible_tabs());
    let share = app.detach_share(id).expect("应有共享状态");
    idle(&ctx, &mut app, 3);
    let published = share.lines.lock().unwrap().clone();
    let actual: Vec<String> = app.tabs[1].term.vt.grid.text_lines(400).into_iter().map(|(_, t)| t).collect();
    assert_eq!(published, actual, "独立窗口必须发布与该标签终端完全相同的画面");
    assert!(published.len() > 5, "画面不该是空的：{published:?}");
    assert_eq!(*share.title.lock().unwrap(), app.tab_title(1), "标题要跟随标签名");
}

#[test]
fn detached_input_queue_is_drained_each_frame() {
    let (ctx, mut app) = two_tabs();
    app.detach_tab(1);
    let id = app.tabs[1].id;
    let share = app.detach_share(id).expect("共享状态应在");
    {
        let mut q = share.input.lock().unwrap();
        q.extend_from_slice(b"typed-in-child");
    }
    idle(&ctx, &mut app, 2);
    assert!(share.input.lock().unwrap().is_empty(), "主窗口每帧要把独立窗口的键入取走，避免重复发送");
    // 反证：没有连接的本机预览终端不会计发送字节（真正送远端由 flow 测试覆盖）
    assert_eq!(app.tabs[1].term.tx_bytes, 0);
}

#[test]
fn recall_button_puts_the_tab_back_in_the_bar() {
    let (ctx, mut app) = two_tabs();
    app.detach_tab(1);
    let id = app.tabs[1].id;
    let share = app.detach_share(id).unwrap();
    *share.recall.lock().unwrap() = true;
    idle(&ctx, &mut app, 2);
    assert!(!app.is_detached(id), "点“收回”后标签应回到标签栏");
    assert!(app.visible_tabs().contains(&1));
    assert!(app.detach_share(id).is_none(), "收回后不该残留共享状态");
}

#[test]
fn dragging_a_tab_below_the_bar_detaches_it() {
    let (ctx, mut app) = two_tabs();
    idle(&ctx, &mut app, 2);
    let (_i, r) = app.tab_rects.iter().find(|(i, _)| *i == 1).copied().expect("应有第二个标签的矩形");
    let below = Pos2::new(r.center().x, r.center().y + 120.0);
    drag_to(&ctx, &mut app, r.center(), below);
    assert_eq!(app.detached.len(), 1, "拖到标签栏外应独立成窗");
    // 反证：在标签栏内拖动只是重排，不会开窗
    let (ctx2, mut app2) = two_tabs();
    idle(&ctx2, &mut app2, 2);
    let rects = app2.tab_rects.clone();
    let a = rects[0].1.center();
    let b = rects.get(1).map(|(_, r)| r.center()).unwrap_or(a);
    drag_to(&ctx2, &mut app2, a, b);
    assert!(app2.detached.is_empty(), "栏内拖动不应拖出新窗口");
}

#[test]
fn start_page_and_split_panes_refuse_to_detach() {
    let (ctx, mut app) = new_app();
    app.cfg.settings.ui.start_page = true;
    app.tabs.clear();
    app.apply_startup_page();
    idle(&ctx, &mut app, 2);
    let sp = app.tabs.iter().position(|t| t.start_page).expect("应有起始页标签");
    assert!(!app.detach_tab(sp), "起始页不该能被拖成窗口");
    assert!(app.detached.is_empty());

    // 分屏面板同理
    let (ctx2, mut app2) = two_tabs();
    idle(&ctx2, &mut app2, 2);
    app2.split_pane(crate::split::Side::Right);
    idle(&ctx2, &mut app2, 2);
    let pane = app2.tabs.len() - 1;
    assert!(app2.tabs[pane].in_group.is_some(), "应确实是个面板");
    assert!(!app2.detach_tab(pane), "组内面板不该单独拖出成窗");
    assert!(app2.detached.is_empty());
}

#[test]
fn detached_window_resize_drives_the_remote_geometry() {
    let (ctx, mut app) = two_tabs();
    app.detach_tab(1);
    let id = app.tabs[1].id;
    let share = app.detach_share(id).expect("共享状态应在");
    let (c0, r0) = (app.tabs[1].term.cols(), app.tabs[1].term.rows());
    assert!(!*share.recall.lock().unwrap(), "刚拖出时不该被标记为收回");
    assert!(share.size.lock().unwrap().iter().all(|v| *v > 0.0), "独立窗口尺寸要被发布出来");
    idle(&ctx, &mut app, 2);
    let (c1, r1) = (app.tabs[1].term.cols(), app.tabs[1].term.rows());
    assert!((c1, r1) != (c0, r0), "独立窗口应把自己区域的行列同步给该终端：{c0}x{r0} -> {c1}x{r1}");
    // 换算函数本身要单调，且与主终端同一套度量
    let small = crate::app::grid_size_for(600.0, 300.0, 8.0, 18.0, 44.0);
    let big = crate::app::grid_size_for(1600.0, 1000.0, 8.0, 18.0, 44.0);
    assert!(big.0 > small.0 && big.1 > small.1, "窗口越大行列应越多：{small:?} {big:?}");
    let tiny = crate::app::grid_size_for(10.0, 10.0, 8.0, 18.0, 44.0);
    assert_eq!(tiny, (2, 2), "再小也要留 2x2，不能算出 0 行列");
}

#[test]
fn menu_action_detaches_and_reattaches_the_same_tab() {
    let (ctx, mut app) = two_tabs();
    app.tab_menu = Some(1);
    app.tab_action(&ctx, crate::app::TabAct::DetachWindow);
    idle(&ctx, &mut app, 2);
    assert_eq!(app.detached.len(), 1, "菜单项应能拖出成窗");
    let id = app.tabs[1].id;
    app.tab_menu = Some(1);
    app.tab_action(&ctx, crate::app::TabAct::DetachWindow);
    idle(&ctx, &mut app, 2);
    assert!(app.detached.is_empty() && !app.is_detached(id), "再点一次应收回");
}

#[test]
fn closing_a_detached_tab_removes_its_share() {
    let (ctx, mut app) = two_tabs();
    app.detach_tab(1);
    let id = app.tabs[1].id;
    assert!(app.detach_share(id).is_some());
    app.close_tab(&ctx, 1);
    idle(&ctx, &mut app, 2);
    assert!(app.detach_share(id).is_none(), "标签关掉后共享状态要一并清掉");
    assert!(!app.is_detached(id));
}

#[test]
fn detach_share_is_send_across_threads() {
    // show_viewport_deferred 的闭包必须是 'static + Send + Sync，这里做个静态断言式的使用
    let share: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
    let s2 = share.clone();
    std::thread::spawn(move || {
        let _g = s2.lock().unwrap();
    })
    .join()
    .unwrap();
    let d: Arc<DetachShare> = DetachShare::new();
    let d2 = d.clone();
    std::thread::spawn(move || {
        *d2.title.lock().unwrap() = "child".into();
        let _ = d2.size;
        let _ = d2.modes;
    })
    .join()
    .unwrap();
    assert_eq!(*d.title.lock().unwrap(), "child");
    let _ = Overlay::None;
}
