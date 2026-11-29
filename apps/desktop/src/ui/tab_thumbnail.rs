//! 标签悬停浮层：六行会话信息 + 下方放大的字形色块预览。
//!
//! 这不是屏幕截图（那条路要抓渲染后的像素，夹具里拿不到），而是直接用
//! 事实窗口里每个 cell 的前景色画点：非空白格子一个小方块，空白格子不画。
//! 预览画在**浮层内部**，不再单独起一个 Area 飘在标签下面。
//!
//! # 尺寸口径
//!
//! 旧实现把预览宽绑在标签宽上（`tab_rect.width()*pct/100`，最小 48），
//! 标签只有一百多点时缩略图小到看不清字块。现在改成**固定尺寸**：宽按
//! 设置档落在 320~480pt，高按屏幕宽高比算、上限 320pt；标签宽度只用来
//! 定浮层左沿，不再决定预览大小。字形色块画法原样保留。

use eframe::egui;
use term_core::grid::{Cell, Colour, ScreenImage};
use term_core::theme::Palette;

use crate::ui::Tab;

/// 固定预览宽的两端（pt）。pct 档 0 = 关，20/40/60 线性铺到这段区间。
pub(in crate::ui) const PREVIEW_MIN_W: f32 = 320.0;
pub(in crate::ui) const PREVIEW_MAX_W: f32 = 480.0;
/// 预览高的上限（pt）。旧版 160 太小，这里提到 320。
pub(in crate::ui) const PREVIEW_MAX_H: f32 = 320.0;
/// 高至少这么大，保证任何档位都明显大于旧的 48×160 小条。
const PREVIEW_MIN_H: f32 = 160.0;
/// 设置里最大的档位（Prefs ▸ Tabs ▸ Thumbnail 的 60%）。
const MAX_PCT: f32 = 60.0;

/// 悬停浮层的六行信息（原版顺序，逐行「标签 + 右对齐值」）。
pub(in crate::ui) struct HoverInfo {
    pub session: String,
    pub target: String,
    pub sync_channel: String,
    pub tab_title: String,
    pub tab_group: String,
    pub tab_index: String,
}

impl HoverInfo {
    /// 六行内容从标签自身现算，绘制处只交出标签、标题与 group 字母。
    pub(in crate::ui) fn for_tab(tab: &Tab, title: &str, group: &str, index: usize) -> Self {
        let cfg = &tab.config;
        Self {
            session: format!(
                "{}://{}",
                cfg.protocol.label().to_lowercase().replace(' ', ""),
                cfg.host
            ),
            target: if cfg.host.is_empty() {
                "-".to_string()
            } else {
                format!("{}:{}", cfg.host, cfg.port)
            },
            // 当前没有逐标签的同步通道状态，None 是事实而不是占位假数据。
            sync_channel: "None".to_string(),
            tab_title: title.to_string(),
            tab_group: group.to_string(),
            tab_index: index.to_string(),
        }
    }
}

fn colour(c: Colour, palette: &Palette) -> egui::Color32 {
    match c {
        Colour::Default => crate::theme::to_color32(palette.default_fg),
        Colour::Indexed(i) => crate::theme::to_color32(palette.ansi[(i as usize) & 15]),
        Colour::Rgb(r, g, b) => egui::Color32::from_rgb(r, g, b),
    }
}

fn visible(cell: &Cell) -> bool {
    !cell.ch.is_whitespace() && cell.ch != '\0'
}

/// 预览的 `(宽, 高, cell 边长)`。纯函数，便于把「不再缩成小条」钉在单测里。
///
/// `screen` 是窗口尺寸：高按屏幕比例 `width * screen.y / screen.x` 取，再夹在
/// 160~320 之间；`cell` 仍按列数均分宽，字形色块的画法完全不变。
pub(in crate::ui) fn preview_metrics(pct: usize, cols: usize, screen: egui::Vec2) -> (f32, f32, f32) {
    if pct == 0 {
        return (0.0, 0.0, 0.0);
    }
    let pct = (pct as f32).clamp(0.0, MAX_PCT);
    let width = PREVIEW_MIN_W + (PREVIEW_MAX_W - PREVIEW_MIN_W) * pct / MAX_PCT;
    // 窄窗口里让预览贴着屏宽，但不能小回旧的 48 点。
    let width = width.clamp(PREVIEW_MIN_W, screen.x.max(PREVIEW_MIN_W));
    let height = (width * screen.y / screen.x.max(1.0))
        .clamp(PREVIEW_MIN_H, PREVIEW_MAX_H)
        .min(screen.y);
    let cell = (width / cols.max(1) as f32).max(2.0);
    (width, height, cell)
}

/// 在标签下方画悬停浮层。`pct = 0` 表示预览关闭（浮层也不画）。
pub(in crate::ui) fn paint(
    ui: &egui::Ui,
    tab_rect: egui::Rect,
    info: &HoverInfo,
    image: &ScreenImage,
    palette: &Palette,
    pct: usize,
) {
    if pct == 0 || image.cols == 0 || image.lines.is_empty() {
        return;
    }
    let screen = ui.ctx().screen_rect();
    let (width, height, cell) = preview_metrics(pct, image.cols, screen.size());
    // 六行信息 + 行距 + 边距：先把浮层总高估出来，再把它整个夹在屏内。
    // 只按 `tab_rect.bottom()` 摆会在窗口下沿附近的标签上把预览切掉一半。
    let popup_h = height + 6.0 * 18.0 + 24.0;
    // Frame 左右各 8pt 内边距也算进夹取，浮层不会从屏幕右沿探出去。
    let popup_w = width + 16.0;
    let left = tab_rect
        .left()
        .min(screen.right() - popup_w)
        .max(screen.left());
    let top = (tab_rect.bottom() + 2.0)
        .min(screen.bottom() - popup_h)
        .max(screen.top() + 2.0);
    let pos = egui::pos2(left, top);
    let area = egui::Area::new(egui::Id::new("tab_hover_popup"))
        // 置顶：浮层要压在终端、面板和状态栏之上，不能被半截裁掉。
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .movable(false)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            // 背景用弹出层专用色 + 主题边框 + 阴影，而不是终端底色——
            // 终端恰好有很多同色字块时，浮层边界必须一眼看得出来。
            egui::Frame::popup(ui.style())
                .fill(crate::theme::chrome(term_core::theme::DESIGN_TOKENS.popup_bg))
                .stroke(egui::Stroke::new(
                    1.0,
                    crate::theme::chrome(term_core::theme::CHROME_SCALE.border),
                ))
                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                .show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, label: &str, value: &str| {
                        ui.label(
                            egui::RichText::new(label)
                                .monospace()
                                .color(egui::Color32::from_gray(150)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::RIGHT), |ui| {
                            ui.label(egui::RichText::new(value).monospace());
                        });
                        ui.end_row();
                    };
                    egui::Grid::new("tab_hover_info")
                        .num_columns(2)
                        .spacing([12.0, 2.0])
                        .show(ui, |ui| {
                            row(ui, "Session:", &info.session);
                            row(ui, "Target:", &info.target);
                            row(ui, "Sync channel:", &info.sync_channel);
                            row(ui, "Tab Title:", &info.tab_title);
                            row(ui, "Tab Group:", &info.tab_group);
                            row(ui, "Tab Index:", &info.tab_index);
                        });
                    ui.add_space(6.0);
                    // 预览就在浮层里占一块真实矩形，不再另起 Area。
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(width, height),
                        egui::Sense::hover(),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(rect, 0.0, crate::theme::to_color32(palette.default_bg));
                    painter.rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(
                            1.0,
                            crate::theme::chrome(term_core::theme::CHROME_SCALE.border),
                        ),
                    );
                    for (row, line) in image.lines.iter().enumerate() {
                        let y = rect.top() + row as f32 * cell;
                        if y >= rect.bottom() {
                            break;
                        }
                        for (col, cell_ref) in line.cells.iter().enumerate() {
                            if !visible(cell_ref) {
                                continue;
                            }
                            let px = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + col as f32 * cell, y),
                                egui::vec2(cell, cell),
                            );
                            painter.rect_filled(px, 0.0, colour(cell_ref.fg, palette));
                        }
                    }
                });
        });
    let _ = area;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_is_not_a_visible_mark() {
        assert!(!visible(&Cell::default()));
        assert!(visible(&Cell { ch: 'x', ..Cell::default() }));
        // 出厂 40% 在大屏上必须是 320~480 的大预览，高也远超旧的 160 上限。
        let screen = egui::vec2(2352.0, 1532.0);
        let (w, h, cell) = preview_metrics(40, 80, screen);
        assert!(w >= PREVIEW_MIN_W && w <= PREVIEW_MAX_W, "w={w}");
        assert!(h > 160.0 && h <= PREVIEW_MAX_H, "h={h}");
        assert!(cell > 3.0, "cell={cell}");
        // 关闭档仍是零尺寸；最大档宽达到上限。
        assert_eq!(preview_metrics(0, 80, screen).0, 0.0);
        assert_eq!(preview_metrics(60, 80, screen).0, PREVIEW_MAX_W);
    }
}
