//! 标签悬停浮层：六行会话信息 + 下方放大的**文字**预览。
//!
//! 这里不是屏幕截图（那条路要抓渲染后的像素，夹具里拿不到），而是直接读事实
//! 窗口里每一行的可见字符，用等宽字体把字画出来：连续的相同前景色合成一段，
//! 逐段交给 `painter.text`。空白格保留成空格，列位因此与原终端一致。
//! 旧版把每个非空格画成一个 `rect_filled` 色块，结果只有几行白/绿色块、一个字
//! 都看不出——这一版不再画任何纯色块。
//!
//! # 尺寸口径
//!
//! 预览宽按设置档落在 320~480pt，高按屏幕宽高比算、上限 320pt；标签宽度只
//! 用来定浮层左沿，不再决定预览大小。字号按「预览宽 / 列数」缩放并卡在可读
//! 下限，超出预览框的尾部由 clip rect 裁掉——大字优先，不做马赛克。

use eframe::egui;
use term_core::grid::{Cell, Colour, LineSlice, ScreenImage};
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
/// 字号下限（pt）：再小就又变成「看不清」。
const PREVIEW_MIN_FONT: f32 = 9.0;
/// 字号上限（pt）：列数很少时也不该撑成一屏大字。
const PREVIEW_MAX_FONT: f32 = 18.0;
/// 字号 / 列宽比：等宽字一个格约 0.6 倍字宽，留一点余量给字形。
const FONT_PER_CELL: f32 = 1.6;
/// 行距 / 字号比。
const LINE_HEIGHT_PER_FONT: f32 = 1.25;

// 仅测试用：`paint` 真正画出浮层的次数。
// 互斥回归靠它证明「弹层打开那一帧根本没画」，而不是只看一个布尔判据。
// 用线程局部而不是进程级 static：每个单测各跑一个线程，并行时计数互不扰动。
#[cfg(test)]
std::thread_local! {
    pub(crate) static PAINT_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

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

/// 预览的 `(宽, 高, 列宽)`。纯函数，便于把「不再缩成小条」钉在单测里。
///
/// `screen` 是窗口尺寸：高按屏幕比例 `width * screen.y / screen.x` 取，再夹在
/// 160~320 之间；列宽按列数均分，给文字排版定字号用。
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

/// 字号：按列宽缩放，但永远卡在可读区间。
pub(in crate::ui) fn preview_font_size(cell: f32) -> f32 {
    (cell * FONT_PER_CELL).clamp(PREVIEW_MIN_FONT, PREVIEW_MAX_FONT)
}

/// 一行的可见字符按**连续同色**分段；空白格保留成空格，维持等宽列位。
///
/// 每段带起始列号：等宽字体下 `x = 左沿 + 起始列 × 单字宽`，换色后的段才不会
/// 从头覆盖前一段（那正是「看不出字」的另一种形状）。
/// 纯函数（只吃事实窗口的行与调色板），单测能直接核对「分段文字拼回去等于原文、
/// 换色处确实断开」，不必靠截图看有没有字。
fn preview_runs(line: &LineSlice, palette: &Palette) -> Vec<(String, egui::Color32, usize)> {
    let mut runs: Vec<(String, egui::Color32, usize)> = Vec::new();
    let mut text = String::new();
    let mut current: Option<egui::Color32> = None;
    let mut start = 0usize;
    for (col, cell) in line.cells.iter().enumerate() {
        let (ch, color) = if visible(cell) {
            (cell.ch, colour(cell.fg, palette))
        } else {
            (' ', crate::theme::to_color32(palette.default_fg))
        };
        if current != Some(color) {
            if !text.is_empty() {
                runs.push((std::mem::take(&mut text), current.unwrap_or_default(), start));
            }
            current = Some(color);
            start = col;
        }
        text.push(ch);
    }
    if !text.is_empty() {
        runs.push((text, current.unwrap_or_default(), start));
    }
    runs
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
    #[cfg(test)]
    PAINT_COUNT.with(|c| c.set(c.get() + 1));
    let screen = ui.ctx().content_rect();
    let (width, height, cell) = preview_metrics(pct, image.cols, screen.size());
    let font_size = preview_font_size(cell);
    let font = egui::FontId::monospace(font_size);
    let line_h = font_size * LINE_HEIGHT_PER_FONT;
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
            // 终端恰好有很多同色字时，浮层边界必须一眼看得出来。
            egui::Frame::popup(ui.style())
                .fill(crate::theme::chrome(term_core::theme::DESIGN_TOKENS.popup_bg))
                .stroke(egui::Stroke::new(
                    1.0,
                    crate::theme::chrome(term_core::theme::CHROME_SCALE.border),
                ))
                .inner_margin(egui::Margin::symmetric(8, 6))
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
                    let painter = ui.painter().with_clip_rect(rect);
                    painter.rect_filled(rect, 0.0, crate::theme::to_color32(palette.default_bg));
                    painter.rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(
                            1.0,
                            crate::theme::chrome(term_core::theme::CHROME_SCALE.border),
                        ), egui::StrokeKind::Outside
                    );
                    for (row, line) in image.lines.iter().enumerate() {
                        let y = rect.top() + row as f32 * line_h;
                        if y + font_size > rect.bottom() {
                            break;
                        }
                        // 真正的文字预览：按连续同色分段画字形，不再画色块。
                        // 段首 x 由起始列决定（等宽字），空白格也占一格，列位不错。
                        let char_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, 'M'));
                        for (text, color, start_col) in preview_runs(line, palette) {
                            painter.text(
                                egui::pos2(rect.left() + start_col as f32 * char_w, y),
                                egui::Align2::LEFT_TOP,
                                text,
                                font.clone(),
                                color,
                            );
                        }
                    }
                });
        });
    let _ = area;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> Palette {
        Palette {
            ansi: [term_core::grid::Rgb::default(); 16],
            default_fg: term_core::grid::Rgb { r: 0xBB, g: 0xBB, b: 0xBB },
            default_bg: term_core::grid::Rgb::default(),
            ansi_source: String::new(),
            theme_name: String::new(),
            font_family: None,
            font_weight: None,
        }
    }

    #[test]
    fn whitespace_is_not_a_visible_mark() {
        assert!(!visible(&Cell::default()));
        assert!(visible(&Cell { ch: 'x', ..Cell::default() }));
        // 出厂 40% 在大屏上必须是 320~480 的大预览，高也远超旧的 160 上限。
        let screen = egui::vec2(2352.0, 1532.0);
        let (w, h, cell) = preview_metrics(40, 80, screen);
        assert!((PREVIEW_MIN_W..=PREVIEW_MAX_W).contains(&w), "w={w}");
        assert!(h > 160.0 && h <= PREVIEW_MAX_H, "h={h}");
        assert!(cell > 3.0, "cell={cell}");
        // 关闭档仍是零尺寸；最大档宽达到上限。
        assert_eq!(preview_metrics(0, 80, screen).0, 0.0);
        assert_eq!(preview_metrics(60, 80, screen).0, PREVIEW_MAX_W);
        // 字号按列宽缩放但卡在可读区间：窄格不会缩成 5pt 的马赛克。
        assert_eq!(preview_font_size(cell), PREVIEW_MIN_FONT);
        assert_eq!(preview_font_size(40.0), PREVIEW_MAX_FONT);
        assert!(preview_font_size(8.0) > PREVIEW_MIN_FONT);

        // 文字预览不再画色块：分段后拼回去仍是原文，换色处断开、空白格保列位。
        let palette = test_palette();
        let cells = vec![
            Cell { ch: 'a', fg: Colour::Indexed(1), ..Cell::default() },
            Cell { ch: 'b', fg: Colour::Indexed(1), ..Cell::default() },
            Cell { ch: ' ', ..Cell::default() },
            Cell { ch: 'c', fg: Colour::Indexed(2), ..Cell::default() },
        ];
        let line = LineSlice { row: 0, cells };
        let runs = preview_runs(&line, &palette);
        // 拼回去仍是这一行的原文（空白格没被吞掉，列位保持）。
        assert_eq!(runs.iter().map(|(t, ..)| t.as_str()).collect::<String>(), "ab c");
        // 换色处断开：ab(列 0) / 空格(列 2) / c(列 3)，段首列号跟着走。
        assert_eq!(runs.len(), 3, "runs={runs:?}");
        assert_eq!(runs[0], ("ab".to_string(), colour(Colour::Indexed(1), &palette), 0));
        assert_eq!(runs[1].0, " ");
        assert_eq!(runs[1].2, 2);
        assert_eq!(runs[2], ("c".to_string(), colour(Colour::Indexed(2), &palette), 3));
    }
}
