use super::*;

fn lines(rows: &[&str]) -> Vec<(i32, String)> {
    rows.iter().enumerate().map(|(i, t)| (i as i32, (*t).to_string())).collect()
}

#[test]
fn literal_search_is_case_insensitive_by_default() {
    let data = lines(&["Hello World", "say hello again", "no match here"]);
    let hits = find_matches(&data, "hello", &SearchOptions::default());
    assert_eq!(hits.len(), 2, "默认忽略大小写：{hits:?}");
    assert_eq!(hits[0].1, 0);
}

#[test]
fn case_sensitive_option_only_matches_exact_case() {
    let data = lines(&["Hello World", "say hello again"]);
    let hits = find_matches(
        &data,
        "hello",
        &SearchOptions { case_sensitive: true, ..Default::default() },
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0, 1, "行号应对应第二行");
}

#[test]
fn whole_word_respects_boundaries() {
    let data = lines(&["cat catalog concat"]);
    let plain = find_matches(&data, "cat", &SearchOptions::default());
    assert_eq!(plain.len(), 3, "不加全词应命中三处：{plain:?}");
    let words = find_matches(&data, "cat", &SearchOptions { whole_word: true, ..Default::default() });
    assert_eq!(words.len(), 1, "全词只应命中独立的 cat：{words:?}");
    assert_eq!(words[0].1, 0);
    // 下划线算词字符
    let data2 = lines(&["cat_name cat"]);
    let w2 = find_matches(&data2, "cat", &SearchOptions { whole_word: true, ..Default::default() });
    assert_eq!(w2.len(), 1);
}

#[test]
fn regex_mode_supports_patterns_and_reports_invalid() {
    let data = lines(&["ip 10.0.0.1 and 192.168.1.7"]);
    let opt = SearchOptions { regex: true, ..Default::default() };
    let hits = find_matches(&data, r"\d+\.\d+\.\d+\.\d+", &opt);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].1, 3);
    assert_eq!(hits[0].2, 11);
    // 非法正则不产生命中，并且被判定为无效
    let bad = SearchOptions { regex: true, ..Default::default() };
    assert!(!query_is_valid("(", &bad));
    assert_eq!(find_matches(&data, "(", &bad).len(), 0);
    assert!(query_is_valid("(", &SearchOptions::default()), "非正则模式下 ( 只是普通文本");
}

#[test]
fn regex_char_offsets_survive_multibyte_text() {
    // 中文是多字节：命中下标必须是字符下标，否则选区和绘制会错位
    let data = lines(&["日志：连接 server 成功"]);
    let hits = find_matches(&data, "server", &SearchOptions::default());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].1, 6, "server 应从第 6 个字符开始：{hits:?}");
    // 连接 与 成功 之间正好是 " server "（8 个字符）
    let re = find_matches(&data, "连接.{8}成功", &SearchOptions { regex: true, case_sensitive: true, ..Default::default() });
    assert_eq!(re.len(), 1, "多字节文本下的正则命中不对：{re:?}");
    assert_eq!(re[0].1, 3, "起始应为“连”的字符下标");
    assert_eq!(re[0].2, 15, "结束应为“功”之后的字符下标");
}

#[test]
fn regex_case_insensitive_and_whole_word_combine() {
    let data = lines(&["ERROR error ErrOr"]);
    let hits = find_matches(&data, "error", &SearchOptions { regex: true, whole_word: true, ..Default::default() });
    assert_eq!(hits.len(), 3, "三个都是独立单词，忽略大小写应全中：{hits:?}");
    let cs = find_matches(
        &data,
        "error",
        &SearchOptions { regex: true, whole_word: true, case_sensitive: true, ..Default::default() },
    );
    assert_eq!(cs.len(), 1);
}

#[test]
fn empty_query_matches_nothing() {
    let data = lines(&["abc"]);
    assert!(find_matches(&data, "", &SearchOptions::default()).is_empty());
}
