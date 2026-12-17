//! 分屏树的纯逻辑测试：逐条对照 Tabby `splitTab.component.ts` 的 SplitContainer 行为。

use crate::split::{Container, Item, Orient, Resize, Side};
use egui::{pos2, Rect};

fn area(r: Rect) -> (f32, f32, f32, f32) {
    (r.min.x, r.min.y, r.max.x, r.max.y)
}

fn rect_full() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0))
}

fn leaf(t: usize) -> Item {
    Item::Leaf(t)
}

#[test]
fn split_right_places_the_new_pane_on_the_right() {
    let mut c = Container::single(1);
    assert!(c.insert(leaf(2), Some(1), Side::Right));
    assert_eq!(c.tabs(), vec![1, 2]);
    let rs = c.rects(rect_full(), 0.0);
    assert_eq!(rs.len(), 2);
    assert_eq!(rs[0].0, 1);
    assert_eq!(rs[1].0, 2);
    let a = rs[0].1;
    let b = rs[1].1;
    assert_eq!(a.min.x, 0.0);
    // 2 号面板在右边，且各占一半
    assert!(b.min.x >= a.max.x - 0.1, "拆右后第二个面板应在右侧：{:?} {:?}", area(a), area(b));
    assert!((a.width() - b.width()).abs() < 0.5);
    assert_eq!(c.container_at(&[]).orient, Orient::H);
}

#[test]
fn split_left_inserts_before_the_reference_pane() {
    let mut c = Container::single(1);
    assert!(c.insert(leaf(2), Some(1), Side::Left));
    assert_eq!(c.tabs(), vec![2, 1], "拆到左边应排在前面（Tabby 的 'tl'.includes(side)）");
    let rs = c.rects(rect_full(), 0.0);
    assert_eq!(rs[0].0, 2);
    assert!(rs[0].1.min.x < rs[1].1.min.x);
}

#[test]
fn split_bottom_then_right_makes_an_l_shape() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Bottom);
    c.insert(leaf(3), Some(2), Side::Right);
    assert_eq!(c.tabs(), vec![1, 2, 3]);
    let rs = c.rects(rect_full(), 0.0);
    let g = |t: usize| rs.iter().find(|(i, _)| *i == t).unwrap().1;
    // 1 在上，2/3 在下且左右并排
    assert!(g(2).min.y >= g(1).max.y - 0.1, "2 号应在 1 号下方");
    assert!(g(3).min.x >= g(2).max.x - 0.1, "3 号应在 2 号右方");
    assert!(g(3).min.y >= g(1).max.y - 0.1);
}

#[test]
fn same_orientation_splits_are_flattened() {
    // Tabby 的 normalize：同方向的嵌套容器会被摊平，避免无意义的层级
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    c.insert(leaf(3), Some(2), Side::Right);
    let root = c.container_at(&[]);
    assert_eq!(root.children.len(), 3, "连续拆右应摊平成三个子项");
    assert_eq!(c.tabs(), vec![1, 2, 3]);
    let total: f32 = root.ratios.iter().sum();
    assert!((total - 1.0).abs() < 1e-4, "占比之和必须是 1，实际 {total}");
}

#[test]
fn equalize_makes_every_pane_the_same_size() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    // 人为拉开比例
    c.resize(1, Resize::H, 0.3);
    let before = c.rects(rect_full(), 0.0);
    assert!((before[0].1.width() - before[1].1.width()).abs() > 10.0);
    c.equalize();
    let after = c.rects(rect_full(), 0.0);
    assert!((after[0].1.width() - after[1].1.width()).abs() < 0.5, "等分后宽度应一致");
}

#[test]
fn resize_only_touches_the_matching_orientation() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Bottom);
    // 纯上下分屏里调“宽度”无处可去 —— 反证：必须返回 false 且几何不变
    let h_before = c.rects(rect_full(), 0.0)[0].1.height();
    assert!(!c.resize(1, Resize::H, 0.2), "没有横向容器时不应成功");
    assert_eq!(c.rects(rect_full(), 0.0)[0].1.height(), h_before);
    // 纵向可以
    assert!(c.resize(1, Resize::V, 0.2));
    let rs = c.rects(rect_full(), 0.0);
    assert!(rs[0].1.height() > h_before + 0.1, "1 号面板应变高");
    assert!(rs[1].1.height() < h_before - 0.1, "2 号面板应变矮");
}

#[test]
fn resize_is_clamped_and_reports_failure() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    assert!(c.resize(1, Resize::H, 0.4));
    // 再想超过 1 就失败（Tabby 的 updatedRatio > 1 直接 return，不改几何）
    let before = c.rects(rect_full(), 0.0)[0].1.width();
    assert!(!c.resize(1, Resize::H, 0.4), "占比不能越过 1");
    assert_eq!(c.rects(rect_full(), 0.0)[0].1.width(), before, "失败时不应改动布局");
    let r = c.rects(rect_full(), 0.0)[0].1;
    assert!(r.width() <= 800.0 + 0.01);
}

#[test]
fn navigation_picks_the_nearest_pane_in_that_direction() {
    // 2x2：先左右拆，再各自上下拆
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    c.insert(leaf(3), Some(1), Side::Bottom);
    c.insert(leaf(4), Some(2), Side::Bottom);
    let g = crate::split::unit_rect();
    let rs = c.rects(g, 0.0);
    let got = |t: usize| rs.iter().find(|(i, _)| *i == t).unwrap().1;
    assert!(got(3).min.y >= got(1).max.y - 0.1 && got(4).min.y >= got(2).max.y - 0.1, "应铺成 2x2");
    // 1 在左上：右邻是 2，下邻是 3
    assert_eq!(c.nearest_in_direction(1, Side::Right, g, 0.0), Some(2));
    assert_eq!(c.nearest_in_direction(1, Side::Bottom, g, 0.0), Some(3));
    // 4 在右下：左邻 3，上邻 2
    assert_eq!(c.nearest_in_direction(4, Side::Left, g, 0.0), Some(3));
    assert_eq!(c.nearest_in_direction(4, Side::Top, g, 0.0), Some(2));
    // 反证：1 的左边/上边没有面板
    assert_eq!(c.nearest_in_direction(1, Side::Left, g, 0.0), None);
    assert_eq!(c.nearest_in_direction(1, Side::Top, g, 0.0), None);
}

#[test]
fn removing_a_pane_collapses_the_group() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    c.insert(leaf(3), Some(2), Side::Right);
    let fb = c.remove(2).expect("应给出下一个焦点");
    assert_eq!(c.tabs(), vec![1, 3]);
    assert!(fb == 1 || fb == 3, "焦点回退应在剩余面板里，实际 {fb}");
    let total: f32 = c.container_at(&[]).ratios.iter().sum();
    assert!((total - 1.0).abs() < 1e-4, "删掉面板后占比要重新归一化");
    assert!(c.remove(1).is_some());
    assert_eq!(c.tabs(), vec![3]);
    // 只剩一个时必须塌成单叶，否则渲染会算出空面板
    let rs = c.rects(rect_full(), 0.0);
    assert_eq!(rs.len(), 1);
    assert!((rs[0].1.width() - 800.0).abs() < 0.5);
}

#[test]
fn layout_shape_survives_encode_decode_and_can_be_refilled() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    c.insert(leaf(3), Some(2), Side::Bottom);
    let text = c.encode();
    let shape = Container::decode(&text).expect("形状应能解析回来");
    assert_eq!(shape.count(), 3, "布局形状应有三个面板");
    // 形状本身不含标签 id，铺新标签时才填 id
    let filled = Container::with_tabs(&shape, &[7, 8, 9]).expect("应按顺序填入面板");
    assert_eq!(filled.tabs(), vec![7, 8, 9]);
    let rs = filled.rects(rect_full(), 0.0);
    assert_eq!(rs.len(), 3);
    // 结构一致：8 在 7 右侧，9 在 8 下方
    let g = |t: usize| rs.iter().find(|(i, _)| *i == t).unwrap().1;
    assert!(g(8).min.x >= g(7).max.x - 0.1);
    assert!(g(9).min.y >= g(8).max.y - 0.1);
    // 反证：面板数量不够时不能铺
    assert!(Container::with_tabs(&shape, &[1, 2]).is_none());
    assert!(Container::decode("不是布局").is_none());
}

#[test]
fn insert_rejects_unknown_reference_pane() {
    let mut c = Container::single(1);
    assert!(!c.insert(leaf(9), Some(42), Side::Right), "relative 不存在时不应改动树");
    assert_eq!(c.tabs(), vec![1]);
}

#[test]
fn gap_between_panes_is_reserved_for_the_spanner() {
    let mut c = Container::single(1);
    c.insert(leaf(2), Some(1), Side::Right);
    let gap = 6.0;
    let rs = c.rects(rect_full(), gap);
    assert!(rs[1].1.min.x - rs[0].1.max.x > gap - 0.01, "面板之间要留出拖条");
    let total = rs[0].1.width() + rs[1].1.width();
    assert!((total - (800.0 - gap)).abs() < 0.5, "两侧宽度加上拖条应等于总宽");
}
