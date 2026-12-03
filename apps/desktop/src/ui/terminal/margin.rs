//! 终端左侧 margin 边栏：时间戳 / 行号 / 折叠标记 / 符号四列（2026-11-07，折叠列 2026-11-18）。
//!
//! 为什么单独一个模块：`pane.rs` 已经贴着 450 行上限，而边栏是**纯绘制**
//! ——它不读也不写任何状态，只把「哪几列开着」（`app::margin::MarginState`）、
//! 内核快照里的三张表（`row_times` / `wraps` / `blocks`）以及**折叠集合**
//! （`tab.folds`）铺成像素。
//!
//! 坐标口径只有一条：**绝对行号**。视口坐标（负数 = 回看）在进这一层前就换算完，
//! 因为三张表与折叠区间全是绝对的，混着用一定错一行。折叠头判定尤其如此：
//! `FoldRegion` 的两端是 `HistoryRow`，边栏若拿窗口下标去比，折叠一开整列记号
//! 就会跟着错位（正文由 `setup::folded_view` 跳过被折行，行号不再连续）。
//!
//! 列宽一律以「单元格」为单位，唯一的像素换算是 `cell_w`——字体变了列宽跟着变，
//! 不会出现「时间戳被行号压住」这种只有某个字号下才有的 bug。

use crate::ui::*;
use term_app::folds::Folds;
use term_app::margin::MarginState;
use term_core::coords::HistoryRow;
use term_core::grid::{GridSnapshot, ScreenImage};

/// 左边距（单元格）。`Margin Blank` 关掉时归零。
const PAD_L: f32 = 0.5;
/// 右边距：边栏与终端正文之间的呼吸位。
const PAD_R: f32 = 1.0;
/// `[HH:MM:SS]` 正好 10 个字符。
const STAMP_COLS: f32 = 10.0;
/// 列与列之间的固定间隔。
const GAP: f32 = 1.0;
/// 行号与符号之间的间隔。
///
/// 比 `GAP` 宽一档：参考截图里这一段是 2.5 格左右，行号紧贴符号会让人以为
/// `›` 是行号的一部分（3 位数以上的行号尤其明显）。
const SYMBOL_GAP: f32 = 2.0;
/// 符号列（`›` / `~`）占一格。
const SYMBOL_COLS: f32 = 1.0;
/// 折叠标记列（`▸`）占一格。与符号列同宽，开一列就是多一格。
const FOLD_COLS: f32 = 1.0;
/// 行号列**恒**预留的格数：位数不再参与宽度。
///
/// 原版口径（owner 在两张不同宽度的原版截图上实测）：同一窗口宽度下，输出行数
/// 从 99 跨到 1000，正文列数与正文起点**不许动**。过去这里按位数预留
/// `clamp(3, 6)` 格，于是跨过 999 时边栏多要一格，`cols` 与正文起点一起跳
/// 一格——同一行输出、同一个窗口，列数却变了。
///
/// 修法是把位数从宽度里**拿掉**：恒按 6 格预留，行号始终右对齐到同一格
/// （[`MarginMetrics::num_right`]）。代价是边栏固定多占一格，换「行数跨过千位
/// 不再整屏重排」。6 位覆盖 999 999 行以内，再长就让它自己截断，不再把正文挤没。
const NUMBER_RESERVE: usize = 6;

/// 折叠列鼠标修饰键 → 折叠命令（纯函数，可单测）。
/// - Ctrl/Cmd：全部块的开关（无折 → FoldAll，已有折 → UnfoldAll）。
/// - Alt（递归）/ Shift（同类型）：本仓块平坦无嵌套、无类型概念，上游语义没有
///   对应物——不假装支持，退回单块 ToggleAt。
pub(super) fn fold_cmd_for_modifiers(
    mods: egui::Modifiers,
    folds_empty: bool,
    abs: term_core::coords::HistoryRow,
) -> term_app::vocab::FoldCmd {
    use term_app::vocab::FoldCmd;
    if mods.ctrl || mods.command {
        if folds_empty { FoldCmd::FoldAll } else { FoldCmd::UnfoldAll }
    } else {
        FoldCmd::ToggleAt(abs)
    }
}

/// 一次算好、逐行复用：每帧只构造一次，行循环里不再做几何判断。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct MarginMetrics {
    /// 整个边栏占多宽（像素）。0 = 一列都没开，投影层连预留都不留。
    pub width: f32,
    stamp_x: f32,
    num_right: f32,
    fold_center: f32,
    fold_on: bool,
    sym_center: f32,
}

/// 行号列恒按 [`NUMBER_RESERVE`] 格预留，**与输出行数无关**。
///
/// 原版口径（owner 在两张不同宽度的原版截图上实测）：同一窗口宽度下，输出行数
/// 从 99 跨到 1000，正文起点**不许动**。这里曾返回 `digits.clamp(3, 6)`，于是跨过
/// 99 / 999 时预留少一位，`cols` 与正文起点一起跳一格——同一行输出、同一个窗口，
/// 列数却变了。行号始终右对齐到 [`MarginMetrics::num_right`]，像素只随
/// 「哪些列开着」变，不随输出行数变。
fn number_cols() -> usize {
    NUMBER_RESERVE
}

impl MarginMetrics {
    /// 边栏几何。`last_line` 是窗口里最后一个**绝对行号**；它**不再参与宽度**
    /// （行号列恒按 [`NUMBER_RESERVE`] 格预留，见 [`number_cols`]），跨 999
    /// 行时宽度不动，于是正文列数与正文起点都不动。参数留着是因为调用点
    /// （`pane.rs` 与本文件的测试）已经在传，函数体里没有任何分支读它。
    pub(in crate::ui) fn new(m: &MarginState, cell_w: f32, _last_line: i64) -> Self {
        if !m.any_column() {
            return Self {
                width: 0.0,
                stamp_x: 0.0,
                num_right: 0.0,
                fold_center: 0.0,
                fold_on: false,
                sym_center: 0.0,
            };
        }
        let mut x = if m.blank { PAD_L * cell_w } else { 0.0 };
        let stamp_x = x;
        if m.timestamp {
            x += (STAMP_COLS + GAP) * cell_w;
        }
        let digits = if m.number { number_cols() } else { 0 };
        let num_right = x + digits as f32 * cell_w;
        if m.number {
            x += digits as f32 * cell_w + SYMBOL_GAP * cell_w;
        }
        // 折叠列夹在行号与符号之间：它标的是「这一行是折叠头」，
        // 与行号同属「这一行是谁」的列，而符号列讲的是「这一行怎么来的」
        // （提示符 / 续行）。顺序换了会让两列语义混在一起看。
        let fold_center = x + FOLD_COLS * cell_w * 0.5;
        if m.fold {
            x += (FOLD_COLS + GAP) * cell_w;
        }
        let sym_center = x + SYMBOL_COLS * cell_w * 0.5;
        if m.symbol {
            x += SYMBOL_COLS * cell_w;
        }
        let pad = if m.blank { PAD_R } else { 0.0 };
        Self {
            width: x + pad * cell_w,
            stamp_x,
            num_right,
            fold_center,
            fold_on: m.fold,
            sym_center,
        }
    }

    /// 折叠列上的鼠标点击产出哪条折叠命令。空白 / 列没开 / 不在本列 → `None`。
    /// 命中判据与 [`paint`] 画 `▸` 的那一格同源，只认真正的折叠头。
    ///
    /// 修饰键（上游 WindTerm 语义）：
    /// - 无修饰 → `ToggleAt`：切换这一块。
    /// - Ctrl → 全部块的 Fold/Unfold 开关：当前无折则 `FoldAll`，否则 `UnfoldAll`。
    /// - Alt（递归）/ Shift（同类型）→ 本仓块平坦不嵌套、无类型概念，语义未定义，
    ///   先退回 `ToggleAt`，在 hover / 日志里说明，不假装支持。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui) fn fold_click_cmd(
        &self,
        cell_w: f32,
        area_min: egui::Pos2,
        geom_start: egui::Pos2,
        geom_cell: egui::Vec2,
        image: &ScreenImage,
        folds: &Folds,
        inputs: &[HistoryRow],
        click_at: Option<egui::Pos2>,
        mods: egui::Modifiers,
    ) -> Option<term_app::vocab::FoldCmd> {
        super::fold_hit::fold_click_at(
            self.fold_on, self.fold_center, cell_w, area_min, geom_start, geom_cell,
            image, folds, inputs, click_at, mods,
        )
    }
}

/// UTC epoch 秒 → `[HH:MM:SS]`。
///
/// 纯 UTC 函数，金样本按这个口径写的，保持不变。本地时区在 `paint` 里取一次
/// 偏移、先把 epoch 换算成本地再传进来（见 `ui/clock.rs`）；状态栏同样在
/// `clock_text` 里换。两处必须一起换，别只改边栏——那时会出现
/// 「状态栏 08:12 / 边栏 00:12」的矛盾。
fn stamp_text(epoch: u64) -> String {
    let s = epoch % 86_400;
    format!("[{:02}:{:02}:{:02}]", s / 3600, s % 3600 / 60, s % 60)
}

/// 在这一行的时间戳（没有就是空串，不画）。
fn stamp_at(snap: &GridSnapshot, abs: i64) -> Option<u64> {
    snap.row_times
        .binary_search_by_key(&abs, |(row, _)| *row)
        .ok()
        .map(|i| snap.row_times[i].1)
}

/// 边栏两列共用的一行身份：**绝对行号** + 该行的时间（还没输出就是 `None`）。
///
/// 行号与时间必须同源于这一个 `abs`：过去两列各自算一次，任何一列换了口径
/// （回看换算、折叠丢行、历史裁剪）都会让时间戳贴到相邻行上，而号码看起来
/// 仍然是对的——用户看到的正是「行号在、时间不对/没有」。这里只算一次，
/// 两列一起用，结构上不可能各说一套。
fn row_identity(
    image: &ScreenImage,
    snap: &GridSnapshot,
    line: &term_core::grid::LineSlice,
) -> (i64, Option<u64>) {
    let abs = image.history as i64 + line.row;
    (abs, stamp_at(snap, abs))
}

/// 这一行是不是 OSC 133 的提示符行（`A` 标记所在行）。
fn is_prompt(snap: &GridSnapshot, abs: i64) -> bool {
    snap.blocks
        .binary_search_by_key(&abs, |b| b.prompt_start)
        .is_ok()
}

/// 这一行是不是自动换行产生的续行。
fn is_wrapped(snap: &GridSnapshot, abs: i64) -> bool {
    term_core::grid::is_continued(&snap.wraps, abs)
}

/// 这一行是不是**逻辑行的续行**——边栏的行号 / 符号列都看这一根轴。
///
/// 两根轴在两态下都必须盖住，否则同一条长行在开关两侧会各画一套标记：
///
/// - **软折开**：段表把一条逻辑行折成多段，第 2+ 段由 [`VisualRow::soft_continued`]
///   标出（段表口径）。
/// - **软折关**：段表恒等，每条**物理**行恰好一段、`soft_continued` 恒 false；
///   此时一条内核硬折长行的每个折段都是独立段。改用内核续行表
///   （[`is_wrapped`]，`GridSnapshot.wraps`）判——表由内核在延迟 autowrap 落到
///   下一行时记，一条长行只有首行不在表里，续行全在。
///
/// 硬折续行在两态下语义一致：它没有真换行、不属于新逻辑行，行号画 `-`、
/// 符号列留空（owner 原版实拍口径）。
fn is_soft_cont(seg: &term_app::wrap::VisualRow, snap: &GridSnapshot, abs: i64) -> bool {
    seg.soft_continued || is_wrapped(snap, abs)
}

/// 这一行是不是某个折叠区间的**首行**（也就是折叠头，用户点开它的那一行）。
///
/// 判据只有一条：`Folds::regions()` 里存在 `start() == abs`。刻意**不**写成
/// `!folds.hides(abs)`——`hides` 说「这一行藏不藏」，而首行按约定永远不藏，
/// 于是屏幕上一大片没折的行都会满足它；反过来用也会把「首行」与「区间外的行」
/// 混成一类。
///
/// `abs` 是绝对历史行号（`image.history + line.row`，与 `paint` 的行循环同源），
/// 负数（理论上不该出现）直接当非折叠头处理，不构造 `HistoryRow`。
fn is_fold_head(folds: &Folds, abs: i64) -> bool {
    let Some(row) = HistoryRow::new(abs) else {
        return false;
    };
    folds
        .regions()
        .binary_search_by_key(&row, |region| region.start())
        .is_ok()
}

/// 画边栏。调用点在画正文**之前**：当前行的整行底色要压在 cell 背景下面。
///
/// `area` 是终端区整块矩形（当前行底色的右端），`start_y` 是第一行的顶边，
/// `current_row` 是光标所在绝对行（只在不回看时给 `Some`），`folds` 是活动标签的
/// 折叠集合（折叠列拿它判「这一行是不是折叠头」）。
#[allow(clippy::too_many_arguments)]
pub(in crate::ui) fn paint(
    painter: &egui::Painter,
    m: &MarginState,
    met: &MarginMetrics,
    area: Rect,
    start_y: f32,
    cell_h: f32,
    image: &ScreenImage,
    snap: &GridSnapshot,
    folds: &Folds,
    font: &egui::FontId,
    current_row: Option<i64>,
    // 与正文同源的一帧折行配置（mode / column / 软折开关）。
    wrap_cfg: term_app::wrap::WrapConfig,
) {
    if met.width <= 0.0 {
        return;
    }
    // 本地时区偏移每帧只取一次：行循环里逐行问 Local::now() 既白烧系统调用，
    // 也会让同一帧的几行落在夏令时切换的两侧。
    let tz_offset = crate::ui::clock::local_utc_offset_secs();
    // 与正文同一套段表口径：软折开时按同一份 mode / column 折，关时恒等。
    // 纯函数、同输入同输出，算两次无副作用（margin 与正文各算一份）。
    let segments = term_app::wrap::segments_for_wrap(image, wrap_cfg);
    let segments = &segments.rows;
    let pal = term_core::theme::MARGIN;
    let time_col = to_color32(Rgb::from_u32(pal.time));
    let number_col = to_color32(Rgb::from_u32(pal.number));
    let current_col = to_color32(Rgb::from_u32(pal.current));
    let prompt_col = to_color32(Rgb::from_u32(pal.prompt));
    let wrap_col = to_color32(Rgb::from_u32(pal.wrap));
    let band = to_color32(Rgb::from_u32(pal.current_bg));

    // 「这一行确实写过」的上界：row_times 里最大的绝对行号。内核按绝对行升序
    // 插入（见 `vt::insert_time`），表头会被 `cap_marks` 裁掉，但表尾始终是最后一
    // 次打点的行——拿它做上界，老行号码不会因为被裁出表而消失。行号与时间戳
    // 共用这一个判据：两列在同一刻出现，也在同一刻消失。
    let written_through = snap.row_times.last().map(|(row, _)| *row);

    // 按段循环而非按逻辑行：软折时一条逻辑行占多段，正文按段序号算 y，边栏
    // 必须同口径（否则行号 / 提示符 / 当前行条带与正文错行）。
    // 原版实拍口径（owner 多次裁定后定稿）：时间戳每行都画；真换行行号递增、
    // 行尾空白；逻辑行续行（软折续段与内核硬折续行，见 `is_soft_cont`）时间戳
    // 照常、行号画 `-`、符号列全空，`~` 不再画。
    // 本逻辑行后面还有段 = 未结束，行尾画青色折返箭头；末段即真换行结尾。
    // `┐`/`┘` 是可折叠标记，归 folds，这里不动。软折关时段表恒等，续行判据
    // 落到内核 `wraps` 表。
    for (seg_idx, seg) in segments.iter().enumerate() {
        let Some(line) = image.lines.get(seg.line) else {
            continue;
        };
        let i = seg_idx;
        // 行号取内核给的那一行（`line.row`），不再做「窗口起点 + 下标」的减法。
        //
        // 理由与 `view.rs` 隔行底色那一条相同：折叠把行收起来之后，事实窗口里的
        // 行号**不再连续**（`lines[i].row != range.start + i`），减法会指到相邻的
        // 另一行——边栏的行号 / 时间戳 / 提示符符号会整列错位。而 `line.row` 本来
        // 就是内核给的行号：**行连续时两者逐值相等**，所以这是零行为变化的改法
        // （空折叠那条路径一个像素都没动）。
        //
        // `image.history as i64 +` 刻意保持裸加：整段换成 `view_to_history` 会在
        // 溢出与负历史处与旧式不等价，那是行为修正，不在「零行为变化」这一刀里。
        // 两列共用这一次换算（见 `row_identity`）。
        let (abs, stamped) = row_identity(image, snap, line);
        let soft_cont = is_soft_cont(seg, snap, abs);
        // 两列共用的「已写到哪」判据：绝对行号在上界以内才算真有输出。
        // 未来 / 空行（上界之外）两列一起留空，行号不再超前显示。
        let written = written_through.is_some_and(|through| abs <= through);
        let y = start_y + i as f32 * cell_h;
        let is_current = current_row == Some(abs);
        // 当前行：整行铺一条淡底（含边栏），时间戳与行号换成强调色。
        // 视觉基线里这一条带子横跨整屏——它标的是「输入行」，不是选区。
        if is_current {
            painter.rect_filled(
                Rect::from_min_size(
                    egui::pos2(area.min.x, y),
                    Vec2::new(area.width(), cell_h),
                ),
                0.0,
                band,
            );
        }
        // 时间戳每一行都画（软折续段与所属逻辑行同源，同一个时间戳重复）；
        // 行号真换行递增，软折续段画 `-` 占位。两列仍共用 `written` 上界：
        // 事实窗口没写过的空行一起留空。关掉时间戳只砍那一列。
        if written {
            if m.timestamp {
                if let Some(epoch) = stamped {
                    painter.text(
                        egui::pos2(area.min.x + met.stamp_x, y),
                        Align2::LEFT_TOP,
                        // 显示本地时区：换算只发生在画之前，stamp_text 仍是纯 UTC 函数。
                        stamp_text(crate::ui::clock::utc_epoch_to_local(epoch, tz_offset)),
                        font.clone(),
                        if is_current { current_col } else { time_col },
                    );
                }
            }
            if m.number {
                painter.text(
                    egui::pos2(area.min.x + met.num_right, y),
                    Align2::RIGHT_TOP,
                    if soft_cont { "-".to_string() } else { format!("{}", abs + 1) },
                    font.clone(),
                    if is_current { current_col } else { number_col },
                );
            }
        }
        if m.fold && is_fold_head(folds, abs) {
            // `▸`：两条线段画的三角，不依赖字体有没有这个字形（与 `›` 同一做法）。
            // 它标的是「这一行是一段被折起来的输出的头」——被折掉的行根本不在
            // `image.lines` 里，所以这一列永远不会出现「一排记号」，只会出现在
            // 折叠头上，本身就是「这里收着一块」的提示。
            let cx = area.min.x + met.fold_center;
            let cy = y + cell_h * 0.5;
            let h = cell_h * 0.24;
            let w = cell_h * 0.18;
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(cx - w, cy - h),
                    egui::pos2(cx + w, cy),
                    egui::pos2(cx - w, cy + h),
                    egui::pos2(cx - w, cy - h),
                ],
                egui::Stroke::new((cell_h * 0.07).max(1.0), if is_current {
                    current_col
                } else {
                    number_col
                }),
            ));
        }
        if m.symbol {
            let cx = area.min.x + met.sym_center;
            let cy = y + cell_h * 0.5;
            // 行尾折返箭头（↵）：本逻辑行后面还有段 = 未结束（软折续段口径），
            // 画在行尾；末段 / 真换行行尾空白。青色 wrap 色、纯手绘线段，不依赖字形。
            if segments.get(i + 1).is_some_and(|next| next.line == seg.line) {
                let x = area.max.x - cell_h * 0.35;
                let (top, bot, w) = (cy - cell_h * 0.28, cy + cell_h * 0.28, cell_h * 0.18);
                let stroke = egui::Stroke::new((cell_h * 0.07).max(1.0), wrap_col);
                painter.add(egui::Shape::line(
                    vec![egui::pos2(x - w, top), egui::pos2(x, top), egui::pos2(x, bot)],
                    stroke,
                ));
                painter.add(egui::Shape::line(
                    vec![egui::pos2(x - w, bot), egui::pos2(x, bot), egui::pos2(x - w, bot - w)],
                    stroke,
                ));
            }
            // 逻辑行续行（软折续段 / 硬折续行，见 `is_soft_cont`）符号列留空；提示符 `›` 只画在真正的逻辑行上。
            if !soft_cont && is_prompt(snap, abs) {
                // `›`：两条线段，不依赖字体有没有这个字形（同会话树的做法）。
                let h = cell_h * 0.26;
                let w = cell_h * 0.20;
                painter.add(egui::Shape::line(
                    vec![
                        egui::pos2(cx - w * 0.5, cy - h),
                        egui::pos2(cx + w * 0.5, cy),
                        egui::pos2(cx - w * 0.5, cy + h),
                    ],
                    egui::Stroke::new((cell_h * 0.07).max(1.0), prompt_col),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_is_ten_cells_and_zero_padded() {
        assert_eq!(stamp_text(0), "[00:00:00]");
        assert_eq!(stamp_text(3723), "[01:02:03]");
        assert_eq!(stamp_text(86_399), "[23:59:59]");
        for t in [0u64, 1, 59, 3_600, 43_199, 86_399, 90_000] {
            assert_eq!(stamp_text(t).chars().count(), STAMP_COLS as usize);
        }
    }

    #[test]
    fn injected_local_offset_shifts_the_stamp_before_the_utc_format() {
        // 东八区：UTC 01:02:03 在边栏上应当是本地 09:02:03。纯函数注入偏移，
        // 不读机器时区；UTC 格式函数本身仍保持原样。
        let shifted = crate::ui::clock::utc_epoch_to_local(3_723, 8 * 3600);
        assert_eq!(stamp_text(shifted), "[09:02:03]");
        // 西五区：真实的墙钟 epoch 往前拨 5 小时（仍为正数，不碰 u64 回绕）。
        let shifted = crate::ui::clock::utc_epoch_to_local(1_605_293_880, -5 * 3600);
        assert_eq!(stamp_text(shifted), "[13:58:00]");
        // 零偏移：UTC 机器上一字不变。
        assert_eq!(stamp_text(crate::ui::clock::utc_epoch_to_local(3_723, 0)), "[01:02:03]");
    }

    #[test]
    fn kernel_stamps_reach_the_margin_as_text() {
        // 写时刻 → 快照带出 → 真画一帧：三跳一条断言钉住，任何一跳断了都红。
        let mut vt = term_core::vt::Terminal::new(20, 4, 100);
        vt.stamp_row(3_723);
        vt.process(b"first\r\n");
        vt.stamp_row(3_724);
        vt.process(b"second\r\n");
        let snap = vt.snapshot(1);
        assert_eq!(snap.row_times, vec![(0, 3_723), (1, 3_724)]);

        let image = snap.to_screen_image();
        let m = MarginState::default();
        let met = MarginMetrics::new(&m, 10.0, snap.rows as i64 - 1);
        let font = egui::FontId::proportional(14.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..Default::default()
        };
        let out = ctx_run_margin(&image, &snap, &m, &met, &font, raw.clone(), term_app::wrap::WrapConfig::char_default(false));
        // 从一帧里取某一列的文字（时间戳 / 行号）。
        let texts = |out: &egui::FullOutput, stamp: bool| -> Vec<String> {
            out.shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => {
                        let text = t.galley.text().to_string();
                        let hit = if stamp {
                            text.starts_with('[')
                        } else {
                            text.chars().all(|c| c.is_ascii_digit())
                        };
                        hit.then_some(text)
                    }
                    _ => None,
                })
                .collect()
        };
        let stamps = texts(&out, true);
        let nums = texts(&out, false);
        assert_eq!(stamps, vec!["[01:02:03]", "[01:02:04]"]);
        // 空行不再画行号：两列共用「这一行确实写过」判据，未来行两列都留空。
        assert_eq!(nums, vec!["1", "2"]);
        // 行号与时间戳同步出现 / 同步消失：同一帧里两列落在完全相同的行上。
        // 用图元的 y 坐标逐行对齐，任何一列单独多画或少画一行都会在这里红。
        let rows_of = |stamp: bool| -> Vec<f32> {
            out.shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => {
                        let text = t.galley.text().to_string();
                        let hit = if stamp {
                            text.starts_with('[')
                        } else {
                            text.chars().all(|c| c.is_ascii_digit())
                        };
                        hit.then_some(t.pos.y)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(rows_of(true), rows_of(false), "行号与时间戳必须逐行同步出现/消失");

        // 关掉时间戳只砍那一列：已输出行的行号照常画，未来行仍两列都空。
        let mut m_off = MarginState::default();
        m_off.timestamp = false;
        let met_off = MarginMetrics::new(&m_off, 10.0, snap.rows as i64 - 1);
        let out_off = ctx_run_margin(&image, &snap, &m_off, &met_off, &font, raw.clone(), term_app::wrap::WrapConfig::char_default(false));
        assert!(texts(&out_off, true).is_empty(), "时间戳关掉就一列都不画");
        assert_eq!(texts(&out_off, false), vec!["1", "2"], "已输出行的行号照常画，未来行仍留空");

        // 原版实拍定稿：软折续段时间戳照常、行号画 `-`、符号列全空（无 `~` /
        // 无连接线）；未结束行尾画青色折返箭头，真换行行尾空白。
        let mut v = term_core::vt::Terminal::new(80, 4, 100);
        v.stamp_row(3_723);
        v.process(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n");
        v.stamp_row(3_724);
        v.process(b"second\r\n");
        let s = v.snapshot(1);
        let img = s.to_screen_image();
        let out_s = ctx_run_margin(&img, &s, &m, &met, &font, raw, term_app::wrap::WrapConfig::char_default(true));
        let all: Vec<String> = out_s.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_string()), _ => None,
        }).collect();
        assert_eq!(all.iter().filter(|t| t.starts_with('[')).count(), 3, "软折续段时间戳照常画");
        assert_eq!(all.iter().filter(|t| t.chars().all(|c| c.is_ascii_digit())).count(), 2, "真换行行号递增");
        assert_eq!(all.iter().filter(|t| t.as_str() == "-").count(), 1, "软折续段行号画 `-`");
        assert!(!all.iter().any(|t| t == "~"), "不再画 `~`");
        let y0 = out_s.shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with('[') => Some(t.pos.y), _ => None,
        }).unwrap();
        let arrows = |y: f32| out_s.shapes.iter().filter(|c| matches!(&c.shape,
            egui::Shape::Path(p) if p.points.iter().any(|pt| pt.y >= y && pt.y < y + 20.0))).count();
        assert_eq!(arrows(y0), 2, "未结束行尾画折返箭头（两段折线）");
        assert_eq!(arrows(y0 + 20.0), 0, "末段/真换行行尾空白");
    }

    #[test]
    fn kernel_hard_wrap_continuations_get_dash_when_soft_wrap_is_off() {
        // owner 默认态（软折关）的一条长行：内核按 cols 硬折，每个折段都记进
        // `wraps` 续行表。边栏行号必须只在逻辑行首行显示数字、续行一律画 `-`，
        // 符号列不再画 `~`。回归的是「段表关软折时恒等、`soft_continued` 恒 false」
        // 导致续行冒出独立数字行号 + `~` 的错。
        let mut v = term_core::vt::Terminal::new(40, 20, 100);
        v.stamp_row(3_723);
        let mut line = b"echo ".to_vec();
        line.extend(std::iter::repeat_n(b'a', 500));
        line.push(b'\n');
        v.process(&line);
        let s = v.snapshot(1);
        let img = s.to_screen_image();
        // 内核侧前提：这条长行确实被硬折，续行表记录了每个折段。
        assert_eq!(s.wraps, (1..=12).collect::<Vec<i64>>(), "内核按 40 列硬折出 13 行");
        let m = MarginState::default();
        let met = MarginMetrics::new(&m, 10.0, s.rows as i64 - 1);
        let font = egui::FontId::proportional(14.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 600.0),
            )),
            ..Default::default()
        };
        let _warm = ctx_run_margin(&img, &s, &m, &met, &font, raw.clone(), term_app::wrap::WrapConfig::char_default(false));
        let out = ctx_run_margin(&img, &s, &m, &met, &font, raw, term_app::wrap::WrapConfig::char_default(false));
        let nums: Vec<&str> = out.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => {
                let text = t.galley.text();
                (text.chars().all(|c| c.is_ascii_digit()) && !text.is_empty()).then_some(text)
            }
            _ => None,
        }).collect();
        // 首行显示数字行号 `1`，12 个续行全画 `-`（无数字）。
        assert_eq!(nums, vec!["1"], "只有逻辑行首行显示数字行号");
        let dashes = out.shapes.iter().filter(|c| matches!(&c.shape,
            egui::Shape::Text(t) if t.galley.text() == "-")).count();
        assert_eq!(dashes, 12, "12 个硬折续行行号一律画 `-`");
        let tilde = out.shapes.iter().any(|c| matches!(&c.shape,
            egui::Shape::Text(t) if t.galley.text() == "~"));
        assert!(!tilde, "续行不再画 `~`");
    }

    /// 跑一帧真实 `paint`，把这一帧的图元交回断言（与 `marks_tests::drawn` 同型）。
    fn ctx_run_margin(
        image: &ScreenImage,
        snap: &GridSnapshot,
        m: &MarginState,
        met: &MarginMetrics,
        font: &egui::FontId,
        raw: egui::RawInput,
        wrap_cfg: term_app::wrap::WrapConfig,
    ) -> egui::FullOutput {
        let ctx = egui::Context::default();
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.available_rect_before_wrap();
                paint(
                    ui.painter(),
                    m,
                    met,
                    r,
                    r.min.y,
                    20.0,
                    image,
                    snap,
                    &Folds::new(),
                    font,
                    None,
                    wrap_cfg,
                );
            });
        })
    }

    #[test]
    fn number_column_width_is_stable_across_row_count() {
        // 原版口径（owner 在两张不同宽度的原版截图上实测）：同一窗口宽度下，输出行数
        // 从 99 跨到 1000、再到 999 999，边栏宽度与正文起点**不许动**。
        // 这一条就是把「列数随输出行数跳一格」钉死的地方。
        let cell = 10.0;
        let m = MarginState::default();
        let narrow = MarginMetrics::new(&m, cell, 8);
        assert_eq!(
            MarginMetrics::new(&m, cell, 99),
            narrow,
            "跨 99 行不得跳一格"
        );
        assert_eq!(MarginMetrics::new(&m, cell, 1_000), narrow, "跨 999 行不得跳一格");
        assert_eq!(MarginMetrics::new(&m, cell, 999_999), narrow, "六位行号不得再跳");
        // 行号右边界恒等于 6 格预留的末端：右对齐基准不随行数动。
        assert_eq!(narrow.num_right, narrow.stamp_x + 11.0 * cell + 6.0 * cell);
    }

    #[test]
    fn width_follows_enabled_columns() {
        let cell = 10.0;
        let mut m = MarginState::default();
        // 默认开时间戳：0.5 留白 + 10 时间戳 + 1 间隙 + 行号 6 + 符号前间隙 2
        // + 符号 1 + 右边距 1 = 21.5 格。
        assert_eq!(MarginMetrics::new(&m, cell, 20).width, 215.0);
        // 关掉时间戳省下 11 格：0.5 + 6 + 2 + 1 + 1 = 10.5 格。
        m.timestamp = false;
        assert_eq!(MarginMetrics::new(&m, cell, 20).width, 105.0);
        // 只留 Blank 时仍有 1.5 格贴边留白：这一列是可见效果，不是空转开关。
        m.number = false;
        m.symbol = false;
        assert_eq!(MarginMetrics::new(&m, cell, 20).width, 15.0);
        // 四列全关：宽度 0，正文从左边开始（不该留一条死白）。
        m.blank = false;
        assert_eq!(MarginMetrics::new(&m, cell, 20).width, 0.0);
    }

    #[test]
    fn blank_toggle_shaves_both_edges() {
        let cell = 10.0;
        let mut m = MarginState::default();
        let with = MarginMetrics::new(&m, cell, 20).width;
        m.blank = false;
        let without = MarginMetrics::new(&m, cell, 20).width;
        // 左边距 0.5 + 右边距 1.0 = 1.5 格
        assert_eq!(with - without, 15.0);
    }

    #[test]
    fn the_fold_column_widens_the_margin_by_exactly_one_cell_and_a_gap() {
        let cell_w = 8.0;
        let mut m = MarginState::default();
        // 默认四列里没有折叠列。
        assert!(!m.fold);
        let without = MarginMetrics::new(&m, cell_w, 120).width;
        m.fold = true;
        let with = MarginMetrics::new(&m, cell_w, 120).width;
        assert_eq!(with - without, (FOLD_COLS + GAP) * cell_w);
        // 折叠列开在行号与符号之间：行号右边界不因它而动。
        let off = MarginState::default();
        assert_eq!(
            MarginMetrics::new(&m, cell_w, 120).num_right,
            MarginMetrics::new(&off, cell_w, 120).num_right,
            "折叠列排在行号之后，不许把行号推走"
        );
    }

    #[test]
    fn fold_heads_are_matched_by_absolute_row_not_by_window_index() {
        let mut folds = Folds::new();
        let start = HistoryRow::new(104).expect("非负行号");
        let end = HistoryRow::new(109).expect("非负行号");
        folds
            .add(term_app::folds::FoldRegion::new(start, end).expect("合法区间"))
            .expect("空集合插入必成功");

        // 只有首行算折叠头（它就是用户点开的那一行）。
        assert!(is_fold_head(&folds, 104));
        // 区间内部与尾行都不是头：正文里它们已被藏掉，边栏不该冒记号。
        assert!(!is_fold_head(&folds, 105));
        assert!(!is_fold_head(&folds, 109));
        // 区间外一行都不算。
        assert!(!is_fold_head(&folds, 103));
        assert!(!is_fold_head(&folds, 110));
        // 负数历史行不构造 `HistoryRow`，直接当「不是头」。
        assert!(!is_fold_head(&folds, -1));
        // 空集合里没有任何头（空折叠 = 老路径，一个像素都不变）。
        assert!(!is_fold_head(&Folds::new(), 104));
    }

    #[test]
    fn lookup_tables_use_absolute_rows() {
        use term_core::grid::GridSnapshot;
        let mut snap = GridSnapshot::empty(10, 4);
        snap.history = 100;
        snap.row_times = vec![(100, 0), (101, 3_723)];
        snap.wraps = vec![101];
        assert_eq!(stamp_at(&snap, 100), Some(0));
        assert_eq!(stamp_at(&snap, 101), Some(3_723));
        assert_eq!(stamp_at(&snap, 102), None);
        assert!(is_wrapped(&snap, 101));
        assert!(!is_wrapped(&snap, 100));
        // 没有 OSC 133 集成时一个提示符都不该冒出来（不能猜）。
        assert!(!is_prompt(&snap, 100));
    }

    #[test]
    fn fold_click_modifiers_choose_the_right_command() {
        use term_app::vocab::FoldCmd;
        let abs = HistoryRow::new(10).unwrap();
        let none = egui::Modifiers::NONE;
        let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
        let alt = egui::Modifiers { alt: true, ..Default::default() };
        let shift = egui::Modifiers { shift: true, ..Default::default() };

        // 无修饰 / Alt / Shift：本仓均无对应语义，退回单块 ToggleAt。
        assert_eq!(fold_cmd_for_modifiers(none, false, abs), FoldCmd::ToggleAt(abs));
        assert_eq!(fold_cmd_for_modifiers(alt, false, abs), FoldCmd::ToggleAt(abs));
        assert_eq!(fold_cmd_for_modifiers(shift, false, abs), FoldCmd::ToggleAt(abs));
        // Ctrl：无折 → 全折，有折 → 全展开。
        assert_eq!(fold_cmd_for_modifiers(ctrl, true, abs), FoldCmd::FoldAll);
        assert_eq!(fold_cmd_for_modifiers(ctrl, false, abs), FoldCmd::UnfoldAll);
    }
}
