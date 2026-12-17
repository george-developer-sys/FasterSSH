//! 主题定义：终端调色板 + 由 `prism`（prism_ui 设计语言移植层）派生的界面配色。

use egui::style::WidgetVisuals;
use egui::{Color32, CornerRadius, Shadow, Stroke, Visuals};

use crate::prism::{self, ColorStyle, Scheme, SurfaceLevel};

// ---------------------------------------------------------------- 工具函数

pub fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn to_u32(c: Color32) -> u32 {
    ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | c.b() as u32
}

/// 在 sRGB 空间混合两个颜色，`t = 0.0` 时保留 `a`。
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// 直接指定 alpha（0.0..=1.0）。
pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 把主题底色当作“页面”层，按 scheme 自己的层级差推移到目标层。
/// 这样既尊重用户选的终端底色，又拿到 iOS 那套只往上（深色）或只往下（浅色）的层次。
fn tier_of(base: Color32, scheme: &Scheme, target: Color32) -> Color32 {
    let page = SurfaceLevel::Page.color_of(scheme);
    let delta = prism::tone_of(target) - prism::tone_of(page);
    let b = prism::rgb_to_lab(base);
    let t = prism::rgb_to_lab(target);
    // 色相与 chroma 走向量混合：底色自带的色彩记忆保留一半，另一半染上强调色的中性调。
    let vx = b.a * 0.55 + t.a * 0.45;
    let vy = b.b * 0.55 + t.b * 0.45;
    prism::lch_to_color(
        vy.atan2(vx).to_degrees(),
        vx.hypot(vy),
        (b.l + delta).clamp(0.0, 100.0),
    )
}

fn shift_tier(base: Color32, scheme: &Scheme, level: SurfaceLevel) -> Color32 {
    tier_of(base, scheme, level.color_of(scheme))
}

/// prism_ui 的 `Color.shiftTone` 转发，避免各处都写 `prism::`。
pub fn shift_tone(c: Color32, delta: f32) -> Color32 {
    prism::shift_tone(c, delta)
}

// -------------------------------------------------------------------- 规格

/// 一个主题的最小描述，可直接序列化到配置文件里，也支持用户自定义。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ThemeSpec {
    pub id: String,
    pub name: String,
    pub group: String,
    pub dark: bool,
    pub bg: u32,
    pub fg: u32,
    /// 0 表示跟随强调色。
    pub cursor: u32,
    /// 0 表示自动派生。
    pub selection: u32,
    pub ansi: [u32; 16],
    /// 0 表示使用 ANSI 蓝。
    pub accent: u32,
    /// 0 表示由 bg 派生。
    pub panel: u32,
    /// 0 表示由 fg/bg 派生。
    pub border: u32,
    pub custom: bool,
}

impl Default for ThemeSpec {
    fn default() -> Self {
        // accent / selection 一律留 0 走派生：写死具体值会让「只写 id+name+bg+fg」
        // 的自定义主题悄悄继承这套蓝色，而整套界面色现在都由 accent 派生。
        Self::new("custom", "自定义主题", "自定义", true, 0x1e1f29, 0xd7dae0, ONE_DARK_ANSI)
            .with(|t| {
                t.custom = true;
            })
    }
}

const ONE_DARK_ANSI: [u32; 16] = [
    0x3f4451, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf, 0x4b5263,
    0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
];

impl ThemeSpec {
    pub fn new(
        id: &str,
        name: &str,
        group: &str,
        dark: bool,
        bg: u32,
        fg: u32,
        ansi: [u32; 16],
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            dark,
            bg,
            fg,
            cursor: 0,
            selection: 0,
            ansi,
            accent: 0,
            panel: 0,
            border: 0,
            custom: false,
        }
    }

    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// 补全可派生字段，供编辑器和内置主题共用。
    pub fn normalized(mut self) -> Self {
        if self.accent == 0 {
            self.accent = self.ansi[4];
        }
        if self.cursor == 0 {
            self.cursor = self.accent;
        }
        self
    }
}

macro_rules! ansi16 {
    ($a:expr,$b:expr,$c:expr,$d:expr,$e:expr,$f:expr,$g:expr,$h:expr,
     $i:expr,$j:expr,$k:expr,$l:expr,$m:expr,$n:expr,$o:expr,$p:expr) => {
        [$a, $b, $c, $d, $e, $f, $g, $h, $i, $j, $k, $l, $m, $n, $o, $p]
    };
}

/// 内置主题集合。
pub fn built_in_themes() -> Vec<ThemeSpec> {
    let mut v: Vec<ThemeSpec> = Vec::new();
    let mut push = |s: ThemeSpec| v.push(s);

    // ---- One --------------------------------------------------------------
    push(ThemeSpec::new(
        "one-dark-pro", "One Dark Pro", "One", true, 0x282c34, 0xabb2bf,
        ansi16!(0x3f4451, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x4b5263, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff),
    ).with(|t| { t.accent = 0x61afef; t.selection = 0x3e4451; }));
    push(ThemeSpec::new(
        "one-dark", "One Dark", "One", true, 0x1e2127, 0x979e9b,
        ansi16!(0x1e2127, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff),
    ).with(|t| { t.accent = 0x61afef; t.selection = 0x2c313a; }));
    push(ThemeSpec::new(
        "one-light", "One Light", "One", false, 0xfafafa, 0x383a42,
        ansi16!(0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0x979e9b,
                0x676767, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0xfafafa),
    ).with(|t| { t.accent = 0x4078f2; t.selection = 0xe0e1e3; }));

    // ---- Dracula ----------------------------------------------------------
    push(ThemeSpec::new(
        "dracula", "Dracula", "Dracula", true, 0x282a36, 0xf8f8f2,
        ansi16!(0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                0x6272a4, 0xff6e6e, 0x69ff94, 0xfdf749, 0xd6acff, 0xff92df, 0xa4fdf3, 0xffffff),
    ).with(|t| { t.accent = 0xbd93f9; t.selection = 0x44475a; }));
    push(ThemeSpec::new(
        "dracula-soft", "Dracula Soft", "Dracula", true, 0x282a36, 0xf8f8f2,
        ansi16!(0x4f566b, 0xff6a88, 0x4ad09c, 0xf2f4a1, 0x85c1fa, 0xb78bfa, 0x9befeb, 0xf8f8f2,
                0x6f758d, 0xff92a0, 0x6fe2b0, 0xf4f6b0, 0xa7d3fb, 0xccabee, 0xbdf4f4, 0xffffff),
    ).with(|t| { t.accent = 0x85c1fa; t.selection = 0x3e4458; }));

    // ---- Nord -------------------------------------------------------------
    push(ThemeSpec::new(
        "nord", "Nord", "Nord", true, 0x2e3440, 0xd8dee9,
        ansi16!(0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4),
    ).with(|t| { t.accent = 0x88c0d0; t.selection = 0x434c5e; }));
    push(ThemeSpec::new(
        "nord-snow", "Nord Snow Storm", "Nord", false, 0xeceff4, 0x2e3440,
        ansi16!(0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xc03d58, 0x8fae72, 0xd89954, 0x4f8cca, 0xa5739c, 0x3f99ad, 0x2e3440),
    ).with(|t| { t.accent = 0x5e81ac; t.selection = 0xd8dee9; }));

    // ---- Catppuccin -------------------------------------------------------
    push(ThemeSpec::new(
        "catppuccin-mocha", "Catppuccin Mocha", "Catppuccin", true, 0x1e1e2e, 0xcdd6f4,
        ansi16!(0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                0x585b70, 0xf37799, 0x8bd98a, 0xf5d896, 0x7ba7f0, 0xf0aee0, 0x7ad5c5, 0xa6adc8),
    ).with(|t| { t.accent = 0x89b4fa; t.selection = 0x313244; }));
    push(ThemeSpec::new(
        "catppuccin-macchiato", "Catppuccin Macchiato", "Catppuccin", true, 0x24273a, 0xcad3f5,
        ansi16!(0x494d64, 0xed8796, 0xa6da95, 0xeed996, 0x8aadf4, 0xf5bde6, 0x8bd5ca, 0xb8c0e0,
                0x5b6078, 0xec7486, 0x94cc84, 0xeacc77, 0x789fee, 0xf2a8dd, 0x7bcfc2, 0xa5adcf),
    ).with(|t| { t.accent = 0x8aadf4; t.selection = 0x363a4f; }));
    push(ThemeSpec::new(
        "catppuccin-frappe", "Catppuccin Frappé", "Catppuccin", true, 0x303446, 0xc6d0f5,
        ansi16!(0x51576d, 0xe78284, 0xa6d189, 0xe5c890, 0x8caaee, 0xf4b9e0, 0x81c8be, 0xb5bedc,
                0x626880, 0xe46c6f, 0x91c76f, 0xdfbc76, 0x739aea, 0xf19ed4, 0x6ab7ab, 0xa5b1d1),
    ).with(|t| { t.accent = 0x8caaee; t.selection = 0x414559; }));
    push(ThemeSpec::new(
        "catppuccin-latte", "Catppuccin Latte", "Catppuccin", false, 0xeff1f5, 0x4c4f69,
        ansi16!(0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0x7c7f93,
                0x9ca0b0, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0x1e2030),
    ).with(|t| { t.accent = 0x1e66f5; t.selection = 0xdce0e8; }));

    // ---- Tokyo Night ------------------------------------------------------
    push(ThemeSpec::new(
        "tokyo-night", "Tokyo Night", "Tokyo Night", true, 0x1a1b26, 0xa9b1d6,
        ansi16!(0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x565f89, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5),
    ).with(|t| { t.accent = 0x7aa2f7; t.selection = 0x283457; }));
    push(ThemeSpec::new(
        "tokyo-night-storm", "Tokyo Night Storm", "Tokyo Night", true, 0x24283b, 0xa9b1d6,
        ansi16!(0x444a73, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x565f89, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5),
    ).with(|t| { t.accent = 0x7aa2f7; t.selection = 0x2f354d; }));
    push(ThemeSpec::new(
        "tokyo-night-light", "Tokyo Night Light", "Tokyo Night", false, 0xd5d6db, 0x565a6e,
        ansi16!(0x0f0f14, 0xf52a65, 0x587539, 0x8c6c3e, 0x34548a, 0x7a59c7, 0x007197, 0x666a7a,
                0x343b58, 0xd30061, 0x448f4f, 0xb15c00, 0x315c91, 0x9a5ddb, 0x008ba3, 0xa5aac4),
    ).with(|t| { t.accent = 0x34548a; t.selection = 0xbcbec6; }));

    // ---- GitHub -----------------------------------------------------------
    push(ThemeSpec::new(
        "github-dark", "GitHub Dark", "GitHub", true, 0x0d1117, 0xc9d1d9,
        ansi16!(0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cfa, 0x39c5cf, 0xb1bac4,
                0x6e7681, 0xffa19a, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc),
    ).with(|t| { t.accent = 0x58a6ff; t.selection = 0x1f3c5c; }));
    push(ThemeSpec::new(
        "github-dimmed", "GitHub Dimmed", "GitHub", true, 0x22272e, 0xadbac7,
        ansi16!(0x545d68, 0xf47067, 0x8ddb8c, 0xf6d859, 0x6cb6ff, 0xdcbdfb, 0x89ebff, 0x96d0ff,
                0x636e7b, 0xf47067, 0x8ddb8c, 0xf6d859, 0x6cb6ff, 0xdcbdfb, 0x89ebff, 0xcdd9e5),
    ).with(|t| { t.accent = 0x6cb6ff; t.selection = 0x373e47; }));
    push(ThemeSpec::new(
        "github-light", "GitHub Light", "GitHub", false, 0xffffff, 0x1f2328,
        ansi16!(0x57606a, 0xcf222e, 0x1a7f37, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781,
                0x6e7781, 0xa40e26, 0x2da44e, 0x3e2b02, 0x218bff, 0xa475cf, 0x3192aa, 0x424a53),
    ).with(|t| { t.accent = 0x0969da; t.selection = 0xabc8ed; }));

    // ---- Gruvbox ----------------------------------------------------------
    push(ThemeSpec::new(
        "gruvbox-dark", "Gruvbox Dark", "Gruvbox", true, 0x282828, 0xebdbb2,
        ansi16!(0x665c54, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2),
    ).with(|t| { t.accent = 0xfe8019; t.selection = 0x3c3836; }));
    push(ThemeSpec::new(
        "gruvbox-light", "Gruvbox Light", "Gruvbox", false, 0xfbf1c7, 0x3c3836,
        ansi16!(0x3c3836, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x32302f,
                0x928374, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x282828),
    ).with(|t| { t.accent = 0xaf3a03; t.selection = 0xebdbb2; }));

    // ---- Solarized --------------------------------------------------------
    push(ThemeSpec::new(
        "solarized-dark", "Solarized Dark", "Solarized", true, 0x002b36, 0x93a1a1,
        ansi16!(0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3),
    ).with(|t| { t.accent = 0x2aa198; t.selection = 0x0a4d5c; }));
    push(ThemeSpec::new(
        "solarized-light", "Solarized Light", "Solarized", false, 0xfdf6e3, 0x657b83,
        ansi16!(0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3),
    ).with(|t| { t.accent = 0x268bd2; t.selection = 0xe6e0c8; }));

    // ---- Monokai ----------------------------------------------------------
    push(ThemeSpec::new(
        "monokai", "Monokai Classic", "Monokai", true, 0x272822, 0xf8f8f2,
        ansi16!(0x75715e, 0xf92672, 0xa6e22e, 0xe6db74, 0x66d9ef, 0xae81ff, 0x5bc0de, 0xf8f8f2,
                0x75715e, 0xf92672, 0xa6e22e, 0xe6db74, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf9f8f5),
    ).with(|t| { t.accent = 0xfd971f; t.selection = 0x49483e; }));
    push(ThemeSpec::new(
        "monokai-pro", "Monokai Pro", "Monokai", true, 0x2d2a2e, 0xfcfcfa,
        ansi16!(0x403e41, 0xff6188, 0xa9dc76, 0xffd86c, 0x78dce8, 0xab9df2, 0x85cebc, 0xfcfcfa,
                0x727072, 0xff6188, 0xa9dc76, 0xffd86c, 0x78dce8, 0xab9df2, 0x85cebc, 0xfdfdfe),
    ).with(|t| { t.accent = 0xffd86c; t.selection = 0x49484e; }));

    // ---- Ayu --------------------------------------------------------------
    push(ThemeSpec::new(
        "ayu-dark", "Ayu Dark", "Ayu", true, 0x0a0e14, 0xbfbdb6,
        ansi16!(0x01060e, 0xff3333, 0xaad94c, 0xffaa4f, 0x39baee, 0xa37acc, 0x95e6cb, 0xc7c7c7,
                0x686868, 0xff6565, 0xbae67e, 0xffcf79, 0x73d0ff, 0xd6a8d6, 0x91e6c5, 0xffffff),
    ).with(|t| { t.accent = 0xffb454; t.selection = 0x1c2531; }));
    push(ThemeSpec::new(
        "ayu-mirage", "Ayu Mirage", "Ayu", true, 0x1f2430, 0xcbccc6,
        ansi16!(0x191e2a, 0xf28779, 0xbae67e, 0xffd580, 0x73d0ff, 0xa88bf0, 0x95e6cb, 0xcbccc6,
                0x708090, 0xf28779, 0xbae67e, 0xffd580, 0x73d0ff, 0xd4bfff, 0x95e6cb, 0xffffff),
    ).with(|t| { t.accent = 0xffad66; t.selection = 0x343f4c; }));
    push(ThemeSpec::new(
        "ayu-light", "Ayu Light", "Ayu", false, 0xf8f8f8, 0x5c6166,
        ansi16!(0x000000, 0xe76c5c, 0x86b300, 0xf2ae49, 0x399ee6, 0xa37acc, 0x4cbf99, 0x5c6166,
                0x323232, 0xf52a65, 0x91c541, 0xffc356, 0x73d8ff, 0xd7a9ff, 0x7ff0cb, 0xffffff),
    ).with(|t| { t.accent = 0xe76c5c; t.selection = 0xf0eee9; }));

    // ---- Rosé Pine --------------------------------------------------------
    push(ThemeSpec::new(
        "rose-pine", "Rosé Pine", "Rosé Pine", true, 0x191724, 0xe0def4,
        ansi16!(0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x56949f, 0xc4a7e7, 0x9ccfd8, 0xd9d7e1,
                0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x56949f, 0xc4a7e7, 0x9ccfd8, 0xe0def4),
    ).with(|t| { t.accent = 0xebbcba; t.selection = 0x403d52; }));
    push(ThemeSpec::new(
        "rose-pine-dawn", "Rosé Pine Dawn", "Rosé Pine", false, 0xfaf4ed, 0x575279,
        ansi16!(0x9893a5, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0x3e8c8a, 0x6e6a86,
                0x575279, 0xb4637a, 0x286983, 0xea9d34, 0x56949f, 0x907aa9, 0x3e8c8a, 0x575279),
    ).with(|t| { t.accent = 0xcecacd; t.selection = 0xdfdad7; }));

    // ---- 其它 -------------------------------------------------------------
    push(ThemeSpec::new(
        "kanagawa", "Kanagawa Wave", "精选", true, 0x1f1f28, 0xdcd7ba,
        ansi16!(0x090606, 0xc34043, 0x76946a, 0xc0a36c, 0x7e9fc8, 0x957fb8, 0x6a9589, 0xc8c093,
                0x54546d, 0xe4686d, 0x98bb6c, 0xe6c384, 0x7fb4df, 0xb8a3d9, 0x7fd9c7, 0xdcd7ba),
    ).with(|t| { t.accent = 0xc0a36c; t.selection = 0x223249; }));
    push(ThemeSpec::new(
        "everforest-dark", "Everforest Dark", "精选", true, 0x272e33, 0xd3c6aa,
        ansi16!(0x49515b, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
                0x9da9a0, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa),
    ).with(|t| { t.accent = 0xa7c080; t.selection = 0x343f44; }));
    push(ThemeSpec::new(
        "everforest-light", "Everforest Light", "精选", false, 0xf3ead3, 0x5c6a72,
        ansi16!(0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35b0ab, 0x939992,
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35b0ab, 0x5c6a72),
    ).with(|t| { t.accent = 0x8da101; t.selection = 0xe5dfc5; }));
    push(ThemeSpec::new(
        "material-ocean", "Material Ocean", "Material", true, 0x0f111a, 0x8f93a2,
        ansi16!(0x545a75, 0xee6573, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x7fdbca, 0xfffeed,
                0x545a75, 0xee6573, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff),
    ).with(|t| { t.accent = 0x82aaff; t.selection = 0x1f2233; }));
    push(ThemeSpec::new(
        "material-palenight", "Material Palenight", "Material", true, 0x292d3e, 0xbfc7d5,
        ansi16!(0x676e95, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x7fdbca, 0xfffeed,
                0x676e95, 0xf07178, 0xc3e88d, 0xffcb6b, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff),
    ).with(|t| { t.accent = 0xc792ea; t.selection = 0x444267; }));
    push(ThemeSpec::new(
        "material-lighter", "Material Lighter", "Material", false, 0xeeeeee, 0x2e2e2e,
        ansi16!(0x2e2e2e, 0xff5370, 0x91b85d, 0xffcb6b, 0x6182b8, 0x7c4dff, 0x39adb5, 0x707070,
                0x545454, 0xff5370, 0x91b85d, 0xffcb6b, 0x6182b8, 0x7c4dff, 0x39adb5, 0x545454),
    ).with(|t| { t.accent = 0x6182b8; t.selection = 0xd5d5d5; }));
    push(ThemeSpec::new(
        "night-owl", "Night Owl", "精选", true, 0x011627, 0xd6deeb,
        ansi16!(0x000000, 0xef5390, 0xc5e28a, 0xfca35b, 0x82aaff, 0xae67c1, 0x7fdbca, 0xffffff,
                0x7f7f7f, 0xef5390, 0xc5e28a, 0xfca35b, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff),
    ).with(|t| { t.accent = 0xc792ea; t.selection = 0x1d3b53; }));
    push(ThemeSpec::new(
        "synthwave", "SynthWave '84", "精选", true, 0x262335, 0xf8f8f2,
        ansi16!(0x262335, 0xfc5c94, 0x72f1b8, 0xf97e19, 0x4d5dff, 0xff7edb, 0x36f9f6, 0xf8f8f2,
                0x495495, 0xfc5c94, 0x72f1b8, 0xf97e19, 0x4d5dff, 0xff7edb, 0x36f9f6, 0xffffff),
    ).with(|t| { t.accent = 0xff7edb; t.selection = 0x3c3353; }));
    push(ThemeSpec::new(
        "snazzy", "Snazzy", "精选", true, 0x282a3e, 0xebebf1,
        ansi16!(0x282a3e, 0xff5c57, 0x5af78e, 0xf3f99d, 0x57c7ff, 0xff6ac1, 0x9aedfe, 0xf1f1f5,
                0x686868, 0xff5c57, 0x5af78e, 0xf3f99d, 0x57c7ff, 0xff6ac1, 0x9aedfe, 0xebebf1),
    ).with(|t| { t.accent = 0x57c7ff; t.selection = 0x3e4056; }));
    push(ThemeSpec::new(
        "horizon", "Horizon", "精选", true, 0x1c1e26, 0xd5d8da,
        ansi16!(0x1c1e26, 0xe93c58, 0x29d398, 0xfab79b, 0x26b8d1, 0xee64e2, 0x6be4e6, 0xe3e0dd,
                0x494b57, 0xe93c58, 0x29d398, 0xfab79b, 0x26b8d1, 0xee64e2, 0x6be4e6, 0xffffff),
    ).with(|t| { t.accent = 0xfd8d8d; t.selection = 0x2e313e; }));
    push(ThemeSpec::new(
        "shades-of-purple", "Shades of Purple", "精选", true, 0x2d2b53, 0xffffff,
        ansi16!(0x000000, 0xd90429, 0x3ad900, 0xf8d847, 0x6943ff, 0xff2c70, 0x00c5c7, 0xc7c7c7,
                0x686868, 0xf92aad, 0x43d426, 0xf1d000, 0x299cf7, 0xf92aad, 0x00c5c7, 0xffffff),
    ).with(|t| { t.accent = 0x995fd6; t.selection = 0x4b4b6b; }));
    push(ThemeSpec::new(
        "panda", "Panda Express", "精选", true, 0x292a2b, 0xe6e6e6,
        ansi16!(0x292a2b, 0xff2c6d, 0x19f9d8, 0xfee44a, 0x45a9f9, 0xcf739e, 0x62f6e1, 0xe6e6e6,
                0x4d4d4d, 0xff2c6d, 0x19f9d8, 0xfee44a, 0x45a9f9, 0xcf739e, 0x62f6e1, 0xffffff),
    ).with(|t| { t.accent = 0xff75b5; t.selection = 0x3d3e40; }));

    // ---- 系统风格 ---------------------------------------------------------
    push(ThemeSpec::new(
        "win11-dark", "Windows 11 Dark", "系统", true, 0x202020, 0xf2f2f2,
        ansi16!(0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc,
                0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2),
    ).with(|t| { t.accent = 0x60cdff; t.selection = 0x2f5c8f; t.panel = 0x272727; }));
    push(ThemeSpec::new(
        "win11-light", "Windows 11 Light", "系统", false, 0xf3f3f3, 0x1a1a1a,
        ansi16!(0x0a0a0a, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc,
                0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2),
    ).with(|t| { t.accent = 0x0067c5; t.selection = 0xcde4f9; t.panel = 0xffffff; }));
    push(ThemeSpec::new(
        "apple-dark", "Apple System Dark", "系统", true, 0x1c1c1e, 0xebebf5,
        ansi16!(0x48484a, 0xff453a, 0x32d74b, 0xffd60a, 0x0a84ff, 0xbf5af0, 0x64d2ff, 0xebebf5,
                0x636366, 0xff6961, 0x30d158, 0xffd426, 0x409cff, 0xda8eff, 0x6ee7ff, 0xffffff),
    ).with(|t| { t.accent = 0x0a84ff; t.selection = 0x0a59a8; }));
    push(ThemeSpec::new(
        "apple-light", "Apple System Light", "系统", false, 0xf2f2f7, 0x1c1c1e,
        ansi16!(0x8e8e93, 0xff3b30, 0x34c759, 0xff9f0a, 0x007aff, 0xaf52de, 0x5ac8fa, 0xf2f2f7,
                0x48484a, 0xd70015, 0x248a3d, 0xc93400, 0x0040dd, 0x581ec9, 0x0087c7, 0x000000),
    ).with(|t| { t.accent = 0x007aff; t.selection = 0xb3d7ff; }));

    v.into_iter().map(ThemeSpec::normalized).collect()
}

// ---------------------------------------------------------------- 调色结果

/// 界面外观参数（来自设置）。
#[derive(Clone, Copy, Debug)]
pub struct ChromeTuning {
    /// 面板圆角档位（point），对应 `prism::corner` 刻度。
    pub corner: f32,
    /// 由强调色派生整套角色色的风格。
    pub style: ColorStyle,
    /// 关闭后所有玻璃层退回同级实色。
    pub glass: bool,
}

impl Default for ChromeTuning {
    fn default() -> Self {
        Self { corner: 16.0, style: ColorStyle::Vivid, glass: true }
    }
}

/// 解析后的完整配色：界面层级 + 终端调色板。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Palette {
    pub name: String,
    pub dark: bool,
    /// prism_ui 移植层派生出的完整角色色，控件绘制直接读它。
    pub scheme: Scheme,

    /// 窗口底色（不透明）。
    pub window: Color32,
    /// 面板底色。
    pub surface: Color32,
    /// 卡片 / 菜单等抬升层。
    pub surface_raised: Color32,
    /// 模态对话框底色。
    pub surface_solid: Color32,
    /// 工具条、侧栏、状态栏站的“外壳”层。
    pub chrome_bar: Color32,
    /// 输入框与内嵌块站的层。
    pub inset: Color32,
    pub border: Color32,
    pub border_bright: Color32,
    /// 原生标题栏底色与文字色。
    pub caption: Color32,
    pub caption_text: Color32,
    pub shadow: Color32,
    pub overlay: Color32,

    // 文本
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub text_strong: Color32,

    // 强调色与语义色
    pub accent: Color32,
    pub accent_bright: Color32,
    pub on_accent: Color32,
    pub accent_container: Color32,
    pub on_accent_container: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub err: Color32,
    pub info: Color32,
    pub destructive: Color32,

    // 交互状态
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub focused: Color32,

    // 玻璃层配方（tint / 受光描边 / 投影）
    pub glass_card: prism::Glass,
    pub glass_pill: prism::Glass,
    pub glass_menu: prism::Glass,
    pub glass_alert: prism::Glass,
    pub glass_banner: prism::Glass,

    // 终端
    pub term_bg: Color32,
    pub term_bg_solid: Color32,
    pub term_fg: Color32,
    pub ansi_full: [Color32; 256],
    pub cursor: Color32,
    pub cursor_text: Color32,
    pub selection: Color32,
    pub search_hit: Color32,
    pub search_hit_current: Color32,
    pub scrollbar: Color32,
    pub scrollbar_hover: Color32,
}

fn build_ansi256(base: [Color32; 16]) -> [Color32; 256] {
    let mut out = [Color32::BLACK; 256];
    out[..16].copy_from_slice(&base);
    let levels = [0u8, 95, 135, 175, 215, 255];
    let mut idx = 16usize;
    for &r in &levels {
        for &g in &levels {
            for &b in &levels {
                out[idx] = Color32::from_rgb(r, g, b);
                idx += 1;
            }
        }
    }
    for i in 0..24usize {
        let v = 8 + (i as u8) * 10;
        out[232 + i] = Color32::from_rgb(v, v, v);
    }
    out
}

impl Palette {
    /// `force_dark` = Some(true/false) 时强制界面深色/浅色（浅色外壳 + 深色终端等组合），
    /// `None` 表示跟随主题自身的明暗。`style` 决定强调色如何铺满整套角色色。
    pub fn from_spec(spec: &ThemeSpec, force_dark: Option<bool>, style: ColorStyle) -> Palette {
        let spec = spec.clone().normalized();
        let dark = force_dark.unwrap_or(spec.dark);
        let follows = force_dark.is_none() || force_dark == Some(spec.dark);
        let term_bg = hex(spec.bg);
        let term_fg = hex(spec.fg);
        let ansi: [Color32; 16] = spec.ansi.map(hex);
        let ansi_full = build_ansi256(ansi);

        // 界面底色：与主题一致时用主题底色，否则用中性底色
        let base = if follows {
            if spec.panel != 0 { hex(spec.panel) } else { term_bg }
        } else if dark {
            hex(0x1c1c1e)
        } else {
            hex(0xf2f2f7)
        };

        // 强调色取主题自带的，整套 iOS 式角色色由它派生。
        let seed = hex(spec.accent);
        let scheme = Scheme::seeded(seed, dark, style);
        let ink = scheme.on_surface;
        let accent = scheme.primary;

        // 表面层级以“主题底色就是页面层”为锚点，按 scheme 自身的层级差推移：
        // 深色只往上提亮、浅色只往下压深，绝不出现一半深一半浅。
        let border = if spec.border != 0 {
            hex(spec.border)
        } else {
            mix(shift_tier(base, &scheme, SurfaceLevel::Inset), scheme.outline_variant, 0.55)
        };
        let selection = if spec.selection != 0 {
            hex(spec.selection)
        } else {
            mix(term_bg, accent, if dark { 0.45 } else { 0.28 })
        };

        // 先把所有派生层算完，再把 scheme 移进结构体。
        let surface = shift_tier(base, &scheme, SurfaceLevel::Card);
        let surface_raised = shift_tier(base, &scheme, SurfaceLevel::Block);
        let surface_solid = shift_tier(
            base,
            &scheme,
            if dark { SurfaceLevel::Inset } else { SurfaceLevel::Card },
        );
        let chrome_bar = tier_of(base, &scheme, prism::chrome_surface(&scheme));
        let inset = shift_tier(base, &scheme, SurfaceLevel::Inset);
        let border_bright = mix(scheme.outline, accent, 0.18);
        let overlay = prism::modal_scrim(&scheme);
        let text_faint = mix(scheme.on_surface_variant, base, if dark { 0.20 } else { 0.16 });
        let text_strong = shift_tone(ink, if dark { 3.0 } else { -9.0 });
        let accent_bright = shift_tone(accent, if dark { 9.0 } else { -9.0 });

        // 玻璃层的染色必须由“主题底色锚定的层级”供给，不能用 prism 里的绝对白：
        // 否则浅色主题下卡片会比页面还暗（层级倒挂），深色主题下 card 与页面只差 3 L* 根本分不开。
        let anchor = |mut g: prism::Glass, level: SurfaceLevel, a: f32| {
            g.tint = with_alpha(shift_tier(base, &scheme, level), a);
            g
        };
        let glass_card = anchor(prism::Glass::card(&scheme), SurfaceLevel::Card, if dark { 0.94 } else { 0.97 });
        let glass_pill = anchor(prism::Glass::pill(&scheme), SurfaceLevel::Block, if dark { 0.95 } else { 0.97 });
        let glass_menu = anchor(prism::Glass::menu(&scheme), SurfaceLevel::Inset, 0.97);
        let glass_alert = anchor(prism::Glass::alert(&scheme), SurfaceLevel::Inset, 0.985);
        let glass_banner = anchor(prism::Glass::banner(&scheme), SurfaceLevel::Block, 0.96);
        // 这两个直接画在终端格子上，属于终端配色，保持跟随主题 ANSI（与重构前一致）。
        let search_hit = with_alpha(ansi[3], 0.55);
        let search_hit_current = with_alpha(ansi[2], 0.80);
        let text_dim = scheme.on_surface_variant;
        let on_accent = scheme.on_primary;
        let accent_container = scheme.primary_container;
        let on_accent_container = scheme.on_primary_container;

        Palette {
            name: spec.name.clone(),
            dark,
            scheme,
            window: base,
            surface,
            surface_raised,
            surface_solid,
            chrome_bar,
            inset,
            border,
            border_bright,
            caption: base,
            caption_text: ink,
            shadow: with_alpha(if dark { Color32::BLACK } else { hex(0x35354a) }, if dark { 0.55 } else { 0.20 }),
            overlay,
            text: ink,
            text_dim,
            text_faint,
            text_strong,
            accent,
            accent_bright,
            on_accent,
            accent_container,
            on_accent_container,
            ok: scheme.success,
            warn: scheme.warning,
            err: scheme.error,
            info: scheme.tertiary,
            destructive: scheme.destructive,
            hover: with_alpha(ink, prism::state::HOVER),
            pressed: with_alpha(ink, prism::state::PRESSED),
            selected: with_alpha(ink, prism::state::SELECTED),
            focused: with_alpha(ink, prism::state::FOCUSED),
            glass_card,
            glass_pill,
            glass_menu,
            glass_alert,
            glass_banner,
            term_bg: if spec.bg == 0 { base } else { term_bg },
            term_bg_solid: if spec.bg == 0 { base } else { term_bg },
            term_fg,
            ansi_full,
            cursor: hex(spec.cursor),
            cursor_text: term_bg,
            selection,
            search_hit,
            search_hit_current,
            scrollbar: with_alpha(ink, 0.22),
            scrollbar_hover: with_alpha(ink, 0.42),
        }
    }

    pub fn color_index(&self, i: u8) -> Color32 {
        self.ansi_full[i as usize]
    }

    /// 原生标题栏需要的 RGB（0x00BBGGRR 顺序由调用方处理）。
    pub fn caption_colors(&self) -> (u32, u32) {
        (to_u32(self.caption), to_u32(self.caption_text))
    }

    /// 把配色写进 egui Style，使内置控件也保持同一套观感。
    pub fn apply(&self, style: &mut egui::Style, g: ChromeTuning) {
        let radius = CornerRadius::same(g.corner.clamp(0.0, 24.0) as u8);
        // 行高亮与输入框共用这一档：太方不像 iOS，太圆又会让菜单行连成一片。
        let small = CornerRadius::same((g.corner * 0.75).clamp(6.0, 16.0) as u8);
        let group = CornerRadius::same((g.corner * 1.25).clamp(8.0, 24.0) as u8);

        let mut visuals = if self.dark { Visuals::dark() } else { Visuals::light() };
        visuals.dark_mode = self.dark;
        visuals.override_text_color = Some(self.text);
        visuals.panel_fill = self.surface;
        visuals.extreme_bg_color = self.term_bg_solid;
        visuals.faint_bg_color = self.inset;
        // egui 自己会用它给 TextEdit 铺底，这样输入框的文字永远在底色之上。
        visuals.text_edit_bg_color = Some(self.inset);
        visuals.hyperlink_color = self.info;
        visuals.warn_fg_color = self.warn;
        visuals.error_fg_color = self.err;
        visuals.window_fill = self.surface_solid;
        visuals.window_stroke = Stroke::new(prism::m::HAIRLINE, self.border);
        visuals.window_corner_radius = radius;
        visuals.menu_corner_radius = group;
        // iOS 式宽柔投影（menuShadows）：一层大范围，而不是 Material 的高程台阶。
        let depth = if self.dark { 1.5 } else { 1.0 };
        visuals.window_shadow =
            Shadow { offset: [0, 8], blur: 29, spread: 0, color: with_alpha(self.shadow, 0.118 * depth) };
        visuals.popup_shadow =
            Shadow { offset: [0, 8], blur: 24, spread: 0, color: with_alpha(self.shadow, 0.10 * depth) };
        visuals.window_highlight_topmost = false;
        visuals.selection.bg_fill = self.selection;
        // egui 用这条描边勾出“正在输入”的输入框，prism 的焦点环是 2px 主色。
        // 聚焦框由 chrome 的 2px 主色环统一画（focus_ring / input_frame），
        // 这里再给一圈描边会变成双环；文本选中仍靠 bg_fill 表达。
        visuals.selection.stroke = Stroke::NONE;

        {
            let set = |w: &mut WidgetVisuals, fill: Color32, stroke: Color32, weak: Color32| {
                w.bg_fill = fill;
                w.weak_bg_fill = weak;
                w.bg_stroke = Stroke::new(1.0, stroke);
                w.fg_stroke = Stroke::new(1.0, self.text);
                w.corner_radius = small;
                w.expansion = 0.0;
            };
            let v = &mut visuals.widgets;
            set(&mut v.noninteractive, Color32::TRANSPARENT, self.border, Color32::TRANSPARENT);
            v.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
            set(&mut v.inactive, Color32::TRANSPARENT, self.border, Color32::TRANSPARENT);
            v.inactive.bg_fill = self.selected;
            set(&mut v.hovered, self.hover, self.border_bright, self.hover);
            set(&mut v.active, self.pressed, self.accent, self.pressed);
            set(&mut v.open, self.hover, self.accent, self.hover);
            for w in [&mut v.inactive, &mut v.hovered, &mut v.active, &mut v.open, &mut v.noninteractive] {
                w.bg_stroke.width = 1.0;
            }
        }

        style.visuals = visuals;
        style.spacing.window_margin = egui::Margin::ZERO;
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.item_spacing = egui::vec2(7.0, 6.0);
    }
}



/// 同一主题组里寻找明暗对应的另一套主题；找不到就退回系统中性主题。
pub fn counterpart(specs: &[ThemeSpec], current: &ThemeSpec, want_dark: bool) -> Option<ThemeSpec> {
    // 同组 + 名称有关联词才算配对（Kanagawa 不该被兜底到同组的 Everforest Light）
    let mut best: Option<((usize, ReverseTokens), ThemeSpec)> = None;
    for s in specs.iter().filter(|s| s.dark == want_dark && s.group == current.group) {
        let shared = shared_tokens(&s.name, &current.name);
        if shared == 0 {
            continue;
        }
        // 关联词越多越好；并列时名称越接近（词数越少）越好
        let rank = (shared, ReverseTokens(s.name.split(char::is_whitespace).count()));
        if best.as_ref().is_none_or(|(prev, _)| rank > *prev) {
            best = Some((rank, s.clone()));
        }
    }
    if let Some((_, spec)) = best {
        return Some(spec);
    }
    let fallback = if want_dark { "win11-dark" } else { "win11-light" };
    specs.iter().find(|s| s.id == fallback).cloned()
}

/// 让"词数更少"排前面（元组比较里用反向序）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ReverseTokens(usize);

fn shared_tokens(a: &str, b: &str) -> usize {
    let lower = a.to_lowercase();
    b.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty() && lower.contains(t))
        .count()
}
