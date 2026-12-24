//! 字体枚举与 egui 字体安装：终端字体、字号、行高、字距、粗体/斜体字面都可自定义。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Context, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use fontdb::{Database, Source, Style};

use crate::config::FontSettings;

#[derive(Clone, Debug)]
pub struct FaceEntry {
    pub style: String,
    pub weight: u16,
    pub italic: bool,
    pub path: PathBuf,
    pub index: u32,
}

#[derive(Clone, Debug)]
pub struct FamilyEntry {
    pub name: String,
    pub monospaced: bool,
    pub faces: Vec<FaceEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceWant {
    Regular,
    Bold,
    Italic,
}

impl FamilyEntry {
    /// 按样式挑选最接近的字面。
    pub fn face(&self, want: FaceWant) -> Option<&FaceEntry> {
        let score = |f: &FaceEntry| -> u8 {
            let lower = f.style.to_lowercase();
            match want {
                FaceWant::Regular => {
                    if lower.contains("regular") || lower == "normal" || lower.contains("book") {
                        3
                    } else if f.weight == 400 && !f.italic {
                        2
                    } else {
                        1
                    }
                }
                FaceWant::Bold => {
                    if lower.contains("bold") && !lower.contains("black") && !lower.contains("extra") {
                        3
                    } else if (600..=800).contains(&f.weight) {
                        2
                    } else {
                        0
                    }
                }
                FaceWant::Italic => {
                    if lower.contains("italic") {
                        3
                    } else if lower.contains("oblique") {
                        2
                    } else {
                        0
                    }
                }
            }
        };
        self.faces
            .iter()
            .map(|f| (score(f), f))
            .filter(|(s, _)| *s > 0)
            .max_by_key(|(s, f)| (*s, std::cmp::Reverse((f.weight as i32 - want.target_weight() as i32).abs())))
            .map(|(_, f)| f)
            .or_else(|| self.faces.first())
    }

    pub fn has_separate(&self, want: FaceWant) -> bool {
        let Some(reg) = self.face(FaceWant::Regular) else { return false };
        let Some(other) = self.face(want) else { return false };
        other.path != reg.path || other.index != reg.index
    }
}

impl FaceWant {
    fn target_weight(self) -> u16 {
        match self {
            FaceWant::Regular => 400,
            FaceWant::Bold => 700,
            FaceWant::Italic => 400,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FontCatalog {
    pub families: Vec<FamilyEntry>,
}

/// 用户未指定终端字体时，按顺序尝试这些常见编程字体。
/// 前段是 Windows 上质量与可得性最好的几档；后段补的是 Termius 字体表里
/// 我们原先没有覆盖的家族（Fira Mono / Meslo / Anonymous Pro / PT Mono 等），
/// 装了就能被自动选中。
const AUTO_MONO: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "JetBrainsMono Nerd Font",
    "Fira Code",
    "Source Code Pro",
    "IBM Plex Mono",
    "SF Mono",
    "Menlo",
    "Consolas",
    "Fira Mono",
    "Meslo LG S",
    "Meslo LGS NF",
    "Meslo",
    "Anonymous Pro",
    "Inconsolata",
    "Ubuntu Mono",
    "PT Mono",
    "Droid Sans Mono",
    "DejaVu Sans Mono",
    "Courier New",
];

const AUTO_UI: &[&str] = &["Segoe UI Variable Text", "Segoe UI", "PingFang SC", "Ubuntu"];

impl FontCatalog {
    pub fn scan() -> FontCatalog {
        let mut db = Database::new();
        db.load_system_fonts();

        let mut map: HashMap<String, FamilyEntry> = HashMap::new();
        for face in db.faces() {
            let Some(name) = face.families.first().map(|(n, _)| n.clone()) else { continue };
            if name.is_empty() {
                continue;
            }
            let path = match &face.source {
                Source::File(p) => p.clone(),
                Source::SharedFile(p, _) => p.clone(),
                Source::Binary(_) => continue,
            };
            let italic = matches!(face.style, Style::Italic | Style::Oblique);
            let style_name = match face.style {
                Style::Normal => "Regular",
                Style::Italic => "Italic",
                Style::Oblique => "Oblique",
            };
            let entry = map.entry(name.clone()).or_insert_with(|| FamilyEntry {
                name: name.clone(),
                monospaced: face.monospaced,
                faces: Vec::new(),
            });
            entry.monospaced |= face.monospaced;
            if !entry.faces.iter().any(|f| f.path == path && f.index == face.index) {
                entry.faces.push(FaceEntry {
                    style: style_name.to_string(),
                    weight: face.weight.0,
                    italic,
                    path,
                    index: face.index,
                });
            }
        }

        let mut families: Vec<FamilyEntry> = map.into_values().collect();
        families.sort_by(|a, b| {
            b.monospaced
                .cmp(&a.monospaced)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        FontCatalog { families }
    }

    pub fn find(&self, name: &str) -> Option<&FamilyEntry> {
        self.families.iter().find(|f| f.name == name)
    }

    pub fn auto_monospace(&self) -> Option<&FamilyEntry> {
        AUTO_MONO
            .iter()
            .find_map(|n| self.find(n))
            .or_else(|| self.families.iter().find(|f| f.monospaced))
    }

    pub fn auto_ui(&self) -> Option<&FamilyEntry> {
        AUTO_UI.iter().find_map(|n| self.find(n)).or_else(|| self.families.first())
    }

    /// 图标字体家族（Win11 的 Segoe Fluent Icons，退化到 Win10 的 MDL2）。
    pub fn icon_family(&self) -> Option<&FamilyEntry> {
        self.find("Segoe Fluent Icons").or_else(|| self.find("Segoe MDL2 Assets"))
    }

    pub fn has_icon_font(&self) -> bool {
        self.icon_family().is_some()
    }

    pub fn describe(&self, name: &str) -> String {
        match self.find(name) {
            Some(f) => format!(
                "{} 个字面 · {}",
                f.faces.len(),
                if f.monospaced { "等宽" } else { "比例" }
            ),
            None => "未安装，使用回退字体".to_string(),
        }
    }

    /// 设置页下拉列表；`monospace_only` 用于终端字体选择。
    pub fn picker_names(&self, monospace_only: bool) -> Vec<String> {
        self.families
            .iter()
            .filter(|f| !monospace_only || f.monospaced)
            .map(|f| format!("{}  ({})", f.name, if f.monospaced { "等宽" } else { "比例" }))
            .collect()
    }
}

/// 终端单元格度量（逻辑 point）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub advance: f32,
    pub cell_h: f32,
    pub row_height: f32,
    pub font_size: f32,
}

impl Default for CellMetrics {
    fn default() -> Self {
        Self { advance: 8.4, cell_h: 20.0, row_height: 16.0, font_size: 14.0 }
    }
}

/// 一次要装进 egui 的字体。
struct Pending {
    key: &'static str,
    face: FaceEntry,
    families: Vec<FontFamily>,
    /// true = 插到家族链最前面（主字体），false = 追加（回退）。
    primary: bool,
}

pub struct FontEngine {
    pub catalog: FontCatalog,
    bytes: HashMap<PathBuf, Vec<u8>>,
    applied: Option<u64>,
    pub metrics: CellMetrics,
    pub mono: FontId,
    pub mono_bold: FontId,
    pub mono_italic: FontId,
    pub has_bold_face: bool,
    pub has_italic_face: bool,
    /// 实际生效的终端字体名，状态栏展示用。
    pub active_term_family: String,
}

impl Default for FontEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl FontEngine {
    pub fn new() -> Self {
        Self {
            catalog: FontCatalog::scan(),
            bytes: HashMap::new(),
            applied: None,
            metrics: CellMetrics::default(),
            mono: FontId::monospace(14.0),
            mono_bold: FontId::monospace(14.0),
            mono_italic: FontId::monospace(14.0),
            has_bold_face: false,
            has_italic_face: false,
            active_term_family: String::new(),
        }
    }

    /// 安装字体数据到 egui。返回是否发生变化。
    pub fn apply(&mut self, ctx: &Context, fs: &FontSettings) -> bool {
        let key = {
            use std::hash::Hash;
            let mut h = std::collections::hash_map::DefaultHasher::new();
            format!("{fs:?}").hash(&mut h);
            std::hash::Hasher::finish(&h)
        };
        if self.applied == Some(key) {
            return false;
        }
        self.applied = Some(key);

        let term = if fs.term_family.is_empty() {
            self.catalog.auto_monospace()
        } else {
            self.catalog.find(&fs.term_family).or_else(|| self.catalog.auto_monospace())
        };
        let ui = if fs.ui_family.is_empty() {
            self.catalog.auto_ui()
        } else {
            self.catalog.find(&fs.ui_family).or_else(|| self.catalog.auto_ui())
        };
        let cjk = if fs.cjk_fallback.is_empty() { None } else { self.catalog.find(&fs.cjk_fallback) };

        self.active_term_family = term.map(|t| t.name.clone()).unwrap_or_default();
        self.has_bold_face = term.map(|t| t.has_separate(FaceWant::Bold)).unwrap_or(false);
        self.has_italic_face = term.map(|t| t.has_separate(FaceWant::Italic)).unwrap_or(false);

        let mut pending: Vec<Pending> = Vec::new();
        if let Some(t) = term {
            if let Some(f) = t.face(FaceWant::Regular) {
                pending.push(Pending {
                    key: "gsstb-term",
                    face: f.clone(),
                    families: vec![FontFamily::Monospace],
                    primary: true,
                });
            }
            if self.has_bold_face {
                if let Some(f) = t.face(FaceWant::Bold) {
                    pending.push(Pending {
                        key: "gsstb-term-bold",
                        face: f.clone(),
                        families: vec![FontFamily::Name("term-bold".into())],
                        primary: true,
                    });
                }
            }
            if self.has_italic_face {
                if let Some(f) = t.face(FaceWant::Italic) {
                    pending.push(Pending {
                        key: "gsstb-term-italic",
                        face: f.clone(),
                        families: vec![FontFamily::Name("term-italic".into())],
                        primary: true,
                    });
                }
            }
        }
        if let Some(u) = ui {
            if let Some(f) = u.face(FaceWant::Regular) {
                // 界面字体只作为比例字体的主字体；对等宽字体而言它是"缺字兜底"，
                // 必须排在最后，否则终端会用比例字体渲染，网格就错位了。
                pending.push(Pending {
                    key: "gsstb-ui",
                    face: f.clone(),
                    families: vec![FontFamily::Proportional],
                    primary: true,
                });
                pending.push(Pending {
                    key: "gsstb-ui",
                    face: f.clone(),
                    families: vec![FontFamily::Monospace],
                    primary: false,
                });
            }
            if let Some(b) = u.face(FaceWant::Bold) {
                pending.push(Pending {
                    key: "gsstb-ui-bold",
                    face: b.clone(),
                    families: vec![FontFamily::Name("ui-bold".into())],
                    primary: true,
                });
            }
        }
        if let Some(c) = cjk {
            if let Some(f) = c.face(FaceWant::Regular) {
                pending.push(Pending {
                    key: "gsstb-cjk",
                    face: f.clone(),
                    families: vec![FontFamily::Monospace, FontFamily::Proportional],
                    primary: false,
                });
            }
        }

        // 图标字体（Segoe Fluent Icons / MDL2）必须和字体表一起安装：
        // 之前它在 apply() 之外单独注册，改字体后 set_fonts 会把图标家族整个丢掉，
        // 所有图标立刻变成豆腐块。
        if let Some(icons) = self.catalog.icon_family() {
            if let Some(f) = icons.faces.first() {
                pending.push(Pending {
                    key: "gsstb-icons",
                    face: f.clone(),
                    families: vec![FontFamily::Name("gsstb-icons".into())],
                    primary: true,
                });
            }
        }

        let mut defs = FontDefinitions::default();
        for p in pending {
            let Some(mut fd) = self.read_face(&p.face) else { continue };
            fd.tweak.scale = 1.0;
            defs.font_data.insert(p.key.to_string(), Arc::new(fd));
            for fam in p.families {
                let list = defs.families.entry(fam).or_default();
                list.retain(|k| k != p.key);
                if p.primary {
                    list.insert(0, p.key.to_string());
                } else {
                    list.push(p.key.to_string());
                }
            }
        }

        ctx.set_fonts(defs);
        true
    }

    fn read_face(&mut self, face: &FaceEntry) -> Option<FontData> {
        if !self.bytes.contains_key(&face.path) {
            let data = std::fs::read(&face.path).ok()?;
            self.bytes.insert(face.path.clone(), data);
        }
        let data = self.bytes.get(&face.path)?.clone();
        let mut fd = FontData::from_owned(data);
        fd.index = face.index;
        Some(fd)
    }

    /// 刷新文字样式与终端度量；度量变化时返回 true（需要重绘）。
    pub fn refresh(&mut self, ctx: &Context, fs: &FontSettings) -> bool {
        let scale = if fs.ui_scale > 0.1 { fs.ui_scale } else { 1.0 };
        let ui = (fs.ui_size * scale).clamp(9.0, 40.0);
        let term = (fs.term_size * scale).clamp(8.0, 64.0);
        let lh = if fs.line_height > 0.5 { fs.line_height } else { 1.2 };

        let mono = FontId::new(term, FontFamily::Monospace);
        self.mono = mono.clone();
        self.mono_bold = if self.has_bold_face { FontId::new(term, FontFamily::Name("term-bold".into())) } else { mono.clone() };
        self.mono_italic = if self.has_italic_face {
            FontId::new(term, FontFamily::Name("term-italic".into()))
        } else {
            mono.clone()
        };

        let (advance, row) = ctx.fonts_mut(|f| {
            let a = f.glyph_width(&mono, 'M').max(1.0);
            let r = f.row_height(&mono).max(1.0);
            (a, r)
        });

        let old = self.metrics;
        self.metrics = CellMetrics {
            advance: advance + fs.letter_spacing,
            row_height: row,
            cell_h: (row * lh).max(row),
            font_size: term,
        };

        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let mono = mono.clone();
            ctx.style_mut_of(theme, move |st| {
                st.text_styles.insert(TextStyle::Body, FontId::proportional(ui));
                st.text_styles.insert(TextStyle::Button, FontId::proportional(ui));
                st.text_styles.insert(TextStyle::Small, FontId::proportional((ui - 2.0).max(8.0)));
                st.text_styles.insert(TextStyle::Heading, FontId::proportional(ui + 4.0));
                st.text_styles.insert(TextStyle::Monospace, mono);
            });
        }

        old != self.metrics
    }
}
