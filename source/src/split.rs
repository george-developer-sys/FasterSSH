//! 分屏容器：逐条对齐 Tabby `tabby-core/src/components/splitTab.component.ts` 里的
//! `SplitContainer`（orientation / children / ratios + normalize / equalize / add /
//! removeTab / resizePane / getNearestPaneInDirection）。
//!
//! 叶子存的是标签 id，几何由 `rects()` 算出，无头测试可以直接断言坐标。

use egui::{Pos2, Rect};

/// 分栏拖条宽度（面板之间的间隔）。
pub const SPANNER: f32 = 6.0;

/// 归一化坐标系里的整块区域：方向判定只看相对位置，用单位矩形即可。
pub fn unit_rect() -> Rect {
    Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0))
}

/// 子项排列方向：H = 左右排开，V = 上下排开。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orient {
    H,
    V,
}

/// 插入方向（Tabby 的 'l' | 'r' | 't' | 'b'）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub fn orient(self) -> Orient {
        match self {
            Side::Left | Side::Right => Orient::H,
            Side::Top | Side::Bottom => Orient::V,
        }
    }

    /// Tabby: `'tl'.includes(side)` —— 上/左意味着插在前面。
    pub fn inserts_before(self) -> bool {
        matches!(self, Side::Top | Side::Left)
    }
}

/// 缩放方向（Tabby 的 'h' | 'v' | 'dh' | 'dv'）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resize {
    /// 变宽（横向容器的占比加大）
    H,
    /// 变高
    V,
    DH,
    DV,
}

#[derive(Clone, Debug)]
pub enum Item {
    Leaf(usize),
    Container(Container),
}

impl Item {
    pub fn tabs(&self, into: &mut Vec<usize>) {
        match self {
            Item::Leaf(t) => into.push(*t),
            Item::Container(c) => c.all_tabs(into),
        }
    }

}

#[derive(Clone, Debug)]
pub struct Container {
    pub orient: Orient,
    pub children: Vec<Item>,
    /// 每个子项的相对占比，总和为 1
    pub ratios: Vec<f32>,
}

impl Container {
    /// 只有一个叶子的容器（Tabby 的 root 初始形态）。
    pub fn single(tab: usize) -> Self {
        Container { orient: Orient::H, children: vec![Item::Leaf(tab)], ratios: vec![1.0] }
    }

    pub fn all_tabs(&self, into: &mut Vec<usize>) {
        for c in &self.children {
            c.tabs(into);
        }
    }

    pub fn tabs(&self) -> Vec<usize> {
        let mut v = Vec::new();
        self.all_tabs(&mut v);
        v
    }

    pub fn count(&self) -> usize {
        self.tabs().len()
    }

    /// 从根到该叶子的子项下标序列，例如 [1, 0] 表示 children[1] 容器里的 children[0]。
    pub fn path_to(&self, tab: usize) -> Option<Vec<usize>> {
        for (i, c) in self.children.iter().enumerate() {
            match c {
                Item::Leaf(t) if *t == tab => return vec![i].into(),
                Item::Leaf(_) => {}
                Item::Container(sub) => {
                    if let Some(mut p) = sub.path_to(tab) {
                        p.insert(0, i);
                        return Some(p);
                    }
                }
            }
        }
        None
    }

    /// 折叠多余的嵌套并重新归一化占比（Tabby 的 normalize）。
    pub fn normalize(&mut self) {
        let mut i = 0usize;
        while i < self.children.len() {
            let merged = match &mut self.children[i] {
                Item::Container(child) => {
                    child.normalize();
                    match child.children.len() {
                        0 => {
                            self.children.remove(i);
                            self.ratios.remove(i);
                            i = 0;
                            continue;
                        }
                        1 => {
                            let only = child.children.pop().unwrap();
                            self.children[i] = only;
                            false
                        }
                        _ if child.orient == self.orient => {
                            let ratio = self.ratios[i];
                            let sub = match self.children.remove(i) {
                                Item::Container(s) => s,
                                _ => unreachable!(),
                            };
                            self.ratios.remove(i);
                            for (j, (sc, sr)) in sub.children.into_iter().zip(sub.ratios).enumerate() {
                                self.children.insert(i + j, sc);
                                self.ratios.insert(i + j, sr * ratio);
                            }
                            i = 0;
                            true
                        }
                        _ => false,
                    }
                }
                Item::Leaf(_) => false,
            };
            let _ = merged;
            i += 1;
        }
        self.renormalize();
    }

    fn renormalize(&mut self) {
        let s: f32 = self.ratios.iter().sum();
        if s > 0.0 && self.ratios.len() == self.children.len() {
            for r in &mut self.ratios {
                *r /= s;
            }
        } else if !self.children.is_empty() {
            let even = 1.0 / self.children.len() as f32;
            self.ratios = vec![even; self.children.len()];
        }
    }

    /// 所有子项等分（Tabby 的 equalize：递归后 ratios.fill(1/n)）。
    pub fn equalize(&mut self) {
        for c in &mut self.children {
            if let Item::Container(sub) = c {
                sub.equalize();
            }
        }
        let n = self.ratios.len().max(1) as f32;
        self.ratios.fill(1.0 / n);
    }

    /// 把 `thing` 插到 `relative` 叶子的某一侧（Tabby `add()` 的等价实现）。
    /// 没有 `relative` 时，把整棵树包进一个新容器并把 `thing` 排在末尾。
    /// 返回 false 表示 relative 不在这棵树里。
    pub fn insert(&mut self, thing: Item, relative: Option<usize>, side: Side) -> bool {
        let want = side.orient();
        let Some(rel) = relative else {
            // Tabby 的 rewrap：根变成新容器的第一个子项
            let old = std::mem::replace(self, Container::single(usize::MAX));
            *self = Container {
                orient: want,
                children: vec![Item::Container(old), thing],
                ratios: vec![0.5, 0.5],
            };
            self.normalize();
            return true;
        };
        let path = match self.path_to(rel) {
            Some(p) => p,
            None => return false,
        };
        let (parent_path, tail) = path.split_at(path.len() - 1);
        let idx = tail[0];
        // 方向不兼容：把 relative 就地套进一个方向正确的子容器（Tabby 的 newContainer 分支）
        if self.container_at(parent_path).orient != want {
            self.container_at_mut(parent_path).children[idx] = Item::Container(Container {
                orient: want,
                children: vec![Item::Leaf(rel)],
                ratios: vec![1.0],
            });
        }
        // 重新取一次路径：套壳后 relative 的下标固定在新一层的 0 位
        let path = self.path_to(rel).unwrap_or(path);
        let (parent_path, tail) = path.split_at(path.len() - 1);
        let idx = tail[0];
        let at = if side.inserts_before() { idx } else { idx + 1 };
        let parent = self.container_at_mut(parent_path);
        let n = parent.children.len();
        // Tabby: 已有 ratios 整体乘以 n/(n+1)，新子项占 1/(n+1)
        for r in &mut parent.ratios {
            *r *= n as f32 / (n + 1) as f32;
        }
        parent.ratios.insert(at, 1.0 / (n + 1) as f32);
        parent.children.insert(at, thing);
        self.normalize();
        true
    }

    /// 按路径（子项下标序列）取容器；空路径即自身。
    pub fn container_at(&self, path: &[usize]) -> &Container {
        let mut cur = self;
        for &i in path {
            cur = match &cur.children[i] {
                Item::Container(c) => c,
                Item::Leaf(_) => return cur,
            };
        }
        cur
    }

    pub fn container_at_mut(&mut self, path: &[usize]) -> &mut Container {
        let mut cur = self;
        for &i in path {
            let next = match &mut cur.children[i] {
                Item::Container(c) => c as *mut Container,
                Item::Leaf(_) => return cur,
            };
            // SAFETY: 每次只下钻一层，路径不会重复访问同一节点
            cur = unsafe { &mut *next };
        }
        cur
    }

    /// 移除一个叶子并塌掉空容器；返回被移除后剩下的焦点建议（Tabby 的 focusAnyIn(parent)）。
    pub fn remove(&mut self, tab: usize) -> Option<usize> {
        let path = self.path_to(tab)?;
        let (parent_path, idx) = path.split_at(path.len() - 1);
        let idx = idx[0];
        let fallback = {
            let p = self.container_at(parent_path);
            let siblings = p.tabs();
            siblings.iter().position(|t| *t == tab).map(|_| siblings.iter().find(|t| **t != tab).copied()).flatten()
        };
        {
            let p = self.container_at_mut(parent_path);
            p.children.remove(idx);
            p.ratios.remove(idx);
            if p.children.len() == 1 && parent_path.is_empty() {
                // 根里只剩一个容器子项：把它提上来当新根
                let only_is_container = matches!(p.children.first(), Some(Item::Container(_)));
                if only_is_container {
                    if let Item::Container(c) = p.children.remove(0) {
                        *self = c;
                    }
                }
            }
        }
        // 逐层塌掉只装了一个子项的中间容器
        self.collapse();
        self.normalize();
        fallback.or_else(|| self.tabs().first().copied())
    }

    fn collapse(&mut self) {
        let mut i = 0;
        while i < self.children.len() {
            if let Item::Container(c) = &self.children[i] {
                if c.children.len() == 1 {
                    let old = self.children.remove(i);
                    self.ratios.remove(i);
                    if let Item::Container(mut c) = old {
                        self.children.insert(i, c.children.pop().unwrap());
                    }
                    continue;
                }
            }
            i += 1;
        }
        for c in &mut self.children {
            if let Item::Container(sub) = c {
                sub.collapse();
            }
        }
    }

    /// 每个叶子的矩形；`gap` 是分栏拖条宽度。
    pub fn rects(&self, rect: Rect, gap: f32) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();
        self.collect_rects(rect, gap, &mut out);
        out
    }

    fn collect_rects(&self, rect: Rect, gap: f32, out: &mut Vec<(usize, Rect)>) {
        let n = self.children.len().max(1);
        let total: f32 = self.ratios.iter().sum::<f32>().max(0.0001);
        let inner_gap = gap * (n.saturating_sub(1)) as f32;
        let avail = (rect.width() - inner_gap).max(0.0);
        let avail_v = (rect.height() - inner_gap).max(0.0);
        let mut cursor = rect.min;
        for (i, child) in self.children.iter().enumerate() {
            let r = self.ratios.get(i).copied().unwrap_or(1.0 / n as f32) / total;
            match child {
                Item::Leaf(t) => {
                    let sub = match self.orient {
                        Orient::H => Rect::from_min_max(
                            Pos2::new(cursor.x, rect.min.y),
                            Pos2::new(cursor.x + avail * r, rect.max.y),
                        ),
                        Orient::V => Rect::from_min_max(
                            Pos2::new(rect.min.x, cursor.y),
                            Pos2::new(rect.max.x, cursor.y + avail_v * r),
                        ),
                    };
                    out.push((*t, sub));
                    cursor = match self.orient {
                        Orient::H => Pos2::new(sub.max.x + gap, rect.min.y),
                        Orient::V => Pos2::new(rect.min.x, sub.max.y + gap),
                    };
                }
                Item::Container(c) => {
                    let sub = match self.orient {
                        Orient::H => Rect::from_min_max(
                            Pos2::new(cursor.x, rect.min.y),
                            Pos2::new(cursor.x + avail * r, rect.max.y),
                        ),
                        Orient::V => Rect::from_min_max(
                            Pos2::new(rect.min.x, cursor.y),
                            Pos2::new(rect.max.x, cursor.y + avail_v * r),
                        ),
                    };
                    cursor = match self.orient {
                        Orient::H => Pos2::new(sub.max.x + gap, rect.min.y),
                        Orient::V => Pos2::new(rect.min.x, sub.max.y + gap),
                    };
                    c.collect_rects(sub, gap, out);
                }
            }
        }
    }

    /// Tabby 的 getNearestPaneInDirection：先按方向过滤，再取中心点曼哈顿距离最近的。
    pub fn nearest_in_direction(&self, from: usize, side: Side, rect: Rect, gap: f32) -> Option<usize> {
        let all = self.rects(rect, gap);
        let (_, mine) = all.iter().find(|(t, _)| *t == from)?;
        let mut best: Option<(f32, usize)> = None;
        for (t, r) in &all {
            if *t == from {
                continue;
            }
            let ok = match side {
                Side::Left => r.max.x <= mine.min.x + 0.5,
                Side::Right => r.min.x >= mine.max.x - 0.5,
                Side::Top => r.max.y <= mine.min.y + 0.5,
                Side::Bottom => r.min.y >= mine.max.y - 0.5,
            };
            if !ok {
                continue;
            }
            let d = (mine.center().x - r.center().x).abs() + (mine.center().y - r.center().y).abs();
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, *t));
            }
        }
        best.map(|(_, t)| t)
    }

    /// Tabby 的 resizePane：向上找第一个方向匹配的容器，把该子项占比加减 step。
    /// 返回 false 表示没有可调整的容器或已越界（Tabby 越界时直接 return）。
    pub fn resize(&mut self, tab: usize, dir: Resize, step: f32) -> bool {
        let want = match dir {
            Resize::H | Resize::DH => Orient::H,
            Resize::V | Resize::DV => Orient::V,
        };
        let decreasing = matches!(dir, Resize::DH | Resize::DV);
        let path = match self.path_to(tab) {
            Some(p) => p,
            None => return false,
        };
        // 从叶子往上走，第一个 orient 匹配的容器即目标
        for depth in (1..=path.len()).rev() {
            let parent_path = &path[..depth - 1];
            let idx = path[depth - 1];
            let c = self.container_at(parent_path);
            if c.orient != want || c.ratios.len() <= idx {
                continue;
            }
            let cur = c.ratios[idx];
            let updated = if decreasing { cur - step } else { cur + step };
            if updated < 0.0 || updated > 1.0 {
                return false;
            }
            self.container_at_mut(parent_path).ratios[idx] = updated;
            return true;
        }
        false
    }

    /// 布局形状编码，用于「把当前布局存为配置文件」（Tabby 的 splitLayoutProfiles）。
    /// 形如 `h[0.5,0.5](*,v[0.5,0.5](*,*))`。
    pub fn encode(&self) -> String {
        let mut s = String::from(if self.orient == Orient::H { "h" } else { "v" });
        s.push('[');
        for (i, r) in self.ratios.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!("{:.3}", *r));
        }
        s.push(']');
        s.push('(');
        for (i, c) in self.children.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            match c {
                Item::Leaf(_) => s.push('*'),
                Item::Container(sub) => s.push_str(&sub.encode()),
            }
        }
        s.push(')');
        s
    }

    /// 解析形状（只关心结构，叶子全部按 `*` 计）。
    pub fn decode(text: &str) -> Option<Container> {
        let b: Vec<char> = text.trim().chars().collect();
        let mut i = 0usize;
        let c = parse_container(&b, &mut i)?;
        while i < b.len() && b[i].is_whitespace() {
            i += 1;
        }
        if i != b.len() {
            return None;
        }
        Some(c)
    }

    /// 按形状铺 n 个标签（叶子顺序 = tabs 顺序）。
    pub fn with_tabs(shape: &Container, tabs: &[usize]) -> Option<Container> {
        let mut cursor = 0usize;
        let out = fill_tabs(shape, tabs, &mut cursor)?;
        if cursor != tabs.len() {
            return None;
        }
        Some(out)
    }
}

fn parse_container(b: &[char], i: &mut usize) -> Option<Container> {
    let orient = match *b.get(*i)? {
        'h' => Orient::H,
        'v' => Orient::V,
        _ => return None,
    };
    *i += 1;
    if *b.get(*i)? != '[' {
        return None;
    }
    *i += 1;
    let mut ratios = Vec::new();
    let mut num = String::new();
    while *i < b.len() && b[*i] != ']' {
        let c = b[*i];
        if c == ',' {
            ratios.push(num.parse::<f32>().ok()?);
            num.clear();
        } else {
            num.push(c);
        }
        *i += 1;
    }
    if !num.is_empty() {
        ratios.push(num.parse::<f32>().ok()?);
    }
    if *b.get(*i)? != ']' {
        return None;
    }
    *i += 1;
    if *b.get(*i)? != '(' {
        return None;
    }
    *i += 1;
    let mut children = Vec::new();
    loop {
        while *i < b.len() && b[*i].is_whitespace() {
            *i += 1;
        }
        match *b.get(*i)? {
            '*' => {
                children.push(Item::Leaf(0));
                *i += 1;
            }
            'h' | 'v' => {
                children.push(Item::Container(parse_container(b, i)?));
            }
            ')' => {
                *i += 1;
                break;
            }
            _ => return None,
        }
        while *i < b.len() && b[*i].is_whitespace() {
            *i += 1;
        }
        match b.get(*i) {
            Some(',') => {
                *i += 1;
                continue;
            }
            Some(')') => {
                *i += 1;
                break;
            }
            _ => return None,
        }
    }
    if ratios.len() != children.len() {
        let even = 1.0 / children.len().max(1) as f32;
        ratios = vec![even; children.len()];
    }
    Some(Container { orient, children, ratios })
}

fn fill_tabs(shape: &Container, tabs: &[usize], cursor: &mut usize) -> Option<Container> {
    let mut children = Vec::new();
    for c in &shape.children {
        match c {
            Item::Leaf(_) => {
                let t = *tabs.get(*cursor)?;
                *cursor += 1;
                children.push(Item::Leaf(t));
            }
            Item::Container(sub) => {
                children.push(Item::Container(fill_tabs(sub, tabs, cursor)?));
            }
        }
    }
    Some(Container { orient: shape.orient, children, ratios: shape.ratios.clone() })
}
