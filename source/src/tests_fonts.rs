//! 字体层测试：字体表装配顺序、图标字体存活、度量随设置变化。
//!
//! 这里覆盖了两个真实发生过的缺陷：
//! 1. 界面字体被插到 Monospace 链首位，导致终端用比例字体渲染、网格错位；
//! 2. 图标字体在 apply() 之外单独注册，改字体后 set_fonts 把图标家族整个丢掉，图标全变豆腐块。

use crate::config::FontSettings;
use crate::fonts::{FaceWant, FontEngine};
use egui::{Context, FontFamily};


fn mono_chain(ctx: &Context) -> Vec<String> {
    ctx.fonts(|f| f.definitions().families.get(&FontFamily::Monospace).cloned()).unwrap_or_default()
}

#[test]
fn terminal_font_is_first_in_monospace_chain() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    let fs = FontSettings::default();
    eng.apply(&ctx, &fs);
    let chain = mono_chain(&ctx);
    assert!(!chain.is_empty(), "Monospace 家族不能为空");
    if eng.active_term_family.is_empty() {
        // 系统里没有任何常见等宽字体时，至少要有一个可用回退
        assert!(chain.len() >= 1);
    } else {
        assert_eq!(chain.first().unwrap(), "gsstb-term", "终端字体必须排在等宽链首位");
        let ui_pos = chain.iter().position(|k| k == "gsstb-ui");
        if let Some(pos) = ui_pos {
            assert!(pos > 0, "界面（比例）字体不能排在等宽链首位，否则终端会错位");
        }
    }
}

#[test]
fn icon_family_survives_repeated_apply_with_changed_settings() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    if !eng.catalog.has_icon_font() {
        // 非 Windows 或没有图标字体时，只验证不会 panic
        eprintln!("本机没有 Segoe Fluent Icons / MDL2，跳过图标断言");
        return;
    }

    let mut fs = FontSettings::default();
    assert!(eng.apply(&ctx, &fs), "首次 apply 应报告变化");
    let defs = ctx.fonts(|f| f.definitions().clone());
    assert!(defs.families.contains_key(&FontFamily::Name("gsstb-icons".into())), "图标家族必须注册");

    // 用户在设置页改字体：再次 apply（这正是之前图标丢失的路径）
    fs.term_size = 17.0;
    fs.ui_family = "Segoe UI".to_string();
    assert!(eng.apply(&ctx, &fs), "设置变化后 apply 应重新装配字体表");
    let defs = ctx.fonts(|f| f.definitions().clone());
    assert!(
        defs.families.contains_key(&FontFamily::Name("gsstb-icons".into())),
        "改字体后图标家族必须仍然存在（回归：图标乱码）"
    );
    assert!(defs.font_data.contains_key("gsstb-icons"), "图标字体数据必须存在");

    // 反复切换也不能丢
    for size in [12.0, 14.0, 20.0] {
        fs.term_size = size;
        eng.apply(&ctx, &fs);
        let defs = ctx.fonts(|f| f.definitions().clone());
        assert!(defs.families.contains_key(&FontFamily::Name("gsstb-icons".into())), "size={size} 后图标家族丢失");
    }
}

#[test]
fn apply_is_idempotent_until_settings_change() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    let fs = FontSettings::default();
    assert!(eng.apply(&ctx, &fs));
    assert!(!eng.apply(&ctx, &fs), "设置未变时不应重复装配字体");
    let mut fs2 = fs.clone();
    fs2.line_height = 1.6;
    assert!(eng.apply(&ctx, &fs2), "设置变化后必须重新装配");
}

#[test]
fn metrics_follow_font_settings() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    let mut fs = FontSettings::default();
    eng.apply(&ctx, &fs);
    eng.refresh(&ctx, &fs);
    let small = eng.metrics;
    assert!(small.advance > 0.0 && small.cell_h > 0.0, "度量必须为正");

    fs.term_size = 28.0;
    eng.apply(&ctx, &fs);
    eng.refresh(&ctx, &fs);
    let big = eng.metrics;
    assert!(big.advance > small.advance, "字号变大后单元格宽度应变大: {small:?} -> {big:?}");

    // 字距直接进入单元格宽度
    fs.letter_spacing = 4.0;
    eng.refresh(&ctx, &fs);
    assert!((eng.metrics.advance - (big.advance + 4.0)).abs() < 0.6, "字距应叠加到单元格宽度");
}

#[test]
fn line_height_affects_cell_height_only() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    let mut fs = FontSettings::default();
    eng.apply(&ctx, &fs);
    eng.refresh(&ctx, &fs);
    let base = eng.metrics;
    fs.line_height = 1.8;
    eng.refresh(&ctx, &fs);
    let tall = eng.metrics;
    assert!(tall.cell_h > base.cell_h, "行高倍数变大应只增大行高");
    assert!((tall.advance - base.advance).abs() < 0.01, "行高不应影响字宽");
}

#[test]
fn bold_and_italic_face_detection() {
    let eng = FontEngine::new();
    // 常见编程字体一般有独立粗体；检测结论必须与目录内容一致
    if let Some(fam) = eng.catalog.auto_monospace() {
        let has_bold = fam.has_separate(FaceWant::Bold);
        let bold = fam.face(FaceWant::Bold);
        assert!(bold.is_some(), "任何家族都应能回退到一个字面");
        if has_bold {
            let reg = fam.face(FaceWant::Regular).unwrap();
            assert_ne!((bold.unwrap().path.clone(), bold.unwrap().index), (reg.path.clone(), reg.index));
        }
    }
}

#[test]
fn picker_lists_only_monospace_when_requested() {
    let eng = FontEngine::new();
    let mono = eng.catalog.picker_names(true);
    for name in &mono {
        let clean = name.split("  (").next().unwrap();
        let fam = eng.catalog.find(clean).unwrap_or_else(|| panic!("列表项 {name} 无法回查"));
        assert!(fam.monospaced, "{clean} 不是等宽字体却出现在等宽列表");
    }
    let all = eng.catalog.picker_names(false);
    assert!(all.len() >= mono.len());
}

#[test]
fn unknown_font_family_degrades_gracefully() {
    let ctx = Context::default();
    let mut eng = FontEngine::new();
    let mut fs = FontSettings::default();
    fs.term_family = "不存在的字体 XYZ".to_string();
    fs.ui_family = "不存在的字体 ABC".to_string();
    fs.cjk_fallback = "不存在的字体 CJK".to_string();
    eng.apply(&ctx, &fs);
    eng.refresh(&ctx, &fs);
    assert!(eng.metrics.advance > 0.0, "指定了不存在的字体时仍要能回退并给出度量");
    assert_eq!(eng.catalog.describe("不存在的字体 XYZ"), "未安装，使用回退字体");
}
