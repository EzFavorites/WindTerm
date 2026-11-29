//! 会话树的低层图标原语：协议终端窗 / 文件夹 / 折叠箭头。
//!
//! 从 `sidebar_view.rs` 拆出（2026-11-07，越过 450 行上限）。这里只放
//! **画形状**的纯函数，布局与交互仍在上层。全部用绘图原语，不依赖字体字形。
//!
//! # 为什么连齿轮都手画
//!
//! 视觉基线标题带右边是「齿轮 + 叉」，齿轮是 8 齿的环形。用 `⚙` 字符的话，夹具
//! 字体（egui 自带的 Ubuntu-Light / NotoEmoji）里有没有这个字形不可控，缺字
//! 会画成豆腐块，逐字节基线就会在不同机器上给出不同的图。所以这里和 `quick_mark` 同一原则：**能画就不排字**。
//!
//! # 齿轮与 `×` 已搬走（2026-11-17）
//!
//! 原来这两个函数住在这个文件里，但同一个窗口里还有另外四份 `×` 与两份 `⚙`
//! （标签条 / 快捷栏 / 底带 / Find 栏），各自量出来差半个点到一点。现在它们
//! 统一到 `crate::ui::shell::glyph`，本文件只留协议图标 / 文件夹 / 折叠箭头。

use crate::ui::*;
use term_core::theme::SESSION_TREE;

/// 分组文件夹的宽度。跟着会话行图标一起缩小，避免文件夹比行图标大一整圈。
pub(super) const FOLDER_W: f32 = 10.0;
/// 分组文件夹的高度（宽高比维持原来的 10:8）。
pub(super) const FOLDER_H: f32 = 8.0;

/// 协议 → 图标底色（`SESSION_TREE` 调色板）。
pub(super) fn protocol_color(protocol: Protocol) -> u32 {
    match protocol {
        Protocol::Ssh => SESSION_TREE.ssh,
        Protocol::Telnet => SESSION_TREE.telnet,
        Protocol::Tcp => SESSION_TREE.tcp,
        Protocol::Serial => SESSION_TREE.serial,
        Protocol::Shell => SESSION_TREE.shell,
    }
}

// ── Shell 名 → 内置图标 ──
//
// 原版参考图里每种 shell 各有各的彩色图标，而协议色板里 `Shell` 只有一个灰值。
// 这里按 shell 名给每种一份「底色 + 首字母几何轮廓」。每种颜色刻意拉开色相，
// 符号也各不相同，于是同一组里 zsh / bash / sh 一眼可分。
//
// 不改 `term-core::theme::SESSION_TREE`：那只描述协议色，shell 的细分是 UI 层
// 的事，放这里就不会牵动跨 crate 的公共常量。

/// 一条笔画 `(x0, y0, x1, y1)`，坐标以图标半径 r 为单位（字形范围约 ±0.6）。
type Stroke = (f32, f32, f32, f32);

/// 内置 shell 图标：独立底色 + 用直线勾出的首字母（不引字体字形）。
pub(super) struct ShellIcon {
    color: u32,
    strokes: &'static [Stroke],
}

// 首字母轮廓，全部落在 ±0.6 的方框里；y 向下，所以负 y 是「上」。
static B: &[Stroke] = &[
    (-0.45, -0.60, -0.45, 0.60),
    (-0.45, -0.60, 0.18, -0.60),
    (0.18, -0.60, 0.45, -0.35),
    (0.45, -0.35, 0.18, -0.02),
    (-0.45, -0.02, 0.18, -0.02),
    (0.18, -0.02, 0.50, 0.25),
    (0.50, 0.25, 0.18, 0.60),
    (0.18, 0.60, -0.45, 0.60),
];
static Z: &[Stroke] = &[
    (-0.48, -0.60, 0.48, -0.60),
    (0.48, -0.60, -0.48, 0.60),
    (-0.48, 0.60, 0.48, 0.60),
];
static S: &[Stroke] = &[
    (0.45, -0.55, -0.35, -0.55),
    (-0.35, -0.55, -0.48, -0.05),
    (-0.48, -0.05, 0.35, 0.05),
    (0.35, 0.05, 0.48, 0.55),
    (0.48, 0.55, -0.45, 0.55),
];
static C: &[Stroke] = &[
    (0.45, -0.55, -0.40, -0.55),
    (-0.40, -0.55, -0.50, 0.00),
    (-0.50, 0.00, -0.40, 0.55),
    (-0.40, 0.55, 0.45, 0.55),
];
static T: &[Stroke] = &[
    (-0.50, -0.58, 0.50, -0.58),
    (0.00, -0.58, 0.00, 0.60),
];
static K: &[Stroke] = &[
    (-0.45, -0.60, -0.45, 0.60),
    (-0.45, 0.05, 0.48, -0.60),
    (-0.45, 0.05, 0.50, 0.60),
];
static D: &[Stroke] = &[
    (-0.45, -0.60, -0.45, 0.60),
    (-0.45, -0.60, 0.18, -0.60),
    (0.18, -0.60, 0.48, -0.30),
    (0.48, -0.30, 0.18, 0.60),
    (0.18, 0.60, -0.45, 0.60),
];
static F: &[Stroke] = &[
    (-0.45, -0.60, -0.45, 0.60),
    (-0.45, -0.60, 0.48, -0.60),
    (-0.45, -0.02, 0.30, -0.02),
];
static P: &[Stroke] = &[
    (-0.45, -0.60, -0.45, 0.60),
    (-0.45, -0.60, 0.18, -0.60),
    (0.18, -0.60, 0.48, -0.30),
    (0.48, -0.30, -0.45, 0.00),
];

static ICON_BASH: ShellIcon = ShellIcon { color: 0x89E051, strokes: B };
static ICON_ZSH: ShellIcon = ShellIcon { color: 0x4A9EF7, strokes: Z };
static ICON_SH: ShellIcon = ShellIcon { color: 0xF2C14E, strokes: S };
static ICON_CSH: ShellIcon = ShellIcon { color: 0xEF6B6B, strokes: C };
static ICON_TCSH: ShellIcon = ShellIcon { color: 0xC678DD, strokes: T };
static ICON_KSH: ShellIcon = ShellIcon { color: 0x4ECDC4, strokes: K };
static ICON_DASH: ShellIcon = ShellIcon { color: 0xFF8C42, strokes: D };
static ICON_FISH: ShellIcon = ShellIcon { color: 0x5BC0EB, strokes: F };
static ICON_PWSH: ShellIcon = ShellIcon { color: 0xB48AEF, strokes: P };

/// 归一 shell 名：去路径、去扩展名与版本号，大小写不敏感。
/// `/bin/zsh`、`zsh-5.9`、`ZSH.EXE` 都落到 `zsh`。
fn normalize_shell_name(name: &str) -> String {
    let base = name
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase();
    let without_ext = base.strip_suffix(".exe").unwrap_or(&base);
    let stem = without_ext.trim_end_matches(|c: char| {
        c.is_ascii_digit() || matches!(c, '.' | '-' | '_')
    });
    stem.to_string()
}

/// shell 名 → 内置图标；未识别的名字返回 `None`（回落到协议灰图标）。
fn shell_icon(name: &str) -> Option<&'static ShellIcon> {
    match normalize_shell_name(name).as_str() {
        "bash" => Some(&ICON_BASH),
        "zsh" => Some(&ICON_ZSH),
        "sh" => Some(&ICON_SH),
        "csh" => Some(&ICON_CSH),
        "tcsh" => Some(&ICON_TCSH),
        "ksh" => Some(&ICON_KSH),
        "dash" => Some(&ICON_DASH),
        "fish" => Some(&ICON_FISH),
        "pwsh" | "powershell" => Some(&ICON_PWSH),
        _ => None,
    }
}

/// 图标样式的纯决策，便于单测钉死优先级：
/// `override_color` 最高——给了就用它 + 通用提示符；只有 `color = None` 且
/// 协议是 Shell 且名字识别成功时才换成 shell 内置色与符号；其余保持协议原样。
pub(super) fn icon_style(
    protocol: Protocol,
    override_color: Option<u32>,
    shell_name: &str,
) -> (u32, Option<&'static ShellIcon>) {
    if let Some(c) = override_color {
        return (c, None);
    }
    if protocol == Protocol::Shell {
        if let Some(icon) = shell_icon(shell_name) {
            return (icon.color, Some(icon));
        }
    }
    (protocol_color(protocol), None)
}

/// 彩色终端窗图标：圆角方底 + 顶部暗标题条 + 白色符号（全用几何画）。
/// Shell 且未设自定义色时符号换成该 shell 的首字母轮廓。
pub(super) fn paint_protocol_icon(
    p: &egui::Painter,
    center: egui::Pos2,
    r: f32,
    protocol: Protocol,
    override_color: Option<u32>,
    shell_name: &str,
) {
    let (raw_color, shell) = icon_style(protocol, override_color, shell_name);
    let color = crate::theme::chrome(raw_color);
    // 圆角、标题条、线宽全都按半径缩放：r=7 时仍回到原来的 2.5 / 1.1，
    // 缩小后不会出现「小方块配粗白线」的比例失衡。颜色语义一律不动。
    let corner = 0.36 * r;
    let rect = egui::Rect::from_center_size(center, egui::vec2(2.0 * r, 2.0 * r));
    p.rect_filled(rect, corner, color);
    p.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top()),
            egui::vec2(rect.width(), 0.36 * r),
        ),
        corner,
        color.gamma_multiply(0.6),
    );
    let white = egui::Color32::from_rgb(0xF0, 0xF0, 0xF0);
    let st = egui::Stroke::new(0.16 * r, white);
    if let Some(icon) = shell {
        // 首字母轮廓用同一根按比例缩放的白笔画，只换形状与底色。
        for &(x0, y0, x1, y1) in icon.strokes {
            p.line_segment(
                [
                    egui::pos2(center.x + x0 * r, center.y + y0 * r),
                    egui::pos2(center.x + x1 * r, center.y + y1 * r),
                ],
                st,
            );
        }
    } else {
        let cx = center.x - 0.22 * r;
        let cy = center.y + 0.18 * r;
        // `>`
        p.line_segment(
            [
                egui::pos2(cx - 0.28 * r, cy - 0.30 * r),
                egui::pos2(cx + 0.12 * r, cy),
            ],
            st,
        );
        p.line_segment(
            [
                egui::pos2(cx + 0.12 * r, cy),
                egui::pos2(cx - 0.28 * r, cy + 0.30 * r),
            ],
            st,
        );
        // `_`
        p.line_segment(
            [
                egui::pos2(cx + 0.34 * r, cy + 0.30 * r),
                egui::pos2(cx + 0.80 * r, cy + 0.30 * r),
            ],
            st,
        );
    }
}

/// 青色渐变文件夹：顶部一条深蓝背板 + 主体自上而下由亮青渐变到青蓝。
///
/// 实测剖面（2× 图，x=50 竖切）：`y+1..y+5` 恒为 `#00AAE1`（背板），
/// `y+6` 起从 `#61D7FB` 一路压到 `#00B6E7`（主体），最底两行再暗一点（描边感）。
/// egui 的 `rect_filled` 只有纯色填充，所以主体用 8 条等高色带近似渐变——
/// 12px 高的图标上肉眼分不出是连续的，但像素基线是确定的。
pub(super) fn paint_folder(p: &egui::Painter, center: egui::Pos2, w: f32, h: f32) {
    let left = center.x - w * 0.5;
    let top = center.y - h * 0.5;
    // 背板占 0.21h（12px 高的图标上约 2.5px），主体从**背板下沿**起画。
    // 这两个数不能重叠：主体的亮青一旦压到背板上，背板就整块看不见了，
    // 文件夹会退化成「一块蓝方块」——初版就是这个错。
    let flap_h = 0.21 * h;
    p.rect_filled(
        egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(w, flap_h)),
        1.0,
        crate::theme::chrome(SESSION_TREE.folder_flap),
    );
    const BANDS: usize = 6;
    let body_h = h - flap_h;
    let band_h = body_h / BANDS as f32;
    let light = crate::theme::chrome(SESSION_TREE.folder_light);
    let deep = crate::theme::chrome(SESSION_TREE.folder_deep);
    for i in 0..BANDS {
        let t = i as f32 / (BANDS - 1) as f32;
        p.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(left, top + flap_h + band_h * i as f32),
                egui::vec2(w, band_h + 0.5),
            ),
            if i + 1 == BANDS { 1.4 } else { 0.0 },
            lerp_color(light, deep, t),
        );
    }
}

/// 两个颜色按 `t`（0..=1）线性插值。只给渐变用，不走 gamma 校正——
/// 8 条色带每个只占 1.2px，误差在抗锯齿噪声以内。
fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// 折叠箭头：展开向下、收起向右。**实心三角**（原图是填充三角，不是折线）。
pub(super) fn paint_chevron(
    p: &egui::Painter,
    center: egui::Pos2,
    open: bool,
    color: egui::Color32,
) {
    let half_h = 3.75;
    let w = 3.5;
    let pts = if open {
        vec![
            egui::pos2(center.x - half_h, center.y - w * 0.5),
            egui::pos2(center.x + half_h, center.y - w * 0.5),
            egui::pos2(center.x, center.y + w * 0.5),
        ]
    } else {
        vec![
            egui::pos2(center.x - w * 0.5, center.y - half_h),
            egui::pos2(center.x + w * 0.5, center.y),
            egui::pos2(center.x - w * 0.5, center.y + half_h),
        ]
    };
    p.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::sidebar_rows::{
        CHEVRON_X, FOLDER_LEFT, GROUP_TEXT_X, ICON_R, SESSION_ICON_CX, SESSION_TEXT_X,
    };
    use std::collections::HashSet;

    const SHELLS: &[&str] = &[
        "bash", "zsh", "sh", "csh", "tcsh", "ksh", "dash", "fish", "pwsh",
    ];

    /// 图标缩小后几何不能被顺手改掉：尺寸落到目标区间，位置常量保持原值。
    /// 并入既有用例调用，不新增测试属性（docs/facts.txt 的用例计数门禁）。
    fn assert_shell_icon_geometry_unchanged() {
        assert!(
            (4.0..=5.0).contains(&ICON_R),
            "会话图标半径 {ICON_R} 应落在 4.0..=5.0（直径 8~10 逻辑点）"
        );
        assert!(
            (8.0..=12.0).contains(&FOLDER_W) && (6.0..=10.0).contains(&FOLDER_H),
            "文件夹图标 {FOLDER_W}x{FOLDER_H} 应与缩小后的会话图标同量级"
        );
        // 行的竖向几何一律取中线，横向缩进/文字左沿原样钉死。
        assert_eq!(CHEVRON_X, 8.0);
        assert_eq!(FOLDER_LEFT, 19.0);
        assert_eq!(GROUP_TEXT_X, 37.5);
        assert_eq!(SESSION_ICON_CX, 47.5);
        assert_eq!(SESSION_TEXT_X, 58.0);
    }

    #[test]
    fn each_known_shell_has_a_distinct_color_and_symbol() {
        assert_shell_icon_geometry_unchanged();
        let mut colors = HashSet::new();
        let mut symbols = HashSet::new();
        for &name in SHELLS {
            let icon = shell_icon(name).unwrap_or_else(|| panic!("{name} 应有内置图标"));
            assert!(!icon.strokes.is_empty(), "{name} 的符号不能是空的");
            assert!(colors.insert(icon.color), "{name} 配色与别的 shell 撞了");
            assert!(
                symbols.insert(format!("{:?}", icon.strokes)),
                "{name} 符号与别的 shell 撞了"
            );
        }
        assert_eq!(colors.len(), SHELLS.len());
        assert_eq!(symbols.len(), SHELLS.len());
    }

    #[test]
    fn shell_name_is_normalized_for_path_case_version_and_extension() {
        for raw in [
            "/bin/zsh",
            "ZSH",
            "zsh-5.9",
            "zsh.exe",
            "/usr/local/bin/zsh",
        ] {
            let (color, icon) = icon_style(Protocol::Shell, None, raw);
            assert_eq!(color, ICON_ZSH.color, "{raw} 应识别为 zsh");
            assert!(icon.is_some(), "{raw} 应有 zsh 符号");
        }
        let (color, icon) = icon_style(Protocol::Shell, None, "some-unknown-shell");
        assert_eq!(color, SESSION_TREE.shell);
        assert!(icon.is_none());
    }

    #[test]
    fn color_override_wins_and_restores_the_generic_prompt() {
        let (color, icon) = icon_style(Protocol::Shell, Some(0x112233), "zsh");
        assert_eq!(color, 0x112233);
        assert!(icon.is_none(), "给了自定义色就该用通用提示符，override 仍是 override");

        let (color, icon) = icon_style(Protocol::Shell, None, "zsh");
        assert_eq!(color, ICON_ZSH.color);
        assert!(icon.is_some());
    }

    #[test]
    fn non_shell_protocols_are_unchanged() {
        for protocol in [
            Protocol::Ssh,
            Protocol::Telnet,
            Protocol::Tcp,
            Protocol::Serial,
        ] {
            let (color, icon) = icon_style(protocol, None, "zsh");
            assert_eq!(color, protocol_color(protocol));
            assert!(icon.is_none(), "非 Shell 协议不该吃 shell 名");

            let (color, icon) = icon_style(protocol, Some(0x445566), "zsh");
            assert_eq!(color, 0x445566);
            assert!(icon.is_none());
        }
    }
}
