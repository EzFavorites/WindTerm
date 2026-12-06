//! 逐行 span 合批与行级缓存。
//!
//! 改造前：80×24 网格每帧最多 1,920 次 `painter.text()` + 1,920 次背景绘制。
//! 改造后：一行里**连续、同样式、非空白**的 cell 合成一个 `Span`，一次
//! `painter.text()` 画完；连续相同背景的 cell 合成一个 `BgRun`，一次
//! `rect_filled()` 画完。典型行从 80 次调用降到 1–3 次。
//!
//! 行内容哈希作为脏区判据：未变化的行直接复用缓存的 spans / bg_runs，
//! 连字符串构建都省掉。宽字符单独成段，避免 CJK 与后续 ASCII 混排导致
//! 字距与逐 cell 绘制不一致。

use term_core::grid::{Attrs, Cell, Colour, ScreenImage};
use term_core::theme::Palette;

use egui::{pos2, Color32, FontId, Painter, Rect, Vec2};
use term_app::selection::Selections;

use crate::theme::to_color32;

/// 一段连续、同样式、非空白的字符。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// 段首列（0-based），绘制时换算成 x。
    pub col: usize,
    pub text: String,
    pub fg: Colour,
    pub bg: Colour,
    pub attrs: Attrs,
}

/// 一段连续的非默认背景。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgRun {
    pub col: usize,
    pub end_col: usize,
    pub bg: Colour,
}

fn attrs_hash(a: Attrs) -> u64 {
    const FLAGS: [u8; 8] = [
        Attrs::BOLD, Attrs::DIM, Attrs::ITALIC, Attrs::UNDERLINE,
        Attrs::BLINK, Attrs::INVERSE, Attrs::HIDDEN, Attrs::STRIKE,
    ];
    let mut v = 0u64;
    for (i, flag) in FLAGS.iter().enumerate() {
        if a.contains(*flag) {
            v |= 1 << i;
        }
    }
    v
}

fn is_blank(c: &Cell) -> bool {
    c.ch == ' ' || c.ch == '\0'
}

/// 把一行合并成文字段。宽字符占位 cell 被跳过。
pub fn build_spans(row: &[Cell]) -> Vec<Span> {
    build_spans_with_fg(row, 0, None)
}

/// 按列覆盖前景色（彩虹括号）合批。覆盖表按绝对列升序，单次归并扫完一行，
/// 不再每格线性查一遍整张括号表。
///
/// 以前的做法是把整行 `Cell` 克隆一份、逐格改 fg 再交给缓存：开着彩虹括号时
/// 每帧每行一次整行分配，且 `hash_row` 对克隆行再哈希一遍。这里把覆盖下推到
/// 未命中时的 span 构建，命中缓存时连覆盖表都不用看，零拷贝。
pub fn build_spans_with_fg(
    row: &[Cell],
    from_col: usize,
    fg_overrides: Option<&[(usize, Colour)]>,
) -> Vec<Span> {
    let mut out = Vec::new();
    let mut cur: Option<Span> = None;
    let mut skip_placeholder = false;
    let mut ov_at = 0usize;

    for (col, cell) in row.iter().enumerate() {
        if skip_placeholder {
            skip_placeholder = false;
            continue;
        }
        if is_blank(cell) {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            continue;
        }
        let fg = override_fg(cell.fg, from_col + col, fg_overrides, &mut ov_at);
        // 宽字符单独成段：CJK 字形的实际宽度由字体决定，不与 ASCII 合排。
        if cell.wide {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            out.push(Span {
                col,
                text: cell.ch.to_string(),
                fg,
                bg: cell.bg,
                attrs: cell.attrs,
            });
            skip_placeholder = true;
            continue;
        }
        let compatible = cur
            .as_ref()
            .map(|s| s.fg == fg && s.bg == cell.bg && s.attrs == cell.attrs)
            .unwrap_or(false);
        if compatible {
            cur.as_mut().unwrap().text.push(cell.ch);
        } else {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = Some(Span {
                col,
                text: cell.ch.to_string(),
                fg,
                bg: cell.bg,
                attrs: cell.attrs,
            });
        }
    }
    if let Some(s) = cur.take() {
        out.push(s);
    }
    out
}

/// `ov_at` 是调用方持有的归并游标：覆盖表按列升序，每列最多前进一次。
fn override_fg(
    original: Colour,
    abs_col: usize,
    overrides: Option<&[(usize, Colour)]>,
    ov_at: &mut usize,
) -> Colour {
    let Some(overrides) = overrides else {
        return original;
    };
    while *ov_at < overrides.len() && overrides[*ov_at].0 < abs_col {
        *ov_at += 1;
    }
    if *ov_at < overrides.len() && overrides[*ov_at].0 == abs_col {
        overrides[*ov_at].1
    } else {
        original
    }
}

/// 把一行里连续的非默认背景合并成矩形段。
pub fn build_bg_runs(row: &[Cell]) -> Vec<BgRun> {
    let mut out: Vec<BgRun> = Vec::new();
    for (col, cell) in row.iter().enumerate() {
        if cell.bg == Colour::Default {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if last.end_col == col && last.bg == cell.bg {
                last.end_col = col + 1;
                continue;
            }
        }
        out.push(BgRun {
            col,
            end_col: col + 1,
            bg: cell.bg,
        });
    }
    out
}

fn hash_row(cells: &[Cell]) -> u64 {
    hash_row_with_fg(cells, 0, None)
}

/// 与 [`hash_row`] 同口径，但把彩虹括号的前景色覆盖算进键里。
///
/// 开关切换 / 嵌套深度变化必须让缓存自然失效；这里的 fg 与
/// [`build_spans_with_fg`] 用的是同一个覆盖表，不会出现「哈希没变、颜色变了」
/// 的陈旧帧。
fn hash_row_with_fg(
    cells: &[Cell],
    from_col: usize,
    fg_overrides: Option<&[(usize, Colour)]>,
) -> u64 {
    // FNV-1a，足够做「这一行变没变」的判据，不用于安全场景。
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x100_0000_01b3);
    };
    let mut ov_at = 0usize;
    for (i, cell) in cells.iter().enumerate() {
        let fg = override_fg(cell.fg, from_col + i, fg_overrides, &mut ov_at);
        mix(cell.ch as u64);
        mix(attrs_hash(cell.attrs));
        mix(match fg {
            Colour::Default => 0,
            Colour::Indexed(i) => 1 + i as u64,
            Colour::Rgb(r, g, b) => 0x1000 | ((r as u64) << 16) | ((g as u64) << 8) | b as u64,
        });
        mix(match cell.bg {
            Colour::Default => 0,
            Colour::Indexed(i) => 1 + i as u64,
            Colour::Rgb(r, g, b) => 0x1000 | ((r as u64) << 16) | ((g as u64) << 8) | b as u64,
        });
        mix(cell.wide as u64);
    }
    h
}

#[derive(Clone, Debug)]
pub struct CachedLine {
    pub key: u64,
    pub spans: Vec<Span>,
    pub bg_runs: Vec<BgRun>,
}

/// 缓存键：**内容行**（`LineSlice.row`，绝对行）+ **段起点列**（`start_col`）。
///
/// 用内容行而不是「本帧段下标」是 Fix 2 的实质：滚动一档时 `image.lines` 整体
/// 平移一行，段下标全变了，但**内容行号不变**——按内容行号做键，滚动帧只新增
/// 滚进来的那几行，其余全命中（零重建）。`start_col` 区分软折续段：同一逻辑行
/// 折成多段时，第 2 段起必须有自己的缓存（否则会命中第 1 段的 spans，画错列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    row: i64,
    start_col: usize,
}

/// 每**内容段**的缓存。`line()` 命中时零分配。
///
/// 世代淘汰：每帧 `begin_frame` 把本帧已见的键标 `touched`，下一帧开始时淘汰
/// 上一帧没被触摸的键（resize / 清屏 / 滚动一档后的旧行）。哈希表键是内容行 +
/// 段起点，`clear()` 在 resize / 清屏时显式调用。
#[derive(Default)]
pub struct LineCache {
    entries: std::collections::HashMap<CacheKey, CachedLine>,
    /// 上一帧已见的键集合（本帧开始时淘汰后清空，再逐步填本帧）。
    touched: std::collections::HashSet<CacheKey>,
    /// 探针：命中（未重建 spans / bg_runs）次数。
    pub(crate) probe_hits: u64,
    /// 探针：未命中（重建了 spans / bg_runs）次数。
    pub(crate) probe_misses: u64,
}

impl LineCache {
    /// 帧首：淘汰上一帧没被触摸的条目。`begin_frame` 必须在每一帧
    /// `paint_rows` 之前调用（resize / 清屏 / 滚动后不再见的行会被清掉，
    /// 缓存不无限增长）。
    pub fn begin_frame(&mut self) {
        let touched = std::mem::take(&mut self.touched);
        self.entries.retain(|k, _| touched.contains(k));
    }

    pub fn line(&mut self, row: i64, start_col: usize, cells: &[Cell]) -> &CachedLine {
        self.line_with_fg(row, start_col, cells, 0, None)
    }

    /// 带彩虹括号前景覆盖的取行。覆盖表按绝对列升序；`from_col` 是 `cells`
    /// 在原行里的起始列。命中时同样零分配、零重建。
    pub fn line_with_fg(
        &mut self,
        row: i64,
        start_col: usize,
        cells: &[Cell],
        from_col: usize,
        fg_overrides: Option<&[(usize, Colour)]>,
    ) -> &CachedLine {
        let key = CacheKey { row, start_col };
        let content_key = hash_row_with_fg(cells, from_col, fg_overrides);
        self.touched.insert(key);
        let hit = self.entries.get(&key).map(|e| e.key) == Some(content_key);
        if !hit {
            self.probe_misses += 1;
            self.entries.insert(
                key,
                CachedLine {
                    key: content_key,
                    spans: build_spans_with_fg(cells, from_col, fg_overrides),
                    bg_runs: build_bg_runs(cells),
                },
            );
        } else {
            self.probe_hits += 1;
        }
        self.entries.get(&key).unwrap()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.touched.clear();
    }

    /// 探针读数：`(命中, 未命中)`，供运行时量化 baseline。
    pub fn probe_stats(&self) -> (u64, u64) {
        (self.probe_hits, self.probe_misses)
    }
}

/// 隔行底色叠的是**前景色**、浓度约 4%。
///
/// 为什么不是固定 RGB：换主题（尤其是浅底主题）时一块写死的深灰会变成突兀的
/// 色条；取当前调色板的前景色按 alpha 叠，浅底上自动变成淡灰、深底上是极淡的
/// 白，始终只是「同一块底色稍微亮/暗一点」。
const ALT_ROW_ALPHA: f32 = 0.04;

/// `Text ▸ Highlight Caret Line` 那层底色的浓度。
///
/// 比隔行底色（4%）稍浓一点，但仍然是**极淡**：它铺在整行文字底下，浓一点就
/// 会把 `ls` 的彩色输出洗掉一块。7% 是在深底与浅底两种主题上都能看见、又都
/// 不抢字的最低一档。
const CARET_LINE_ALPHA: f32 = 0.07;

/// 这一行要不要叠隔行底色。`abs_row` 是**内容绝对行号**（不是视口内第几行）。
///
/// 抽成纯函数是为了让「口径」能被单测钉住：奇数行着色、第 0 行不着色，且
/// 负数行（回看到历史起点之前）也不会翻符号。绘制处只负责把绝对行号算对。
pub fn shades_row(abs_row: i64) -> bool {
    abs_row % 2 != 0
}

/// 隔行底色本身：把当前前景色降到 [`ALT_ROW_ALPHA`] 的透明度。
///
/// # 为什么手算 premultiplied，而不是 `from_rgba_unmultiplied`
///
/// 那个构造函数在 egui 0.29 里按**线性空间**乘 alpha 再转回 sRGB，得到的字节
/// 是 `(10/255)^(1/2.2) × 255 ≈ 56`，而 epaint 的混合是 `src + dst × (1 − a)`
/// （premultiplied 语义），于是 4% 的意图画出来是 22% 的白——实测底色 28 → 81，
/// 条纹比正文还显眼。这里自己乘：4% 就是 4%。
///
/// # 为什么要用前景色而不是固定 RGB
///
/// 前置乘法对黑与白都成立：深底主题（前景近白）叠上去是「提亮 4%」，浅底主题
/// （前景近黑）叠上去是「压暗 4%」。写死一个灰，在另一种主题上就是一块突兀的
/// 色条——而主题是运行时可换的。
/// `Color32` 的调色板前景色本身不透明，所以 `to_array()` 给的就是直通道。
pub fn alternate_row_tint(fg: Color32) -> Color32 {
    faint_tint(fg, ALT_ROW_ALPHA)
}

/// [`Text ▸ Highlight Caret Line`](CARET_LINE_ALPHA) 的行底色。
///
/// 与隔行底色同一套前置乘法（理由见 [`alternate_row_tint`]），只是浓度不同：
/// 两种「铺一整行」的淡底必须走同一个算法，否则它们在同一屏上会一个偏亮一个
/// 偏暗，看着像两种材质。
pub fn caret_line_tint(fg: Color32) -> Color32 {
    faint_tint(fg, CARET_LINE_ALPHA)
}

/// 光标所在**视觉段**的序号——当前行三处标记共用的唯一锚点。
///
/// 原版黄金样板定下的策略：一条逻辑行软折成 n 段时，品红行号 / 整行高亮 /
/// 正文底色只落在光标**实际所在的那一段**，其余续段（`~`）保持青色、不参与
/// 当前行标记。因此这里走与 [`paint_cursor`] 完全相同的两步反查：
/// 网格行 → 内容行 → 段序号。
///
/// 不能用「逻辑行绝对行号」（`scroll_base + line.row`）代替：同一逻辑行的
/// 所有软折段共享同一个绝对行，会把整条逻辑行每段都点亮，与样板正相反。
pub(super) fn caret_segment(
    image: &ScreenImage,
    segments: &term_app::wrap::SegmentTable,
    cr: usize,
    cc: usize,
) -> Option<usize> {
    let line_idx = super::pane::screen_index_of_grid_row(image, cr)?;
    segments.cell_to_segment(line_idx, cc)
}

/// 整行淡底是否命中本段：唯一判据。`band_seg` 与 `seg_idx` 同为段表下标。
pub(super) fn band_matches(band_seg: Option<usize>, seg_idx: usize) -> bool {
    band_seg == Some(seg_idx)
}

/// 鼠标点击的**焦点行**落入的视觉段序号（独立指示器，不跟光标）。
///
/// 原版黄金样板里的两个指示器分工：边栏条带 / 品红行号 / 光标块跟**光标**，
/// 正文整行淡底跟**鼠标点击的那一行**。在回看区点一行时两者分离是设计
/// （样板图三），不是错位——所以这里刻意不读 `cursor`。
pub(super) fn focus_segment(
    image: &ScreenImage,
    segments: &term_app::wrap::SegmentTable,
    focus: (i64, usize),
) -> Option<usize> {
    let (row, col) = focus;
    let line_idx = super::pane::screen_index_of(image, row)?;
    segments.cell_to_segment(line_idx, col)
}

/// 一帧两把锚点：`(边栏/品红行号/光标块的段, 正文整行淡底的段)`。
///
/// 前者跟光标（贴底才有），后者优先跟鼠标点击的焦点行——焦点行是**独立**
/// 指示器，回看时也照画；还没点过时回落到光标段，于是默认画面与改造前
/// 逐像素相同。
pub(super) fn anchors(
    image: &ScreenImage,
    at_bottom: bool,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
    wrap_cfg: term_app::wrap::WrapConfig,
    focus: Option<(i64, usize)>,
) -> (Option<usize>, Option<usize>) {
    let segments = term_app::wrap::segments_for_wrap(image, wrap_cfg);
    let caret = at_bottom.then(|| {
        let (cr, cc) = cursor;
        let cr = cr.min(rows.saturating_sub(1));
        let cc = cc.min(cols.saturating_sub(1));
        caret_segment(image, &segments, cr, cc)
    }).flatten();
    let band = focus
        .and_then(|f| focus_segment(image, &segments, f))
        .or(caret);
    (caret, band)
}

/// 把前景色按 `alpha` 前置乘法压成一个半透明色（手算，理由见上）。
fn faint_tint(fg: Color32, alpha: f32) -> Color32 {
    let [r, g, b, _] = fg.to_array();
    let alpha = (alpha * 255.0).round() as u8;
    let premultiply = |c: u8| (u16::from(c) * u16::from(alpha) / 255) as u8;
    Color32::from_rgba_premultiplied(
        premultiply(r),
        premultiply(g),
        premultiply(b),
        alpha,
    )
}

/// 把事实窗口逐行画出来：cell 背景合批 → 选区底色 → 字形。
///
/// 2026-11-07 从 `pane.rs` 搬出来——那边加了 margin 边栏后贴着 450 行
/// 上限。**只搬不改**：绘制顺序、坐标、颜色一个字节都没动，五张整窗基线是判据。
///
/// 选区从「一份」变成「一批」。**活动那份满档、其余淡一档**——只改模型
/// 不改画法的话，「Activate Next Selection」点了就是没有效果。浓度口径由
/// `select::tint` 给，这里只负责按行把每一份的列区间画出来。
///
/// 三种东西共用同一条 `origin + col*cell_w` 换算，所以选区、查找高亮、正文
/// 永远不会互相错开半格。
///
/// `alt_row_bg` 是 `Text ▸ Alternate line background color` 的开关（`Prefs`
/// 的同名字段经窗口副本传进来）；它只多画一层极淡的行底色，不改变任何坐标。
///
/// `caret_row` 是 `Text ▸ Highlight Caret Line` 命中的**视口行号**
/// （`Some(i)` = 给第 i 行铺底色），判据在 `marks::caret_band_row`。它必须画在
/// 这里而不是 `marks_paint.rs`：这层底色要压在字形**之下**，而那个文件的所有
/// 标记都追加在 span 循环之后（压在字上）。两种东西的叠放次序不同，所以落点不同。
///
/// # 按**段**画，不按行画
///
/// `segments` 是调用方折好的段表（`pane_body::paint_body` 用
/// `wrap::glyph_widths` + `wrap::wrap_lines` 算出来）。一条 `LineSlice` 现在可以
/// 折成 n 段、每段占一行屏幕，所以循环变量是**段序号**而不是行下标，`y` 也按段
/// 序号算。
///
/// 今天（软换行还没接线）每条 `LineSlice` 只折出 1 段：内核本来就在**同一个
/// 列宽**上硬折过行，所以 `start_col == 0`、`width == cells.len()`、
/// `continued == false`，段序号恒等于行下标，本函数画出来的像素与改造前逐字节
/// 相同。这个身份性由 `every_grid_row_wraps_into_exactly_one_segment` 钉住——
/// 它不是注释里的一句好话，是「零像素变化」这个验收判据的可证伪前提。
///
/// 只留一条路径，不做 `if wrap { … } else { … }`：两条路径意味着两份画法要各自
/// 维护，而它们本该是同一份。
///
/// `segments` 为空是退化情形（`image.cols == 0`），那时一行都不画——不 panic、
/// 不越界。
#[allow(clippy::too_many_arguments)]
pub fn paint_rows(
    painter: &Painter,
    cache: &mut LineCache,
    image: &ScreenImage,
    origin: egui::Pos2,
    cell: Vec2,
    palette: &Palette,
    font: &FontId,
    selections: &Selections,
    selection_bg: Color32,
    alt_row_bg: bool,
    // 正文整行淡底命中的**视觉段序号**（焦点行所在段）；`None` = 不画。
    // 它与边栏那把锚是两回事：这里跟鼠标点击行，边栏跟光标。
    band_seg: Option<usize>,
    highlight_rows: &[i64],
    fold_rows: &[i64],
    word_cells: &[(i64, usize)],
    pair_cells: &[(i64, usize)],
    segments: &[term_app::wrap::VisualRow],
    // 彩虹括号的按行前景覆盖：`行号 → [(绝对列, 颜色)]`，列升序。
    // 空表 = 关闭，走原来的零拷贝路径。
    bracket_colors: &std::collections::HashMap<i64, Vec<(usize, Colour)>>,
    // 正文列数（六段布局 `TerminalLayout.body_cols`）：绘制夹在这里，不许铺到
    // 软折段 / 滚动条。与 `image.cols` 在稳态相等；resize 中间态里快照晚一帧，
    // 这一帧按**本帧目标**画，不按旧快照猜——否则整行底色 / 选区宽度与鼠标命中
    // 不是同一把尺子。
    body_cols: usize,
    // 正文行数（`TerminalLayout.rows`）：只画本帧装得下的行。resize 缩小窗口时
    // 快照仍是旧行数，多出来的段会画到面板下方——那是「区域重叠」的纵向来源。
    body_rows: usize,
) {

    let active = selections.active_index();
    let body_cols = body_cols.max(1);
    for (i, seg) in segments.iter().take(body_rows).enumerate() {
        // `seg.line` 是 `image.lines` 的下标。取不到就跳过：段表与图像本该是同
        // 一次投影的产物，但夹具 / resize 的中间态里没有这个保证，宁可少画一行
        // 也不许在这里 panic。
        let Some(line) = image.lines.get(seg.line) else {
            continue;
        };
        // 切段：`start_col` 是**显示列**，而 `cells` 恰好按显示列一格一项，所以
        // 直接按下标切，中间不需要任何换算表。右界要夹一次——`width` 是排版宽度
        // （含段末那格宽字符留出的空白），可能比 cell 个数大 1。左界跟着右界夹，
        // 这样两界永远有序，切片不会 panic。
        let len = line.cells.len();
        let to = (seg.start_col + seg.width).min(len).min(body_cols);
        let from = seg.start_col.min(to);
        // 彩虹括号：按行取一次覆盖表（列升序），下推到缓存的哈希 / span 构建。
        // 不再每格线性扫整张括号表，也不再克隆整行 Cell；关闭时传 None，与
        // 原来的零拷贝路径逐字节相同。
        let fg_overrides = bracket_colors.get(&line.row).map(Vec::as_slice);
        let cells: &[term_core::grid::Cell] = &line.cells[from..to];

        // y 按**段序号**算：一行折成 n 段就占 n 行屏幕。今天段序号 == 行下标。
        let y = origin.y + (i as f32) * cell.y;
        // 缓存键从「本帧段下标」改成「**内容行 + 段起点列**」（Fix 2）：滚动一档
        // `image.lines` 整体平移一行，段下标全变，但内容行号 `line.row` 不变——
        // 按内容行号做键，滚动帧只有滚进来的新行未命中，其余全命中零重建。
        // `seg.start_col` 区分软折续段（同一逻辑行折成多段时第 2 段起各有缓存，
        // 否则会命中第 1 段的 spans 画到错误 y 上）。`from` 已把右界夹过，切片
        // 永远有序；`hash_row` 含 fg，彩虹括号开关切换会自然失效。
        let cached = cache.line_with_fg(line.row, seg.start_col, cells, from, fg_overrides);


        // 隔行底色画在 cell 背景**之前**：程序自己设的 ANSI 背景必须压住它，
        // 否则 `ls` 的彩色块会被这层淡色洗掉一块。
        //
        // 行号用**绝对行**（`line.row`，贴底时就是 `range.start + 视口行号`），
        // 不是视口内第几行：回看时窗口整体平移，按视口号算会让底色在滚动中
        // 一帧一个样（整屏闪）。
        //
        // 也不能用循环下标 `i` 代替：折叠后行数不连续，`i` 是**屏幕位置**而不是
        // 内容位置，底色会按屏幕奇偶而不是内容奇偶取，收起一行之后整屏都会错位。
        //
        // 取奇数行（1/3/5…）：第 0 行是每屏最上面那一行，让它保持原底色——
        // 顶端第一行就变色看着像「整个终端换了背景」，从第二行起才像行间分隔。
        //
        // 宽度仍是**整行**（`image.cols`）而不是本段宽度：隔行底色是「这一行内容」
        // 的属性，不是「这一段」的属性；窄于网格时右侧会缺一块。
        if alt_row_bg && shades_row(line.row) {
            // 六段布局：底色夹在正文列内（body_cols），不铺到软折段 / 滚动条。
            let w = (body_cols.min(image.cols) as f32) * cell.x;
            painter.rect_filled(
                Rect::from_min_size(pos2(origin.x, y), Vec2::new(w, cell.y)),
                0.0,
                alternate_row_tint(to_color32(palette.default_fg)),
            );
        }

        super::highlights::paint_row_floor(
            painter, image, pos2(origin.x, y), y, cell,
            highlight_rows, fold_rows, word_cells, pair_cells, line.row,
            seg.start_col, seg.width,
        );

        // `span.col` / `run.col` 都是**段内**列，所以 x 从 `origin.x` 起算
        // （段起点就是 `origin.x`，不是 `origin.x + start_col * cell.x`）。
        for run in &cached.bg_runs {
            let bg = to_color32(term_core::theme::resolve(palette, run.bg, false));
            let x = origin.x + (run.col as f32) * cell.x;
            let w = ((run.end_col - run.col) as f32) * cell.x;
            painter.rect_filled(
                Rect::from_min_size(pos2(x, y), Vec2::new(w, cell.y)),
                0.0,
                bg,
            );
        }

        // `Text ▸ Highlight Caret Line`：光标行铺一层极淡底。
        //
        // 位置在 cell 背景**之后**、选区与字形**之前**：
        // - 在 cell 背景之后 —— 否则程序设的 ANSI 底色会把整行盖掉，用户看不到
        //   这层底色（`ls` 的彩色行正好是看代码时最需要「我在第几行」的地方）；
        // - 在字形之前 —— 底色永远不许盖住文字，这是「底色」与「标记」的分界；
        // - 在选区之前 —— 选中一段时选区那档更亮，选择本身要压过光标行提示。
        //
        // `band_seg` 是**焦点行**（鼠标点击行）落入的视觉段序号。它不跟光标：
        // 边栏条带 / 品红行号 / 光标块用光标段，这条淡底用点击段——回看区点
        // 一行时两者分离，正是原版样板图三的形状。软折时只亮点击的那一段，
        // 续段（青色 `~`）保持普通色；关软折时段表恒等，零像素变化。
        if band_matches(band_seg, i) {
            // 六段布局：光标行底色夹在正文列内（body_cols），不铺到软折段 / 滚动条。
            let w = (body_cols.min(image.cols) as f32) * cell.x;
            painter.rect_filled(
                Rect::from_min_size(pos2(origin.x, y), Vec2::new(w, cell.y)),
                0.0,
                caret_line_tint(to_color32(palette.default_fg)),
            );
        }
        for (idx, sel) in selections.items().iter().enumerate() {
            let Some((sel_from, sel_to)) = sel.columns_on(line.row) else {
                continue;
            };
            // 先夹到网格宽度（`sel_to` 可能是 `usize::MAX`），再夹到本段。
            let sel_from = sel_from.min(image.cols).max(seg.start_col);
            let sel_to = sel_to.min(image.cols).min(seg.start_col + seg.width);
            if sel_to > sel_from {
                let col = sel_from - seg.start_col;
                let x = origin.x + (col as f32) * cell.x;
                let w = ((sel_to - sel_from) as f32) * cell.x;
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), Vec2::new(w, cell.y)),
                    0.0,
                    super::select::tint(Some(idx) == active, selection_bg),
                );
            }
        }

        for span in &cached.spans {
            let fg = to_color32(term_core::theme::resolve(palette, span.fg, true));
            let x = origin.x + (span.col as f32) * cell.x;
            painter.text(
                pos2(x, y),
                egui::Align2::LEFT_TOP,
                span.text.clone(),
                font.clone(),
                fg,
            );
        }
    }
}

/// 画终端光标。回看（视口不在底部）或内核说不可见时整段跳过。
///
/// 从 `pane.rs` 搬过来：那边加了「打字隐光标」之后顶到 500 行上限。
/// **只搬不改**——形状映射、闪烁相位、坐标换算一个字节都没动；`draw_caret`
/// 仍是 `terminal.rs` 里那一份（设置页 Caret 的预览也用同一个函数）。
///
/// `hide_while_typing` = `Text ▸ Hide cursor when typing` 开着；真的藏不藏由
/// `tab.typing_pause_left()` 决定（最近 500ms 内有过输入就不画）。光标藏起来
/// 只影响这一笔绘制，不改变网格尺寸、滚动位置或选区。
pub fn paint_cursor(
    painter: &Painter,
    ctx: &egui::Context,
    tab: &crate::ui::Tab,
    origin: egui::Pos2,
    cell: Vec2,
    fg: Color32,
    hide_while_typing: bool,
    // 与正文同源的一帧折行配置；光标落点按同一张段表反查。
    wrap_cfg: term_app::wrap::WrapConfig,
) {
    let typing_pause = if hide_while_typing {
        tab.typing_pause_left()
    } else {
        None
    };
    if let Some(left) = typing_pause {
        // 500ms 之后光标要自己回来：egui 空闲时不重画，不在这里排一次重绘
        // 它就会一直不出现，直到下一次有事件——正是「光标丢了」的那种观感。
        ctx.request_repaint_after(left);
    }
    if !tab.viewport.is_bottom() || !tab.snapshot.cursor_visible || typing_pause.is_some() {
        return;
    }
    // 2026-11-19 只读查看（`Window ▸ Local Mode`）：不画光标。
    //
    // 光标说的是「下一个字符会插在这里」——只读态下没有任何字符会插进去，
    // 画一个闪烁的方块等于承诺一个做不到的动作。判据放在这里而不是复用
    // `hide_cursor_typing`：那是「刚打完字，先别闪」的临时静默，两者语义不同，
    // 混用会让设置页那个开关的解释变成两件事。
    if tab.local_mode {
        return;
    }
    // IME 预编辑期间不画光标：光标的意思是「下一个字符插在这里」，而此刻
    // 下一个字符是预编辑串的首字，它自己就在画。两者叠在一起会出现
    // 「方块压在拼音第一格上」，读起来像第一个字被选中了。
    if tab.ime.is_active() {
        return;
    }

    let snap = &tab.snapshot; let cr = snap.cursor.0.min(snap.rows.saturating_sub(1)); let cc = snap.cursor.1.min(snap.cols.saturating_sub(1));
    // `cursor.0` 是**网格行**（0 = 屏首），不是屏内下标：折叠后两者不再相等。
    // 查不到 = 光标那一行被折叠收起，此时**不画光标**是正确行为而非退化——那一行
    // 用户看不见，硬按 `cr` 画会把它浮在别的行上，等于指着另一行说「光标在这」。
    // 软折后光标列 cc 可能落在逻辑行的第 2+ 段：用 `caret_segment` 反查所在段，
    // y = 段序号、x = 段内列。当前行三处标记（边栏条带 / 品红行号 / 正文底色）
    // 都调这同一个函数取段序号，因此「标记与光标同行」是结构保证，不是对齐约定。
    let segments = term_app::wrap::segments_for_wrap(&tab.view, wrap_cfg);
    let Some(seg_idx) = caret_segment(&tab.view, &segments, cr, cc) else {
        return;
    };
    let seg = &segments.rows[seg_idx]; let local_col = cc - seg.start_col;
    let cell_rect = Rect::from_min_size(
        pos2(
            origin.x + (local_col as f32) * cell.x,
            origin.y + (seg_idx as f32) * cell.y,
        ),
        cell,
    );

    // 会话偏好 `caret_style`（0-7）现在真正生效——映射到
    // (形状, 是否闪烁)。此前这里硬编码成空心描边，八种样式名存实亡。
    //
    // **形状只认配置，不认远端的 `DECSCUSR`（`CSI Ps SP q`）**。这是产品决策，
    // 不是漏接线：WindTerm 原版把光标外观归到 `window.caretStyle` 会话属性，
    // 与 `backspace_sends` / `delete_sends` 同一类——「用户设的」优先于
    // 「远端要的」。远端确实设了形状的话，`term-screen` 的 `Snapshot`
    // 里有 `cursor_kind`，将来要加「跟随终端」档时从那里取，不必动内核。
    let (shape, blink) = term_core::config::caret_style_to_shape_blink(tab.config.caret_style);
    // 闪烁：用墙钟相位切方波；开启时持续请求重绘，否则光标会卡在某一帧。
    // 2026-11-19：周期改由 `SessionConfig.caret_period` 决定（此前硬编码 1 Hz）。
    // `caret_lit_at` 是纯函数，`period=0.5` 时与旧的 `time*2 % 1 < 0.5` 等价。
    let lit = if blink {
        ctx.request_repaint();
        term_core::config::caret_lit_at(ctx.input(|i| i.time), tab.config.caret_period)
    } else {
        true
    };
    if lit {
        super::draw_caret(
            painter,
            cell_rect,
            shape,
            fg,
            cell.x,
            cell.y,
            term_core::config::clamp_caret_width(tab.config.caret_width),
        );
    }
}

/// 画 IME 预编辑串（S1）。
///
/// 与 `paint_cursor` 同一套锚点换算：都从「网格行 → 段表 → 段内列」走一遍，
/// 因为软折之后「网格行 + 列」到「屏幕 x/y」不是一次乘法能算的。两份各算一次
/// 而不是抽公共函数，是因为光标要额外处理闪烁相位与形状，抽出来只会让两边
/// 都多一层参数。
///
/// **底下的 Grid 字符被直接盖掉**（S1 §4.2 的方案 a）：预编辑串出现的位置
/// 通常是命令行光标处，那里是空白；盖掉比「半透明叠字」实现少一半而视觉更干净。
///
/// 候选框定位用 `ViewportCommand::IMERect`（逻辑点，由后端换算 DPI）：
/// 坐标与预编辑串首字**同源**，不会出现「候选框贴在前一列」。
#[allow(clippy::too_many_arguments)]
pub fn paint_ime(
    painter: &Painter,
    ctx: &egui::Context,
    tab: &crate::ui::Tab,
    origin: egui::Pos2,
    cell: Vec2,
    font: &FontId,
    fg: Color32,
    bg: Color32,
    wrap_cfg: term_app::wrap::WrapConfig,
) {
    if !tab.ime.is_active() {
        return;
    }
    // 回看历史时不画：预编辑串属于「命令行输入行」，用户正在翻历史时它
    // 应当暂时消失而不是叠在某条旧输出上。滚回底部自然重现。
    if !tab.viewport.is_bottom() {
        return;
    }
    let snap = &tab.snapshot;
    let (anchor_row, anchor_col) = tab.ime.anchor();
    let cr = anchor_row.min(snap.rows.saturating_sub(1));
    let Some(line_idx) = super::pane::screen_index_of_grid_row(&tab.view, cr) else {
        return;
    };
    let segments = term_app::wrap::segments_for_wrap(&tab.view, wrap_cfg);
    let cc = anchor_col.min(snap.cols.saturating_sub(1));
    let Some(seg_idx) = segments.cell_to_segment(line_idx, cc) else {
        return;
    };
    let local_col = cc.saturating_sub(segments.rows[seg_idx].start_col);
    let start = egui::pos2(
        origin.x + (local_col as f32) * cell.x,
        origin.y + (seg_idx as f32) * cell.y,
    );

    // 候选框贴首字，宽高各一格。`IMEAllowed(true)` 与它同帧发：
    // 只发 rect 而不允许 IME 的话，部分后端不会移动已有的候选框。
    ctx.send_viewport_cmd(egui::ViewportCommand::IMERect(Rect::from_min_size(start, cell)));
    ctx.send_viewport_cmd(egui::ViewportCommand::IMEAllowed(true));

    let active = tab.ime.active_range();
    let mut x = start.x;
    for (idx, ch) in tab.ime.text().chars().enumerate() {
        // 宽字符占两列：与正文的宽字符排版同源（`term_core::width::is_wide`），
        // 否则「你」会画在一格宽里、后面的字整体左移半个字。
        let cols = if term_core::width::is_wide(ch) { 2.0 } else { 1.0 };
        let w = cols * cell.x;
        let crect = Rect::from_min_size(egui::pos2(x, start.y), Vec2::new(w, cell.y));
        // 盖掉底下的 Grid 字符（方案 a）。
        painter.rect_filled(crect, 0.0, bg);
        painter.text(
            egui::pos2(x, start.y),
            egui::Align2::LEFT_TOP,
            ch,
            font.clone(),
            fg,
        );
        // 转换段（正在选词的那几个字）画下划线；拼写中但未进入转换段的那部分
        // 不画——ecolor 没有「虚线笔画」，用不同颜色区分在深色主题下容易被
        // 当成正文。两者都不画也无妨：预编辑串本身就与 Grid 内容不同源。
        if active.as_ref().is_some_and(|r| r.contains(&idx)) {
            let bar = Rect::from_min_size(
                egui::pos2(x, start.y + cell.y - 1.5),
                Vec2::new(w, 1.5),
            );
            painter.rect_filled(bar, 0.0, fg);
        }
        x += w;
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
