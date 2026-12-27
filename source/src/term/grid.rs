//! 终端网格模型：单元格、滚动缓冲区、备用屏幕、选区、光标。
//!
//! 约定：`Line.cells` 可以短于 `Grid.cols`，缺失部分视为空白单元格，
//! 这样没有输出过的行不占内存；写入前用 `ensure_cells` 扩容。

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;

pub const F_BOLD: u8 = 1 << 0;
pub const F_DIM: u8 = 1 << 1;
pub const F_ITALIC: u8 = 1 << 2;
pub const F_UNDERLINE: u8 = 1 << 3;
pub const F_BLINK: u8 = 1 << 4;
pub const F_INVERSE: u8 = 1 << 5;
pub const F_HIDDEN: u8 = 1 << 6;
pub const F_STRIKE: u8 = 1 << 7;

macro_rules! mode_flags {
    (
        pub struct $name:ident : $ty:ty {
            $(const $flag:ident = $value:expr;)*
        }
    ) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
        pub struct $name {
            pub bits: $ty,
        }

        impl $name {
            $(pub const $flag: $ty = $value;)*

            pub const NONE: Self = Self { bits: 0 };

            pub const fn contains(self, other: $ty) -> bool {
                (self.bits & other) == other
            }
            pub fn set(&mut self, other: $ty, on: bool) {
                if on {
                    self.bits |= other;
                } else {
                    self.bits &= !other;
                }
            }
        }
    };
}

mode_flags! {
    pub struct Modes: u32 {
        const WRAP             = 1 << 0;  // DECAWM (7)
        const INSERT           = 1 << 1;  // IRM (4)
        const ORIGIN           = 1 << 2;  // DECOM (6)
        const APP_CURSOR       = 1 << 3;  // DECCKM (1)
        const SHOW_CURSOR      = 1 << 5;  // DECTCEM (25)
        const BLINK_CURSOR     = 1 << 6;  // (12)
        const BRACKETED_PASTE  = 1 << 7;  // (2004)
        const MOUSE_CLICK      = 1 << 8;  // (1000)
        const MOUSE_DRAG       = 1 << 9;  // (1002)
        const MOUSE_MOTION     = 1 << 10; // (1003)
        const MOUSE_SGR        = 1 << 11; // (1006)
        const MOUSE_UTF8       = 1 << 12; // (1005)
        const MOUSE_FOCUS      = 1 << 13; // (1004)
        const ALT_SCROLL       = 1 << 14; // (1007)
        const NEWLINE_LF       = 1 << 15; // (20)
        const SYNC_UPDATE      = 1 << 16; // (2026)
        const URGENCY          = 1 << 18; // (1042)
    }
}

/// 打包颜色：高字节 0xFF = 默认色，0x80 = 256 色索引，其余 = 24 位 RGB。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TermColor(pub u32);

impl Default for TermColor {
    /// 默认必须是"跟随主题前景/背景色"，不能是 rgb(0,0,0)。
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TermColor {
    pub const DEFAULT: TermColor = TermColor(0xFF00_0000);

    pub const fn rgb(v: u32) -> Self {
        TermColor(v & 0x00FF_FFFF)
    }
    pub const fn indexed(i: u8) -> Self {
        TermColor(0x8000_0000 | i as u32)
    }
    pub const fn is_default(self) -> bool {
        self.0 & 0xFF00_0000 == 0xFF00_0000
    }
    pub const fn is_indexed(self) -> bool {
        self.0 & 0xFF00_0000 == 0x8000_0000
    }
    pub const fn index(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
    pub const fn rgb_value(self) -> u32 {
        self.0 & 0x00FF_FFFF
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: TermColor,
    pub bg: TermColor,
    pub flags: u8,
    /// 1 = 常规，2 = 宽字符首格，0 = 宽字符占位。
    pub width: u8,
}

pub const BLANK: Cell =
    Cell { ch: ' ', fg: TermColor::DEFAULT, bg: TermColor::DEFAULT, flags: 0, width: 1 };

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pen {
    pub fg: TermColor,
    pub bg: TermColor,
    pub flags: u8,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// 本行由上一行折行而来，复制文本时不插入换行。
    pub wrapped: bool,
    pub revision: u64,
    pub id: u64,
}

impl Line {
    const fn empty() -> Self {
        Self { cells: Vec::new(), wrapped: false, revision: 0, id: 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Point {
    pub x: u32,
    pub y: u32,
}

impl Point {
    pub const fn new(x: u32, y: u32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelectKind {
    Char,
    Word,
    Line,
}

/// 选区坐标中 y 相对屏幕顶部，负数落在回滚区。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: (u32, i32),
    pub focus: (u32, i32),
    pub kind: SelectKind,
}

impl Selection {
    pub fn ordered(&self) -> ((u32, i32), (u32, i32)) {
        let (a, b) = (self.anchor, self.focus);
        if a.1 < b.1 || (a.1 == b.1 && a.0 <= b.0) { (a, b) } else { (b, a) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorShape {
    Block,
    Hollow,
    Beam,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WrapPending {
    None,
    Pending,
}

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub main: Vec<Line>,
    pub alt: Vec<Line>,
    pub scrollback: VecDeque<Line>,
    pub max_scrollback: usize,

    pub cursor: Point,
    pub cursor_visible: bool,
    pub cursor_shape: CursorShape,
    pub cursor_blinking: bool,
    pub pen: Pen,

    pub modes: Modes,
    pub wrap_pending: WrapPending,
    pub top_margin: usize,
    pub bottom_margin: usize,

    pub saved: Option<(Point, Pen)>,
    pub tabs: Vec<bool>,

    pub title: String,
    /// OSC 9;4 进度状态（0 无 1 正常 2 错误 3 暂停 5 不确定）。
    pub progress: u8,
    pub working_dir: String,
    pub bell_revision: u64,
    pub revision: u64,
    pub use_alt: bool,
    pub alt_cursor: Option<Point>,

    /// 0 = 贴底，正数 = 向上回滚的行数。
    pub scroll_offset: usize,
    pub selection: Option<Selection>,
    pub auto_scroll: bool,
    next_id: u64,
}

impl Grid {
    pub fn new(cols: usize, rows: usize, max_scrollback: usize) -> Grid {
        let cols = cols.max(2);
        let rows = rows.max(2);
        let mut modes = Modes::NONE;
        modes.set(Modes::WRAP, true);
        modes.set(Modes::SHOW_CURSOR, true);
        Grid {
            cols,
            rows,
            main: (0..rows).map(|_| Line::empty()).collect(),
            alt: Vec::new(),
            scrollback: VecDeque::new(),
            max_scrollback,
            cursor: Point::new(0, 0),
            cursor_visible: true,
            cursor_shape: CursorShape::Block,
            cursor_blinking: true,
            pen: Pen::default(),
            modes,
            wrap_pending: WrapPending::None,
            top_margin: 0,
            bottom_margin: rows - 1,
            saved: None,
            tabs: (0..cols.max(133)).map(|i| i % 8 == 0).collect(),
            title: String::new(),
            progress: 0,
            working_dir: String::new(),
            bell_revision: 0,
            revision: 1,
            use_alt: false,
            alt_cursor: None,
            scroll_offset: 0,
            selection: None,
            auto_scroll: true,
            next_id: 1,
        }
    }

    #[inline]
    pub fn bump(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    #[inline]
    pub fn lines(&self) -> &[Line] {
        if self.use_alt { &self.alt } else { &self.main }
    }

    #[inline]
    pub fn lines_mut(&mut self) -> &mut Vec<Line> {
        if self.use_alt { &mut self.alt } else { &mut self.main }
    }

    pub fn line_mut(&mut self, row: usize) -> &mut Line {
        let lines = self.lines_mut();
        if row >= lines.len() {
            lines.resize(row + 1, Line::empty());
        }
        &mut lines[row]
    }

    fn ensure_cells(&mut self, row: usize, len: usize) {
        let len = len.min(self.cols);
        let line = self.line_mut(row);
        if line.cells.len() < len {
            line.cells.resize(len, BLANK);
        }
    }

    fn new_line_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// 清屏时一并清空回滚缓冲。
    pub fn clear_scrollback(&mut self) {
        if !self.use_alt {
            self.scrollback.clear();
            self.scroll_offset = 0;
            self.bump();
        }
    }

    pub fn set_scrollback_limit(&mut self, limit: usize) {
        self.max_scrollback = limit;
        while self.scrollback.len() > limit {
            self.scrollback.pop_front();
        }
        self.scroll_offset = self.scroll_offset.min(self.max_scroll());
    }

    /// abs < 0 落在回滚区，0..rows 是屏幕区。
    pub fn line_at(&self, abs: i32) -> Option<&Line> {
        if self.use_alt {
            return self.alt.get(abs.max(0) as usize);
        }
        let sb = self.scrollback.len() as i32;
        if abs < 0 {
            if -abs > sb {
                None
            } else {
                self.scrollback.get((sb + abs) as usize)
            }
        } else {
            self.main.get(abs as usize)
        }
    }

    #[inline]
    pub fn visible_top(&self) -> i32 {
        if self.use_alt { 0 } else { -(self.scroll_offset as i32) }
    }

    #[inline]
    pub fn max_scroll(&self) -> usize {
        if self.use_alt { 0 } else { self.scrollback.len() }
    }

    pub fn scroll_to(&mut self, offset: usize) -> bool {
        let mut new = offset.min(self.max_scroll());
        if self.use_alt {
            new = 0;
        }
        if new != self.scroll_offset {
            self.scroll_offset = new;
            self.bump();
            true
        } else {
            false
        }
    }

    // ------------------------------------------------------------ 写入

    pub fn put(&mut self, c: char) {
        let width = UnicodeWidthChar::width(c).unwrap_or(1).clamp(1, 2) as u8;
        let cols = self.cols;
        let wrap = self.modes.contains(Modes::WRAP);
        let mut x = self.cursor.x as usize;

        if self.wrap_pending == WrapPending::Pending {
            self.line_mut(self.cursor.y as usize).wrapped = true;
            self.index_only();
            x = 0;
            self.cursor.x = 0;
            self.wrap_pending = WrapPending::None;
        } else if x >= cols {
            x = cols - 1;
            self.cursor.x = x as u32;
        } else if x + width as usize > cols {
            if wrap {
                self.line_mut(self.cursor.y as usize).wrapped = true;
                self.index_only();
                x = 0;
                self.cursor.x = 0;
                self.wrap_pending = WrapPending::None;
            } else {
                x = cols - width as usize;
                self.cursor.x = x as u32;
            }
        }

        let y = self.cursor.y as usize;
        if self.modes.contains(Modes::INSERT) {
            self.insert_cells(y, x, width as usize);
        }
        self.ensure_cells(y, x + width as usize);
        let rev = self.bump();
        let pen = self.pen;
        let line = self.line_mut(y);
        line.cells[x] = Cell { ch: c, fg: pen.fg, bg: pen.bg, flags: pen.flags, width };
        for extra in 1..width {
            let i = x + extra as usize;
            if i < line.cells.len() {
                line.cells[i] = Cell { ch: '\u{0}', fg: pen.fg, bg: pen.bg, flags: pen.flags, width: 0 };
            }
        }
        line.revision = rev;

        if x + width as usize >= cols {
            self.cursor.x = (cols - 1) as u32;
            self.wrap_pending = WrapPending::Pending;
        } else {
            self.cursor.x = (x + width as usize) as u32;
        }
    }

    pub fn backspace(&mut self) {
        self.wrap_pending = WrapPending::None;
        if self.cursor.x == 0 {
            return;
        }
        let mut x = self.cursor.x - 1;
        let skip = self
            .lines()
            .get(self.cursor.y as usize)
            .and_then(|l| l.cells.get(x as usize))
            .map(|c| c.width == 0 && x > 0)
            .unwrap_or(false);
        if skip {
            x -= 1;
        }
        self.cursor.x = x;
    }

    pub fn tab(&mut self) {
        self.wrap_pending = WrapPending::None;
        let x = self.cursor.x as usize;
        let next = self.tabs.iter().enumerate().find_map(|(i, occ)| if *occ && i > x { Some(i) } else { None });
        self.cursor.x = next.unwrap_or(self.cols - 1).min(self.cols - 1) as u32;
    }

    pub fn tab_clear(&mut self, mode: u16) {
        let x = self.cursor.x as usize;
        match mode {
            0 => {
                if x < self.tabs.len() {
                    self.tabs[x] = false;
                }
            }
            3 => self.tabs.iter_mut().for_each(|t| *t = false),
            2 => {
                let y = self.cursor.y as usize;
                let lines = self.lines_mut();
                if let Some(l) = lines.get_mut(y) {
                    l.cells.clear();
                }
            }
            _ => {}
        }
    }

    pub fn tab_set(&mut self) {
        let x = self.cursor.x as usize;
        if x < self.tabs.len() {
            self.tabs[x] = true;
        }
    }

    /// LF：光标下移，必要时滚动。
    pub fn line_feed(&mut self) {
        self.wrap_pending = WrapPending::None;
        self.index_only();
        if self.modes.contains(Modes::NEWLINE_LF) {
            self.cursor.x = 0;
        }
    }

    fn index_only(&mut self) {
        let y = self.cursor.y as usize;
        if y == self.bottom_margin && y < self.rows - 1 {
            self.scroll_up(1);
        } else if y + 1 < self.rows {
            self.cursor.y = (y + 1) as u32;
        } else {
            self.scroll_up(1);
        }
    }

    pub fn index(&mut self) {
        self.index_only();
    }

    pub fn reverse_index(&mut self) {
        let y = self.cursor.y as usize;
        if y == self.top_margin {
            self.scroll_down(1);
        } else if y > 0 {
            self.cursor.y = (y - 1) as u32;
        }
    }

    /// 滚动区内容上移 n 行：顶部 n 行离开区域（整屏时进入回滚区），底部补 n 行空白。
    pub fn scroll_up(&mut self, n: usize) {
        let n = n.max(1);
        let top = self.top_margin;
        let bottom = self.bottom_margin.min(self.rows - 1);
        if bottom <= top {
            return;
        }
        let n = n.min(bottom - top + 1);
        let keep_history = !self.use_alt && top == 0 && bottom + 1 == self.rows;
        let removed: Vec<Line> = {
            let lines = self.lines_mut();
            let region: Vec<Line> = lines.drain(top..=bottom).collect();
            let mut it = region.into_iter();
            let removed: Vec<Line> = it.by_ref().take(n).collect();
            let mut new: Vec<Line> = it.collect();
            new.extend((0..n).map(|_| Line::empty()));
            lines.splice(top..top, new);
            removed
        };
        if keep_history {
            for mut l in removed {
                trim_line(&mut l);
                l.id = self.new_line_id();
                self.scrollback.push_back(l);
                while self.scrollback.len() > self.max_scrollback {
                    self.scrollback.pop_front();
                }
            }
        }
        self.bump();
    }

    /// 滚动区内容下移 n 行：底部 n 行离开区域，顶部补 n 行（整屏时优先从回滚区取回）。
    pub fn scroll_down(&mut self, n: usize) {
        let n = n.max(1);
        let top = self.top_margin;
        let bottom = self.bottom_margin.min(self.rows - 1);
        if bottom <= top {
            return;
        }
        let n = n.min(bottom - top + 1);
        let full = !self.use_alt && top == 0 && bottom + 1 == self.rows;
        let restore: Vec<Line> = if full {
            (0..n).filter_map(|_| self.scrollback.pop_back()).collect()
        } else {
            Vec::new()
        };
        let restore_len = restore.len();
        {
            let lines = self.lines_mut();
            let region: Vec<Line> = lines.drain(top..=bottom).collect();
            let keep = region.len().saturating_sub(n);
            let mut new: Vec<Line> = restore;
            new.extend(region.into_iter().take(keep));
            while new.len() < bottom - top + 1 {
                new.push(Line::empty());
            }
            lines.splice(top..top, new);
        }
        let _ = restore_len;
        self.bump();
    }

    pub fn insert_cells(&mut self, row: usize, x: usize, n: usize) {
        let cols = self.cols;
        if x >= cols {
            return;
        }
        self.ensure_cells(row, cols);
        let n = n.min(cols - x);
        let rev = self.bump();
        let line = self.line_mut(row);
        let tail: Vec<Cell> = line.cells[x..cols - n].to_vec();
        for (i, cell) in tail.iter().enumerate() {
            if x + n + i < line.cells.len() {
                line.cells[x + n + i] = *cell;
            }
        }
        for i in x..x + n {
            line.cells[i] = BLANK;
        }
        line.revision = rev;
    }

    pub fn delete_cells(&mut self, x: usize, n: usize) {
        let cols = self.cols;
        let row = self.cursor.y as usize;
        if x >= cols {
            return;
        }
        self.ensure_cells(row, cols);
        let rev = self.bump();
        let line = self.line_mut(row);
        let end = (x + n).min(cols);
        let count = end - x;
        for i in x..cols {
            let src = i + count;
            line.cells[i] = if src < cols { line.cells[src] } else { BLANK };
        }
        line.revision = rev;
    }

    pub fn insert_lines(&mut self, n: usize) {
        let start = self.cursor.y as usize;
        self.shift_region_down(start, n);
    }

    pub fn delete_lines(&mut self, n: usize) {
        let start = self.cursor.y as usize;
        self.shift_region_up(start, n);
    }

    fn shift_region_down(&mut self, start: usize, n: usize) {
        let top = start.min(self.rows - 1);
        let bottom = self.bottom_margin.min(self.rows - 1);
        if bottom < top {
            return;
        }
        let n = n.min(bottom - top + 1).max(1);
        {
            let lines = self.lines_mut();
            lines[top..=bottom].rotate_right(n);
        }
        let rev = self.bump();
        {
            let lines = self.lines_mut();
            for l in lines.iter_mut().take(top + n).skip(top) {
                l.cells.clear();
                l.wrapped = false;
                l.revision = rev;
            }
        }
    }

    /// DL：删除 start 起的 n 行，区域内其余内容上移。
    fn shift_region_up(&mut self, start: usize, n: usize) {
        let top = start.min(self.rows - 1);
        let bottom = self.bottom_margin.min(self.rows - 1);
        if bottom < top {
            return;
        }
        let n = n.min(bottom - top + 1).max(1);
        let rev = self.bump();
        {
            let lines = self.lines_mut();
            lines[top..=bottom].rotate_left(n);
            for l in lines.iter_mut().take(bottom + 1).skip(bottom + 1 - n) {
                l.cells.clear();
                l.wrapped = false;
                l.revision = rev;
            }
        }
    }

    pub fn erase_line(&mut self, mode: u16) {
        let row = self.cursor.y as usize;
        let x = self.cursor.x as usize;
        let cols = self.cols;
        self.ensure_cells(row, cols);
        let rev = self.bump();
        let blank = Cell { bg: self.pen.bg, ..BLANK };
        let line = self.line_mut(row);
        let range = match mode {
            0 => x..cols,
            1 => 0..x.min(cols),
            _ => 0..cols,
        };
        for c in &mut line.cells[range] {
            *c = blank;
        }
        if mode == 2 {
            line.wrapped = false;
        }
        line.revision = rev;
    }

    /// 光标回到左上角（本地清屏用；连着远端时不能动，否则与远端真实位置脱节）。
    pub fn cursor_home(&mut self) {
        self.cursor.x = 0;
        self.cursor.y = 0;
        self.bump();
    }

    pub fn erase_display(&mut self, mode: u16) {
        let row = self.cursor.y as usize;
        match mode {
            1 => {
                self.erase_line(1);
                self.clear_region(0, row);
            }
            2 | 3 => {
                self.clear_region(0, self.rows);
                if mode == 3 && !self.use_alt {
                    self.scrollback.clear();
                    self.scroll_offset = 0;
                }
            }
            _ => {
                self.erase_line(0);
                self.clear_region(row + 1, self.rows);
            }
        }
    }

    fn clear_region(&mut self, from: usize, to: usize) {
        let rev = self.bump();
        let blank = Cell { bg: self.pen.bg, ..BLANK };
        let cols = self.cols;
        let limit = to.min(self.lines().len());
        let lines = self.lines_mut();
        for l in lines.iter_mut().take(limit).skip(from) {
            l.cells = vec![blank; cols];
            l.wrapped = false;
            l.revision = rev;
        }
    }

    pub fn erase_chars(&mut self, n: usize) {
        let x = self.cursor.x as usize;
        let row = self.cursor.y as usize;
        let cols = self.cols;
        self.ensure_cells(row, cols);
        let rev = self.bump();
        let blank = Cell { bg: self.pen.bg, ..BLANK };
        let line = self.line_mut(row);
        for i in x..(x + n).min(cols) {
            line.cells[i] = blank;
        }
        line.revision = rev;
    }

    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        let cols = cols.max(2);
        let rows = rows.max(2);
        if cols == self.cols && rows == self.rows {
            return false;
        }
        for l in self.main.iter_mut() {
            l.cells.truncate(cols);
        }
        for l in self.alt.iter_mut() {
            l.cells.truncate(cols);
        }
        for l in self.scrollback.iter_mut() {
            l.cells.truncate(cols);
        }
        self.main.resize(rows, Line::empty());
        self.main.truncate(rows);
        if self.use_alt {
            self.alt.resize(rows, Line::empty());
            self.alt.truncate(rows);
        }
        self.cols = cols;
        self.rows = rows;
        self.top_margin = 0;
        self.bottom_margin = rows - 1;
        self.cursor.x = self.cursor.x.min(cols as u32 - 1);
        self.cursor.y = self.cursor.y.min(rows as u32 - 1);
        self.tabs = (0..cols.max(133)).map(|i| i % 8 == 0).collect();
        self.scroll_offset = self.scroll_offset.min(self.max_scroll());
        self.bump();
        true
    }

    pub fn set_margins(&mut self, top: u16, bottom: u16) {
        let t = (top as usize).saturating_sub(1).min(self.rows - 1);
        let b = if bottom == 0 || bottom as usize > self.rows {
            self.rows - 1
        } else {
            (bottom as usize).saturating_sub(1).min(self.rows - 1)
        };
        if b > t {
            self.top_margin = t;
            self.bottom_margin = b;
            self.cursor = Point::new(0, t as u32);
            self.wrap_pending = WrapPending::None;
            self.bump();
        }
    }

    pub fn save_cursor(&mut self) {
        self.saved = Some((self.cursor, self.pen));
    }

    pub fn restore_cursor(&mut self) {
        if let Some((p, pen)) = self.saved {
            self.cursor = Point::new(p.x.min(self.cols as u32 - 1), p.y.min(self.rows as u32 - 1));
            self.pen = pen;
            self.wrap_pending = WrapPending::None;
            self.bump();
        }
    }

    // -------------------------------------------------------- 备用屏幕

    pub fn enter_alt(&mut self, save_cursor: bool) {
        if self.use_alt {
            return;
        }
        if save_cursor {
            self.alt_cursor = Some(self.cursor);
            self.saved = Some((self.cursor, self.pen));
        }
        self.use_alt = true;
        self.alt = (0..self.rows).map(|_| Line::empty()).collect();
        self.cursor = Point::new(0, 0);
        self.top_margin = 0;
        self.bottom_margin = self.rows - 1;
        self.selection = None;
        self.scroll_offset = 0;
        self.bump();
    }

    pub fn leave_alt(&mut self) {
        if !self.use_alt {
            return;
        }
        self.use_alt = false;
        self.alt = Vec::new();
        if let Some((p, pen)) = self.saved.take() {
            self.cursor = Point::new(p.x.min(self.cols as u32 - 1), p.y.min(self.rows as u32 - 1));
            self.pen = pen;
        } else if let Some(c) = self.alt_cursor.take() {
            self.cursor = Point::new(c.x.min(self.cols as u32 - 1), c.y.min(self.rows as u32 - 1));
        }
        self.selection = None;
        self.bump();
    }

    // ----------------------------------------------------------- 选区

    pub fn select(&mut self, sel: Option<Selection>) -> bool {
        if self.selection == sel {
            return false;
        }
        self.selection = sel;
        true
    }

    pub fn is_wrapped(&self, abs: i32) -> bool {
        self.line_at(abs).map(|l| l.wrapped).unwrap_or(false)
    }

    /// 给定显示行，返回它所属逻辑行的首末显示行（沿折行标记向两侧扩展）。
    /// 语义：`wrapped=true` 标在溢出那一行，即 is_wrapped(y) = 「y 折到 y+1」。
    /// 三击选行、跨折行复制都靠它把「一整行屏幕输出」还原成「一整条逻辑行」。
    pub fn logical_range(&self, y: i32) -> (i32, i32) {
        let mut top = y;
        while self.is_wrapped(top - 1) {
            top -= 1;
        }
        let mut bot = y;
        while self.is_wrapped(bot) {
            bot += 1;
        }
        (top, bot)
    }

    pub fn selected_text(&self) -> String {
        let Some(sel) = self.selection else { return String::new() };
        let ((x0, y0), (x1, y1)) = sel.ordered();
        let mut out = String::new();
        for y in y0..=y1 {
            let Some(line) = self.line_at(y) else { continue };
            let start = if y == y0 { x0 as usize } else { 0 };
            // 中间行整行取；首行从 x0、末行到 x1。之前所有行都按 x1 截断，
            // 跨折行拖选会把中间行尾部啃掉（复制长命令丢字）。
            let stop = if y == y1 { x1 as usize } else { usize::MAX };
            let mut row = String::new();
            let mut x = 0usize;
            for cell in &line.cells {
                if cell.width == 0 {
                    continue;
                }
                if x >= start && x < stop {
                    row.push(if cell.ch == '\u{0}' { ' ' } else { cell.ch });
                }
                x += cell.width as usize;
            }
            // y 是 y-1 的折行延续（is_wrapped(y-1)）则拼接，否则换行。
            // 之前判的是 is_wrapped(y)——off-by-one，折行组的最后一行前会多插换行。
            if y > y0 && !self.is_wrapped(y - 1) {
                out.push('\n');
            }
            out.push_str(row.trim_end());
        }
        out
    }

    /// 全选：从回滚区最早一行一直选到当前可见区最后一行。
    pub fn select_all(&mut self, visible_rows: usize) -> bool {
        let first = -(self.scrollback.len() as i32);
        let last = self.visible_top() + visible_rows.saturating_sub(1) as i32;
        self.select(Some(Selection { anchor: (0, first), focus: (self.cols as u32, last.max(first)), kind: SelectKind::Line }))
    }

    pub fn word_range(&self, x: u32, y: i32, break_chars: &[char]) -> (u32, u32) {
        let Some(line) = self.line_at(y) else { return (x, x + 1) };
        let chars: Vec<char> = line.cells.iter().filter(|c| c.width != 0).map(|c| c.ch).collect();
        if chars.is_empty() {
            return (x, x + 1);
        }
        let idx = (x as usize).min(chars.len() - 1);
        let is_break = |c: char| c.is_whitespace() || break_chars.contains(&c);
        if is_break(chars[idx]) {
            return (idx as u32, idx as u32 + 1);
        }
        let mut a = idx;
        while a > 0 && !is_break(chars[a - 1]) {
            a -= 1;
        }
        let mut b = idx;
        while b + 1 < chars.len() && !is_break(chars[b + 1]) {
            b += 1;
        }
        (a as u32, (b + 1) as u32)
    }

    pub fn line_end(&self, y: i32) -> u32 {
        let Some(line) = self.line_at(y) else { return self.cols as u32 };
        line.cells.iter().rposition(|c| c.ch != ' ' && c.width != 0).map(|i| (i + 1) as u32).unwrap_or(1)
    }

    pub fn row_text(&self, abs: i32) -> String {
        let Some(line) = self.line_at(abs) else { return String::new() };
        let mut s = String::with_capacity(line.cells.len());
        for c in &line.cells {
            if c.width == 0 {
                continue;
            }
            s.push(if c.ch == '\u{0}' { ' ' } else { c.ch });
        }
        s.trim_end().to_string()
    }

    /// 搜索用：回滚区 + 屏幕区，带绝对行号。
    pub fn text_lines(&self, limit: usize) -> Vec<(i32, String)> {
        let mut out = Vec::new();
        if !self.use_alt {
            let sb = self.scrollback.len();
            let from = sb.saturating_sub(limit);
            for i in from..sb {
                let line = &self.scrollback[i];
                let text: String = line
                    .cells
                    .iter()
                    .filter(|c| c.width != 0)
                    .map(|c| if c.ch == '\u{0}' { ' ' } else { c.ch })
                    .collect::<String>()
                    .trim_end()
                    .to_string();
                out.push((-((sb - i) as i32), text));
            }
        }
        for y in 0..self.rows as i32 {
            out.push((y, self.row_text(y)));
        }
        out
    }
}

fn trim_line(line: &mut Line) {
    while line
        .cells
        .last()
        .map(|c| (c.ch == ' ' || c.ch == '\u{0}') && c.bg.is_default() && c.fg.is_default() && c.flags == 0)
        .unwrap_or(false)
    {
        line.cells.pop();
    }
    if line.cells.is_empty() {
        line.cells.push(BLANK);
    }
}
