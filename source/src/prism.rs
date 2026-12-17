//! prism_ui 设计语言的 Rust 移植。
//!
//! 参考实现是 Flutter 库 prism_ui（https://github.com/chen08209/prism_ui，GPL-3.0）。
//! 这里移植的是它的**设计规格**而不是控件本身——没有复制任何一行 Dart 代码，
//! 全部按下列规则用 Rust 重写：
//!
//! - `color.dart` / `color_scheme.dart`：由一个强调色（seed）派生整套角色色，
//!   四种配色风格（鲜艳 / 沉浸 / 柔和 / 单色），明暗两侧同等打磨。
//! - `surface.dart`：`page / card / block / inset` 四级表面，深色只往上提亮、绝不回落。
//! - `shape.dart`：圆角刻度 xs4 / sm8 / md16 / lg20 / xl24 / xxl28，分组卡 26、弹窗 34。
//! - `metrics.dart`：列表行最小 44、纵向 padding 15.5、图标槽 24、徽标牌 30、分组间距 35。
//! - `typography.dart`：iOS Dynamic Type 字号与行高表。
//! - `liquid_glass.dart`：玻璃板的染色浓度、0.67dp 受光描边、iOS 式宽投影。
//!
//! 本文件只做“取色与数值”，所有绘制在 `chrome.rs`。

use egui::Color32;

// ================================================================ 色彩数学
//
// prism_ui 用 HCT（色相 / chroma / CIE L* 明度）建调色板。这里用同一套
// LCh：以 CIE Lab 的 L* 作 tone、C* 作 chroma，感知均匀度足够，且不需要
// CAM16 的整套视场适配。超出 sRGB 色域时按二分收缩 chroma（色相与明度不变），
// 与 HCT 的 gamut mapping 行为一致。

const XN: f32 = 0.95047;
const YN: f32 = 1.0;
const ZN: f32 = 1.08883;
const EPS: f32 = 216.0 / 24389.0;
const KAPPA: f32 = 24389.0 / 27.0;

fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

pub fn rgb_to_lab(c: Color32) -> Lab {
    let r = to_linear(c.r() as f32 / 255.0);
    let g = to_linear(c.g() as f32 / 255.0);
    let b = to_linear(c.b() as f32 / 255.0);
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / XN;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / ZN;
    let f = |t: f32| if t > EPS { t.cbrt() } else { (KAPPA * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    Lab { l: 116.0 * fy - 16.0, a: 500.0 * (fx - fy), b: 200.0 * (fy - fz) }
}

/// 线性 RGB，未做色域裁剪；返回值可能落在 [0,1] 之外。
fn lab_to_linear(lab: Lab) -> [f32; 3] {
    let fy = (lab.l + 16.0) / 116.0;
    let fx = fy + lab.a / 500.0;
    let fz = fy - lab.b / 200.0;
    let finv = |t: f32| {
        let t3 = t * t * t;
        if t3 > EPS { t3 } else { (116.0 * t - 16.0) / KAPPA }
    };
    let x = XN * finv(fx);
    let y = if lab.l > KAPPA * EPS { YN * fy * fy * fy } else { YN * lab.l / KAPPA };
    let z = ZN * finv(fz);
    [
        3.2404542 * x - 1.5371385 * y - 0.4985314 * z,
        -0.9692660 * x + 1.8760108 * y + 0.0415560 * z,
        0.0556434 * x - 0.2040259 * y + 1.0572252 * z,
    ]
}

pub fn hue_of(c: Color32) -> f32 {
    let l = rgb_to_lab(c);
    let h = l.b.atan2(l.a).to_degrees();
    norm_hue(h)
}

/// CIE L*，即 prism_ui 里的 `tone`（0..=100）。
pub fn tone_of(c: Color32) -> f32 {
    rgb_to_lab(c).l
}

pub fn norm_hue(h: f32) -> f32 {
    let m = h % 360.0;
    if m < 0.0 { m + 360.0 } else { m }
}

fn lch_lab(hue: f32, chroma: f32, tone: f32) -> Lab {
    let rad = hue.to_radians();
    Lab { l: tone, a: rad.cos() * chroma, b: rad.sin() * chroma }
}

fn in_gamut(lab: Lab) -> bool {
    const TOL: f32 = 0.0015;
    lab_to_linear(lab).iter().all(|v| *v > -TOL && *v < 1.0 + TOL)
}

/// LCh → sRGB，越界时收缩 chroma 保住色相与明度。
pub fn lch_to_color(hue: f32, chroma: f32, tone: f32) -> Color32 {
    let hue = norm_hue(hue);
    let tone = tone.clamp(0.0, 100.0);
    if chroma <= 0.01 {
        let lin = [tone_lin(tone); 3];
        return from_linear(lin);
    }
    let full = lch_lab(hue, chroma, tone);
    if in_gamut(full) {
        return from_linear(lab_to_linear(full));
    }
    let (mut lo, mut hi) = (0.0f32, chroma);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if in_gamut(lch_lab(hue, mid, tone)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    from_linear(lab_to_linear(lch_lab(hue, lo, tone)))
}

/// L* → 线性 Y（用于纯灰）。
fn tone_lin(tone: f32) -> f32 {
    if tone > KAPPA * EPS {
        ((tone + 16.0) / 116.0).powi(3)
    } else {
        tone / KAPPA
    }
}

fn from_linear(lin: [f32; 3]) -> Color32 {
    let q = |v: f32| (to_srgb(v.clamp(0.0, 1.0)) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(q(lin[0]), q(lin[1]), q(lin[2]))
}

/// prism_ui 的 `Color.shiftTone`：保住色相与 chroma，只挪明度。
pub fn shift_tone(c: Color32, delta: f32) -> Color32 {
    let l = rgb_to_lab(c);
    let target = (l.l + delta).clamp(0.0, 100.0);
    lch_to_color(l.b.atan2(l.a).to_degrees(), l.b.hypot(l.a), target)
}

/// 24 位十六进制 → 不透明色，配置与内置常量都用它。
pub fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

// ================================================================ 调色板

/// 一条固定色相与 chroma 的明度阶梯（prism_ui 的 `TonalPalette`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalPalette {
    pub hue: f32,
    pub chroma: f32,
}

impl TonalPalette {
    pub fn of(hue: f32, chroma: f32) -> Self {
        Self { hue: norm_hue(hue), chroma: chroma.max(0.0) }
    }

    pub fn from_color(c: Color32) -> Self {
        let l = rgb_to_lab(c);
        Self { hue: norm_hue(l.b.atan2(l.a).to_degrees()), chroma: l.b.hypot(l.a) }
    }

    pub fn get(&self, tone: f32) -> Color32 {
        lch_to_color(self.hue, self.chroma, tone)
    }
}

/// 四种配色风格，对应 prism_ui 的 `ColorStyle`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorStyle {
    /// 强调色登台：饱和、对比强。
    #[default]
    Vivid,
    /// 沉浸：底色也染上强调色的色相。
    Tinted,
    /// 柔和：降饱和的克制版本。
    Soft,
    /// 单色：只留明度关系。
    Monochrome,
}

impl ColorStyle {
    pub const ALL: [ColorStyle; 4] =
        [ColorStyle::Vivid, ColorStyle::Tinted, ColorStyle::Soft, ColorStyle::Monochrome];

    pub fn label(self) -> &'static str {
        match self {
            ColorStyle::Vivid => "鲜艳",
            ColorStyle::Tinted => "沉浸",
            ColorStyle::Soft => "柔和",
            ColorStyle::Monochrome => "单色",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            ColorStyle::Vivid => "强调色最抢眼，适合深色终端",
            ColorStyle::Tinted => "界面底色也带上强调色的色相",
            ColorStyle::Soft => "降饱和，长时间看不累",
            ColorStyle::Monochrome => "完全去色，只留明暗层次",
        }
    }
}

/// `color.dart` 里的私有常量，逐条搬过来。
const SURFACE_CHROMA: f32 = 3.0;
const PAPER_CHROMA: f32 = 1.5;
const TINT_DIVISOR: f32 = 6.0;
const MAX_TINT_CHROMA: f32 = 10.0;
const PRIMARY_CONTAINER_CHROMA: f32 = 48.0;
const STATUS_CONTAINER_CHROMA: f32 = 16.0;
const DARK_ON_SURFACE_TONE: f32 = 97.0;
const DARK_CARD_TONE: f32 = 15.0;
const DARK_BLOCK_TONE: f32 = 21.0;
const DARK_INSET_TONE: f32 = 27.0;
const MIN_ACCENT_TONE: f32 = 35.0;
const MAX_ACCENT_TONE: f32 = 60.0;
const DARK_ACCENT_LIFT: f32 = 3.0;
const MIN_DARK_ACCENT_TONE: f32 = 50.0;
const MAX_DARK_ACCENT_TONE: f32 = 75.0;

/// iOS 27 的 systemGreen / systemOrange / systemRed。
const IOS_GREEN: u32 = 0x34C759;
const IOS_ORANGE: u32 = 0xFF8D28;
const IOS_RED: u32 = 0xFF383C;

/// 强调色与其上的文字：把 seed 的明度夹到“既不太暗也不太亮”的区间。
#[derive(Clone, Copy, Debug)]
pub struct Accent {
    pub fill: Color32,
    pub on: Color32,
}

pub fn accent_of(seed: Color32, dark: bool) -> Accent {
    let l = rgb_to_lab(seed);
    let hue = norm_hue(l.b.atan2(l.a).to_degrees());
    let chroma = l.b.hypot(l.a);
    let tone = if dark {
        (l.l + DARK_ACCENT_LIFT).clamp(MIN_DARK_ACCENT_TONE, MAX_DARK_ACCENT_TONE)
    } else {
        l.l.clamp(MIN_ACCENT_TONE, MAX_ACCENT_TONE)
    };
    let fill = if (tone - l.l).abs() < 0.5 { seed } else { lch_to_color(hue, chroma, tone) };
    let on = if tone <= MAX_ACCENT_TONE {
        Color32::WHITE
    } else {
        TonalPalette::of(hue, chroma).get(10.0)
    };
    Accent { fill, on }
}

/// 一个徽标牌的底色与墨色（prism_ui 的 `GlyphFills`）。
#[derive(Clone, Copy, Debug)]
pub struct Plate {
    pub fill: Color32,
    pub ink: Color32,
}

/// 徽标牌按用途分四类：连接、数据、设置、系统。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlateTone {
    Connection,
    Data,
    Settings,
    System,
}

/// 由一个 seed 派生的完整角色色，对应 prism_ui 的 `seededColorScheme`。
///
/// 这是整套角色表，控件按需取用；没有现成消费方的角色也保留，
/// 否则换风格/换主题时又要重新推导一遍。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct Scheme {
    pub dark: bool,
    pub style: ColorStyle,
    pub seed: Color32,

    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,
    pub secondary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,
    pub tertiary: Color32,
    pub tertiary_container: Color32,
    pub on_tertiary_container: Color32,
    pub error: Color32,
    pub on_error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,

    pub surface: Color32,
    pub on_surface: Color32,
    pub surface_bright: Color32,
    pub container_lowest: Color32,
    pub container_low: Color32,
    pub container: Color32,
    pub container_high: Color32,
    pub container_highest: Color32,
    pub on_surface_variant: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub inverse_surface: Color32,
    pub on_inverse_surface: Color32,
    pub inverse_primary: Color32,
    pub shadow: Color32,
    pub scrim: Color32,

    pub success: Color32,
    pub on_success: Color32,
    pub warning: Color32,
    pub on_warning: Color32,
    pub success_container: Color32,
    pub on_success_container: Color32,
    pub warning_container: Color32,
    pub on_warning_container: Color32,
    /// 弹窗里的破坏性动作专用（prism_ui 的 `destructive`）。
    pub destructive: Color32,

    pub plate_connection: Plate,
    pub plate_data: Plate,
    pub plate_settings: Plate,
    pub plate_system: Plate,
}

impl Scheme {
    pub fn seeded(seed: Color32, dark: bool, style: ColorStyle) -> Scheme {
        let l = rgb_to_lab(seed);
        let src_hue = norm_hue(l.b.atan2(l.a).to_degrees());
        let src_chroma = l.b.hypot(l.a);
        let pal = palettes(src_hue, src_chroma, style);

        // tinted 让中性色也带上 seed 的色相，chroma 封顶 10。
        let tint = if style == ColorStyle::Tinted {
            (src_chroma / TINT_DIVISOR).min(MAX_TINT_CHROMA)
        } else {
            0.0
        };
        let neutral = |role: TonalPalette, max_chroma: f32, dark_tone: Option<f32>, tone: f32| {
            let chroma = if tint > 0.0 { tint } else { role.chroma.min(max_chroma) };
            // 深色专属的档位覆盖只在深色下生效，否则浅色层级会被压成同一个白。
            let t = if dark { dark_tone.unwrap_or(tone) } else { tone };
            TonalPalette::of(role.hue, chroma).get(t)
        };
        let paper_chroma = if dark { SURFACE_CHROMA } else { PAPER_CHROMA };
        let (t_surface, t_bright) = if dark { (6.0, 24.0) } else { (98.0, 98.0) };

        let accent = match style {
            ColorStyle::Vivid | ColorStyle::Tinted => Some(accent_of(seed, dark)),
            ColorStyle::Soft | ColorStyle::Monochrome => None,
        };
        let (primary, on_primary) = match &accent {
            Some(a) => (a.fill, a.on),
            None => (pal.primary.get(if dark { 80.0 } else { 40.0 }), pal.primary.get(if dark { 20.0 } else { 100.0 })),
        };
        let container = TonalPalette::of(pal.primary.hue, pal.primary.chroma.min(PRIMARY_CONTAINER_CHROMA));

        let plates = plates_of(&pal, primary, on_primary, src_hue, src_chroma, dark, style, seed);
        let status = |v: u32| accent_of(rgb(v), dark);
        let ok = status(IOS_GREEN);
        let warn = status(IOS_ORANGE);
        let err = status(IOS_RED);
        let success_pal = TonalPalette::from_color(rgb(IOS_GREEN));
        let warning_pal = TonalPalette::from_color(rgb(IOS_ORANGE));
        let capped = |p: TonalPalette| TonalPalette::of(p.hue, p.chroma.min(STATUS_CONTAINER_CHROMA));

        Scheme {
            dark,
            style,
            seed,
            primary,
            on_primary,
            primary_container: container.get(if dark { 30.0 } else { 90.0 }),
            on_primary_container: container.get(if dark { 90.0 } else { 30.0 }),
            secondary: pal.secondary.get(if dark { 80.0 } else { 40.0 }),
            secondary_container: capped(pal.secondary).get(if dark { 30.0 } else { 90.0 }),
            on_secondary_container: pal.secondary.get(if dark { 90.0 } else { 10.0 }),
            tertiary: pal.tertiary.get(if dark { 80.0 } else { 40.0 }),
            tertiary_container: capped(pal.tertiary).get(if dark { 30.0 } else { 90.0 }),
            on_tertiary_container: pal.tertiary.get(if dark { 90.0 } else { 10.0 }),
            error: err.fill,
            on_error: err.on,
            error_container: capped(pal.error).get(if dark { 30.0 } else { 90.0 }),
            on_error_container: pal.error.get(if dark { 90.0 } else { 10.0 }),

            surface: neutral(pal.neutral, paper_chroma, None, t_surface),
            on_surface: neutral(
                pal.neutral,
                SURFACE_CHROMA,
                if dark { Some(DARK_ON_SURFACE_TONE) } else { None },
                if dark { 90.0 } else { 10.0 },
            ),
            surface_bright: neutral(pal.neutral, paper_chroma, None, t_bright),
            container_lowest: neutral(pal.neutral, SURFACE_CHROMA, Some(4.0), 100.0),
            container_low: neutral(pal.neutral, SURFACE_CHROMA, Some(10.0), 96.0),
            container: neutral(pal.neutral, SURFACE_CHROMA, Some(DARK_CARD_TONE), 94.0),
            container_high: neutral(pal.neutral, SURFACE_CHROMA, Some(DARK_BLOCK_TONE), 92.0),
            container_highest: neutral(pal.neutral, SURFACE_CHROMA, Some(DARK_INSET_TONE), 90.0),
            on_surface_variant: pal.neutral_variant.get(if dark { 80.0 } else { 30.0 }),
            outline: pal.neutral_variant.get(if dark { 60.0 } else { 50.0 }),
            outline_variant: neutral(pal.neutral_variant, 4.0, Some(30.0), 80.0),
            inverse_surface: pal.neutral.get(if dark { 90.0 } else { 20.0 }),
            on_inverse_surface: pal.neutral.get(if dark { 20.0 } else { 95.0 }),
            inverse_primary: pal.primary.get(if dark { 40.0 } else { 80.0 }),
            shadow: if dark { Color32::BLACK } else { Color32::from_rgb(0x35, 0x35, 0x4a) },
            scrim: Color32::BLACK,

            success: ok.fill,
            on_success: ok.on,
            warning: warn.fill,
            on_warning: warn.on,
            success_container: capped(success_pal).get(if dark { 30.0 } else { 90.0 }),
            on_success_container: success_pal.get(if dark { 90.0 } else { 30.0 }),
            warning_container: capped(warning_pal).get(if dark { 30.0 } else { 90.0 }),
            on_warning_container: warning_pal.get(if dark { 90.0 } else { 30.0 }),
            destructive: if dark { rgb(0xFF4245) } else { err.fill },

            plate_connection: plates[0],
            plate_data: plates[1],
            plate_settings: plates[2],
            plate_system: plates[3],
        }
    }

    pub fn plate(&self, tone: PlateTone) -> Plate {
        match tone {
            PlateTone::Connection => self.plate_connection,
            PlateTone::Data => self.plate_data,
            PlateTone::Settings => self.plate_settings,
            PlateTone::System => self.plate_system,
        }
    }

    /// 按会话自带的颜色挑一块最贴近的徽标牌，保持整套界面的色彩秩序。
    pub fn plate_for_seed(&self, seed: Color32) -> Plate {
        let want = hue_of(seed);
        let cands = [
            (self.plate_connection, hue_of(self.primary)),
            (self.plate_data, hue_of(self.plate_data.fill)),
            (self.plate_settings, hue_of(self.plate_settings.fill)),
            (self.plate_system, hue_of(self.plate_system.fill)),
        ];
        cands
            .iter()
            .min_by(|(_, a), (_, b)| hue_distance(want, *a).total_cmp(&hue_distance(want, *b)))
            .map(|(p, _)| *p)
            .unwrap_or_else(|| self.plate(PlateTone::System))
    }
}

fn hue_distance(a: f32, b: f32) -> f32 {
    ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs()
}

struct Palettes {
    primary: TonalPalette,
    secondary: TonalPalette,
    tertiary: TonalPalette,
    neutral: TonalPalette,
    neutral_variant: TonalPalette,
    error: TonalPalette,
}

/// Material 动态配色里 content / tonalSpot / monochrome 三个变体的调色板，
/// prism_ui 用它们分别支撑 vivid+tinted / soft / monochrome 四种风格。
fn palettes(hue: f32, chroma: f32, style: ColorStyle) -> Palettes {
    let at = |c: f32| if chroma < c { c } else { chroma };
    let error = TonalPalette::of(25.0, 84.0);
    match style {
        ColorStyle::Vivid | ColorStyle::Tinted => Palettes {
            primary: TonalPalette::of(hue, at(48.0)),
            secondary: TonalPalette::of(hue, if chroma < 12.0 { 16.0 } else { 24.0 }),
            tertiary: TonalPalette::of(hue + 60.0, if chroma < 12.0 { 24.0 } else { 48.0 }),
            neutral: TonalPalette::of(hue, if chroma < 4.0 { 4.0 } else { 8.0 }),
            neutral_variant: TonalPalette::of(hue, if chroma < 6.0 { 8.0 } else { 12.0 }),
            error,
        },
        ColorStyle::Soft => Palettes {
            primary: TonalPalette::of(hue, at(70.0)),
            secondary: TonalPalette::of(hue, at(24.0)),
            tertiary: TonalPalette::of(hue + 60.0, at(48.0)),
            neutral: TonalPalette::of(hue, at(4.0)),
            neutral_variant: TonalPalette::of(hue, at(8.0)),
            error,
        },
        ColorStyle::Monochrome => Palettes {
            primary: TonalPalette::of(hue, at(30.0)),
            secondary: TonalPalette::of(hue, 0.0),
            tertiary: TonalPalette::of(hue, 0.0),
            neutral: TonalPalette::of(hue, 0.0),
            neutral_variant: TonalPalette::of(hue, 0.0),
            error,
        },
    }
}

/// `_glyphFills`：四块徽牌，色相绕 seed 旋转，并避开 error 的色相区。
fn plates_of(
    pal: &Palettes,
    primary: Color32,
    on_primary: Color32,
    seed_hue: f32,
    seed_chroma: f32,
    dark: bool,
    style: ColorStyle,
    seed: Color32,
) -> [Plate; 4] {
    if style == ColorStyle::Monochrome {
        let shift = ((tone_of(seed) - 50.0) / 10.0).clamp(-2.0, 2.0);
        let shade = |light: f32, dk: f32| Plate {
            fill: TonalPalette::of(seed_hue, 6.0).get(if dark { dk + shift } else { light + shift }),
            ink: if dark { Color32::BLACK } else { Color32::WHITE },
        };
        return [shade(12.0, 95.0), shade(29.0, 82.0), shade(45.0, 69.0), shade(58.0, 56.0)];
    }

    let main = rgb_to_lab(primary);
    let main_chroma = main.b.hypot(main.a);
    let chroma = main_chroma.clamp(32.0, 100.0);
    let ink_tone = if style == ColorStyle::Soft { 20.0 } else { 10.0 };
    let ink_is_white = on_primary == Color32::WHITE;
    let fill = |h: f32, c: f32, tone: f32| Plate {
        fill: lch_to_color(h, c, tone),
        ink: if ink_is_white { on_primary } else { lch_to_color(h, c, ink_tone) },
    };
    let rotated = |offset: f32| {
        let h = norm_hue(seed_hue + offset);
        let dist = ((h - pal.error.hue + 180.0).rem_euclid(360.0) - 180.0).abs();
        let safe = if dist < 35.0 { norm_hue(pal.error.hue + offset.signum() * 45.0) } else { h };
        fill(safe, chroma, main.l)
    };
    // 近灰的强调色只能靠明度差把自己从底色里拉出来。
    let neutral_tone = if main_chroma < 24.0 { main.l + if ink_is_white { -14.0 } else { 14.0 } } else { main.l };
    [
        Plate { fill: primary, ink: on_primary },
        rotated(108.0),
        rotated(-60.0),
        fill(seed_hue, (seed_chroma / 4.0).min(12.0), neutral_tone),
    ]
}

// ================================================================ 表面层级

/// prism_ui 的 `SurfaceLevel`：页面、卡片、色块、内嵌。
/// 深色只往上提亮、绝不回落；浅色反过来靠更深的容器分层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceLevel {
    Page,
    Card,
    Block,
    Inset,
}

impl SurfaceLevel {
    pub fn color_of(self, s: &Scheme) -> Color32 {
        match (s.dark, self) {
            (true, SurfaceLevel::Page) => s.surface,
            (false, SurfaceLevel::Page) => s.container,
            (true, SurfaceLevel::Card) => s.container,
            (false, SurfaceLevel::Card) => s.surface_bright,
            (true, SurfaceLevel::Block) => s.container_high,
            (false, SurfaceLevel::Block) => s.container,
            (_, SurfaceLevel::Inset) => s.container_highest,
        }
    }

}

/// 工具条与侧栏站的那一层（prism_ui 的 `chromeSurface`）。
pub fn chrome_surface(s: &Scheme) -> Color32 {
    if s.dark { s.container_low } else { s.container_highest }
}

// ================================================================ 圆角刻度

pub mod corner {
    #![allow(dead_code)] // 移植的圆角刻度表，控件按需取用
    pub const NONE: f32 = 0.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 16.0;
    pub const LG: f32 = 20.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 28.0;
    /// 分组列表的一张卡片。
    pub const LIST_GROUP: f32 = 26.0;
    /// 弹窗比抽屉更圆。
    pub const ALERT: f32 = 34.0;
    pub const FULL: f32 = 1000.0;

    /// 短边太小时逐级收窄，保证不会出现“比自身还圆”的形状。
    pub fn fit(shortest_side: f32) -> f32 {
        let limit = shortest_side / 3.0;
        if limit >= XXL {
            XXL
        } else if limit >= XL {
            XL
        } else if limit >= LG {
            LG
        } else if limit >= MD {
            MD
        } else if limit >= SM {
            SM
        } else if limit >= XS {
            XS
        } else {
            NONE
        }
    }

    /// 把用户设定的“圆角档位”映射到刻度上，再按控件尺寸收敛。
    pub fn scaled(tier: f32, shortest_side: f32) -> f32 {
        fit(shortest_side).min(tier.max(fit(shortest_side).min(MD)))
    }
}

// ================================================================ 字号刻度

pub mod text {
    #![allow(dead_code)] // 移植的 iOS Dynamic Type 字号表
    pub const PAGE_TITLE: f32 = 24.0;
    pub const TITLE1: f32 = 28.0;
    pub const TITLE2: f32 = 22.0;
    pub const TITLE3: f32 = 20.0;
    pub const HEADLINE: f32 = 17.0;
    pub const BODY: f32 = 17.0;
    pub const CALLOUT: f32 = 16.0;
    pub const SUBHEADLINE: f32 = 15.0;
    pub const FOOTNOTE: f32 = 13.0;
    pub const CAPTION: f32 = 12.0;
    pub const CAPTION2: f32 = 11.0;
}

// ================================================================ 度量

pub mod m {
    #![allow(dead_code)] // 移植的度量表
    /// iOS 的最小点击目标。
    pub const ROW_MIN_H: f32 = 44.0;
    pub const ROW_VPAD: f32 = 15.5;
    pub const ROW_VPAD_2LINE: f32 = 10.0;
    /// 行首图标占的列宽。
    pub const LEADING_SLOT: f32 = 24.0;
    /// 徽标牌与其上的图形。
    pub const BADGE: f32 = 30.0;
    pub const BADGE_GLYPH: f32 = 20.0;
    pub const BADGE_TITLE_GAP: f32 = 12.0;
    /// 行首没有徽牌时，图形到标题的间距。
    pub const LEADING_TITLE_GAP: f32 = 16.0;
    /// 分组之间、分组标题与内容之间。
    pub const SECTION_GAP: f32 = 35.0;
    pub const HEADER_GAP: f32 = 6.0;
    pub const INFO_SECTION_SPACING: f32 = 16.0;
    pub const INFO_SECTION_CONTENT_GAP: f32 = 8.0;
    /// 页面留白：紧凑 16，宽屏 20。
    pub const MARGIN_COMPACT: f32 = 16.0;
    pub const MARGIN_WIDE: f32 = 20.0;
    pub const LEADING_COMPACT: f32 = 16.0;
    pub const LEADING_WIDE: f32 = 20.0;
    /// 视图切换器与工具条。
    pub const VIEW_SWITCHER_H: f32 = 44.0;
    pub const APP_BAR_H: f32 = 44.0;
    pub const PAGE_TOOLBAR_H: f32 = 72.0;
    pub const SHEET_TOOLBAR_H: f32 = 48.0;
    pub const APP_BAR_CONTENT_GAP: f32 = 12.0;
    /// 描边宽度：iOS 的玻璃描边比 1px 更细。
    pub const HAIRLINE: f32 = 0.67;
    pub const FOCUS_RING: f32 = 2.0;
    pub const FOCUS_RING_GAP: f32 = 1.0;

    }

/// 状态层（prism_ui 的 sidebar 用色）：一律是 onSurface 的半透明叠加。
pub mod state {
    pub const HOVER: f32 = 0.04;
    pub const PRESSED: f32 = 0.06;
    pub const SELECTED: f32 = 0.08;
    pub const FOCUSED: f32 = 0.10;
    pub const DISABLED: f32 = 0.38;
}

// ================================================================ 玻璃配方

/// 一块玻璃：染色、受光描边、投影。
///
/// egui 的 glow 后端拿不到背景纹理，做不了真正的折射与模糊，所以这里把
/// prism_ui 的配方折算成“可绘制的等价物”：
/// - `tint` 用 `liquid_glass.dart` 里各档的 alpha（深色 surfaceContainer 提亮 7 tone @0.62，
///   胶囊 @0.48，菜单 @0.63；浅色 #FDFDFD@0.54 / #F4F4F4@0.58 / surfaceBright@0.55）；
/// - `rim_*` 把 `_shineBands` 的“自上而下衰减”摊成四条边的 alpha；
/// - `shadow_*` 用 `menuShadows` / `dockShadows` 的宽柔投影代替 Material 高程。
#[derive(Clone, Copy, Debug)]
pub struct Glass {
    pub tint: Color32,
    /// 高光色：iOS 的受光永远来自上方，所以深浅两侧都用白。
    pub rim: Color32,
    /// 外沿色：深色下同样是白，浅色下必须是暗的，否则白底上什么都看不见。
    pub edge: Color32,
    pub edge_a: f32,
    pub rim_top: f32,
    pub rim_side: f32,
    pub rim_bottom: f32,
    pub hairline: f32,
    pub shadow: Color32,
    pub shadow_blur: u8,
    pub shadow_dy: i8,
    pub shadow_second: Color32,
    pub shadow_second_blur: u8,
}

impl Glass {
    fn base(s: &Scheme, tint: Color32, rim: f32, hairline: f32, blur: u8, dy: i8, strength: f32) -> Glass {
        Glass {
            tint,
            rim: Color32::WHITE,
            edge: if s.dark { Color32::WHITE } else { Color32::from_rgb(0x3a, 0x3a, 0x44) },
            edge_a: if s.dark { rim * 0.47 } else { (rim * 0.75).max(0.16) },
            // _shineBands 的自上而下衰减：顶 1.0 / 侧 0.47 / 底 0.18
            rim_top: rim,
            rim_side: rim * 0.47,
            rim_bottom: rim * 0.18,
            hairline,
            shadow: with_alpha(s.shadow, 0.118 * strength),
            shadow_blur: blur,
            shadow_dy: dy,
            shadow_second: with_alpha(s.shadow, 0.04 * strength),
            shadow_second_blur: 3,
        }
    }

    /// 常规玻璃面板（`LiquidGlassStyle.regular`）。
    pub fn card(s: &Scheme) -> Glass {
        if s.dark {
            let tint = shift_tone(s.container, 7.0);
            Self::base(s, with_alpha(tint, 0.74), 0.30, 0.0, 24, 8, 3.0)
        } else {
            Self::base(s, Color32::from_rgba_unmultiplied(0xfd, 0xfd, 0xfd, 196), 0.30, 0.25, 24, 8, 1.0)
        }
    }

    /// 胶囊（`LiquidGlassStyle.pill`）：haze 更重，染色更薄。
    pub fn pill(s: &Scheme) -> Glass {
        if s.dark {
            let tint = shift_tone(s.container, 7.0);
            Self::base(s, with_alpha(tint, 0.48), 0.35, 0.0, 15, 4, 2.0)
        } else {
            Self::base(s, Color32::from_rgba_unmultiplied(0xf4, 0xf4, 0xf4, 147), 0.28, 0.35, 15, 4, 1.0)
        }
    }

    /// 菜单与浮层（`LiquidGlassStyle.menu`）。
    ///
    /// prism 靠 shader 模糊背景来保证可读性；egui 拿不到背景纹理，所以这里把染色提到
    /// 接近不透明——内容透出来只会糊字，不如让浮层自己站得住。
    pub fn menu(s: &Scheme) -> Glass {
        if s.dark {
            let tint = shift_tone(s.container, 7.0);
            Self::base(s, with_alpha(tint, 0.94), 0.34, 0.0, 29, 8, 1.5)
        } else {
            Self::base(s, with_alpha(s.surface_bright, 0.95), 0.34, 0.25, 29, 8, 1.0)
        }
    }

    /// 模态弹窗（`alert` = menu 的 blur 16 版本，圆角 34）。
    pub fn alert(s: &Scheme) -> Glass {
        let mut g = Self::menu(s);
        g.shadow_blur = 34;
        // 模态层没有真正的背景模糊，靠透明度只会糊字，直接压到接近实色。
        g.tint = with_alpha(if s.dark { shift_tone(s.container, 9.0) } else { s.surface_bright }, if s.dark { 0.97 } else { 0.98 });
        g
    }

    /// 通知横幅（`LiquidGlassStyle.banner`）。
    pub fn banner(s: &Scheme) -> Glass {
        if s.dark {
            let tint = shift_tone(s.container, 18.0);
            Self::base(s, with_alpha(tint, 0.92), 0.32, 0.0, 24, 8, 3.0)
        } else {
            Self::base(s, Color32::from_rgba_unmultiplied(0xf9, 0xf9, 0xf9, 235), 0.32, 0.25, 24, 8, 1.0)
        }
    }

}

/// 模态遮罩：iOS 27 在深色下压得更狠。
pub fn modal_scrim(s: &Scheme) -> Color32 {
    with_alpha(s.scrim, if s.dark { 0.48 } else { 0.2 })
}

pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}
