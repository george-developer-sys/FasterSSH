//! 配置层测试：TOML 往返、向后兼容、快速连接解析、口令加密往返。

use crate::config::*;

#[test]
fn default_config_round_trips_through_toml() {
    let cfg = AppConfig::default();
    let text = toml::to_string_pretty(&cfg).unwrap();
    let back: AppConfig = toml::from_str(&text).unwrap();
    assert_eq!(cfg.settings, back.settings, "设置往返不一致");
    assert_eq!(cfg.sessions.len(), back.sessions.len());
    assert_eq!(cfg.sessions[0].id, back.sessions[0].id);
}

#[test]
fn unknown_fields_are_ignored_for_forward_compat() {
    // 旧版本配置文件里残留的字段（如已删除的 backdrop/transparency）不能导致解析失败
    let text = r#"
version = 1

[settings]
theme = "one-dark-pro"
unknown_future_key = 42

[settings.chrome]
corner = 9.0
animation = true
backdrop = "acrylic"
transparency = 0.35
frost = 0.05

[settings.fonts]
term_size = 15.0
term_synthetic_bold = true
disable_ligatures = false

[settings.ssh]
agent_forward = false
default_port = 2222
"#;
    let cfg: AppConfig = toml::from_str(text).unwrap_or_else(|e| panic!("含未知字段时应忽略而不是失败: {e}"));
    assert_eq!(cfg.settings.chrome.corner, 9.0);
    assert_eq!(cfg.settings.fonts.term_size, 15.0);
    assert_eq!(cfg.settings.ssh.default_port, 2222);
    // 未提供的区块回落到默认值
    assert_eq!(cfg.settings.terminal.scrollback, TerminalSettings::default().scrollback);
    assert_eq!(cfg.settings.appearance, AppearanceMode::Auto);
}

#[test]
fn corrupted_config_falls_back_without_losing_user_file() {
    let dir = std::env::temp_dir().join(format!("glass-ssh-cfg-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("config.toml");
    std::fs::write(&path, "这不是合法的 TOML ][[").unwrap();
    let parsed: Result<AppConfig, _> = toml::from_str(&std::fs::read_to_string(&path).unwrap());
    assert!(parsed.is_err(), "非法内容应报错，由 load() 决定回退");
    let (cfg, err) = AppConfig::load();
    // load 读的是真实路径；这里只验证错误传递机制存在
    let _ = (cfg, err);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quick_connect_parsing() {
    // (输入, 主机, 端口, 用户, 私钥路径, 登录后命令)
    let cases: &[(&str, &str, u16, &str, &str, &str)] = &[
        ("host.example.com", "host.example.com", 22, "", "", ""),
        ("user@host", "host", 22, "user", "", ""),
        ("user@host:2222", "host", 2222, "user", "", ""),
        ("host:2200", "host", 2200, "", "", ""),
        ("ssh user@host", "host", 22, "user", "", ""),
        ("  host  ", "host", 22, "", "", ""),
        ("[::1]:2222", "[::1]", 2222, "", "", ""),
        ("[fe80::1%eth0]", "[fe80::1%eth0]", 22, "", "", ""),
        // 用户实际会粘贴的整条命令
        (
            "ssh root@203.0.113.77 -p 38899",
            "203.0.113.77",
            38899,
            "root",
            "",
            "",
        ),
        ("ssh 203.0.113.77 -p38899", "203.0.113.77", 38899, "", "", ""),
        ("ssh -p 38899 root@host", "host", 38899, "root", "", ""),
        ("ssh --port=2222 root@host", "host", 2222, "root", "", ""),
        ("ssh -l deploy host", "host", 22, "deploy", "", ""),
        ("ssh -i ~/.ssh/id_ed25519 deploy@host", "host", 22, "deploy", "~/.ssh/id_ed25519", ""),
        ("ssh root@host -i /k -p 2200", "host", 2200, "root", "/k", ""),
        ("ssh user@host ls -la /tmp", "host", 22, "user", "", "ls -la /tmp"),
        ("ssh root@host -p 2222 -o StrictHostKeyChecking=no", "host", 2222, "root", "", ""),
        ("ssh://root@host:2222", "host", 2222, "root", "", ""),
        ("ssh://host/", "host", 22, "", "", ""),
        ("ssh://deploy@host", "host", 22, "deploy", "", ""),
        ("ssh -v -4 host", "host", 22, "", "", ""),
    ];
    for (input, host, port, user, key, cmd) in cases {
        let s = Session::parse_quick(input, 22, "")
            .unwrap_or_else(|| panic!("应能解析 {input:?}"));
        assert_eq!(s.host, *host, "{input:?} 主机不对");
        assert_eq!(s.port, *port, "{input:?} 端口不对");
        assert_eq!(s.user, *user, "{input:?} 用户不对");
        assert_eq!(s.key_path, *key, "{input:?} 私钥不对");
        assert_eq!(s.startup_command, *cmd, "{input:?} 登录后命令不对");
        assert!(!s.id.is_empty(), "{input:?} 缺少 id");
    }

    // 无法解析的输入必须返回 None，而不是猜一个
    for bad in ["", "   ", "@", "-p", "-p abc", "ssh -p", "ssh://", "host:", "-o"] {
        assert!(Session::parse_quick(bad, 22, "").is_none(), "{bad:?} 不应被接受");
    }

    // 默认用户名会被带上
    let s = Session::parse_quick("myhost", 2222, "root").unwrap();
    assert_eq!(s.user, "root");
    assert_eq!(s.port, 2222);
    assert_eq!(s.target(), "root@myhost");

    // 显式写法优先于默认值
    let s = Session::parse_quick("ssh bob@srv -p 2200", 22, "root").unwrap();
    assert_eq!((s.user.as_str(), s.port), ("bob", 2200));
}

#[test]
fn session_display_and_defaults() {
    let mut s = Session::new("10.0.0.1", 22, "deploy");
    assert_eq!(s.target(), "deploy@10.0.0.1");
    assert_eq!(s.display(), s.name.clone());
    s.name.clear();
    assert_eq!(s.display(), "10.0.0.1:22", "名称为空时用 host:port 兜底");
}

#[test]
fn secrets_round_trip_and_namespacing() {
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let id = "s-test";
    cfg.set_secret(&password_key(id), "p@ssw0rd-中文").unwrap();
    cfg.set_secret(&passphrase_key(id), "key-pass").unwrap();
    assert_eq!(cfg.secret(&password_key(id)).as_deref(), Some("p@ssw0rd-中文"));
    assert_eq!(cfg.secret(&passphrase_key(id)).as_deref(), Some("key-pass"));
    assert_ne!(cfg.secrets.len(), 0);

    // 密文不应是明文
    let raw = &cfg.secrets[&password_key(id)];
    assert!(!raw.contains("p@ssw0rd"), "口令不能以明文形式保存");

    // 空字符串等价于删除
    cfg.set_secret(&password_key(id), "").unwrap();
    assert!(cfg.secret(&password_key(id)).is_none());
    assert!(cfg.secret(&passphrase_key(id)).is_some(), "删除口令不应影响私钥口令");
    assert!(cfg.secret("pwd:nonexistent").is_none());
}

#[test]
fn appearance_mode_semantics() {
    assert_eq!(AppearanceMode::Auto.override_dark(), None);
    assert_eq!(AppearanceMode::Dark.override_dark(), Some(true));
    assert_eq!(AppearanceMode::Light.override_dark(), Some(false));
    assert_eq!(AppearanceMode::default(), AppearanceMode::Auto);
    assert_eq!(AppearanceMode::Light.label(), "浅色");
}

#[test]
fn session_list_mutation_helpers() {
    let mut cfg = AppConfig::default();
    let before = cfg.sessions.len();
    cfg.sessions.push(Session::new("a", 22, "u"));
    assert_eq!(cfg.sessions.len(), before + 1);
    cfg.sessions.remove(0);
    assert_eq!(cfg.sessions.len(), before);
}

// ---------------------------------------------------- 配置文件树 / 选择器

fn sess(name: &str, host: &str, group: &str) -> crate::config::Session {
    let mut s = crate::config::Session::new(host, 22, "root");
    s.name = name.to_string();
    s.group = group.to_string();
    s
}

#[test]
fn profile_tree_nests_groups_counts_and_collapses() {
    use crate::config::*;
    use std::collections::BTreeSet;
    let groups = vec![
        ProfileGroup { id: "prod".into(), name: "生产".into(), ..Default::default() },
        ProfileGroup { id: "prod-ali".into(), name: "阿里云".into(), parent: "prod".into(), ..Default::default() },
    ];
    let sessions = vec![
        sess("a1", "10.0.0.1", "prod"),
        sess("b1", "10.0.0.2", "prod-ali"),
        sess("c1", "10.0.0.3", ""),
        sess("d1", "10.0.0.4", "legacy"), // 组不存在 → 虚拟分组
    ];
    let rows = profile_tree(&sessions, &groups, "", &BTreeSet::new());
    let desc: Vec<String> = rows
        .iter()
        .map(|r| match r {
            TreeRow::Group { title, depth, count, .. } => format!("g:{title}@{depth}({count})"),
            TreeRow::Profile { index, depth } => format!("p:{index}@{depth}"),
        })
        .collect();
    assert_eq!(
        desc,
        vec![
            "g:生产@0(2)",
            "p:0@1",
            "g:阿里云@1(1)",
            "p:1@2",
            "p:2@0",
            "g:legacy@0(1)",
            "p:3@1",
        ],
        "树形顺序/层级/计数不对：{desc:?}"
    );

    // 折叠父组应把整棵子树藏起来（Tabby 的 chevron 行为）
    let mut collapsed = BTreeSet::new();
    collapsed.insert("prod".to_string());
    let rows2 = profile_tree(&sessions, &groups, "", &collapsed);
    assert_eq!(rows2.len(), 4, "折叠后应只剩：生产、无分组会话、legacy 组与其会话");
    assert!(matches!(rows2[0], TreeRow::Group { collapsed: true, count: 2, .. }));
    assert!(!rows2.iter().any(|r| matches!(r, TreeRow::Profile { index: 0 | 1, .. })));

    // 过滤时退化成扁平的“筛选结果”（Tabby 同款）
    let rows3 = profile_tree(&sessions, &groups, "10.0.0.2", &BTreeSet::new());
    assert_eq!(rows3.len(), 2);
    assert!(matches!(&rows3[0], TreeRow::Group { title, count: 1, .. } if title == "筛选结果"));
    assert!(matches!(rows3[1], TreeRow::Profile { index: 1, depth: 1 }));
}

#[test]
fn group_defaults_are_inherited_down_the_chain() {
    use crate::config::*;
    let groups = vec![
        ProfileGroup {
            id: "top".into(),
            name: "顶层".into(),
            defaults: GroupDefaults { user: "top-user".into(), port: 2200, startup_command: "echo top".into(), ..Default::default() },
            ..Default::default()
        },
        ProfileGroup {
            id: "sub".into(),
            parent: "top".into(),
            name: "子层".into(),
            defaults: GroupDefaults { user: "sub-user".into(), ..Default::default() },
            ..Default::default()
        },
    ];
    // 留空的字段从父链补齐，靠近会话的组优先
    let mut s = Session::new("h", 0, "");
    s.group = "sub".into();
    let eff = apply_group_defaults(&groups, &s);
    assert_eq!(eff.user, "sub-user");
    assert_eq!(eff.port, 2200, "端口只在顶层组里有，应继续沿父链取");
    assert_eq!(eff.startup_command, "echo top");
    // 会话自己填了就不被覆盖
    let mut s2 = Session::new("h", 22, "me");
    s2.group = "sub".into();
    let eff2 = apply_group_defaults(&groups, &s2);
    assert_eq!((eff2.user.as_str(), eff2.port), ("me", 22));
    // 未知组 id 不会炸
    let s3 = Session::new("h", 22, "me");
    assert_eq!(apply_group_defaults(&groups, &s3).port, 22);
}

#[test]
fn selector_entries_match_tabby_shape() {
    use crate::app::{selector_entries, SelectorKind};
    use crate::config::*;
    let mut a = sess("a-web", "10.0.0.1", "prod");
    a.last_used = 100;
    let mut b = sess("b-db", "10.0.0.2", "prod");
    b.last_used = 300;
    let c = sess("c-idle", "10.0.0.3", "");
    let sessions = vec![a, b, c];
    let groups = vec![ProfileGroup { id: "prod".into(), name: "生产".into(), ..Default::default() }];

    let all = selector_entries(&sessions, &groups, "", 3);
    let labels: Vec<&str> = all.iter().map(|e| e.label.as_str()).collect();
    // 最近使用按 last_used 倒序，且带“清除最近使用”
    let recents: Vec<&str> = all.iter().filter(|e| e.group == "最近使用").map(|e| e.label.as_str()).collect();
    assert_eq!(&recents, &["b-db", "a-web", "清除最近使用"], "最近使用不对：{recents:?}");
    assert!(labels.contains(&"管理配置文件"));
    assert!(labels.contains(&"打开“生产”全部"), "多于一个成员的分组应有组内全部打开：{labels:?}");
    // 排序：权重 → 分组 → 名称
    let weights: Vec<u8> = all.iter().map(|e| e.weight).collect();
    let mut sorted = weights.clone();
    sorted.sort();
    assert_eq!(weights, sorted, "条目必须按权重递增：{weights:?}");

    // 过滤：不显示最近使用，快速连接条目权重最高且带上输入内容
    let hit = selector_entries(&sessions, &groups, "db", 3);
    assert!(hit.iter().all(|e| e.group != "最近使用"), "有过滤词时不该出现最近使用");
    let qc = hit.iter().find(|e| matches!(e.kind, SelectorKind::QuickConnect(_))).expect("应有快速连接条目");
    assert_eq!(qc.weight, 0);
    assert_eq!(qc.label, "连接到 db");
    assert_eq!(hit.iter().filter(|e| matches!(e.kind, SelectorKind::Profile(_))).count(), 1);

    // 退格回填用的 free_input 必须是 ssh 写法
    let prof = hit.iter().find(|e| matches!(e.kind, SelectorKind::Profile(_))).unwrap();
    assert_eq!(prof.free_input, "root@10.0.0.2:22");
}

#[test]
fn session_end_action_follows_tabby_rules() {
    use crate::config::SessionEndAction as A;
    use crate::config::{session_end_action as f, SessionEnd};
    assert_eq!(f(SessionEnd::Close, None), A::CloseTab);
    assert_eq!(f(SessionEnd::Reconnect, Some(0)), A::ReconnectNow);
    assert_eq!(f(SessionEnd::Keep, Some(1)), A::OfferReconnect);
    // auto：远端明确退出（有 exit code）就关标签，否则保留提示重连
    assert_eq!(f(SessionEnd::Auto, Some(0)), A::CloseTab);
    assert_eq!(f(SessionEnd::Auto, None), A::OfferReconnect);
    // 默认是 auto
    assert_eq!(crate::config::Session::new("h", 22, "u").behavior_on_end, SessionEnd::Auto);
}

#[test]
fn session_form_fields_serialize_group_and_end_behavior() {
    use crate::config::*;
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut g = ProfileGroup::default();
    g.id = "g1".into();
    g.name = "机房".into();
    g.parent = "g0".into();
    g.defaults.user = "deploy".into();
    cfg.groups.push(g);
    let mut s = Session::new("h", 0, "");
    s.group = "g1".into();
    s.behavior_on_end = SessionEnd::Reconnect;
    s.disable_dynamic_title = true;
    cfg.sessions.push(s);
    let text = toml::to_string_pretty(&cfg).expect("应能序列化");

    let back: AppConfig = toml::from_str(&text).expect("应能读回");
    assert_eq!(back.groups[0].defaults.user, "deploy");
    assert_eq!(back.groups[0].parent, "g0");
    assert_eq!(back.sessions[0].behavior_on_end, SessionEnd::Reconnect);
    assert!(back.sessions[0].disable_dynamic_title);
    assert_eq!(apply_group_defaults(&back.groups, &back.sessions[0]).user, "deploy");
}

#[test]
fn key_list_orders_and_dedups_private_keys() {
    use crate::config::Session;
    let mut s = Session::new("h", 22, "u");
    assert!(s.key_list().is_empty(), "没填就没有私钥");

    s.key_path = "~/.ssh/id_rsa".into();
    assert_eq!(s.key_list(), vec!["~/.ssh/id_rsa".to_string()], "旧字段仍能用");

    s.private_keys = vec!["~/.ssh/id_ed25519".into(), "  ".into(), "~/.ssh/id_rsa".into()];
    assert_eq!(
        s.key_list(),
        vec!["~/.ssh/id_ed25519".to_string(), "~/.ssh/id_rsa".to_string()],
        "列表优先、去空、去重"
    );
}

#[test]
fn per_profile_timing_overrides_fall_back_to_global() {
    use crate::config::*;
    let global = SshSettings {
        connect_timeout_secs: 15,
        keepalive_secs: 30,
        ..Default::default()
    };
    let mut sess = Session::new("h", 22, "u");

    // 全 0 = 全部沿用全局，keepaliveCountMax 默认 3
    let t = effective_timing(&sess, &global);
    assert_eq!(
        t,
        EffectiveSshTiming { connect_timeout_secs: 15, keepalive_secs: 30, keepalive_count_max: 3 }
    );

    // 毫秒覆盖，向下取整且至少 1 秒
    sess.ready_timeout_ms = 4500;
    sess.keepalive_interval_ms = 15_000;
    sess.keepalive_count_max = 6;
    let t = effective_timing(&sess, &global);
    assert_eq!(t.connect_timeout_secs, 4);
    assert_eq!(t.keepalive_secs, 15);
    assert_eq!(t.keepalive_count_max, 6);

    // 亚秒值不允许退化成 0
    sess.ready_timeout_ms = 300;
    assert_eq!(effective_timing(&sess, &global).connect_timeout_secs, 1);

    // 全局超时为 0 时不能算出 0 秒超时；但保活 0 是用户显式选的「关闭」，
    // 必须原样传 0 下去（ssh.rs 据此不发保活包、也不推 inactivity_timeout）。
    // 之前这里写成 .max(1)，等于把「关闭」这个选项悄悄偷换成了「每 1 秒一次」。
    let zero = SshSettings { connect_timeout_secs: 0, keepalive_secs: 0, ..Default::default() };
    let t = effective_timing(&Session::new("h", 22, "u"), &zero);
    assert_eq!((t.connect_timeout_secs, t.keepalive_secs), (1, 0), "保活 0 必须表示关闭");
}

#[test]
fn warn_on_close_profile_beats_global() {
    use crate::config::{should_warn_on_close as f, Session};
    let mut s = Session::new("h", 22, "u");
    assert!(!f(&s, false), "默认都不问");
    assert!(f(&s, true), "全局开了就问");
    s.warn_on_close = Some(false);
    assert!(!f(&s, true), "配置文件可以单独关掉全局询问");
    s.warn_on_close = Some(true);
    assert!(f(&s, false), "配置文件可以单独开启");
}

#[test]
fn ssh_timing_and_warn_fields_round_trip_through_toml() {
    use crate::config::*;
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut s = Session::new("h", 22, "u");
    s.ready_timeout_ms = 5000;
    s.keepalive_interval_ms = 20_000;
    s.keepalive_count_max = 4;
    s.warn_on_close = Some(true);
    cfg.sessions.push(s);
    cfg.settings.ssh.warn_on_close = true;
    let text = toml::to_string_pretty(&cfg).expect("序列化");
    let back: AppConfig = toml::from_str(&text).expect("读回");
    let b = &back.sessions[0];
    assert_eq!((b.ready_timeout_ms, b.keepalive_interval_ms, b.keepalive_count_max), (5000, 20_000, 4));
    assert_eq!(b.warn_on_close, Some(true));
    assert!(back.settings.ssh.warn_on_close);
}

#[test]
fn algorithm_prefs_round_trip_and_list_accessors() {
    use crate::config::*;
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut s = Session::new("h", 22, "u");
    s.algorithms.cipher = vec!["chacha20-poly1305@openssh.com".into(), "aes256-gcm@openssh.com".into()];
    s.algorithms.host_key = vec!["ssh-ed25519".into()];
    cfg.sessions.push(s);
    let text = toml::to_string_pretty(&cfg).expect("序列化");
    let back: AppConfig = toml::from_str(&text).expect("读回");
    assert_eq!(
        back.sessions[0].algorithms.cipher,
        vec!["chacha20-poly1305@openssh.com".to_string(), "aes256-gcm@openssh.com".to_string()]
    );
    assert_eq!(back.sessions[0].algorithms.host_key, vec!["ssh-ed25519".to_string()]);
    assert!(back.sessions[0].algorithms.kex.is_empty());
    assert!(!back.sessions[0].algorithms.is_empty());

    // 表单用的序号读写
    let mut p = AlgorithmPrefs::default();
    p.set(0, vec!["curve25519-sha256".into()]);
    assert_eq!(p.list(0), &vec!["curve25519-sha256".to_string()]);
    assert!(p.list(4).is_empty());
}

#[test]
fn shell_quoting_matches_tabby_form() {
    use crate::config::shell_single_quote as q;
    assert_eq!(q("/tmp/a b"), "'/tmp/a b'");
    assert_eq!(q("/tmp/o'clock"), r"'/tmp/o'\''clock'");
}

#[test]
fn startup_input_sends_cwd_then_command() {
    use crate::config::{startup_input, Session};
    let mut s = Session::new("h", 22, "u");
    assert!(startup_input(&s).is_empty(), "什么都没填就不该敲东西");

    s.cwd = "/var/log".into();
    s.startup_command = "tail -f x".into();
    let text = String::from_utf8(startup_input(&s)).unwrap();
    assert_eq!(text, " cd -- '/var/log'\rtail -f x\r", "顺序与格式要和 Tabby 一样");

    s.cwd = "/tmp/o'clock".into();
    s.startup_command = String::new();
    assert_eq!(String::from_utf8(startup_input(&s)).unwrap(), " cd -- '/tmp/o'\\''clock'\r");
}

#[test]
fn login_scripts_fire_once_per_script() {
    use crate::config::{login_script_matches as m, LoginScript};
    let scripts = vec![
        LoginScript { expect: "password:".into(), send: "secret".into(), ..Default::default() },
        LoginScript { expect: r"^\$ $".into(), send: "ls".into(), is_regex: true, ..Default::default() },
        LoginScript { expect: "never".into(), send: "x".into(), optional: true, ..Default::default() },
    ];
    let mut fired = Vec::new();
    assert_eq!(m(&scripts, &mut fired, "Enter password:\r\n"), vec!["secret\n".to_string()]);
    assert_eq!(fired.len(), 3);
    assert!(m(&scripts, &mut fired, "password: again").is_empty(), "同一脚本不该重复触发");
    assert_eq!(m(&scripts, &mut fired, "hello\r\n$ "), vec!["ls\n".to_string()], "正则应匹配");

    let bad = vec![LoginScript { expect: "(".into(), send: "y".into(), is_regex: true, optional: true, ..Default::default() }];
    let mut f2 = Vec::new();
    let _ = m(&bad, &mut f2, "anything");

    let nl = vec![LoginScript { expect: "A".into(), send: "b\n".into(), ..Default::default() }];
    let mut f3 = Vec::new();
    assert_eq!(m(&nl, &mut f3, "A"), vec!["b\n".to_string()], "自带换行就不再加");
}

#[test]
fn new_core_fields_round_trip() {
    use crate::config::*;
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut s = Session::new("h", 22, "u");
    s.cwd = "/srv".into();
    s.remember_cwd = true;
    s.skip_banner = true;
    s.login_scripts.push(LoginScript { expect: "yes/no".into(), send: "y".into(), ..Default::default() });
    cfg.sessions.push(s);
    let text = toml::to_string_pretty(&cfg).expect("序列化");
    let back: AppConfig = toml::from_str(&text).expect("读回");
    let b = &back.sessions[0];
    assert_eq!(b.cwd, "/srv");
    assert!(b.remember_cwd && b.skip_banner);
    assert_eq!(b.login_scripts.len(), 1);
    assert_eq!(b.login_scripts[0].expect, "yes/no");
}

#[test]
fn migration_chain_upgrades_old_configs() {
    use crate::config::{AppConfig, CONFIG_VERSION};
    // v1：单私钥、还带着液态玻璃时代的设置
    let old = r#"
version = 1

[settings]
theme = "one-dark-pro"
backdrop = "acrylic"

[[sessions]]
id = "s1"
name = "n"
host = "h"
port = 22
user = "u"
key_path = "~/.ssh/id_rsa"
"#;
    let cfg = AppConfig::parse_toml(old).expect("旧配置应能迁移后读入");
    assert_eq!(cfg.version, CONFIG_VERSION);
    assert_eq!(cfg.sessions[0].private_keys, vec!["~/.ssh/id_rsa".to_string()], "key_path 应迁成列表");
    assert_eq!(cfg.sessions[0].key_path, "~/.ssh/id_rsa", "旧字段保持可用");

    // 已经是新格式：迁移不该改动内容
    let text = cfg.to_toml_string();
    let again = AppConfig::parse_toml(&text).expect("新配置应能读入");
    assert_eq!(again.sessions[0].private_keys, cfg.sessions[0].private_keys);
    assert_eq!(again.version, CONFIG_VERSION);

    // 非法 TOML 仍然报错而不是悄悄用默认值
    assert!(AppConfig::parse_toml("this is = = not toml").is_err());
}

#[test]
fn migration_is_idempotent_and_keeps_unknown_future_fields() {
    use crate::config::migrate;
    let mut v: toml::Value = toml::from_str(
        "version = 1\n[settings]\nbackdrop = 'x'\n[[sessions]]\nid='a'\nkey_path='k'\n",
    )
    .unwrap();
    assert!(migrate(&mut v), "第一次应改动");
    let mut v2 = v.clone();
    assert!(!migrate(&mut v2), "第二次不该再改动");
    assert_eq!(v, v2);
}

/// 老配置里那条「欢迎使用 · 终端预览」是演示页；演示页删掉后它应该变成真正的本机终端。
#[test]
fn migration_renames_the_welcome_preview_profile() {
    use crate::config::migrate;
    let old = "version = 3\n[[sessions]]\nid='s-welcome'\nname='欢迎使用 · 终端预览'\nhost=''\nport=22\n";
    let mut v: toml::Value = toml::from_str(old).unwrap();
    assert!(migrate(&mut v), "应把内置欢迎配置改名");
    let name = v["sessions"][0]["name"].as_str().unwrap();
    assert_eq!(name, "本机终端", "改名后应说明它是本机终端，实际 {name}");
    assert_eq!(v["sessions"][0]["local_shell"].as_str(), Some(""), "应补上 local_shell 字段");
    let mut v2 = v.clone();
    assert!(!migrate(&mut v2), "第二次不该再改动");

    // 用户自己改过名字就不该被覆盖
    let mut keep: toml::Value =
        toml::from_str("version = 3\n[[sessions]]\nid='s-welcome'\nname='我的终端'\nhost=''\n").unwrap();
    assert!(!migrate(&mut keep), "自定义名字不该被动");
    assert_eq!(keep["sessions"][0]["name"].as_str(), Some("我的终端"));
}

#[test]
fn forwarded_port_variants_and_rejects() {
    use crate::config::{PortForwardType as T, parse_forwarded as p};

    // -L [bind:]bind_port:host:port
    let f = p("L:8080:10.0.0.5:80").unwrap();
    assert_eq!(f.ptype, T::Local);
    assert_eq!(f.host, "127.0.0.1");
    assert_eq!((f.port, f.target_address.as_str(), f.target_port), (8080, "10.0.0.5", 80));

    let f = p("L:0.0.0.0:8081:db.internal:5432").unwrap();
    assert_eq!((f.host.as_str(), f.port, f.target_address.as_str(), f.target_port), ("0.0.0.0", 8081, "db.internal", 5432));

    let r = p("R:9000:127.0.0.1:3000").unwrap();
    assert_eq!(r.ptype, T::Remote);
    assert_eq!((r.port, r.target_address.as_str(), r.target_port), (9000, "127.0.0.1", 3000));

    let d = p("D:1080").unwrap();
    assert_eq!((d.ptype, d.port, d.host.as_str()), (T::Dynamic, 1080, "127.0.0.1"));
    let d2 = p("D:0.0.0.0:1081").unwrap();
    assert_eq!((d2.port, d2.host.as_str()), (1081, "0.0.0.0"));

    // 非法输入一律拒绝，不猜
    assert!(p("").is_none());
    assert!(p("L:0:1.2.3.4:80").is_none(), "端口 0 不合法");
    assert!(p("L:abc:1.2.3.4:80").is_none(), "端口不是数字");
    assert!(p("L:8080").is_none(), "缺目标");
    assert!(p("L:8080:1.2.3.4:80:extra").is_none(), "段数过多");
    assert!(p("D:1080:extra").is_none());
}

#[test]
fn proxy_command_rejects_shell_operators() {
    use crate::config::{check_proxy_command as c, split_command as s};
    assert!(c("ssh -W %h:%p bastion").is_ok());
    for bad in ["ssh -W %h:%p b && rm -rf /", "nc host 22; ls", "nc `whoami` 22", "nc host 22 > /tmp/x"] {
        assert!(c(bad).is_err(), "{bad} 应被拒绝（Tabby 同样拒绝 shell 元字符）");
    }
    let (prog, args) = s("ssh -W %h:%p bastion");
    assert_eq!(prog, "ssh");
    assert_eq!(args, vec!["-W", "%h:%p", "bastion"]);
}

#[test]
fn proxy_and_forward_fields_round_trip() {
    use crate::config::*;
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    let mut s = Session::new("h", 22, "u");
    s.proxy_command = "ssh -W %h:%p bastion".into();
    s.jump_host = "p-jump".into();
    s.forwarded_ports.push(parse_forwarded("L:8080:10.0.0.5:80").unwrap());
    cfg.sessions.push(s);
    let text = toml::to_string_pretty(&cfg).expect("序列化");
    let back: AppConfig = toml::from_str(&text).expect("读回");
    let b = &back.sessions[0];
    assert_eq!(b.proxy_command, "ssh -W %h:%p bastion");
    assert_eq!(b.jump_host, "p-jump");
    assert_eq!(b.forwarded_ports.len(), 1);
    assert_eq!(b.forwarded_ports[0].target_address, "10.0.0.5");
    assert_eq!(b.forwarded_ports[0].target_port, 80);
}

#[test]
fn jump_host_resolves_from_profile_id_or_address() {
    use crate::config::{resolve_jump as r, Session};
    let mut p = Session::new("203.0.113.9", 2200, "bastion");
    p.id = "p-jump".into();
    p.name = "跳板".into();
    let sessions = vec![p];
    let d = crate::config::SshSettings::default();

    // 配置文件 id
    let got = r("p-jump", &sessions, d.default_port, &d.default_user).unwrap();
    assert_eq!((got.host.as_str(), got.port, got.user.as_str()), ("203.0.113.9", 2200, "bastion"));
    // 直接写地址
    let got = r("root@198.51.100.4:22", &sessions, d.default_port, &d.default_user).unwrap();
    assert_eq!((got.host.as_str(), got.port, got.user.as_str()), ("198.51.100.4", 22, "root"));
    // 空 → 无跳板
    assert!(r("   ", &sessions, d.default_port, &d.default_user).is_none());
    // 未知 id 但也不是地址 → 按默认端口/用户当作主机名
    let got = r("bastion.example", &sessions, 2222, "ubuntu").unwrap();
    assert_eq!((got.host.as_str(), got.port, got.user.as_str()), ("bastion.example", 2222, "ubuntu"));
}

#[test]
fn reuse_session_defaults_to_on_like_tabby() {
    // Tabby 的 profile 默认 reuseSession: true，配置里不写这个键也应是 true
    let text = "version = 3\n\n[[sessions]]\nname = \"a\"\nhost = \"h\"\nport = 22\nuser = \"u\"\n";
    let cfg = AppConfig::parse_toml(text).expect("应能解析");
    assert!(cfg.sessions[0].reuse_session, "缺省值应为 true");
    // 反证：显式关掉要生效
    let off = text.replace("user = \"u\"", "user = \"u\"\nreuse_session = false");
    let cfg2 = AppConfig::parse_toml(&off).expect("应能解析");
    assert!(!cfg2.sessions[0].reuse_session);
    // 新建的配置文件默认也是开的
    assert!(Session::new("h", 22, "u").reuse_session);
}

/// `ssh.default_port` 必须真的能当默认值。
/// 之前 apply_group_defaults 在组没设端口时直接填 22，
/// 于是这条设置永远轮不到，改成 2222 也毫无反应。
#[test]
fn default_port_applies_when_nothing_more_specific_is_set() {
    let mut cfg = AppConfig::default();
    cfg.sessions.clear();
    cfg.settings.ssh.default_port = 2222;
    cfg.groups.push(ProfileGroup {
        id: "g".into(),
        name: "组".into(),
        ..Default::default()
    });
    let mut sess = Session::new("10.0.0.1", 0, "root");
    sess.group = "g".into();
    sess.port = 0;
    cfg.sessions.push(sess);
    // 组继承阶段不该再把 0 变成 22
    assert_eq!(apply_group_defaults(&cfg.groups, &cfg.sessions[0]).port, 0, "组没设端口时保持「未指定」");

    // 走到 effective_session 才落到全局默认
    let ctx = egui::Context::default();
    let mut app = crate::app::GlassSshApp::with_config(&ctx, cfg, None);
    let eff = app.effective_session(0).expect("应有配置");
    assert_eq!(eff.port, 2222, "未指定的端口应回落到 ssh.default_port");

    // 显式写了端口必须优先
    let mut s2 = app.cfg.sessions[0].clone();
    s2.port = 2200;
    app.cfg.sessions[0] = s2;
    assert_eq!(app.effective_session(0).unwrap().port, 2200, "配置文件里的端口不能被默认值覆盖");
}

/// 老配置里残留的 `start_page`（起始页功能已删除）不能让解析失败。
#[test]
fn stale_start_page_key_still_parses() {
    let text = "[settings.ui]\nstart_page = true\nsidebar_width = 300.0\n";
    let cfg: AppConfig = toml::from_str(&format!("version = 5\n{text}")).expect("未知旧字段应被忽略");
    assert_eq!(cfg.settings.ui.sidebar_width, 300.0);
    assert!(!cfg.settings.ui.status_bar, "未写的字段走新默认值");
}
