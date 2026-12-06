//! 正文二选一：字符网格（`view::paint_rows`）还是 hex 转储（`bin::paint`）。
//!
//! # 为什么从 `pane.rs` 拆出来
//!
//! 从 `pane.rs` 拆出，理由与前两次同因（`pane_pointer.rs` 的行数上限、
//! `paste.rs` 的 ws-b1）——4j 的单文件 500 代码行上限。搬之前 `pane.rs` 是 492
//! 代码行，接下来三批工作（段驱动渲染 / reflow / 坐标系联动）都要往 `draw_tab`
//! 里加代码。这一段是「本帧画什么」的全部决策，切出来之后 `pane.rs` 只留一个
//! 分叉点的名字，本文件 73 代码行。
//!
//! # 为什么必须是自由函数
//!
//! `draw_tab` 手里握着借自 `self.tabs` 的 `&mut Tab`，再调 `self.xxx(...)` 就是
//! E0499（同时要 `&mut self` 与 `&mut self.tabs`）。所以这里只收**拆分好的借用**：
//! `&Tab`（调用点用 `&*tab` 重借）、`&Palette` / `&FontId`、以及一句 `&mut LineCache`。
//!
//! 那句 `&mut LineCache` 是**在调用点先算好**再传进来的，不是把 `TabSlot` 交给
//! 本文件自己取：`line_cache(&mut self.term_view, &mut self.term_view_shell, slot)`
//! 要借窗口的两个字段，让本文件自己取就等于给它 `&mut TerminalWindow`，整个拆分
//! 的目的（避开 E0499）当场作废。
//!
//! # `bin` 是参数
//!
//! 不在本文件里从 `tab.mode` 重算：`draw_tab` 是在视觉基线夹具**之前**算出这个值
//! 的，而夹具会把 `tab.mode` 换成 `fixture.mode`（静态画面）。重算就是换了一个
//! 判定时刻，搬移也就不再是「零行为变化」。

use super::bin;
use super::hex_params::HexParams;
use super::pane::screen_index_of_grid_row;
use super::pane_pointer::GridGeom;
use super::view::{self, LineCache};
use crate::ui::*;
use std::collections::HashMap;
use term_app::i18n::Lang;
use term_app::wrap;

/// 正文二选一：`bin` 为真时画 hex 转储，否则画字符网格。
///
/// `geom` 复用 `pane_pointer::GridGeom`：原点 + 格子大小 + 本屏行数三样总是一起
/// 算、一起用，再新造一个几乎一样的结构体只是多一处漂移点。
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_body(
    painter: &egui::Painter,
    cache: &mut LineCache,
    tab: &Tab,
    lang: Lang,
    palette: &Palette,
    font_id: &egui::FontId,
    rect: Rect,
    geom: GridGeom,
    // 本帧正文的裁剪区（`TerminalLayout.clip` = body ∩ 面板）。resize 中间态里
    // 快照可能比本帧网格多出几行 / 几列，画出去就是压到滚动条或下方面板上的
    // 「区域重叠」；这里把正文的每一笔都裁进本帧几何。
    clip: Rect,
    hex: HexParams,
    alt_row_bg: bool,
    // 本帧折行配置：窗口级 mode / column + 当前标签的软折开关，六消费者同源。
    wrap_cfg: term_app::wrap::WrapConfig,
    // 正文整行淡底命中的视觉段序号 = **焦点行**（鼠标点击的那一行，见
    // `view::focus_segment`）。它是独立指示器：边栏条带 / 品红行号跟光标，
    // 这里跟点击行，两者可以分离（原版样板图三）。由调用方算好传进来。
    band_seg: Option<usize>,
    bin: bool,
) {
    // 裁剪只作用于正文自身：边栏 / 软折钩子 / 滚动条各有自己的绘制调用，
    // 它们本来就不该被正文的裁剪区限制。
    //
    // hex 视图例外：它自带表头 / 表尾，高度由 `bin::view_rows` 单独算（不按
    // `body.height()`），裁到 body 会切掉最后两行字节。它只按面板裁剪。
    let clip = if bin { rect } else { clip };
    let painter = &painter.with_clip_rect(clip);
    let image = &tab.view;
    let start = geom.start;
    let cell = geom.cell;
    // 选区底色的浓度：调色板前景色按 alpha 叠。由本函数自己算，因为它是
    // `paint_rows` 的**唯一**输入——调用方再算一遍只能多一处可能漂移的常量。
    let selection_bg = to_color32(palette.default_fg).gamma_multiply(0.25);

    if bin {
        // hex 渲染器：只吃环、几何、调色板与字体（见 `bin.rs` 模块头）。
        bin::paint(
            painter,
            &tab.raw,
            rect,
            cell,
            hex,
            // 被窗宽夹过时表头要说出「你选的那一档是多少」，
            // 所以把标签上的原值也传进去。
            tab.hex.columns,
            // 斑马线跟着**这条会话的参数**走（`Tab.hex.zebra`，与上面四个
            // 排版数同一份值、同一个来源）。窗口上不再有第二份：那是一份
            // 「默认参数」的渲染期副本，读它等于让设置页的勾选框当场改掉
            // 所有已开标签——同一个设置页五个同类参数两套语义。
            // 分几段由 `hex.division` 决定，开关本身跟它一起从 `hex` 里取。
            hex.zebra,
            palette,
            font_id,
            lang,
        );
    } else {
        // `Text ▸ Highlight Caret Line` 的判据只算这一次：整屏行数、是否贴底、
        // 光标在第几行都在手上。命中时给 `paint_rows` 一个视口行号，它负责
        // 在**字形之下**铺那层底色（标记都画在字上，只有底色要在字下）。
        // 网格行（`0` = 屏首）先夹一次再换成屏内下标。夹的上界是**网格行数**
        // （`snapshot.rows`），不是本帧看得见的行数：折叠之后两者不再相等，
        // 按看得见的行数夹会把光标从 `rows-1` 拽到 `line_count-1`，光标行
        // 底色就画到了上面若干行去——行数越少错得越远。
        //
        // 夹取本身不能省：夹具 / resize 的中间态里 `cursor.0` 可能越界，
        // 那时应当钳到末行，而不是整条不画（与 `caret_band_row` 内部那句
        // `cursor_row.min(rows - 1)` 是同一个口径）。
        let caret_grid_row = tab.snapshot.cursor.0.min(tab.snapshot.rows.saturating_sub(1));
        // 光标所在的**内容行号**：三项高亮共用同一份坐标。软折后一条内容行
        // 占多段，paint_rows 按段循环时会用这个内容行号判断哪几段要铺光标底色。
        let caret_content = screen_index_of_grid_row(image, caret_grid_row)
            .and_then(|idx| image.lines.get(idx))
            .map(|line| line.row);
        // 整行淡底的锚是调用方算好的 `band_seg`（`view::anchors()` 的第二把锚）：
        // 有点击跟点击行、没点过才回落到光标段。软折时只有那一段被点亮，续段
        // 保持普通色；按「逻辑行 / 绝对行」判断会把整条逻辑行每段一起点亮。
        // `caret_line` 开关关掉时整块不画。
        let band_seg = if tab.marks.caret_line { band_seg } else { None };
        let caret_col = tab.snapshot.cursor.1;
        let at = caret_content.map(|row| term_app::selection::Pos::new(row, caret_col));
        let mut word_cells: Vec<(i64, usize)> = Vec::new();
        if tab.marks.caret_word {
            if let Some(sel) = at.and_then(|p| term_app::selection::word_at(image, p)) {
                let (start, end) = sel.normalized();
                for col in start.col..end.col {
                    word_cells.push((start.row, col));
                }
            }
        }
        let mut pair_cells: Vec<(i64, usize)> = Vec::new();
        if tab.marks.current_pair {
            if let Some(at) = at {
                let pairs = term_app::selection::Pairs::parse(&tab.config.bracket_pairs);
                for pos in [
                    term_app::selection::pair_start_with(image, at, &pairs),
                    term_app::selection::pair_end_with(image, at, &pairs),
                ]
                .into_iter()
                .flatten()
                {
                    pair_cells.push((pos.row, pos.col));
                }
            }
        }
        let mut fold_rows: Vec<i64> = Vec::new();
        if tab.marks.current_fold {
            if let Some(row) = caret_content {
                for block in &tab.snapshot.blocks {
                    let start = block.command_start;
                    let end = block.end.unwrap_or(start).max(start);
                    if (start..=end).contains(&row) {
                        fold_rows.push(start);
                        break;
                    }
                }
            }
        }
        // 字形缓存按槽位分两份（`term_view` / `term_view_shell`）：
        // `LineCache` 的键是「行号 + 内容 hash」，两块区域交替写同一下标会
        // **每帧互相失效**——画得没错，但缓存等于白养。取哪一份由调用点
        // （`tab_slot::line_cache`）算好传进来，见本文件模块头。
        //
        // ws-wrap：段表在这里算，因为「一条 `LineSlice` 折成几段」是**本帧画
        // 什么**的一部分，不是像素细节——`view::paint_rows` 只负责按段落笔。
        //
        // 列宽用 `image.cols`（内核列宽），**不是** `rect` 或 PTY 尺寸算出来的
        // 那个 `cols`：后者是面板尺寸，resize 中间态里与快照不同步，两者混用会
        // 让折行宽度在拖动窗口时一帧一个值——而软换行的判据是「折点稳定」。
        //
        // 已知开销：每帧一次 `Vec<Vec<u8>>`（约 行数 × 列数 字节）+ 一份段表。
        // 本批不优化：下一批 reflow 会把「拼逻辑行 → 重折 → 缓存」一起重构，
        // 现在先做局部优化等于给马上要拆的代码加一层缓存。留在这里是为了让它
        // 是一个**写下来的**已知项，而不是一个没人知道的秘密。
        // 段表唯一入口：关 → 恒等映射（image.cols、不裁 padding，零像素变化）；
        // 开 → 同一份 mode / column 折行并裁行尾 padding。与 margin / 查找 /
        // 选区命中 / 预览 / 指针命中读同一张表，折点不可能各自漂移。
        let segments = wrap::segments_for_wrap(image, wrap_cfg);
        let segments = segments.rows.as_slice();
        // 彩虹括号：按嵌套深度算括号颜色。关时传空表（零开销、零像素变化）。
        // 深度用会话的 bracket_pairs（出厂 ()[]{}），与 Pair 导航同口径。
        //
        // 按行分桶：绘制循环是「一行 N 段」，过去传扁平的
        // `Vec<(行, 列, 色)>`，每格都要线性扫全表。`bracket_depths` 按阅读
        // 顺序返回，逐行 push 后每桶天然列升序——`view` 侧靠这个升序做单次
        // 归并，不再每格 `find`。
        let bracket_colors: HashMap<i64, Vec<(usize, term_core::grid::Colour)>> =
            if tab.marks.rainbow_brackets {
                let pairs = term_app::selection::Pairs::parse(&tab.config.bracket_pairs);
                let mut by_row: HashMap<i64, Vec<(usize, term_core::grid::Colour)>> =
                    HashMap::new();
                for (pos, depth) in term_app::selection::bracket_depths(image, &pairs) {
                    if depth == usize::MAX {
                        continue;
                    }
                    by_row
                        .entry(pos.row)
                        .or_default()
                        .push((pos.col, super::rainbow::depth_color(depth)));
                }
                by_row
            } else {
                HashMap::new()
            };
        view::paint_rows(
            painter,
            cache,
            image,
            start,
            cell,
            palette,
            font_id,
            &tab.selections,
            selection_bg,
            // `Text ▸ Alternate line background color`：窗口上那份副本，每行读一次。
            alt_row_bg,
            band_seg,
            &tab.trigger_highlight_rows,
            &fold_rows,
            &word_cells,
            &pair_cells,
            &segments,
            &bracket_colors,
            // 正文列数：绘制夹在这里，不许铺到软折段 / 滚动条。
            geom.cols,
            // 正文行数：只画本帧装得下的行（快照晚一帧也不许往面板外溢）。
            geom.rows,
        );

    }
}
