//! 行缓存键唯一性测试：渲染层按 (line.id, line.revision, 样式版本) 缓存整行排版结果，
//! 因此"内容不同的两行"绝不能共享同一个键，否则会出现串行错位。

use crate::term::vt::Vt;

/// 收集所有可见行 + 回滚行的键与文本，断言键与内容一一对应。
fn assert_keys_unique(v: &Vt, tag: &str) {
    let mut seen: std::collections::HashMap<(u64, u64), String> = std::collections::HashMap::new();
    for abs in (-(v.grid.scrollback.len() as i32))..(v.grid.rows as i32) {
        let Some(line) = v.grid.line_at(abs) else { continue };
        let text: String = line
            .cells
            .iter()
            .filter(|c| c.width != 0)
            .map(|c| if c.ch == '\u{0}' { ' ' } else { c.ch })
            .collect::<String>()
            .trim_end()
            .to_string();
        let key = (line.id, line.revision);
        if let Some(prev) = seen.insert(key, text.clone()) {
            if prev != text {
                panic!("[{tag}] 缓存键 {:?} 同时对应两种内容：{:?} 与 {:?}", key, prev, text);
            }
        }
    }
}

#[test]
fn cache_keys_unique_after_typical_operations() {
    let mut v = Vt::new(20, 6, 200);

    // 1) 普通多行输出
    v.feed(b"alpha\r\nbravo\r\ncharlie\r\ndelta\r\n");
    assert_keys_unique(&v, "输出");

    // 2) 整屏清屏后重新写入不同内容
    v.feed(b"\x1b[2J\x1b[H");
    v.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\n");
    assert_keys_unique(&v, "清屏后");

    // 3) IL / DL（插入、删除行）
    v.feed(b"\x1b[2;1H\x1b[2L");
    assert_keys_unique(&v, "IL 后");
    v.feed(b"\x1b[1;1H\x1b[3M");
    assert_keys_unique(&v, "DL 后");

    // 4) 滚动区滚动 + 回滚区
    for i in 0..30 {
        v.feed(format!("line{i}\r\n").as_bytes());
    }
    assert_keys_unique(&v, "大量输出后");
    v.grid.scroll_to(4);
    assert_keys_unique(&v, "回滚后");
    v.grid.scroll_to(0);

    // 5) 局部擦除
    v.feed(b"\x1b[1;1H\x1b[2K\x1b[3;1H\x1b[1K");
    assert_keys_unique(&v, "行擦除后");

    // 6) resize（宽度变化会截断单元格）
    assert!(v.grid.resize(12, 4));
    assert_keys_unique(&v, "变窄后");
    assert!(v.grid.resize(30, 10));
    v.feed(b"\x1b[1;1Hxxxxxxxxxx\r\nyyyyyyyyyy\r\n");
    assert_keys_unique(&v, "变宽后");

    // 7) 备用屏幕来回切换
    v.feed(b"\x1b[?1049h\x1b[1;1Halt-a\r\nalt-b\r\n\x1b[?1049l");
    assert_keys_unique(&v, "备用屏幕后");
}

#[test]
fn blank_lines_do_not_shadow_written_lines() {
    // 全空行与有内容的行不能落在同一个键上
    let mut v = Vt::new(10, 4, 50);
    v.feed(b"\x1b[2;1HXY");
    let written = v.grid.main[1].clone();
    let blank = v.grid.main[0].clone();
    assert_ne!(
        (written.id, written.revision),
        (blank.id, blank.revision),
        "空行与有内容的行共享缓存键会导致串行"
    );
}

#[test]
fn erase_display_does_not_alias_rows_written_afterwards() {
    let mut v = Vt::new(12, 3, 50);
    v.feed(b"\x1b[2J");
    v.feed(b"aa\r\nbb\r\ncc\r\n");
    let texts: Vec<String> = (0..3).map(|r| v.grid.row_text(r).to_string()).collect();
    assert!(texts.iter().any(|t| !t.is_empty()), "清屏后写入的内容丢失: {texts:?}");
    assert_keys_unique(&v, "清屏再写入");
}
