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

    // ---- Termius ----------------------------------------------------------
    // 取自 Termius 10.4.1 离线包 ui-process 资源里的 colorSchemesArray（64 套），
    // 每套都带完整 16 色 ANSI 板与 app.terminalUIColor 强调色（界面整套角色色由它派生）。
    // 其中 Dracula / Nord / Solarized / Tokyo Night / Catppuccin / Gruvbox / Rosé Pine /
    // Kanagawa / Everforest / Monokai / Material / Ayu / Cobalt2 / Night Owl / Flexoki /
    // Homebrew / Pro / Red Sands 等本就是第三方开源配色集，Termius 只是收录。
    // id 统一加 tm- 前缀，避免与上面已有的同名主题撞 id。
    push(ThemeSpec::new(
        "tm-termius-dark", "Termius Dark", "Termius", true, 0x141729, 0x21b568,
        ansi16!(0x343851, 0xf24e50, 0x008463, 0xeca855, 0x08639f, 0xc13282, 0x2091f6, 0xe2e3e8, 0x8d91a5, 0xff7375, 0x3ed7be, 0xfdc47d, 0x6ba0c3, 0xff7dc5, 0x44a7ff, 0xffffff),
    ).with(|t| { t.accent = 0x8d91a5; t.cursor = 0x21b568; t.selection = 0x21b568; }));
    push(ThemeSpec::new(
        "tm-termius-light", "Termius Light", "Termius", false, 0xd5dde0, 0x32364a,
        ansi16!(0x141729, 0xf24e50, 0x198c51, 0xab6918, 0x004878, 0x8f3c91, 0x2091f6, 0xeeeeee, 0x3e4257, 0xff7375, 0x21b568, 0xfdc47d, 0x1d6da2, 0xff7dc5, 0x44a7ff, 0xffffff),
    ).with(|t| { t.accent = 0x6c797e; t.cursor = 0x32364a; t.selection = 0x32364a; }));
    push(ThemeSpec::new(
        "tm-flexoki-dark", "Flexoki Dark", "Termius", true, 0x100f0f, 0xcecdc3,
        ansi16!(0x100f0f, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0xa02f6f, 0x24837b, 0x878580, 0x6f6e69, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0xce5d97, 0x3aa99f, 0xcecdc3),
    ).with(|t| { t.accent = 0x888781; t.cursor = 0xcecdc3; t.selection = 0xcecdc3; }));
    push(ThemeSpec::new(
        "tm-flexoki-light", "Flexoki Light", "Termius", false, 0xfffcf0, 0x100f0f,
        ansi16!(0x100f0f, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0xce5d97, 0x3aa99f, 0xfffcf0, 0x6f6e69, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0xa02f6f, 0x24837b, 0xf2f0e5),
    ).with(|t| { t.accent = 0x878580; t.cursor = 0x100f0f; t.selection = 0x100f0f; }));
    push(ThemeSpec::new(
        "tm-kanagawa-wave", "Kanagawa Wave", "Termius", true, 0x1f1f28, 0xdcd7ba,
        ansi16!(0x16161d, 0xc34043, 0x5d864d, 0xc0a36e, 0x7e9cd8, 0x6f549b, 0x6a9589, 0xc8c093, 0x727169, 0xe9585b, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0xa18bc4, 0x8bc5b9, 0xdcd7ba),
    ).with(|t| { t.accent = 0x88928a; t.cursor = 0xc8c093; t.selection = 0xd7ba80; }));
    push(ThemeSpec::new(
        "tm-kanagawa-dragon", "Kanagawa Dragon", "Termius", true, 0x181616, 0xc5c9c5,
        ansi16!(0x0d0c0c, 0xc4746e, 0x596f44, 0xc4b28a, 0x8ba4b0, 0x9c5f9f, 0x5a948f, 0xe6e2c7, 0xa6a69c, 0xe88a83, 0x9ccd9c, 0xe6c384, 0x7fb4ca, 0xd7bdd9, 0x77c7c0, 0xfffad9),
    ).with(|t| { t.accent = 0x88928a; t.cursor = 0xc8c093; t.selection = 0xc9c580; }));
    push(ThemeSpec::new(
        "tm-kanagawa-lotus", "Kanagawa Lotus", "Termius", false, 0xf2ecbc, 0x545464,
        ansi16!(0x1f1f28, 0xc84053, 0x6f894e, 0xcbbc41, 0x4871af, 0xe56792, 0x5fa99c, 0x545464, 0x555448, 0xe65569, 0x88a760, 0xe5d978, 0x6693bf, 0xc299ff, 0x7cc4b0, 0x43436c),
    ).with(|t| { t.accent = 0x88928a; t.cursor = 0x43436c; t.selection = 0x546480; }));
    push(ThemeSpec::new(
        "tm-hacker-blue", "Hacker Blue", "Termius", true, 0x010515, 0x11b7ff,
        ansi16!(0x1e2644, 0x0d7eaf, 0x529cbd, 0x00608a, 0x034765, 0x648593, 0x7ad6ff, 0xd1f1ff, 0x2f385a, 0x0fbdff, 0x6fb7d3, 0x43c3f4, 0x5cc0e6, 0x7ab2c7, 0x4dceff, 0xfefefe),
    ).with(|t| { t.accent = 0x2c71a4; t.cursor = 0x10b6ff; t.selection = 0xc1e4ff; }));
    push(ThemeSpec::new(
        "tm-hacker-green", "Hacker Green", "Termius", true, 0x020f01, 0x16b10e,
        ansi16!(0x243128, 0x14af0d, 0x86ce83, 0x068a00, 0x50be4b, 0x4b7649, 0xa8f0a4, 0xd6fcd4, 0x36463b, 0x28f11d, 0x90e08b, 0x4cf443, 0x63e65c, 0xa8d9a5, 0x59ea51, 0xfefefe),
    ).with(|t| { t.accent = 0x2ca43f; t.cursor = 0x15d00d; t.selection = 0xd4ffc1; }));
    push(ThemeSpec::new(
        "tm-hacker-red", "Hacker Red", "Termius", true, 0x200000, 0xb10e0e,
        ansi16!(0x381313, 0xb00d0d, 0x5d2020, 0x890000, 0xbe4a4a, 0x7a3b3b, 0xff7979, 0xffd2d2, 0x993f3f, 0xff1111, 0xd26d6d, 0xf54242, 0xe55b5b, 0xc87b7b, 0xff4d4d, 0xfefefe),
    ).with(|t| { t.accent = 0xa42c2c; t.cursor = 0xb00d0d; t.selection = 0xebc1ff; }));
    push(ThemeSpec::new(
        "tm-everforest-dark", "Everforest Dark", "Termius", true, 0x282e32, 0xd3c6aa,
        ansi16!(0x42494e, 0xa1484a, 0x778e54, 0xba9e68, 0x388084, 0x906378, 0x6ca37a, 0xc0dac6, 0x575656, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xe8f4eb),
    ).with(|t| { t.accent = 0x88928a; t.cursor = 0xd3c6aa; t.selection = 0xd3c6aa; }));
    push(ThemeSpec::new(
        "tm-everforest-light", "Everforest Light", "Termius", false, 0xfefbf1, 0x5c6a72,
        ansi16!(0x42494e, 0xd2413e, 0x919d45, 0xd89902, 0x2b7ba7, 0xbc72a5, 0x50b08c, 0xc8d0c9, 0x575656, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd7e2d8),
    ).with(|t| { t.accent = 0x959f92; t.cursor = 0x5c6a72; t.selection = 0x5c6a72; }));
    push(ThemeSpec::new(
        "tm-night-owl", "Night Owl", "Termius", true, 0x011627, 0xd6deeb,
        ansi16!(0x072945, 0xef5350, 0x22da6e, 0xc5e478, 0x82aaff, 0xc792ea, 0x21c7a8, 0xe1f1ff, 0x575656, 0xff7472, 0x40fa8d, 0xffeb95, 0xa0beff, 0xdaa4ff, 0x7fdbca, 0xffffff),
    ).with(|t| { t.accent = 0x6d90ad; t.cursor = 0x80a4c2; t.selection = 0xd6deeb; }));
    push(ThemeSpec::new(
        "tm-light-owl", "Light Owl", "Termius", false, 0xfbfbfb, 0x403f53,
        ansi16!(0x403f53, 0xde3d3b, 0x08916a, 0xe0af02, 0x288ed7, 0xd6438a, 0x2aa298, 0xe8e5e5, 0x57566d, 0xfa5d5b, 0x1abf90, 0xf4c315, 0x3ca3ec, 0xf559a4, 0x39c6ba, 0xf6f6f6),
    ).with(|t| { t.accent = 0x8898a4; t.cursor = 0x90a7b2; t.selection = 0x403f53; }));
    push(ThemeSpec::new(
        "tm-aura", "Aura", "Termius", true, 0x21202e, 0xedecee,
        ansi16!(0x1c1b22, 0xff6767, 0x4deeb8, 0xf4be77, 0x5b72ee, 0xa277ff, 0x51fafa, 0xdddbfa, 0x4d4d4d, 0xffa285, 0x99ffdd, 0xffd49d, 0x8296ff, 0xb592ff, 0x8cffff, 0xffffff),
    ).with(|t| { t.accent = 0xa6a2d7; t.cursor = 0xedecee; t.selection = 0xedecee; }));
    push(ThemeSpec::new(
        "tm-ros-pine", "Rosé Pine", "Termius", true, 0x191724, 0xe0def4,
        ansi16!(0x26233a, 0xbe5d78, 0x78b1bb, 0xe4ad5f, 0x266782, 0x9c7ac5, 0xc28987, 0xe0def4, 0x6e6a86, 0xeb6f92, 0x9ccfd8, 0xf6c177, 0x4386a1, 0xd5b2ff, 0xebbcba, 0xf0eeff),
    ).with(|t| { t.accent = 0x858297; t.cursor = 0xe0def4; t.selection = 0xe0def4; }));
    push(ThemeSpec::new(
        "tm-ros-pine-moon", "Rosé Pine Moon", "Termius", true, 0x232136, 0xe0def4,
        ansi16!(0x393552, 0xbe5d78, 0x78b1bb, 0xe4ad5f, 0x307997, 0x9c7ac5, 0xda8c8a, 0xe0def4, 0x6e6a86, 0xeb6f92, 0x9ccfd8, 0xf6c177, 0x3e8fb0, 0xd5b2ff, 0xebbcba, 0xf0eeff),
    ).with(|t| { t.accent = 0x858297; t.cursor = 0xe0def4; t.selection = 0xe0def4; }));
    push(ThemeSpec::new(
        "tm-ros-pine-dawn", "Rosé Pine Dawn", "Termius", false, 0xfaf4ed, 0x575279,
        ansi16!(0xc9c0b9, 0xb4637a, 0x56949f, 0xea9d34, 0x286983, 0x875fb5, 0xc47874, 0x3e3a5b, 0xe5dcd3, 0xe8829f, 0xa0d5df, 0xf6c177, 0x46afd9, 0xbe96ec, 0xdd8f8c, 0xaaa2e2),
    ).with(|t| { t.accent = 0x7d776f; t.cursor = 0x575279; t.selection = 0x575279; }));
    push(ThemeSpec::new(
        "tm-cobalt2", "Cobalt2", "Termius", true, 0x132738, 0xffffff,
        ansi16!(0x000000, 0xff0000, 0x38de21, 0xffe50a, 0x1460d2, 0xff4387, 0x00bbbb, 0xcfcfcf, 0x555555, 0xff757a, 0x69fb79, 0xfff285, 0x77adff, 0xff92cc, 0x6bffff, 0xffffff),
    ).with(|t| { t.accent = 0x8b9cab; t.cursor = 0xf0cc09; t.selection = 0xffffff; }));
    push(ThemeSpec::new(
        "tm-octocat-dark", "Octocat Dark", "Termius", true, 0x101216, 0x8b949e,
        ansi16!(0x000000, 0xf78166, 0x56d364, 0xe3b341, 0x6ca4f8, 0xdb61a2, 0x2b7489, 0xdadada, 0x4d4d4d, 0xffb5a5, 0x69fb79, 0xffcf5f, 0xb0d0ff, 0xff92cc, 0x54d8ff, 0xffffff),
    ).with(|t| { t.accent = 0x626873; t.cursor = 0xc9d1d9; t.selection = 0x8b949e; }));
    push(ThemeSpec::new(
        "tm-octocat-light", "Octocat Light", "Termius", false, 0xf4f4f4, 0x3e3e3e,
        ansi16!(0x000000, 0x970b16, 0x07962a, 0xf1d007, 0x0053b9, 0xe94691, 0x89d1ec, 0xdfdddd, 0x666666, 0xde0000, 0x87d5a2, 0xffe689, 0x2e6cba, 0xffa29f, 0x1cfafe, 0xffffff),
    ).with(|t| { t.accent = 0xa1a1a1; t.cursor = 0x3f3f3f; t.selection = 0x3e3e3e; }));
    push(ThemeSpec::new(
        "tm-ayu-dark", "Ayu Dark", "Termius", true, 0x0f1419, 0xe6e1cf,
        ansi16!(0x000000, 0xff3333, 0xb8cc52, 0xdbb012, 0x36a3d9, 0xdf7a80, 0x6ceedf, 0xababab, 0x323232, 0xff8181, 0xeafe84, 0xffe174, 0x68d5ff, 0xffa3aa, 0x94fff1, 0xffffff),
    ).with(|t| { t.accent = 0x716f67; t.cursor = 0xf29718; t.selection = 0xe6e1cf; }));
    push(ThemeSpec::new(
        "tm-ayu-light", "Ayu Light", "Termius", false, 0xfafafa, 0x5c6773,
        ansi16!(0x000000, 0xff3333, 0x319900, 0xf29718, 0x41a6d9, 0xe07ead, 0x1dd1b0, 0xdfdddd, 0x323232, 0xff5959, 0xb8e532, 0xffc94a, 0x73d8ff, 0xffa3aa, 0x7ff1cb, 0xffffff),
    ).with(|t| { t.accent = 0xa1a1a1; t.cursor = 0xff6a00; t.selection = 0x5c6773; }));
    push(ThemeSpec::new(
        "tm-cyberpunk", "Cyberpunk", "Termius", true, 0x332a57, 0xe5e5e5,
        ansi16!(0x100c1d, 0xff7092, 0x01da7f, 0xddd84f, 0x00a0d6, 0xbe4eee, 0x28e3cc, 0xeaeaea, 0x221b3a, 0xff9999, 0x00f890, 0xfff787, 0x28bfe9, 0xe4a7ff, 0x95fff2, 0xffffff),
    ).with(|t| { t.accent = 0x8174b8; t.cursor = 0x21f6bc; t.selection = 0xe5e5e5; }));
    push(ThemeSpec::new(
        "tm-cyberpunk-scarlet", "Cyberpunk Scarlet", "Termius", true, 0x101116, 0xff0055,
        ansi16!(0x272831, 0xc5123d, 0x019540, 0xffed30, 0x00b0ff, 0xc77bff, 0x4ae3c2, 0x6e7281, 0x3f4352, 0xff8aa4, 0x44d884, 0xfff7ac, 0xc2ecff, 0xe6aefe, 0x7bffe2, 0xffffff),
    ).with(|t| { t.accent = 0x933f5b; t.cursor = 0x00ffc8; t.selection = 0xff0055; }));
    push(ThemeSpec::new(
        "tm-romania-night", "Romania Night", "Termius", true, 0x0b141f, 0xf5f5ea,
        ansi16!(0x0b141f, 0xb50011, 0x124150, 0x8d562d, 0x444f60, 0x5b2928, 0x80252d, 0x917d7c, 0x1d2d41, 0xde1016, 0xb16749, 0xd74d29, 0xe69148, 0xc2b1ad, 0xf7d382, 0xf5f5ea),
    ).with(|t| { t.accent = 0x8092a7; t.cursor = 0xf7d382; t.selection = 0xf5f5ea; }));
    push(ThemeSpec::new(
        "tm-romania-day", "Romania Day", "Termius", false, 0xf5e8e7, 0x632228,
        ansi16!(0x300f0d, 0xb50011, 0x1c817b, 0xb4a667, 0x798cb1, 0xcf7751, 0xfd7d89, 0xbfb3a4, 0x5b2c29, 0x000000, 0x5bc2b1, 0xffcd87, 0xe69148, 0xc2b1ad, 0xddb763, 0xfffefd),
    ).with(|t| { t.accent = 0xb29a98; t.cursor = 0xd7b25e; t.selection = 0x632228; }));
    push(ThemeSpec::new(
        "tm-aubergine", "Aubergine", "Termius", true, 0x2c001e, 0xeeeeec,
        ansi16!(0x47233b, 0xae3120, 0x4e9a06, 0xc4a000, 0x3465a4, 0x8f6696, 0x5dbdac, 0xcdc2b6, 0x682e59, 0xe95420, 0x8ae234, 0xfce94f, 0x729fcf, 0xb188ad, 0x34e2e2, 0xeeeeec),
    ).with(|t| { t.accent = 0xb385a5; t.cursor = 0xbbbbbb; t.selection = 0xeeeeec; }));
    push(ThemeSpec::new(
        "tm-peach-fresh", "Peach Fresh", "Termius", false, 0xf5c19e, 0x520701,
        ansi16!(0x220200, 0xcb4434, 0x65a06a, 0xe6a200, 0x3c5672, 0x7a1a48, 0x517e9a, 0xfddac3, 0x61201b, 0xdb6355, 0x7db882, 0xffcf5c, 0x5f7c9d, 0xd06397, 0x82adc9, 0xffffff),
    ).with(|t| { t.accent = 0x8a6851; t.cursor = 0xb33a00; t.selection = 0xe67601; }));
    push(ThemeSpec::new(
        "tm-1984-dark", "1984 Dark", "Termius", true, 0x0d1030, 0xdedee1,
        ansi16!(0x2a2a54, 0xdb229d, 0x89b15c, 0xddca34, 0x377fd2, 0xc124db, 0x4497a2, 0xdedef4, 0x363666, 0xfd27b5, 0x9ed262, 0xf3e049, 0x44a6e0, 0xe42cf4, 0x6bcdda, 0xececf9),
    ).with(|t| { t.accent = 0x767698; t.cursor = 0xdedee1; t.selection = 0xdedee1; }));
    push(ThemeSpec::new(
        "tm-1984-light", "1984 Light", "Termius", false, 0xe4ecf4, 0x353247,
        ansi16!(0x1f2022, 0xf93bb8, 0x2cb569, 0xea9033, 0x0380d9, 0xcf29ea, 0x0698a4, 0xdedef4, 0x1f2022, 0xff89d6, 0x59d08e, 0xffb76d, 0x6dc2ff, 0xe26eff, 0x3bcfdb, 0xfbfbfe),
    ).with(|t| { t.accent = 0x798da1; t.cursor = 0x353247; t.selection = 0x353247; }));
    push(ThemeSpec::new(
        "tm-winter-night", "Winter Night", "Termius", true, 0x00192c, 0xe4d5cc,
        ansi16!(0x1e2c37, 0x933911, 0x51876b, 0xcc9867, 0x3e5f7e, 0x82658a, 0x7cb298, 0xf9edcc, 0x35424c, 0xd85751, 0x7b9a8a, 0xe7cf91, 0x6098aa, 0xb690e6, 0x94d2b5, 0xfff9ea),
    ).with(|t| { t.accent = 0x869cb2; t.cursor = 0xf8cfa6; t.selection = 0xe4d5cc; }));
    push(ThemeSpec::new(
        "tm-winter-day", "Winter Day", "Termius", false, 0xece3d1, 0x1a2720,
        ansi16!(0x685b3f, 0x9c3b12, 0x5a9f79, 0xdca067, 0x546f88, 0x5d4864, 0x2e8e9a, 0xd1c6af, 0x857554, 0xb26848, 0x7cb596, 0xffc48d, 0x6d8fb0, 0xd3b3dd, 0x56b6c2, 0xfff7e4),
    ).with(|t| { t.accent = 0x887f6a; t.cursor = 0x5c6370; t.selection = 0xabb2bf; }));
    push(ThemeSpec::new(
        "tm-tokyo-night", "Tokyo Night", "Termius", true, 0x1a1b26, 0xcdd6ff,
        ansi16!(0x373947, 0xf7768e, 0x92ba68, 0xe8be80, 0x5d91ff, 0xa079e5, 0x7dcfff, 0x6d759a, 0x414868, 0xff8da2, 0xb8e785, 0xffd292, 0x739fff, 0xb288ff, 0xb1e2ff, 0xdbe2ff),
    ).with(|t| { t.accent = 0x6e769a; t.cursor = 0xc0caf5; t.selection = 0xc0caf5; }));
    push(ThemeSpec::new(
        "tm-tokyo-day", "Tokyo Day", "Termius", false, 0xe1e2e7, 0x2f54a8,
        ansi16!(0xf4f4fb, 0xf52a65, 0x506d31, 0xa07433, 0x4782d4, 0x9854f1, 0x004b65, 0x465484, 0xbfc2d0, 0xff6692, 0x819966, 0x9f8662, 0x5898f0, 0xcba4ff, 0x00a6de, 0xb6c4f9),
    ).with(|t| { t.accent = 0x757885; t.cursor = 0x3760bf; t.selection = 0x3760bf; }));
    push(ThemeSpec::new(
        "tm-catppuccin-latte", "Catppuccin Latte", "Termius", false, 0xeff1f5, 0x4c4f69,
        ansi16!(0x5c5f77, 0xc41037, 0x389524, 0xd58515, 0x3167d2, 0xd26eb7, 0x09908e, 0xacb0be, 0x7a7d92, 0xe6224c, 0x4cb435, 0xeb9926, 0x2f75ff, 0xff99e3, 0x1eabb3, 0xd3d7e3),
    ).with(|t| { t.accent = 0x858a9c; t.cursor = 0xdc8a78; t.selection = 0xdc8a78; }));
    push(ThemeSpec::new(
        "tm-catppuccin-mocha", "Catppuccin Mocha", "Termius", true, 0x1e1e2e, 0xcdd6f4,
        ansi16!(0x45475a, 0xad626b, 0x95cb91, 0xb09e76, 0x4c82d9, 0xbc81ae, 0x71b2aa, 0x5a5d74, 0x64698a, 0xfb99b4, 0xaeeca9, 0xffe7b4, 0x67bfff, 0xffccf1, 0xa2f3e5, 0xd7ddf3),
    ).with(|t| { t.accent = 0x777790; t.cursor = 0xf5e0dc; t.selection = 0xf5e0dc; }));
    push(ThemeSpec::new(
        "tm-diwali", "Diwali", "Termius", true, 0x311652, 0xfdf6f6,
        ansi16!(0x1e0b34, 0xad0656, 0x00b45d, 0xf8d203, 0x4548e1, 0xe869ea, 0x00d5dd, 0x856da2, 0x5a3f7e, 0xf02889, 0x35ef96, 0xffe769, 0x7578ff, 0xfc99ff, 0x47eef4, 0xf8efff),
    ).with(|t| { t.accent = 0x856ea2; t.cursor = 0xffa900; t.selection = 0xffa900; }));
    push(ThemeSpec::new(
        "tm-movember", "Movember", "Termius", true, 0x1f0900, 0xffe7c3,
        ansi16!(0x421400, 0xa43219, 0x4b6d21, 0xcaa630, 0x1e4888, 0x7c2f4a, 0x357b6e, 0xcdba9e, 0x561900, 0xd04325, 0x749c43, 0xfac04f, 0x4080e0, 0xb44c72, 0x52bca8, 0xfff1dd),
    ).with(|t| { t.accent = 0x8c6d5e; t.cursor = 0xe6c03c; t.selection = 0x3b2626; }));
    push(ThemeSpec::new(
        "tm-atom-one-dark", "Atom One Dark", "Termius", true, 0x1e2127, 0xabb2bf,
        ansi16!(0x000000, 0xca6169, 0x82a568, 0xbf8c5d, 0x56a2e1, 0xb76ccd, 0x4e9aa3, 0xc5cbd6, 0x5c6370, 0xe77c84, 0xb4e294, 0xe9b17b, 0x7ec5ff, 0xdb8df2, 0x64cfdd, 0xffffff),
    ).with(|t| { t.accent = 0x70798d; t.cursor = 0x5c6370; t.selection = 0xabb2bf; }));
    push(ThemeSpec::new(
        "tm-atom-one-light", "Atom One Light", "Termius", false, 0xf9f9f9, 0x383a42,
        ansi16!(0x000000, 0xe45649, 0x4c9b4b, 0xc99525, 0x4078f2, 0xa626a4, 0x0184bc, 0xb8b9bf, 0x474747, 0xff7468, 0x74ca72, 0xdba633, 0x6a99ff, 0xc142bf, 0x00b1fd, 0xffffff),
    ).with(|t| { t.accent = 0x9395a3; t.cursor = 0x383a42; t.selection = 0x383a42; }));
    push(ThemeSpec::new(
        "tm-halloween", "Halloween", "Termius", true, 0x22012b, 0xe5e5e5,
        ansi16!(0x100015, 0xa31736, 0x887225, 0xff7600, 0x5c50a6, 0x6d008d, 0xae4fa4, 0xc7c7c6, 0x694a71, 0xff2e5d, 0xc3a640, 0xffa85e, 0x8e7cff, 0xc500ff, 0xf491ea, 0xfafafa),
    ).with(|t| { t.accent = 0x9f84a7; t.cursor = 0xffa900; t.selection = 0xffa900; }));
    push(ThemeSpec::new(
        "tm-dia-de-muertos", "Dia De Muertos", "Termius", false, 0xfffdf5, 0x281f63,
        ansi16!(0x020018, 0xeb1670, 0x23816c, 0xfb6633, 0x5c439e, 0x9d2686, 0xe29b00, 0xd2cbb4, 0x3f3b64, 0xf63b7b, 0x28aa8b, 0xffa85e, 0x7a54df, 0xff81c7, 0xffbe30, 0xf1ebd9),
    ).with(|t| { t.accent = 0x8b8982; t.cursor = 0xb33a00; t.selection = 0xe67601; }));
    push(ThemeSpec::new(
        "tm-gruvbox-dark", "Gruvbox Dark", "Termius", true, 0x282828, 0xebdbb2,
        ansi16!(0x151515, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xc3b198, 0x695c50, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xf59db5, 0x8ec07c, 0xebdbb2),
    ).with(|t| { t.accent = 0x908477; t.cursor = 0xebdbb2; t.selection = 0xebdbb2; }));
    push(ThemeSpec::new(
        "tm-gruvbox-light", "Gruvbox Light", "Termius", false, 0xfbf1c7, 0x282828,
        ansi16!(0xdfd6b1, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836, 0x9d8374, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xd180a5, 0x689d69, 0x7c6f64),
    ).with(|t| { t.accent = 0x857d5f; t.cursor = 0x282828; t.selection = 0x282828; }));
    push(ThemeSpec::new(
        "tm-material-dark", "Material Dark", "Termius", true, 0x232322, 0xe5e5e5,
        ansi16!(0x040404, 0xb7141f, 0x457b24, 0xf6981e, 0x134eb2, 0x560088, 0x0e717c, 0xefefef, 0x424242, 0xe83b3f, 0x7aba3a, 0xffea2e, 0x54a4f3, 0xaa4dbc, 0x26bbd1, 0xd9d9d9),
    ).with(|t| { t.accent = 0x75756e; t.cursor = 0x16afca; t.selection = 0xe5e5e5; }));
    push(ThemeSpec::new(
        "tm-material-light", "Material Light", "Termius", false, 0xeaeaea, 0x2f2f2f,
        ansi16!(0x000000, 0xb7141f, 0x457b24, 0xf6981e, 0x134eb2, 0x560088, 0x0e717c, 0xf5f5f5, 0x424242, 0xe83b3f, 0x7aba3a, 0xffea2e, 0x54a4f3, 0xaa4dbc, 0x26bbd1, 0xd9d9d9),
    ).with(|t| { t.accent = 0x747474; t.cursor = 0x16afca; t.selection = 0x232322; }));
    push(ThemeSpec::new(
        "tm-manhattan", "Manhattan", "Termius", true, 0x0a0a0a, 0xb8b9b4,
        ansi16!(0x0a0a0a, 0x840f02, 0x5e5e5c, 0xc3a421, 0x727370, 0xd1d1cb, 0x4f4f4c, 0xaaaba6, 0x2e2e2c, 0xd15510, 0x636361, 0xd8b741, 0x777875, 0xd6d6d0, 0x696966, 0xafb0ab),
    ).with(|t| { t.accent = 0x7b7b7b; t.cursor = 0xdfe0db; t.selection = 0xb8b9b4; }));
    push(ThemeSpec::new(
        "tm-plastic-world", "Plastic World", "Termius", true, 0xea56c1, 0xffe9da,
        ansi16!(0x581743, 0xde0000, 0x99d76d, 0xf2d66f, 0xeb8dd7, 0x9b37ff, 0x68b9dc, 0xf6b8ec, 0x86316b, 0xff7ba3, 0xd3ffaf, 0xffe383, 0xfe9be8, 0xa65cf0, 0xb0e6fe, 0xffe6f7),
    ).with(|t| { t.accent = 0xffd9f2; t.cursor = 0xbafc8b; t.selection = 0xffe9da; }));
    push(ThemeSpec::new(
        "tm-basic", "Basic", "Termius", false, 0xffffff, 0x000000,
        ansi16!(0x2e2e2e, 0xc61a1a, 0x007900, 0x999900, 0x0f48cd, 0xb200b2, 0x3fc1dd, 0xacacac, 0x757575, 0xff3e3e, 0x00b300, 0xd4d400, 0x316fff, 0xff60c9, 0x6ce5ff, 0xcac5c5),
    ).with(|t| { t.accent = 0x808080; t.cursor = 0x7f7f7f; t.selection = 0x000000; }));
    push(ThemeSpec::new(
        "tm-homebrew", "Homebrew", "Termius", true, 0x000000, 0x00ff00,
        ansi16!(0x2e2e2e, 0xc93434, 0x348e48, 0xe09e00, 0x0031e0, 0xe235ff, 0x3fc1dd, 0xd0cfcf, 0x5b5b5b, 0xff6767, 0x31ff31, 0xffdca8, 0x4465da, 0xff5fc8, 0x8debff, 0xe6e6e6),
    ).with(|t| { t.accent = 0x9d9d9d; t.cursor = 0x23ff18; t.selection = 0x00ff00; }));
    push(ThemeSpec::new(
        "tm-grass", "Grass", "Termius", true, 0x13773d, 0xfff0a5,
        ansi16!(0x000000, 0x9a183c, 0x6eb95e, 0xffa673, 0x00378a, 0x771361, 0x3bcbea, 0x939393, 0x393939, 0xe0692f, 0xb2ffa2, 0xffc27b, 0x2380c4, 0xec88c2, 0x70e4ff, 0xffffff),
    ).with(|t| { t.accent = 0x8ed4ac; t.cursor = 0x8c2800; t.selection = 0xfff0a5; }));
    push(ThemeSpec::new(
        "tm-man-page", "Man Page", "Termius", false, 0xfef49c, 0x000000,
        ansi16!(0x383838, 0x9a183c, 0x009100, 0xbe6600, 0x114695, 0xb72fb9, 0x3bcbea, 0x959595, 0xa7a7a7, 0xe0692f, 0x00b400, 0xffb571, 0x3392d6, 0xec88c2, 0x70e4ff, 0xdadada),
    ).with(|t| { t.accent = 0x848057; t.cursor = 0x7f7f7f; t.selection = 0x000000; }));
    push(ThemeSpec::new(
        "tm-novel", "Novel", "Termius", false, 0xdfdbc3, 0x3b2322,
        ansi16!(0x000000, 0xd30f0f, 0x00933b, 0xd38b40, 0x00528e, 0xcc32cf, 0x26c3e6, 0xa6a6a6, 0x5c5c5c, 0xe0692f, 0x00b400, 0xfff284, 0x3ba6f3, 0xec88c2, 0x38daff, 0xf2f2f2),
    ).with(|t| { t.accent = 0x6f6c5a; t.cursor = 0x73635a; t.selection = 0x3b2322; }));
    push(ThemeSpec::new(
        "tm-ocean", "Ocean", "Termius", true, 0x224fbc, 0xffffff,
        ansi16!(0x000000, 0x881616, 0x399518, 0xdda114, 0x00a3ff, 0xa83aff, 0x28ccd6, 0xd3d3d3, 0xd2d2d2, 0xff7658, 0x00ff47, 0xf5c147, 0x79ceff, 0xea6fff, 0x58f4ff, 0xffffff),
    ).with(|t| { t.accent = 0x9bb4ee; t.cursor = 0x7f7f7f; t.selection = 0xffffff; }));
    push(ThemeSpec::new(
        "tm-pro", "Pro", "Termius", true, 0x000000, 0xf2f2f2,
        ansi16!(0x2e2e2e, 0xc93434, 0x348e48, 0xe09e00, 0x002bc7, 0xe235ff, 0x3fc1dd, 0xd0cfcf, 0x5b5b5b, 0xff6767, 0x31ff31, 0xffdca8, 0x4465da, 0xff5fc8, 0x8debff, 0xe6e6e6),
    ).with(|t| { t.accent = 0x9d9d9d; t.cursor = 0x4d4d4d; t.selection = 0xf2f2f2; }));
    push(ThemeSpec::new(
        "tm-red-sands", "Red Sands", "Termius", true, 0x7a251e, 0xd7c9a7,
        ansi16!(0x000000, 0xd30e0e, 0x58aa47, 0xffa673, 0x0072ff, 0xff57ee, 0x3bcbea, 0xe6e6e6, 0x606060, 0xe0692f, 0xb2ffa2, 0xffc27b, 0x0193fc, 0xffbce2, 0x70e4ff, 0xffffff),
    ).with(|t| { t.accent = 0xcc8984; t.cursor = 0xffffff; t.selection = 0xd7c9a7; }));
    push(ThemeSpec::new(
        "tm-solarized-dark", "Solarized Dark", "Termius", true, 0x002b36, 0x839496,
        ansi16!(0x11586a, 0xdc322f, 0x8ea20a, 0xb58900, 0x268bd2, 0xc41f6f, 0x2aa198, 0xe7e0cc, 0x003b4a, 0xf15c59, 0x677558, 0x7e7a61, 0x83a8ad, 0x886cc4, 0x72b6b6, 0xfdf6e3),
    ).with(|t| { t.accent = 0x5d838d; t.cursor = 0x657779; t.selection = 0x657779; }));
    push(ThemeSpec::new(
        "tm-solarized-light", "Solarized Light", "Termius", false, 0xfdf6e3, 0x657b83,
        ansi16!(0x073642, 0xdc322f, 0x8fa30a, 0xb58900, 0x268bd2, 0xc41f6f, 0x2aa198, 0xe6e0cb, 0x00252f, 0xe05319, 0x667558, 0x7e7960, 0x83a8ad, 0x886cc4, 0x72b6b6, 0xfff0c7),
    ).with(|t| { t.accent = 0x9c9686; t.cursor = 0x657b83; t.selection = 0x657b83; }));
    push(ThemeSpec::new(
        "tm-silver-aerogel", "Silver Aerogel", "Termius", false, 0x919191, 0x000000,
        ansi16!(0x262424, 0xca3535, 0x09672f, 0xffbe73, 0x004582, 0xcf41e6, 0x45adce, 0xeae9e9, 0xb6b6b6, 0xff7658, 0x57cc5c, 0xfff06b, 0x487bff, 0xff60c9, 0x2cc6f7, 0xffffff),
    ).with(|t| { t.accent = 0x4d4d4d; t.cursor = 0xd9d9d9; t.selection = 0x000000; }));
    push(ThemeSpec::new(
        "tm-dracula", "Dracula", "Termius", true, 0x282a36, 0xf8f8f2,
        ansi16!(0x000000, 0xe04242, 0x45e16c, 0xe3ec7d, 0x9b7dc6, 0xe469b0, 0x8be9fd, 0xcac5c5, 0x4a4a4a, 0xff5555, 0xb5ffc8, 0xfff9c8, 0xc8a1ff, 0xff8cce, 0xc8f5ff, 0xffffff),
    ).with(|t| { t.accent = 0x7d8197; t.cursor = 0xbbbbbb; t.selection = 0xf8f8f2; }));
    push(ThemeSpec::new(
        "tm-monokai", "Monokai", "Termius", true, 0x0c0c0c, 0xd9d9d9,
        ansi16!(0x1a1a1a, 0xdd0056, 0x92d526, 0xfd971f, 0x874deb, 0xea095a, 0x48bfd8, 0xc4c5b5, 0x625e4c, 0xff3382, 0xa6f12f, 0xe0d561, 0x9d65ff, 0xff116d, 0x58d1eb, 0xf6f6ef),
    ).with(|t| { t.accent = 0x86899a; t.cursor = 0xfc971f; t.selection = 0xd9d9d9; }));
    push(ThemeSpec::new(
        "tm-nord-light", "Nord Light", "Termius", false, 0xe5e9f0, 0x414858,
        ansi16!(0x2c3344, 0xae545d, 0x8ca377, 0xdabe84, 0x718fae, 0x95728e, 0x78acbb, 0xd8dee9, 0x4c556a, 0xd97982, 0xa3be8b, 0xeacb8a, 0xa4c7e9, 0xb48dac, 0x8fbcbb, 0xeceff4),
    ).with(|t| { t.accent = 0x6f7683; t.cursor = 0x88c0d0; t.selection = 0x414858; }));
    push(ThemeSpec::new(
        "tm-nord-dark", "Nord Dark", "Termius", true, 0x2e3440, 0xd8dee9,
        ansi16!(0x3b4252, 0xae545d, 0x8ca377, 0xdabe84, 0x718fae, 0x95728e, 0x78acbb, 0xd8dee9, 0x4c556a, 0xd97982, 0xa3be8b, 0xeacb8a, 0xa4c7e9, 0xb48dac, 0x8fbcbb, 0xeceff4),
    ).with(|t| { t.accent = 0x808a9e; t.cursor = 0xeceff4; t.selection = 0xeceff4; }));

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
    /// 关闭后控件的 hover / pressed / 选中 / 焦点状态瞬时切换，不做插值。
    pub animation: bool,
}

impl Default for ChromeTuning {
    fn default() -> Self {
        Self { corner: 16.0, style: ColorStyle::Vivid, glass: true, animation: true }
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
            set(&mut v.inactive, Color32::TRANSPARENT, self.border, self.inset);
            v.inactive.bg_fill = self.selected;
            set(&mut v.hovered, self.hover, self.border_bright, self.hover);
            set(&mut v.active, self.pressed, self.accent, self.pressed);
            set(&mut v.open, self.hover, self.accent, self.hover);
            // ComboBox 与 DragValue 在 egui 0.38 里是「和 Button 同一套 atom 样式」画出来的，
            // 用的是 weak_bg_fill 而不是 bg_fill。之前 weak_bg_fill 全是透明，
            // 于是表单里 TextEdit 有胶囊、下拉框和数字框却是裸的，看着像漏了边框。
            // 给它们输入框同级的底色，就和 ftext 的字段对齐了。
            v.inactive.weak_bg_fill = self.inset;
            v.inactive.bg_stroke = Stroke::new(1.0, self.border);
            v.hovered.weak_bg_fill = self.inset;
            v.active.weak_bg_fill = self.inset;
            v.open.weak_bg_fill = self.inset;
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
