//! 终端纵向六段布局的**唯一权威**。
//!
//! 六段：时间戳 | 行号 | 折叠 | 正文 | 软换行 | 滚动条。
//!
//! # 为什么必须只有这一处计算
//!
//! 过去六段宽度分散在 margin / pane / pane_scrollbar / marks_paint / view 各自
//! 计算：正文从 `rect.min.x + GRID_PAD + margin.width` 起算、滚动条在
//! `rect.max.x - GRID_PAD - SB_W` 处浮动、软折钩子画在正文最后一列……任何一处
//! 改了宽度，其他处都不会跟着动，于是永远漂移、永远 off-by-N：
//!
//! - 滚动条浮动压在正文上（正文铺到滚动条下）；
//! - 软折钩子画在正文最后一列，被滚动条压住；
//! - 改边栏开关，正文起点与滚动条位置各自为政。
//!
//! 现在 `TerminalLayout::compute` 原子地算好六段的 `x + width`，所有渲染器只读
//! 它。**从零重算**，不做任何增量修改：上一帧的余数绝不带进下一帧，所以
//! 连续拖窗口 / 换字体 / 跨屏 DPI 都不会累积漂移。
//!
//! # 三条硬约束（`#[cfg(test)]` 里逐条钉住）
//!
//! 1. 正文左缘 = 装订线右缘：`body.min.x == segments[Fold].right()`；
//! 2. 正文尺寸是 cell 的**整数倍**：`body.width == cols*cell_w`、
//!    `body.height == rows*cell_h`。余数像素只许留在正文之外（`padding`），
//!    否则「画了 78 列却上报 78 列 + 半格」，最后一列的字会压到软折段上；
//! 3. 滚动条紧贴**正文之后最后一个预留段**（软折段）的右缘、与正文顶对齐，
//!    轨道高到面板内容底：`scrollbar.left == soft.right`、`scrollbar.top == body.top`、
//!    `scrollbar.height == content_h ≥ body.height`（差不到一格）。软折段固定一格、
//!    锚在滚动条左侧——这一步刻意保持改造前的像素位置，钩子不随余数左右跳。
//!
//! # `clip`：区域重叠的最后一道闸
//!
//! resize 的中间态里，本帧几何（新尺寸）与内核快照（旧尺寸）不是同一次产物：
//! 快照可能多出若干行 / 若干列。`body` 保证几何自身自洽，`clip` 保证**任何**
//! 绘制都出不了本帧正文：它是 `body ∩ 面板内容区`，正常尺寸下逐像素等于
//! `body`，只有在面板窄到不足一格时才小于 `body`（那时宁可少画，也不许压到
//! 相邻控件上）。
//!
//! # 与设计稿的差异
//!
//! 设计稿的段清单是 6 段，但实际边栏有 4 列（时间戳 / 行号 / 折叠 / 符号）加
//! 左右留白。符号列（提示符 `›` / 硬折 `~`）排在折叠列之后、正文之前，这里把
//! 它和右边距一起并入「折叠」段（`Fold` 段的宽度 = 折叠列 + 符号列 + 右边距），
//! 于是六段仍连续无缝，而 `fold_center` / `sym_center` 单独暴露给边栏绘制。

use crate::ui::*;
use term_app::margin::MarginState;
use term_core::config::{MAX_COLS, MAX_ROWS};

/// 左边距（单元格）。`Margin Blank` 关掉时归零。
pub(super) const PAD_L: f32 = 0.5;
/// 右边距：边栏与正文之间的呼吸位。
pub(super) const PAD_R: f32 = 1.0;
/// `[HH:MM:SS]` 正好 10 个字符。
pub(super) const STAMP_COLS: f32 = 10.0;
/// 列与列之间的固定间隔。
pub(super) const GAP: f32 = 1.0;
/// 正文裁剪右界在 `body` 之外放宽的量（格）。等宽字体的字形墨迹可以比
/// advance 略宽，裁剪框严格压格线会削掉满行最后一列的右半笔（`B` → `E`）。
/// 实测约 0.2 格；取 0.35 留余量，且仍远小于正文与软折段之间的 1 格气口。
pub(super) const GLYPH_SLACK: f32 = 0.35;
/// 行号与符号之间的间隔（比 `GAP` 宽一档，见 margin.rs 原注释）。
pub(super) const SYMBOL_GAP: f32 = 2.0;
/// 符号列（`›` / `~`）占一格。
pub(super) const SYMBOL_COLS: f32 = 1.0;
/// 折叠标记列（`▸`）占一格。
pub(super) const FOLD_COLS: f32 = 1.0;
/// 行号列最窄 3 格：否则每进一位整列会跳。
pub(super) const MIN_NUMBER_COLS: usize = 3;
/// 行号列最宽 6 格（99 万行以后截断，不再把正文挤没）。
pub(super) const MAX_NUMBER_COLS: usize = 6;

/// 滚动条 / 轨道宽（兼容终端 GIF 观测约 15pt）。滚动条段、边栏药丸让位复用同一个值。
pub(super) const SB_W: f32 = 15.0;

/// 滑块右缘相对 `rect.max.x` 的外扩量：CentralPanel 右 margin 8px 减去原版
/// 滑块到窗口边线的 2px 间隙（原版图实测「还空 2 个」）= +6。滑块贴边但留 2px。
pub(super) const PANEL_MARGIN_INSET: f32 = 6.0;

/// 行号列宽度（格数）。沿用「3 格起、6 格封顶」的旧口径。
pub(super) fn number_cols(last_line: i64) -> usize {
    let n = last_line.max(0) as u64 + 1;
    n.to_string().len().clamp(MIN_NUMBER_COLS, MAX_NUMBER_COLS)
}

/// 行尾折返箭头（↵）的像素几何。
///
/// 它画在软折段里，而那段只有 `cell_w` 宽。横向一律按 `cell_w` 算：早先按
/// `cell_h` 定横宽，在等宽字体（`cell_h > cell_w`）下箭头右半边会伸进紧邻的
/// 滚动条，被滑块压掉。纵向仍按 `cell_h`，箭头才不会被压扁。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WrapArrowGeom {
    /// 竖笔 x。
    pub x: f32,
    /// 横笔长度（向左收）。
    pub w: f32,
    pub top: f32,
    pub bot: f32,
}

pub(super) fn wrap_arrow_geom(soft_wrap_x: f32, cell: Vec2, y: f32) -> WrapArrowGeom {
    let w = (cell.x * 0.18).max(1.0);
    // 落在软折段的右半边（行尾），但整段仍留一圈气口给滚动条。
    let x = soft_wrap_x + (cell.x - w).max(0.0) * 0.72;
    let cy = y + cell.y * 0.5;
    let half = cell.y * 0.28;
    WrapArrowGeom { x, w, top: cy - half, bot: cy + half }
}

/// 六段的身份。数组顺序就是从左到右的物理顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SegmentKind {
    Timestamp,
    LineNumber,
    Fold,
    Body,
    SoftWrap,
    Scrollbar,
}

/// 一段：起点 + 宽度，单位是面板像素（含 `GRID_PAD`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Segment {
    pub kind: SegmentKind,
    pub x: f32,
    pub width: f32,
}

impl Segment {
    pub(super) fn right(&self) -> f32 {
        self.x + self.width
    }
}

/// 边栏内部几何（相对 `rect.min.x`，**已含** `GRID_PAD`）。
///
/// `content_width` 不含 `GRID_PAD`：它是边栏自身占多宽，`MarginMetrics.width` 读它，
/// 原有的「宽度 = 单元格数」单测口径保持不变。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MarginGeom {
    pub content_width: f32,
    pub stamp_x: f32,
    pub num_right: f32,
    pub fold_center: f32,
    pub fold_on: bool,
    pub sym_center: f32,
}

/// 唯一一处计算边栏各列的 x。`margin.rs` 只读结果，不再自己算。
pub(super) fn margin_geometry(m: &MarginState, cell_w: f32, last_line: i64) -> MarginGeom {
    let mut x = GRID_PAD;
    if m.blank {
        x += PAD_L * cell_w;
    }
    let stamp_x = x;
    if m.timestamp {
        x += (STAMP_COLS + GAP) * cell_w;
    }
    let digits = if m.number { number_cols(last_line) } else { 0 };
    let num_right = x + digits as f32 * cell_w;
    if m.number {
        x += digits as f32 * cell_w + SYMBOL_GAP * cell_w;
    }
    let fold_center = x + FOLD_COLS * cell_w * 0.5;
    if m.fold {
        x += (FOLD_COLS + GAP) * cell_w;
    }
    let sym_center = x + SYMBOL_COLS * cell_w * 0.5;
    if m.symbol {
        x += SYMBOL_COLS * cell_w;
    }
    if m.blank {
        x += PAD_R * cell_w;
    }
    MarginGeom {
        content_width: x - GRID_PAD,
        stamp_x,
        num_right,
        fold_center,
        fold_on: m.fold,
        sym_center,
    }
}

/// 布局的全部输入。**所有变化源都改写成这个值**（窗口尺寸 / 字体度量 / DPI
/// 都已折叠进 `rect` 与 `cell_*`），因此「从零重算」只需重新构造一次。
#[derive(Clone, Copy, Debug)]
pub(super) struct LayoutInput {
    /// 面板矩形（逻辑点）。字体 / DPI 变化后由调用方给新的 `cell_*`。
    pub rect: egui::Rect,
    pub cell_w: f32,
    pub cell_h: f32,
    pub margin: MarginState,
    /// 最后一行绝对行号（只影响行号列宽）。
    pub last_line: i64,
    /// hex 视图没有边栏 / 软折 / 滚动条，正文直接铺到 `rect.max.x - GRID_PAD`。
    pub bin: bool,
}

/// 一帧的终端布局：六段 + 边栏几何 + 格子尺寸 + 行列数 + 正文矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TerminalLayout {
    pub cell_w: f32,
    pub cell_h: f32,
    /// 正文列数（PTY 列数）。
    pub cols: usize,
    pub rows: usize,
    /// 面板内纵向内容顶（`rect.min.y + GRID_PAD`）。
    pub top: f32,
    /// 面板内容高（`rect.height() - GRID_PAD*2`）。滚动条轨道高度来源：
    /// 轨道跟**面板**等高（与改造前逐像素一致），正文跟**整数格**等高，
    /// 两者最多差不到一格（`padding.y`）。
    pub content_h: f32,
    /// 正文矩形（约束 1–2 的产物）：所有正文 / 标记 / 光标都以它为准。
    pub body: egui::Rect,
    /// 绘制裁剪区：`body ∩ 面板内容区`。正常尺寸下等于 `body`。
    pub clip: egui::Rect,
    /// 正文之外的余数像素（右 / 下），不塞字符。
    pub padding: Vec2,
    pub segments: [Segment; 6],
    pub margin: MarginGeom,
}

impl TerminalLayout {
    /// 唯一计算点：给定面板 rect + 格子尺寸 + 边栏开关 + 是否有历史，算出全部六段。
    ///
    /// 纯函数、从零重算、无缓存：同一份输入必然得到同一份布局（幂等性由
    /// `recompute_is_idempotent_*` 钉住）。
    pub(super) fn compute(input: LayoutInput) -> Self {
        let LayoutInput { rect, cell_w, cell_h, margin: m, last_line, bin } = input;
        // 1. 字体度量。低于 1px 的格子无法排版（调用方已按 4×8 兜底）。
        let cell_w = cell_w.max(1.0);
        let cell_h = cell_h.max(1.0);
        // 2. 装订线五列开关 → 边栏宽。
        let margin = margin_geometry(&m, cell_w, last_line);
        let gutter_right = rect.min.x + GRID_PAD + margin.content_width;
        let top = rect.min.y + GRID_PAD;

        // 3. 右侧两段的锚点。滚动条**常显**且贴窗口右缘（`PANEL_MARGIN_INSET`
        //    抵消 CentralPanel 的 frame margin）；软折段常驻一格，在正文之后。
        let sb_w = if bin { 0.0 } else { SB_W };
        let soft_w = if bin { 0.0 } else { cell_w };
        let sb_x = rect.max.x + PANEL_MARGIN_INSET - sb_w;
        // 4. 正文可用宽 / 高。bin 没有软折与滚动条，右界就是面板内容右缘——
        //    不能再借用 `sb_x`（它外扩了 INSET，会把正文顶出面板 6px）。
        //
        //    非 bin 时正文与软折段之间**固定留一格**（`GAP`）：软折钩子是
        //    一个符号，不是标点，紧贴最后一个字时看起来就像压住了它
        //    （窄窗下正文只有五列，`aaaaa]` 连成一串）。这一格从正文可用宽里
        //    扣，而不是把软折段右移——右移会撞上贴窗口右缘的滚动条。
        let soft_gap_w = if bin { 0.0 } else { GAP * cell_w };
        let right_limit = if bin {
            rect.max.x - GRID_PAD
        } else {
            sb_x - soft_w - soft_gap_w
        };
        let body_avail = (right_limit - gutter_right).max(0.0);
        let avail_h = (rect.height() - GRID_PAD * 2.0).max(0.0);
        // 5. 只收**装得下**的整数格。下限 1 是退化保护：面板窄于一格时仍要有
        //    一个合法网格，由 `clip` 负责不画出去。
        let cols = ((body_avail / cell_w).floor() as usize).clamp(1, MAX_COLS);
        let rows = ((avail_h / cell_h).floor() as usize).clamp(1, MAX_ROWS);
        // 6. 正文矩形 + 余数。约束 2：宽高必须是 cell 整数倍。
        let body = egui::Rect::from_min_size(
            egui::pos2(gutter_right, top),
            egui::vec2(cols as f32 * cell_w, rows as f32 * cell_h),
        );
        let padding = egui::vec2(
            (body_avail - body.width()).max(0.0),
            (avail_h - body.height()).max(0.0),
        );
        // 7. 裁剪区：正常等于 body；面板窄于 / 矮于一格（或窄到连边栏都放不下）
        //    时收紧到面板内，宁可这一帧一个字都不画，也不许压到相邻控件上。
        //
        //    右界在 `body` 之外再放宽 `GLYPH_SLACK` 格：等宽字体的字形墨迹可以
        //    比 advance 略宽（实测 7.8pt 的格子里 `B` 的墨迹多出约 1.5pt）。裁剪
        //    框若严格压在最后一格的格线上，满行最后一列的右半笔会被削掉，`B`
        //    看起来成了 `E`——用户读成「右侧符号把字压了」。放宽量封顶在
        //    「软折段左缘前 1pt」，所以它永远吃不到折返钩子的地盘。
        let soft_seg_w = soft_w;
        let soft_x = sb_x - soft_seg_w;
        let clip_min = egui::pos2(
            body.min.x.clamp(rect.min.x, rect.max.x),
            body.min.y.clamp(rect.min.y, rect.max.y),
        );
        let natural_right = body.max.x.min(right_limit).clamp(clip_min.x, rect.max.x);
        let glyph_slack = if bin {
            0.0
        } else {
            (cell_w * GLYPH_SLACK).min((soft_x - 1.0 - natural_right).max(0.0))
        };
        let clip_max = egui::pos2(
            (natural_right + glyph_slack).clamp(clip_min.x, rect.max.x),
            body.max.y.min(rect.max.y - GRID_PAD).clamp(clip_min.y, rect.max.y),
        );
        let clip = egui::Rect::from_min_max(clip_min, clip_max);

        // 8. 六段。前三段铺满「面板左缘 → 正文左缘」，正文之后依次是软折段与
        //    滚动条；`padding.x` 是最后的余数，落在软折段与滚动条之间。
        let seg0_x = rect.min.x + GRID_PAD;
        let seg0_w = ((if m.blank { PAD_L } else { 0.0 })
            + (if m.timestamp { STAMP_COLS + GAP } else { 0.0 }))
            * cell_w;
        let seg1_w = (if m.number {
            number_cols(last_line) as f32 + SYMBOL_GAP
        } else {
            0.0
        }) * cell_w;
        let body_seg = Segment { kind: SegmentKind::Body, x: body.min.x, width: body.width() };
        // 软折段锚在滚动条左侧一格，**紧贴滚动条**（约束 3 不变）；`soft_x`
        // 在 step 7 就已算好（裁剪右界的上限要用它）。正文与它之间至少一格
        // 气口的保证来自 `right_limit` 里扣掉的那一格。
        //
        // 这里**绝不**再把软折段往右顶到 `body.right()`：面板窄到连
        // 「正文一格 + 气口 + 软折一格」都放不下时，`body` 的几何右缘会
        // 越过 `sb_x - cell_w`，旧写法 `max(body.right())` 就把软折段推到
        // 滚动条底下，钩子被滑块压住——正是「右侧符号重叠」的另一种形态。
        // 此时可见文字已被 `clip` 截在软折段左侧，所以软折段保持在
        // `sb_x - cell_w` 既不会压字，也不会压滚动条。
        let segments = [
            Segment { kind: SegmentKind::Timestamp, x: seg0_x, width: seg0_w },
            Segment { kind: SegmentKind::LineNumber, x: seg0_x + seg0_w, width: seg1_w },
            Segment {
                kind: SegmentKind::Fold,
                x: seg0_x + seg0_w + seg1_w,
                width: (body.min.x - (seg0_x + seg0_w + seg1_w)).max(0.0),
            },
            body_seg,
            Segment { kind: SegmentKind::SoftWrap, x: soft_x, width: soft_seg_w },
            Segment { kind: SegmentKind::Scrollbar, x: sb_x, width: sb_w },
        ];

        Self {
            cell_w,
            cell_h,
            cols,
            rows,
            top,
            content_h: avail_h,
            body,
            clip,
            padding,
            segments,
            margin,
        }
    }

    /// 正文左上角（面板绝对坐标）。所有正文 / 标记 / 光标都以它为原点。
    pub(super) fn body_origin(&self) -> egui::Pos2 {
        self.body.min
    }

    /// 正文列数（`paint_rows` 用它夹住绘制范围，不许铺到软折段 / 滚动条）。
    pub(super) fn body_cols(&self) -> usize {
        self.cols
    }

    /// 软折段左缘：软折钩子 / 折返箭头画在这里，正好是正文右缘之后一格。
    pub(super) fn soft_wrap_x(&self) -> f32 {
        self.segments[4].x
    }

    /// 滚动条轨道矩形：贴窗口右缘、与正文顶对齐、高到面板内容底（约束 3）。
    pub(super) fn scrollbar_rect(&self) -> egui::Rect {
        let sb = self.segments[5];
        egui::Rect::from_min_size(
            egui::pos2(sb.x, self.body.min.y),
            egui::vec2(sb.width, self.content_h),
        )
    }

    /// 边栏内容宽（`MarginMetrics.width` 的唯一来源）。
    pub(super) fn margin_width(&self) -> f32 {
        self.margin.content_width
    }
}

// 布局单测单独一个文件：加「逐像素宽度扫描」后本文件逼近门禁 4j 的 500 代码行
// 上限。按仓库 `#[path]` 惯例（与 `margin_tests.rs` 同一处理）外挂。
#[cfg(test)]
#[path = "terminal_layout_tests.rs"]
mod tests;
