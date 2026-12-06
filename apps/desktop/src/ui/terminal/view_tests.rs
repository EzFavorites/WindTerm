//! `terminal/view.rs` 单测（拆出以守 500 行门禁）。

use super::*;

    fn row(text: &str) -> Vec<Cell> {
        let mut v: Vec<Cell> = text.chars().map(|ch| Cell { ch, ..Cell::default() }).collect();
        v.resize(80, Cell::default());
        v
    }

    /// 「段驱动」零像素变化的身份性前提。
    ///
    /// `paint_rows` 现在按段画，`y` 与缓存键都用**段序号**。它之所以与改造前
    /// 逐字节相同，靠的是一条外部事实：内核本来就在**同一个列宽**上硬折过行，
    /// 所以每条 `LineSlice` 的显示宽度 ≤ `image.cols`，按 `image.cols` 折出来
    /// 恰好 1 段、且覆盖整行。
    ///
    /// 这条测试就是那个前提的可证伪形式：哪天内核改成不在同宽折行（或投影给了
    /// 比网格更宽的行），它先红——而不是等到人眼在某张截图上看出「行距变了」
    /// 再去反推坐标系。
    #[test]
    fn every_grid_row_wraps_into_exactly_one_segment() {
        let cols = 12usize;
        // 三行覆盖三种真实形状：全空白（内核对每一行都补齐到 cols；这些空格是
        // 真实的格子，不许当尾随空白裁掉）、满格 ASCII、宽字符。
        let blank = vec![Cell::default(); cols];
        let mut full = blank.clone();
        // 恰好 12 个字符 = 满格。
        for (i, ch) in "hello world!".chars().enumerate() {
            full[i].ch = ch;
        }
        // 宽字符占**两**格（字形格 + 占位格）：字形数与显示列数不相等，
        // 「逐 cell 一项」的宽度表在这一行会多算一列。
        let mut cjk = blank.clone();
        cjk[0] = Cell { ch: '中', wide: true, ..Cell::default() };
        cjk[2] = Cell { ch: 'a', ..Cell::default() };
        let lines: Vec<term_core::grid::LineSlice> = [blank, full, cjk]
            .into_iter()
            .enumerate()
            .map(|(i, cells)| term_core::grid::LineSlice { row: i as i64, cells })
            .collect();
        let image = ScreenImage {
            cols,
            version: 0,
            range: 0..lines.len() as i64,
            lines,
            cursor: None,
            history: 0,
            base: 0,
        };

        // 与 `pane_body::paint_body` 完全相同的一条数据流。
        let widths: Vec<Vec<u8>> = image
            .lines
            .iter()
            .map(|l| term_app::wrap::glyph_widths(&l.cells))
            .collect();
        let segments = term_app::wrap::wrap_lines(&widths, image.cols);

        assert_eq!(
            segments.len(),
            image.lines.len(),
            "每条 LineSlice 必须恰好折出 1 段，否则 y 坐标与缓存键不再与改造前等价"
        );
        for (seg, line) in segments.iter().zip(&image.lines) {
            let want = term_app::wrap::VisualRow {
                line: seg.line,
                start_col: 0,
                width: line.cells.len(),
                soft_continued: false,
                hard_continued: false,
            };
            assert_eq!(*seg, want, "第 {} 行折出了不止一段或不是整行", line.row);
        }
    }

    #[test]
    fn blank_row_has_no_spans() {
        assert!(build_spans(&row("")).is_empty());
    }

    #[test]
    fn plain_text_merges_into_one_span() {
        let spans = build_spans(&row("hello"));
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "hello");
        assert_eq!(spans[0].col, 0);
    }

    #[test]
    fn a_space_breaks_the_span() {
        let spans = build_spans(&row("hello world"));
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "hello");
        assert_eq!(spans[1].col, 6);
        assert_eq!(spans[1].text, "world");
    }

    #[test]
    fn a_colour_change_breaks_the_span() {
        let mut cells = row("abcd");
        cells[2].fg = Colour::Indexed(1);
        let spans = build_spans(&cells);
        // 默认色 "ab" / 变色 "c" / 恢复默认 "d" → 3 段
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].text, "ab");
        assert_eq!(spans[1].text, "c");
        assert_eq!(spans[2].text, "d");
    }

    #[test]
    fn wide_glyph_is_its_own_span_and_skips_placeholder() {
        let mut cells = row("中 x");
        cells[0].wide = true;
        // cells[1] 是宽字符占位（空格），cells[2] = 'x'
        let spans = build_spans(&cells);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(spans[0].text, "中");
        assert_eq!(spans[1].text, "x");
        assert_eq!(spans[1].col, 2);
    }

    #[test]
    fn bg_runs_merge_consecutive_cells() {
        let mut cells = row("abcd");
        cells[1].bg = Colour::Indexed(2);
        cells[2].bg = Colour::Indexed(2);
        let runs = build_bg_runs(&cells);
        assert_eq!(runs.len(), 1, "连续同色应合成一个矩形");
        assert_eq!(runs[0], BgRun { col: 1, end_col: 3, bg: Colour::Indexed(2) });
    }

    #[test]
    fn bg_runs_split_on_colour_change() {
        let mut cells = row("ab");
        cells[0].bg = Colour::Indexed(1);
        cells[1].bg = Colour::Indexed(2);
        assert_eq!(build_bg_runs(&cells).len(), 2);
    }

    #[test]
    fn cache_hit_does_not_rebuild() {
        let mut cache = LineCache::default();
        let cells = row("hello world");
        let first = cache.line(0, 0, &cells).clone();
        let second = cache.line(0, 0, &cells).clone();
        assert_eq!(first.key, second.key);
        assert_eq!(first.spans, second.spans);
    }

    #[test]
    fn cache_invalidates_when_the_row_changes() {
        let mut cache = LineCache::default();
        let a = cache.line(0, 0, &row("hello")).clone();
        let b = cache.line(0, 0, &row("world")).clone();
        assert_ne!(a.key, b.key);
        assert_eq!(b.spans[0].text, "world");
    }

    #[test]
    fn typical_grid_needs_far_fewer_draw_calls_than_cells() {
        // 24 行 × 80 列，每行 "hello world " 重复：1920 个 cell。
        let mut cache = LineCache::default();
        let mut calls = 0usize;
        for r in 0..24 {
            let cells = row(&"hello world ".repeat(6));
            let line = cache.line(r as i64, 0, &cells);
            calls += line.spans.len() + line.bg_runs.len();
        }
        // 12 个单词/行 × 24 行 = 288 次文字调用，背景 0 次。
        assert_eq!(calls, 288);
        assert!(calls < 1920 / 4, "合批后调用数应显著低于逐 cell 绘制");
    }

    /// 探针（Fix 2 版本）：键是**内容行 + 段起点**。静止帧后滚动一档（视口上移
    /// 一行），重叠的 23 行内容行号不变 → 全命中；只有新滚进来的那一行是
    /// 全新键 → 恰 1 次 miss。这正是「改后滚动帧 miss ≈ 0（而非改前的 ≈ rows）」
    /// 的验收判据：整屏不再重排，只有真正新出现的行重建。
    #[test]
    fn probe_scroll_misses_are_only_the_newly_revealed_row() {
        let mut cache = LineCache::default();
        // 内容行 0..24 各一行内容（绝对行号 = 内容行号）。
        let mut screen: Vec<Vec<Cell>> = Vec::new();
        for r in 0..24 {
            screen.push(row(&format!("line {r} content here")));
        }
        // 帧 1（静止）：视口 [0,24)，屏幕位置 i 显示内容行 i。
        cache.begin_frame();
        for i in 0..24 {
            let _ = cache.line(i as i64, 0, &screen[i]);
        }
        let (_, base_misses) = cache.probe_stats();
        // 帧 2（上滚一行）：视口 [-1,23)，屏幕位置 i 显示内容行 i-1。
        // 重叠行 i>=1：内容行 i-1，内容 = screen[i-1]（与帧 1 同键同内容 → 命中）。
        cache.begin_frame();
        for i in 1..24 {
            let _ = cache.line(i as i64 - 1, 0, &screen[i - 1]);
        }
        // 新滚进来的行：内容行 -1，全新键（此前从未渲染过）。
        let _ = cache.line(-1, 0, &row("newer older line"));
        let (_, after_misses) = cache.probe_stats();
        let scroll_misses = after_misses - base_misses;
        // 改后：23 行重叠全命中，只有 1 行新进 → miss 恰为 1。
        assert_eq!(scroll_misses, 1, "滚动一帧只重建新滚进的那一行");
    }
    /// 不退化已有行为：**静止帧**（内容不变、行号不变）跨 `begin_frame` 不重排
    /// ——每一行都命中缓存，miss 恒 0。
    #[test]
    fn static_frame_does_not_rebuild() {
        let mut cache = LineCache::default();
        cache.begin_frame();
        for r in 0..24 {
            let _ = cache.line(r as i64, 0, &row(&format!("static {r}")));
        }
        let (_, base_misses) = cache.probe_stats();
        // 第二帧：完全相同的键与内容。
        cache.begin_frame();
        for r in 0..24 {
            let _ = cache.line(r as i64, 0, &row(&format!("static {r}")));
        }
        let (_, after_misses) = cache.probe_stats();
        assert_eq!(after_misses, base_misses, "静止帧不许重建任何一行");
    }

    /// 软折续段：同一逻辑行折成两段（start_col 0 / 40），两段各自缓存、
    /// 互不串键——第 2 段不能命中第 1 段的 spans。
    #[test]
    fn segments_with_distinct_start_col_are_cached_separately() {
        let mut cache = LineCache::default();
        cache.begin_frame();
        let line_cells = row(&"a".repeat(80));
        let first = cache.line(7, 0, &line_cells[0..40]).clone();
        let second = cache.line(7, 40, &line_cells[40..80]).clone();
        assert_eq!(first.spans[0].col, 0);
        assert_eq!(second.spans[0].col, 0, "段内列从 0 起");
        // 同键同段再读命中。
        let (before_hits, _) = cache.probe_stats();
        let _ = cache.line(7, 40, &line_cells[40..80]);
        let (after_hits, _) = cache.probe_stats();
        assert_eq!(after_hits, before_hits + 1, "同段同内容命中");
    }

    #[test]
    fn begin_frame_evicts_stale_rows_after_scroll() {
        let mut cache = LineCache::default();
        cache.begin_frame();
        for r in 0..3 {
            let _ = cache.line(r as i64, 0, &row(&format!("row {r}")));
        }
        // 下一帧：窗口滚走一行（行 0 不再可见）。begin_frame 后行 0 被淘汰。
        cache.begin_frame();
        for r in 1..4 {
            let _ = cache.line(r as i64, 0, &row(&format!("row {r}")));
        }
        // 再下一帧：行 0 在上一帧没被触摸，begin_frame 必须把它从缓存里淘汰。
        cache.begin_frame();
        let (before_hits, before_misses) = cache.probe_stats();
        let _ = cache.line(0, 0, &row("row 0"));
        let (_, after_misses) = cache.probe_stats();
        assert_eq!(after_misses, before_misses + 1, "滚走的行必须被淘汰、重读即 miss");
        let _ = before_hits;
    }

    #[test]
    fn clear_wipes_everything() {
        let mut cache = LineCache::default();
        cache.begin_frame();
        let _ = cache.line(3, 0, &row("hello"));
        cache.clear();
        cache.begin_frame();
        let (before_hits, before_misses) = cache.probe_stats();
        let _ = cache.line(3, 0, &row("hello"));
        let (_, after_misses) = cache.probe_stats();
        assert_eq!(after_misses, before_misses + 1, "clear 后同内容同键也重新构建");
        let _ = before_hits;
    }


    #[test]
    fn alternate_row_background_shades_odd_absolute_rows_only() {
        // 第 0 行保持原底色（每屏最上面那一行），从第 1 行起隔行着色。
        assert!(!shades_row(0), "顶端第一行不该变色");
        assert!(shades_row(1));
        assert!(!shades_row(2));
        assert!(shades_row(3));
        // 回看到历史起点之前时行号可能是负的：仍然只按奇偶分，不会因为符号翻掉
        // （`-1 % 2 == -1`，所以这里断言的是「非零即着色」，不是「等于 1」）。
        assert!(shades_row(-1));
        assert!(!shades_row(-2));
        // 相邻两行一个着色一个不着色——这正是「隔行」的定义，写死成常量就会红。
        for r in -4..4 {
            assert_ne!(shades_row(r), shades_row(r + 1), "第 {r} 行与下一行同色");
        }
    }

    #[test]
    fn the_alternate_row_tint_is_a_faint_alpha_of_the_foreground() {
        // 断言看的是 **premultiplied 的原始字节**：epaint 的混合是
        // `src.rgb + dst.rgb × (1 − a)`，所以真正加到画面上的是 rgb 这几个字节
        // （4% ≈ 10/255），不是 `to_srgba_unmultiplied` 换算回来的值——那个函数
        // 走的是线性空间，与绘制时的 sRGB 混合不是同一套口径。
        let tint = alternate_row_tint(Color32::WHITE);
        assert_eq!(tint.a(), 10, "4% 的 alpha ≈ 10/255");
        assert_eq!(
            (tint.r(), tint.g(), tint.b()),
            (10, 10, 10),
            "白前景叠出来的是「提亮 4%」"
        );
        // 浅底主题的前景是近黑：同一个 alpha、方向相反（压暗 4%）。这就是为什么
        // 用前景色而不是写死一个灰——写死的灰在另一种主题上是「一块色条」。
        let dark = alternate_row_tint(Color32::BLACK);
        assert_eq!(dark.a(), tint.a(), "浓度与主题无关");
        assert_eq!((dark.r(), dark.g(), dark.b()), (0, 0, 0), "纯黑只压 alpha");
        // premultiplied 的合法条件：每个通道都不超过 alpha。
        for c in [tint, dark] {
            assert!(c.r() <= c.a() && c.g() <= c.a() && c.b() <= c.a());
        }
    }

/// 当前行底色 / 边栏条带 / 光标块三者锚在**同一个视觉段**（原版黄金样板的策略）。
///
/// 边栏条带 / 品红行号 / 光标块：三处共用**光标**落入的那一段。
///
/// 原版第 6 行带 `~`（软折续段）是青色普通行，第 7 行才是品红行号 + 高亮 +
/// 光标块，全落在光标实际所在的那一段。两条错误口径都要避开：
/// - 按**绝对行**（`scroll_base + line.row`）：同一逻辑行的所有软折段共享一个
///   绝对行 → 整条逻辑行每段都点亮，续段也被染成品红；
/// - 按**内容行**（`line.row`）：回看 / 折叠后内容行与段序号脱钩 → 标记错位。
/// 只有 `caret_segment()` 给出的段序号满足「与光标同行 + 只亮一段」。
#[test]
fn caret_mark_anchors_to_the_visual_segment_the_cursor_is_in() {
    // 一条逻辑行折成 3 段（start_col 0/40/80）；光标列 55 落在第 1 段。
    let image = ScreenImage {
        cols: 100,
        version: 0,
        range: 0..1,
        lines: vec![term_core::grid::LineSlice { row: 0, cells: vec![Cell::default(); 100] }],
        cursor: Some((0, 55)),
        history: 0,
        base: 0,
    };
    let segments = term_app::wrap::SegmentTable {
        rows: vec![
            term_app::wrap::VisualRow { line: 0, start_col: 0, width: 40, soft_continued: false, hard_continued: false },
            term_app::wrap::VisualRow { line: 0, start_col: 40, width: 40, soft_continued: true, hard_continued: false },
            term_app::wrap::VisualRow { line: 0, start_col: 80, width: 20, soft_continued: true, hard_continued: false },
        ],
        cols: 40,
    };
    // 光标列 55 → 段 1；只有段 1 命中当前行标记，段 0/2（含软折续段）不亮。
    let seg = caret_segment(&image, &segments, 0, 55);
    assert_eq!(seg, Some(1));
    for i in 0..segments.rows.len() {
        assert_eq!(band_matches(seg, i), i == 1, "段 {i} 的当前行标记");
    }

    // 光标移到首段 / 末段：标记跟着落到那一段，不留在原段。
    assert_eq!(caret_segment(&image, &segments, 0, 5), Some(0));
    assert_eq!(caret_segment(&image, &segments, 0, 90), Some(2));

    // 关软折（段表恒等：1 行 1 段）时段序号 == 行下标，零像素变化。
    let flat = term_app::wrap::SegmentTable {
        rows: vec![term_app::wrap::VisualRow { line: 0, start_col: 0, width: 100, soft_continued: false, hard_continued: false }],
        cols: 100,
    };
    assert_eq!(caret_segment(&image, &flat, 0, 55), Some(0));
    assert!(band_matches(Some(0), 0));

    // 光标落在段表的 padding 之外 / 网格行查不到内容行：不画（None）。
    assert_eq!(caret_segment(&image, &segments, 0, 200), None);
    assert_eq!(caret_segment(&image, &segments, 7, 55), None);

    // None（回看 / 开关关）时一段都不画。
    assert!(!band_matches(None, 0));
    assert!(!band_matches(None, 1));
}

/// 焦点行是**独立指示器**：正文整行淡底跟鼠标点击行，边栏跟光标，两者分离。
///
/// 这是原版黄金样板图三的形状——不是错位。四条边界：分开、回落、回看照画、
/// 窗口外不硬造。
#[test]
fn the_focus_row_is_an_independent_indicator_from_the_caret() {
    // 两个内容行都填满可见字符（`pack` 会裁掉行尾空白，全空白行折不出段）。
    let full = || vec![Cell { ch: 'a', ..Cell::default() }; 100];
    let image = ScreenImage {
        cols: 100,
        version: 0,
        range: 0..2,
        lines: vec![
            term_core::grid::LineSlice { row: 0, cells: full() },
            term_core::grid::LineSlice { row: 1, cells: full() },
        ],
        cursor: Some((1, 5)),
        history: 0,
        base: 0,
    };
    let cfg = term_app::wrap::WrapConfig::char_default(true);

    // 光标在第 1 行第 5 列（段 3），点在 0 行第 55 列（段 1）：
    // 边栏锚与正文淡底锚各在各的段上，互不牵连。
    let (caret, band) = anchors(&image, true, (1, 5), 2, 100, cfg, Some((0, 55)));
    assert_eq!(caret, Some(3), "边栏 / 品红行号跟光标");
    assert_eq!(band, Some(1), "正文整行淡底跟鼠标点击行");
    assert_ne!(caret, band, "两个指示器分离是设计");

    // 还没点过：正文淡底回落到光标段 —— 与改造前逐像素相同。
    assert_eq!(anchors(&image, true, (1, 5), 2, 100, cfg, None), (Some(3), Some(3)));

    // 回看：边栏那把锚不画（光标不在这屏），焦点行照画 —— 独立指示器
    // 不看「贴底」这个只属于光标的判据。
    assert_eq!(anchors(&image, false, (1, 5), 2, 100, cfg, Some((0, 55))), (None, Some(1)));

    // 焦点行落在窗口之外（已滚出这一屏）：不硬造标记，回落光标段。
    assert_eq!(anchors(&image, true, (1, 5), 2, 100, cfg, Some((99, 0))), (Some(3), Some(3)));

    // 直接查段：`focus_segment` 只认「这一行 + 这一列」，同一逻辑行的
    // 其它软折段不命中。
    let segments = term_app::wrap::segments_for_wrap(&image, cfg);
    assert_eq!(focus_segment(&image, &segments, (0, 55)), Some(1));
    assert_eq!(focus_segment(&image, &segments, (0, 85)), Some(2));
    assert_eq!(focus_segment(&image, &segments, (1, 5)), Some(3));
    assert_eq!(focus_segment(&image, &segments, (42, 0)), None, "窗口外的行不给段");
}

/// 彩虹括号的覆盖表下推必须与「克隆整行再逐格改 fg」逐字节等价。
///
/// 旧实现在 `paint_rows` 里克隆整行 `Cell`、逐格 `find` 括号表改 fg，再交给
/// `LineCache`。新实现把覆盖表下推到 `build_spans_with_fg` / `hash_row_with_fg`，
/// 靠「列升序 + 单次归并」拿到同样的颜色，同时省掉每帧每行的整行分配。
///
/// 这条测试钉的是**等价性**而不是实现：以后若要再改写这段（比如换成前缀和），
/// 只要颜色落点与缓存键口径不变，它就该继续绿。
#[test]
fn fg_overrides_reproduce_the_cloned_patch_pixel_for_pixel() {
    let mut cells = row("fn main() { if (a) { 中 b } }");
    // 宽字符占两格：第二格是占位 cell，覆盖表若落在它上面也不能错位。
    cells[19] = Cell { ch: '中', wide: true, ..Cell::default() };

    // 段起点不在 0（软折续段）：覆盖表是**绝对列**，切片是**段内列**，
    // 两者差一个 `from`，正是最容易写错的地方。
    let from = 3usize;
    let slice = &cells[from..60];
    // 覆盖表：故意含 from 之前 / 段内普通列 / 宽字符列 / 段尾列，
    // 且不是每列都有覆盖（旧实现靠 `find` 未命中回落原色）。
    let overrides: Vec<(usize, Colour)> = vec![
        (1, Colour::Indexed(3)),          // 段起点之前：不生效
        (from + 2, Colour::Rgb(1, 2, 3)),
        (19, Colour::Indexed(9)),         // 宽字符首格
        (20, Colour::Rgb(4, 5, 6)),       // 宽字符占位格
        (59, Colour::Indexed(1)),         // 段最后一格
    ];

    // 旧路径的忠实复刻：整段克隆 → 逐格线性查覆盖表。
    let patched: Vec<Cell> = slice
        .iter()
        .enumerate()
        .map(|(j, c)| {
            let abs_col = from + j;
            match overrides.iter().find(|(col, _)| *col == abs_col) {
                Some((_, color)) => Cell { fg: *color, ..*c },
                None => *c,
            }
        })
        .collect();

    assert_eq!(
        build_spans_with_fg(slice, from, Some(&overrides)),
        build_spans(&patched),
        "span 合并结果（含段边界与颜色）必须与克隆法一致"
    );
    assert_eq!(
        hash_row_with_fg(slice, from, Some(&overrides)),
        hash_row(&patched),
        "缓存键必须与克隆法同口径，否则「哈希没变、颜色变了」"
    );
    // 关闭彩虹括号（空表 / None）时与改造前逐字节相同：走的是借用原切片的路径。
    assert_eq!(build_spans_with_fg(slice, from, None), build_spans(slice));
    assert_eq!(hash_row_with_fg(slice, from, None), hash_row(slice));
    assert_eq!(
        build_spans_with_fg(slice, from, Some(&[])),
        build_spans(slice),
        "空表不是「每格都覆盖」"
    );

    // 深度变化必须让缓存键变：同一行、同一段，仅覆盖色不同 → 不该命中旧帧。
    let mut cache = LineCache::default();
    cache.begin_frame();
    let _ = cache.line_with_fg(0, from, slice, from, Some(&overrides));
    cache.begin_frame();
    let recolored: Vec<(usize, Colour)> = overrides
        .iter()
        .map(|(col, _)| (*col, Colour::Rgb(9, 9, 9)))
        .collect();
    let (before_hits, _) = cache.probe_stats();
    let _ = cache.line_with_fg(0, from, slice, from, Some(&recolored));
    let (after_hits, _) = cache.probe_stats();
    assert_eq!(after_hits, before_hits, "换了颜色还命中缓存 = 陈旧帧");
    // 同色再来一次必须命中（覆盖表参与键，不是「有覆盖就必 miss」）。
    cache.begin_frame();
    let (hits, _) = cache.probe_stats();
    let _ = cache.line_with_fg(0, from, slice, from, Some(&recolored));
    let (hits2, _) = cache.probe_stats();
    assert_eq!(hits2, hits + 1, "同覆盖表同内容必须命中");
}
