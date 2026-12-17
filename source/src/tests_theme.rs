//! 主题层测试：内置主题数据完整性、明暗派生、明暗对应关系、写入 egui Style 的结果。

use crate::theme::{self, ChromeTuning, Palette, ThemeSpec, built_in_themes};
use egui::{Color32, Style};

/// 主题测试统一走默认风格，等价于旧签名。
fn palette(spec: &ThemeSpec, force: Option<bool>) -> Palette {
    Palette::from_spec(spec, force, crate::prism::ColorStyle::Vivid)
}

fn tuning() -> ChromeTuning {
    ChromeTuning { corner: 8.0, ..Default::default() }
}

#[test]
fn built_in_themes_are_well_formed() {
    let specs = built_in_themes();
    assert!(specs.len() >= 40, "内置主题数量过少: {}", specs.len());

    let mut ids = std::collections::HashSet::new();
    for s in &specs {
        assert!(!s.id.is_empty(), "主题 id 不能为空");
        assert!(ids.insert(s.id.clone()), "主题 id 重复: {}", s.id);
        assert!(!s.name.is_empty(), "{} 缺少名称", s.id);
        assert!(!s.group.is_empty(), "{} 缺少分组", s.id);
        let n = s.clone().normalized();
        assert_ne!(n.accent, 0, "{} 强调色应被补全", s.id);
        assert_ne!(n.cursor, 0, "{} 光标色应被补全", s.id);
        // 颜色分量都在 24 位内
        for (name, v) in [("bg", s.bg), ("fg", s.fg), ("accent", s.accent)] {
            assert!(v <= 0xFF_FFFF, "{} 的 {} 超出 24 位: {:#08x}", s.id, name, v);
        }
        for (i, c) in s.ansi.iter().enumerate() {
            assert!(*c <= 0xFF_FFFF, "{} 的 ansi[{i}] 超出 24 位", s.id);
        }
    }
}

#[test]
fn palette_is_fully_opaque_for_classic_look() {
    // 经典外观不允许任何半透明界面色（亚克力已移除）
    for spec in built_in_themes() {
        let pal = palette(&spec, None);
        for (field, c) in [
            ("window", pal.window),
            ("surface", pal.surface),
            ("surface_raised", pal.surface_raised),
            ("surface_solid", pal.surface_solid),
            ("border", pal.border),
            ("text", pal.text),
            ("text_dim", pal.text_dim),
            ("text_strong", pal.text_strong),
            ("accent", pal.accent),
            ("term_bg", pal.term_bg),
            ("term_fg", pal.term_fg),
            ("cursor", pal.cursor),
            ("selection", pal.selection),
        ] {
            assert_eq!(c.a(), 255, "{} 的界面色 {field} 不应半透明 (a={})", spec.id, c.a());
        }
        for i in 0..256 {
            assert_eq!(pal.ansi_full[i].a(), 255, "{} 的 ansi_full[{i}] 带 alpha", spec.id);
        }
    }
}

#[test]
fn ansi256_table_layout_is_correct() {
    let spec = built_in_themes().into_iter().find(|s| s.id == "one-dark-pro").unwrap();
    let pal = palette(&spec, None);
    // 0..16 来自主题
    assert_eq!(pal.ansi_full[1], Color32::from_rgb(0xe0, 0x6c, 0x75));
    // 16..232 是 6x6x6 立方
    assert_eq!(pal.ansi_full[16], Color32::from_rgb(0, 0, 0));
    assert_eq!(pal.ansi_full[231], Color32::from_rgb(0xFF, 0xFF, 0xFF), "6x6x6 立方右上角为纯白");
    assert_eq!(pal.ansi_full[46], Color32::from_rgb(0, 0xFF, 0), "xterm 46 应为纯绿");
    // 232..256 是灰阶
    assert_eq!(pal.ansi_full[232], Color32::from_rgb(8, 8, 8));
    assert_eq!(pal.ansi_full[255], Color32::from_rgb(238, 238, 238));
    assert_eq!(pal.color_index(255), pal.ansi_full[255]);
}

#[test]
fn forced_mode_flips_chrome_but_keeps_terminal_palette() {
    let dark = built_in_themes().into_iter().find(|s| s.id == "one-dark-pro").unwrap();
    let pal = palette(&dark, Some(false));
    assert!(!pal.dark, "强制浅色后界面应为浅色");
    // 终端保持主题自身的配色组合（深色底 + 浅色字），不能一半深一半浅
    assert_eq!(pal.term_fg, Color32::from_rgb(0xab, 0xb2, 0xbf));
    assert_eq!(pal.term_bg, Color32::from_rgb(0x28, 0x2c, 0x34));
    assert_ne!(pal.window, pal.term_bg, "强制换模式时界面用中性底色，终端保留自身配色");
    let auto = palette(&dark, None);
    assert_eq!(auto.window, auto.term_bg, "跟随主题时界面底色应等于主题底色");
    // 但界面文字/面板换成浅色体系
    assert!(pal.text.intensity() < 0.5, "强制浅色后界面正文应为深色字");
    let pal2 = palette(&dark, Some(true));
    assert!(pal2.dark);
    let auto = palette(&dark, None);
    assert!(auto.dark, "One Dark Pro 默认应为深色");
}

#[test]
fn counterpart_finds_light_and_dark_pairs() {
    let specs = built_in_themes();
    let find = |id: &str| specs.iter().find(|s| s.id == id).cloned().unwrap_or_else(|| panic!("缺少主题 {id}"));

    let cases = [
        ("one-dark-pro", "one-light"),
        ("one-dark", "one-light"),
        ("catppuccin-mocha", "catppuccin-latte"),
        ("catppuccin-frappe", "catppuccin-latte"),
        ("tokyo-night", "tokyo-night-light"),
        ("github-dark", "github-light"),
        ("github-dimmed", "github-light"),
        ("gruvbox-dark", "gruvbox-light"),
        ("solarized-dark", "solarized-light"),
        ("ayu-dark", "ayu-light"),
        ("nord", "nord-snow"),
        ("win11-dark", "win11-light"),
        ("apple-dark", "apple-light"),
        ("everforest-dark", "everforest-light"),
    ];
    for (from, want) in cases {
        let got = theme::counterpart(&specs, &find(from), false).unwrap_or_else(|| panic!("{from} 找不到浅色对应"));
        assert_eq!(got.id, want, "{from} 的浅色对应应为 {want}，实际 {}", got.id);
        assert!(!got.dark);
    }

    // 反向：浅色找深色
    let back = theme::counterpart(&specs, &find("one-light"), true).unwrap();
    assert!(back.dark, "one-light 的深色对应必须真的是深色");

    // 没有同组对应时回落到系统中性主题
    for solo in ["kanagawa", "night-owl", "synthwave", "panda"] {
        let got = theme::counterpart(&specs, &find(solo), false).unwrap_or_else(|| panic!("{solo} 应有兜底主题"));
        assert_eq!(got.id, "win11-light", "{solo} 的兜底不正确");
    }
}

#[test]
fn applying_style_produces_opaque_visuals() {
    for spec in [built_in_themes()[0].clone(), built_in_themes()[2].clone()] {
        let pal = palette(&spec, None);
        let mut style = Style::default();
        pal.apply(&mut style, tuning());
        assert_eq!(style.visuals.panel_fill.a(), 255);
        assert_eq!(style.visuals.window_fill.a(), 255);
        assert_eq!(style.visuals.extreme_bg_color, pal.term_bg_solid);
        assert_eq!(style.visuals.override_text_color, Some(pal.text));
        assert_eq!(style.visuals.dark_mode, pal.dark);
        assert_eq!(style.spacing.item_spacing, egui::vec2(7.0, 6.0));
        // 圆角来自设置
        assert_eq!(style.visuals.window_corner_radius, CornerRadiusOf(tuning().corner).value());
    }
}

struct CornerRadiusOf(f32);
impl CornerRadiusOf {
    fn value(&self) -> egui::CornerRadius {
        egui::CornerRadius::same(self.0.clamp(0.0, 24.0) as u8)
    }
}

#[test]
fn theme_spec_toml_round_trip() {
    let spec = built_in_themes().into_iter().find(|s| s.id == "dracula").unwrap();
    let text = toml::to_string_pretty(&spec).unwrap();
    let back: ThemeSpec = toml::from_str(&text).unwrap();
    assert_eq!(spec, back, "主题 TOML 往返不一致");

    // 自定义主题可以只写部分字段
    let partial = r#"
id = "mine"
name = "我的主题"
bg = 0x101010
fg = 0xE0E0E0
"#;
    let parsed: ThemeSpec = toml::from_str(partial).unwrap();
    assert_eq!(parsed.id, "mine");
    assert_eq!(parsed.ansi.len(), 16, "缺省 ansi 应使用默认表");
    let pal = palette(&parsed, None);
    assert_eq!(pal.name, "我的主题");
}

#[test]
fn normalized_fills_accent_and_cursor() {
    let mut spec = ThemeSpec::new("t", "T", "G", true, 0x101010, 0xE0E0E0, [0x202020; 16]);
    spec.accent = 0;
    spec.cursor = 0;
    let n = spec.clone().normalized();
    assert_eq!(n.accent, spec.ansi[4], "强调色应回退到 ANSI 蓝");
    assert_eq!(n.cursor, n.accent, "光标色应回退到强调色");
    spec.accent = 0xFF_00_00;
    assert_eq!(spec.normalized().cursor, 0xFF_00_00);
}
