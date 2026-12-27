//! 终端仿真正确性测试：直接喂字节流给 Vt，断言网格状态。

use crate::term::grid::{
    CursorShape, F_BOLD, F_DIM, F_INVERSE, Modes, TermColor, WrapPending,
};
use crate::term::vt::{TermEvent, Vt};

fn vt(cols: usize, rows: usize) -> Vt {
    Vt::new(cols, rows, 1000)
}

fn text(v: &Vt, row: usize) -> String {
    v.grid.row_text(row as i32)
}

/// 带 writer 的终端，用来捕获 DSR/DA 之类的回复。
fn vt_with_writer(cols: usize, rows: usize) -> (Vt, tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut v = Vt::new(cols, rows, 1000);
    v.attach_writer(tx);
    (v, rx)
}

#[test]
fn print_advances_cursor_and_wraps() {
    let mut v = vt(10, 3);
    v.feed(b"abc");
    assert_eq!(text(&v, 0), "abc");
    assert_eq!(v.grid.cursor.x, 3);

    // 填满一行触发自动折行
    v.feed(b"defghijk");
    assert_eq!(text(&v, 0), "abcdefghij");
    assert_eq!(text(&v, 1), "k");
    assert_eq!(v.grid.cursor.x, 1);
    assert!(v.grid.main[0].wrapped, "折行应标记 wrapped");
}

#[test]
fn cr_bs_tab_and_nl() {
    let mut v = vt(20, 4);
    v.feed(b"hello\rworld");
    assert_eq!(text(&v, 0), "world");
    v.feed(b"\x08\x08X");
    assert_eq!(text(&v, 0), "worXd");

    v.feed(b"\r\n\tT");
    assert_eq!(text(&v, 1), "        T", "制表符应跳到 8 列停止位");
}

#[test]
fn sgr_colors_and_attrs() {
    let mut v = vt(20, 3);
    v.feed(b"\x1b[31;1mA\x1b[0m\x1b[38;5;123mB\x1b[0m\x1b[38;2;10;20;30mC\x1b[0m\x1b[2mD");
    {
        let line = &v.grid.main[0];
        assert_eq!(line.cells[0].fg, TermColor::indexed(1));
        assert_ne!(line.cells[0].flags & F_BOLD, 0);
        assert_eq!(line.cells[1].fg, TermColor::indexed(123));
        assert_eq!(line.cells[2].fg, TermColor::rgb(0x0A14_1E));
        assert_ne!(line.cells[3].flags & F_DIM, 0);
    }
    // 复位后回到默认色
    v.feed(b"\x1b[0mE");
    assert!(v.grid.main[0].cells[4].fg.is_default());
}

#[test]
fn inverse_swap_and_reset() {
    let mut v = vt(10, 2);
    v.feed(b"\x1b[7mZ\x1b[0m");
    assert_ne!(v.grid.main[0].cells[0].flags & F_INVERSE, 0);
}

#[test]
fn cursor_positioning_and_erases() {
    let mut v = vt(10, 4);
    v.feed(b"0123456789");
    v.feed(b"\x1b[3;5H"); // CUP：第 3 行第 5 列（1 基）
    assert_eq!(v.grid.cursor.y, 2);
    assert_eq!(v.grid.cursor.x, 4);
    v.feed(b"X");
    assert_eq!(text(&v, 2).as_str(), "    X");

    v.feed(b"\x1b[2;3H\x1b[K"); // EL：清除从光标到行尾
    assert_eq!(text(&v, 1), "");

    v.feed(b"\x1b[H\x1b[2J"); // ED 整屏
    for l in 0..4 {
        assert_eq!(text(&v, l), "", "第 {l} 行应被清空");
    }
}

#[test]
fn relative_moves_and_repeat() {
    let mut v = vt(20, 20);
    v.feed(b"\x1b[10;10H\x1b[2A\x1b[3C\x1b[1B");
    assert_eq!((v.grid.cursor.y, v.grid.cursor.x), (8, 12));
    v.feed(b"a\x1b[4b"); // REP：重复上一个字符 4 次
    assert_eq!(text(&v, 8), "            aaaaa");
}

#[test]
fn wide_characters_occupy_two_cells() {
    let mut v = vt(10, 2);
    v.feed("中文".as_bytes());
    assert_eq!(v.grid.main[0].cells[0].width, 2);
    assert_eq!(v.grid.main[0].cells[1].width, 0, "宽字符后应插入占位格");
    assert_eq!(v.grid.cursor.x, 4);
    assert_eq!(v.grid.row_text(0), "中文");

    // 行尾放不下宽字符时提前折行
    let mut v2 = vt(3, 3);
    v2.feed("宽度".as_bytes());
    assert_eq!(v2.grid.cursor.y, 1, "第二个宽字符应折到下一行");
    assert_eq!(v2.grid.row_text(0), "宽");
    assert_eq!(v2.grid.row_text(1), "度");
}

#[test]
fn scrollback_receives_lines_pushed_off_top() {
    let mut v = vt(10, 2);
    v.feed(b"one\r\ntwo\r\nthree\r\n");
    assert_eq!(v.grid.scrollback.len(), 2, "两行应进入回滚区");
    assert_eq!(v.grid.row_text(-2), "one");
    assert_eq!(v.grid.row_text(-1), "two");
    assert_eq!(text(&v, 0), "three");
    // 向上滚动可以看到历史行
    assert!(v.grid.scroll_to(1));
    assert_eq!(v.grid.visible_top(), -1);
}

#[test]
fn insert_delete_lines_and_scroll_region() {
    let mut v = vt(10, 4);
    for i in 0..4 {
        v.feed(format!("L{i}\r\n").as_bytes());
    }
    v.feed(b"\x1b[2;1H\x1b[1L"); // IL：在第 2 行插入一行
    assert_eq!(text(&v, 1), "");
    assert_eq!(text(&v, 2), "L2");

    v.feed(b"\x1b[3;1H\x1b[2M"); // DL：删除两行
    assert_eq!(text(&v, 2), "");

    v.feed(b"\x1b[1;3r"); // DECSTBM：滚动区 1..3
    assert_eq!((v.grid.top_margin, v.grid.bottom_margin), (0, 2));
    assert_eq!(v.grid.cursor.y, 0);
}

#[test]
fn alternate_screen_keeps_main_intact() {
    let mut v = vt(10, 3);
    v.feed(b"main-line\r\n");
    v.feed(b"\x1b[?1049h");
    assert!(v.grid.use_alt);
    v.feed(b"\x1b[2;2Halt");
    assert_eq!(text(&v, 1), " alt");
    v.feed(b"\x1b[?1049l");
    assert!(!v.grid.use_alt);
    assert_eq!(text(&v, 0), "main-line");
}

#[test]
fn modes_and_cursor_shape() {
    let mut v = vt(10, 2);
    v.feed(b"\x1b[?7l"); // 关闭自动折行
    assert!(!v.grid.modes.contains(Modes::WRAP));
    v.feed(b"\x1b[?7h\x1b[?25l");
    assert!(!v.grid.cursor_visible);
    v.feed(b"\x1b[?25h\x1b[5 q"); // DECSCUSR：闪烁竖线
    assert_eq!(v.grid.cursor_shape, CursorShape::Beam);
    assert!(v.grid.cursor_blinking);
    v.feed(b"\x1b[?1049;2004h");
    assert!(v.grid.modes.contains(Modes::BRACKETED_PASTE));
    let m = v.grid.modes;
    assert!(m.contains(Modes::MOUSE_SGR) == false);
    v.feed(b"\x1b[?6h"); // DECOM
    assert!(v.grid.modes.contains(Modes::ORIGIN));
    assert_eq!(v.grid.wrap_pending, WrapPending::None);
}

#[test]
fn dsr_and_da_reply_written_back() {
    let (mut v, mut rx) = vt_with_writer(20, 5);
    v.feed(b"\x1b[3;7H\x1b[6n"); // DSR 报告光标位置
    let reply = rx.try_recv().expect("应回复 cursor position report");
    assert_eq!(String::from_utf8_lossy(&reply), "\x1b[3;7R");

    v.feed(b"\x1b[c"); // DA1
    let da = rx.try_recv().expect("应回复 DA1");
    assert!(String::from_utf8_lossy(&da).starts_with("\x1b[?62"));

    v.feed(b"\x1b[>c"); // DA2
    let da2 = rx.try_recv().expect("应回复 DA2");
    assert!(String::from_utf8_lossy(&da2).starts_with("\x1b[>"));
}

#[test]
fn osc_title_and_bell_events() {
    let mut v = vt(20, 3);
    v.feed(b"\x1b]0;root@server: ~\x07");
    assert_eq!(v.grid.title, "root@server: ~");
    let events = v.take_events();
    assert!(events.iter().any(|e| matches!(e, TermEvent::Title(t) if t == "root@server: ~")));

    v.feed(b"\x1b]7;file://localhost/var/log\x07");
    assert!(v.grid.working_dir.contains("/var/log"));

    let before = v.grid.bell_revision;
    v.feed(b"\x07");
    assert!(v.take_events().iter().any(|e| matches!(e, TermEvent::Bell)));
    assert_ne!(before, v.grid.bell_revision, "响铃应更新 bell_revision 供界面感知");
}

#[test]
fn resize_clamps_and_preserves() {
    let mut v = vt(20, 4);
    v.feed(b"0123456789\r\nabcdefghij");
    assert!(v.grid.resize(10, 3));
    assert_eq!(v.grid.cols, 10);
    assert_eq!(v.grid.rows, 3);
    assert_eq!(text(&v, 0), "0123456789");
    // 变宽时不越界
    assert!(v.grid.resize(40, 10));
    v.feed(b"\x1b[100;100H");
    assert!(v.grid.cursor.x < v.grid.cols as u32);
    assert!(v.grid.cursor.y < v.grid.rows as u32);
}

#[test]
fn selection_text_and_word_range() {
    let mut v = vt(20, 3);
    v.feed(b"cp /etc/hosts /tmp/x");
    let breaks: Vec<char> = "-/\\+.,~!@#$%^&*()=;:'\"".chars().collect();
    let (a, b) = v.grid.word_range(1, 0, &breaks);
    assert_eq!(&v.grid.row_text(0)[a as usize..b as usize], "cp");
    let (a2, b2) = v.grid.word_range(4, 0, &breaks);
    assert_eq!(&v.grid.row_text(0)[a2 as usize..b2 as usize], "etc");
}

/// 软换行的行必须整条选中、整条复制：三击落在折行的任何一段，
/// 选区都要覆盖整条逻辑行；复制文本在折行处不得截断或插换行。
#[test]
fn wrapped_line_select_and_copy() {
    use crate::term::grid::{SelectKind, Selection};
    let mut v = vt(10, 3);
    // 26 字符 → 第 0 行 10 个（wrapped）、第 1 行 10 个（wrapped）、第 2 行 6 个
    v.feed(b"abcdefghijklmnopqrstuvwxyz");
    assert!(v.grid.is_wrapped(0), "第 0 行应被标记为折行");
    assert!(v.grid.is_wrapped(1), "第 1 行应被标记为折行");
    assert!(!v.grid.is_wrapped(2), "第 2 行是逻辑行末尾，不应标记折行");
    // 三击落在中间段：logical_range 必须向两侧扩展出整条逻辑行
    let (ys, ye) = v.grid.logical_range(1);
    assert_eq!((ys, ye), (0, 2), "三击必须覆盖整条折行的逻辑行");
    // 按三击构造选区后复制：必须拿回完整 26 字符
    v.grid.select(Some(Selection { anchor: (0, ys), focus: (v.grid.line_end(ye), ye), kind: SelectKind::Line }));
    assert_eq!(v.grid.selected_text(), "abcdefghijklmnopqrstuvwxyz");
}

/// 跨折行拖选时，中间行必须整行输出——之前用末行的 x1 截断每一行，
/// 复制长命令会把中段啃掉。
#[test]
fn selection_across_wrapped_rows_keeps_full_middle_rows() {
    use crate::term::grid::{SelectKind, Selection};
    let mut v = vt(10, 3);
    v.feed(b"aaaaaaaaaabbbbbbbbbbcccccccccc");
    v.grid.select(Some(Selection { anchor: (3, 0), focus: (5, 2), kind: SelectKind::Char }));
    // 行0 取 3..10，行1 整行，行2 取 0..5；三行同属一条折行逻辑行 → 无换行拼接
    assert_eq!(v.grid.selected_text(), "aaaaaaabbbbbbbbbbccccc");
}

#[test]
fn dec_special_graphics_mapping() {
    let mut v = vt(10, 2);
    v.feed(b"\x1b(0lqxt\x1b(B"); // G0 = DEC 线绘图，然后切回 ASCII
    let s = text(&v, 0);
    assert!(s.starts_with("┌─│├"), "线绘图字符未映射: {s:?}");
}

#[test]
fn osc9_progress_is_recorded() {
    // Tabby 的 detectProgress：OSC 9;4;<code>
    let mut vt = crate::term::vt::Vt::new(80, 24, 8000);
    vt.feed(b"\x1b]9;4;5\x07");
    assert_eq!(vt.grid.progress, 5, "不确定进度");
    vt.feed(b"\x1b]9;4;2\x1b\\");
    assert_eq!(vt.grid.progress, 2, "错误进度");
    vt.feed(b"\x1b]9;4;0\x1b\\");
    assert_eq!(vt.grid.progress, 0, "清除进度");
    // 普通 OSC 9 不该被当进度
    vt.feed(b"\x1b]9;notify\x07");
    assert_eq!(vt.grid.progress, 0);
}

#[test]
fn osc7_reports_working_dir() {
    // Tabby 的 rememberCwd 依赖 OSC 7 上报
    let mut vt = crate::term::vt::Vt::new(80, 24, 8000);
    vt.feed(b"\x1b]7;file://localhost/var/log/app\x07");
    assert_eq!(vt.grid.working_dir, "/var/log/app");
}

/// 清屏后光标必须回到左上角（本地预览没有远端重画它）。
#[test]
fn clear_screen_in_a_local_preview_moves_the_caret_home() {
    let ts = crate::config::TerminalSettings::default();
    let mut t = crate::term::Term::new(60, 20, &ts);
    for i in 0..12 {
        t.vt.feed(format!("第 {i} 行输出\r\n").as_bytes());
    }
    assert!(t.vt.grid.cursor.y > 0, "喂入后光标应已下移");
    t.clear_screen();
    assert_eq!((t.vt.grid.cursor.x, t.vt.grid.cursor.y), (0, 0), "本地清屏后光标应回到左上角");
    let texts: Vec<String> = t.vt.grid.text_lines(60).into_iter().map(|(_, s)| s).collect();
    assert!(texts.iter().all(|s| s.trim().is_empty()), "清屏后画面应无残留：{texts:?}");
    // 反证：连着远端时光标位置属于远端，不能本地乱改
    let (ptx, _prx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (rtx, _rrx) = tokio::sync::mpsc::channel::<(u32, u32)>(1);
    let (stx, _srx) = tokio::sync::mpsc::channel::<()>(1);
    let (mtx, mrx) = crate::ssh::EventReceiver::new();
    let _ = mtx;
    t.attach(crate::ssh::SshControl::new(ptx, rtx, stx), mrx);
    for i in 0..9 {
        t.vt.feed(format!("remote {i}\r\n").as_bytes());
    }
    // 连着远端时，「清屏」不再本地抹网格（那会留下悬空光标和空提示符），
    // 而是发 Ctrl+L 让远端自己清屏重画提示符——等同手敲 clear。
    assert_eq!(t.clear_via_remote(), Some(vec![0x0c]), "有连接时应发 Ctrl+L 交给远端");
    // 光标位置属于远端，本地清屏路径不会被走到；真要本地清时也必须归位光标
    let mut local = crate::term::Term::new(80, 24, &crate::config::TerminalSettings::default());
    assert_eq!(local.clear_via_remote(), None, "没连接时走本地清屏");
}

/// 「输出时自动贴底」关掉后，重连 / RIS / DECSTR 都不能把它偷偷打开。
/// 之前 Grid::new 硬编码 auto_scroll: true，而每次连接都会 reset()。
#[test]
fn auto_scroll_setting_survives_resets() {
    let ts = crate::config::TerminalSettings { auto_scroll: false, ..Default::default() };
    let mut t = crate::term::Term::new(80, 24, &ts);
    assert!(!t.vt.grid.auto_scroll, "新建就要带上设置");
    t.reset();
    assert!(!t.vt.grid.auto_scroll, "Term::reset 之后仍应是关闭");
    // 远端发 RIS（ESC c）与 DECSTR（CSI ! p）也会重建网格
    t.vt.feed(b"\x1bc");
    assert!(!t.vt.grid.auto_scroll, "RIS 之后仍应是关闭");
    t.vt.feed(b"\x1b[!p");
    assert!(!t.vt.grid.auto_scroll, "DECSTR 之后仍应是关闭");

    // 开着的时候反过来也必须保持开着
    let ts2 = crate::config::TerminalSettings { auto_scroll: true, ..Default::default() };
    let mut t2 = crate::term::Term::new(80, 24, &ts2);
    t2.reset();
    assert!(t2.vt.grid.auto_scroll);
}
