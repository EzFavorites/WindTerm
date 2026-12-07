//! 全软件唯一图标注册中心（Lucide，24×24 网格 / 2px 描边）。
//!
//! # 为什么要有这一层
//!
//! 此前 UI 里散着若干 `paint_*icon` 与字形排字：同一颗 `×` 有五份画法，底栏三颗
//! 手绘图标又各写一遍折线。本模块把「有哪些图标」与「怎么画」收成一处：
//!
//! - 图标形状来自 vendor 的 `assets/icons/lucide/*.svg`，由 `scripts/gen-icons.py`
//!   在生成期采样成折线常量（`icons_generated.rs`），运行期零解析、零联网、零新依赖；
//! - [`Icon`] 是唯一允许的图标名；调用点只描述「要哪一颗、画在哪、什么颜色」；
//! - [`paint`] / [`paint_on`] 把 24 网格线性缩放到传入矩形，并按
//!   `size / 24 * 2` 算描边宽度——同一颗图标在任何尺寸下笔画粗细一致。
//!
//! # 纪律
//!
//! 1. 不排字：字形受夹具字体影响，缺字会画成豆腐块，逐像素基线就不可复现。
//! 2. 不缓存形状：`Shape::line` 每帧重建的只是一次 Vec 拷贝，常量折线本身是静态的。
//! 3. 先注册再迁移：新调用点先在这里加变体并生成折线，再替换手画版本；首批只迁
//!    `shell/glyph` 与 `panels/filer_ops` 两处，其余 40 个文件是后续任务。

use eframe::egui;

/// 三档统一尺寸（逻辑点）。调用方按内容选档，不再各自写死像素数。
pub(in crate::ui) const ICON_12: f32 = 12.0;
pub(in crate::ui) const ICON_16: f32 = 16.0;
pub(in crate::ui) const ICON_24: f32 = 24.0;

const GRID: f32 = 24.0;
const HALF_GRID: f32 = GRID / 2.0;

/// 全软件可用的图标名。每个变体在生成表里都有一条同名折线集合。
///
/// 首批迁移只用到其中五颗；其余先登记，后续调用点按这里逐颗替换手画版本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Icon {
    /// Lucide `x`——关闭按钮。
    X,
    /// Lucide `settings`——齿轮菜单。
    Settings,
    /// Filer 底栏第一颗：Lucide `folder` + 缩小的 `arrow-right`。
    FolderArrow,
    /// Lucide `map-pin`——同步终端目录。
    MapPin,
    /// Lucide `user`——shell 字形基线样本。
    User,
    /// 自动同步终端文件夹开关：一枚大定位图钉 + 左右两枚小定位标记。
    /// 由 `gen-icons.py` 组合三枚 `map-pin` 生成，不是联系人。
    MapPinTriple,
}

impl Icon {
    fn key(self) -> &'static str {
        match self {
            Icon::X => "x",
            Icon::Settings => "settings",
            Icon::FolderArrow => "folder-arrow",
            Icon::MapPin => "map-pin",
            Icon::User => "user",
            Icon::MapPinTriple => "map-pin-triple",
        }
    }
}

type Entry = (&'static str, &'static [&'static [egui::Vec2]], f32);

fn entry(icon: Icon) -> Option<&'static Entry> {
    super::icons_generated::ICON_POLYLINES
        .iter()
        .find(|(name, _, _)| *name == icon.key())
}

/// Lucide 描边：24 网格上 2px，随容器尺寸线性缩放。
pub(in crate::ui) fn stroke_width(size: f32) -> f32 {
    size / GRID * 2.0
}

/// 该图标在 24 网格上的墨迹边长（生成期按折线 bbox + 一个描边宽算出）。
///
/// 传给 `paint_*` 的矩形由它反推，视觉基线的墨迹尺寸才不会因为换成 Lucide 而漂。
pub(in crate::ui) fn grid_ink_span(icon: Icon) -> f32 {
    entry(icon).map(|e| e.2).unwrap_or(GRID)
}

/// 以 `center` 为中心造一个矩形，使 `icon` 画出来墨迹恰好是 `ink` 逻辑点。
pub(in crate::ui) fn rect_for_ink(center: egui::Pos2, icon: Icon, ink: f32) -> egui::Rect {
    let span = grid_ink_span(icon);
    let size = if span > 0.0 { ink * GRID / span } else { ink };
    egui::Rect::from_center_size(center, egui::Vec2::splat(size))
}

/// 把图标折线映射到 `rect`：24 网格中心对齐矩形中心，等比缩放。
///
/// 返回空 Vec 只有两种可能：图标名没登记，或矩形尺寸非正 / 非有限值。调用方
/// 无需处理「画了但什么也没有」的第三态。
pub(in crate::ui) fn polylines(rect: egui::Rect, icon: Icon) -> Vec<Vec<egui::Pos2>> {
    let Some((_, lines, _)) = entry(icon) else {
        return Vec::new();
    };
    let size = rect.width().min(rect.height());
    if !size.is_finite() || size <= 0.0 {
        return Vec::new();
    }
    let scale = size / GRID;
    let center = rect.center();
    lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|p| {
                    center + egui::vec2((p.x - HALF_GRID) * scale, (p.y - HALF_GRID) * scale)
                })
                .collect()
        })
        .filter(|line: &Vec<egui::Pos2>| line.len() >= 2)
        .collect()
}

/// 有 `Painter` 就能画——给仍以 `&Painter` 为 API 的老调用点（`glyph`、Filer
/// 底栏）过渡转发用；新调用点一律走 [`paint`]。
pub(in crate::ui) fn paint_on(
    p: &egui::Painter,
    rect: egui::Rect,
    icon: Icon,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(stroke_width(rect.width().min(rect.height())), color);
    for line in polylines(rect, icon) {
        p.add(egui::Shape::line(line, stroke));
    }
}

/// 唯一绘制入口：`rect` 决定尺寸与落点，`color` 由调用方按状态给出。
pub(in crate::ui) fn paint(ui: &egui::Ui, rect: egui::Rect, icon: Icon, color: egui::Color32) {
    paint_on(ui.painter(), rect, icon, color);
}
