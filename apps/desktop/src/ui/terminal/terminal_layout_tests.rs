/// 行号列宽跟的是「最后一行**绝对行号**」的位数，不是回看深度的位数。
///
/// 未封顶时 `base == 0`，两个口径数值相同，这个错法完全看不出来；
/// scrollback 封顶之后 `base` 才推进，而 `history + rows` 会把行号算小。
/// 真实后果只有一格宽度：列按偏少的位数排，六位数的行号被挤掉一位。
/// 这条测试钉住「两种算法确实不同」，`pane.rs` 用哪个由代码审查保证。
#[test]
fn the_line_number_column_follows_the_scroll_base_not_the_history_depth() {
    // 封顶后的典型形态：历史停在上限（5 位），base 已经推进到 9 万。
    let history: i64 = 10_000;
    let base: i64 = 90_000;
    let rows: i64 = 40;
    let scroll_base = base + history;

    assert_eq!(number_cols(history + rows), 5, "只加 history：行号算成 5 位");
    assert_eq!(number_cols(scroll_base + rows), 6, "scroll_base：真行号是 6 位");
    assert!(
        number_cols(scroll_base + rows) > number_cols(history + rows),
        "封顶后按 history 排行号列会窄一格，长跑会话里六位数会被挤掉"
    );
}

use super::*;

const CELL_W: f32 = 8.0;
const CELL_H: f32 = 16.0;
const PAD: f32 = GRID_PAD;

fn rect_at(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
}

fn layout(rect: egui::Rect, cw: f32, ch: f32, m: MarginState) -> TerminalLayout {
    TerminalLayout::compute(LayoutInput {
        rect,
        cell_w: cw,
        cell_h: ch,
        margin: m,
        last_line: 100,
        bin: false,
    })
}

fn default_layout() -> TerminalLayout {
    layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default())
}

fn assert_three_invariants(l: &TerminalLayout, what: &str) {
    // 1) 正文左缘 = 装订线右缘。
    assert!(
        (l.body.min.x - l.segments[2].right()).abs() < 0.01,
        "{what}: body.left {:.3} != gutter.right {:.3}",
        l.body.min.x,
        l.segments[2].right()
    );
    // 2) 正文尺寸为 cell 整数倍。
    assert!(
        (l.body.width() - l.cols as f32 * l.cell_w).abs() < 0.01
            && (l.body.height() - l.rows as f32 * l.cell_h).abs() < 0.01,
        "{what}: body {:?} 不是 {}x{} 的整数倍",
        l.body,
        l.cols,
        l.rows
    );
    // 3) 滚动条贴软折段右缘、与正文顶对齐、轨道高到面板底。
    let sb = l.scrollbar_rect();
    assert!(
        (sb.min.x - l.segments[4].right()).abs() < 0.01,
        "{what}: 滚动条左缘 {:.3} != 软折段右缘 {:.3}",
        sb.min.x,
        l.segments[4].right()
    );
    assert!(
        (sb.min.y - l.body.min.y).abs() < 0.01,
        "{what}: 滚动条没和正文顶对齐"
    );
    assert!(
        (sb.height() - l.content_h).abs() < 0.01,
        "{what}: 轨道高 {:.3} != 面板内容高 {:.3}",
        sb.height(),
        l.content_h
    );
    assert!(
        sb.height() >= l.body.height() - 0.01 && sb.height() < l.body.height() + l.cell_h,
        "{what}: 轨道高与正文高的差超过一格"
    );
    // 余数绝不进正文：padding 小于一格。
    assert!(
        l.padding.x < l.cell_w + 0.01 && l.padding.y < l.cell_h + 0.01,
        "{what}: 余数 {:.3} 超过一格",
        l.padding.x
    );
    // 4) 软折钩子与正文之间恒有一格气口：钩子不是标点，贴住最后一个字
    //    时窄窗下会连成 `aaaaa]` 一串。这一格从正文可用宽里扣，不靠余数。
    assert!(
        l.segments[4].x - l.body.right() >= GAP * l.cell_w - 0.01,
        "{what}: 软折钩子离正文 {:.3} < 一格 {:.3}",
        l.segments[4].x - l.body.right(),
        GAP * l.cell_w
    );
}

#[test]
fn three_invariants_hold_across_window_sizes_fonts_and_margins() {
    // 只取「装得下边栏 + 至少一格」的面板：连边栏都放不下的退化尺寸由
    // `no_panel_size_can_clip_outside_itself` 负责（那里只要求不越界）。
    let rects = [
        rect_at(0.0, 0.0, 800.0, 420.0),
        rect_at(37.0, 53.0, 1534.0, 861.0),
        rect_at(-120.0, 10.0, 420.0, 180.0),
    ];
    let cells = [(8.0, 16.0), (7.3, 17.9), (12.0, 24.0)];
    let mut m = MarginState::default();
    for (i, (cw, ch)) in cells.iter().enumerate() {
        for r in rects {
            for combo in 0..32u32 {
                m.blank = combo & 1 != 0;
                m.number = combo & 2 != 0;
                m.fold = combo & 4 != 0;
                m.symbol = combo & 8 != 0;
                m.timestamp = combo & 16 != 0;
                let l = layout(r, *cw, *ch, m);
                assert_three_invariants(&l, &format!("rect#{r:?} cell#{i} m{combo}"));
            }
        }
    }
}

#[test]
fn no_width_paints_the_arrow_over_the_scrollbar_or_into_the_body() {
    // 逐像素扫宽度：正文最后一列 → 软折钩子 → 滚动条，三者谁都不许踩谁。
    // 判据只看**面板内可见的那一段**（区间求交为空）：极窄面板里六段可以
    // 几何上互相越过，但裁剪之后屏幕上不许有重叠像素。
    let mut m = MarginState::default();
    // 区间 [a,b) 与面板求交；空区间返回 None。
    let vis = |a: f32, b: f32, lo: f32, hi: f32| -> Option<(f32, f32)> {
        let x0 = a.max(lo);
        let x1 = b.min(hi);
        (x1 > x0).then_some((x0, x1))
    };
    let overlaps = |a: Option<(f32, f32)>, b: Option<(f32, f32)>| match (a, b) {
        (Some((a0, a1)), Some((b0, b1))) => a1 > b0 + 0.01 && b1 > a0 + 0.01,
        _ => false,
    };
    for cw in [8.0f32, 12.0] {
        for w in 1..=1600 {
            let rect = rect_at(0.0, 0.0, w as f32, 420.0);
            let l = layout(rect, cw, 16.0, m);
            let sb = l.segments[5];
            let soft = l.segments[4];
            let arrow = super::wrap_arrow_geom(
                l.soft_wrap_x(),
                egui::vec2(cw, 16.0),
                l.body.min.y,
            );
            let body_vis = vis(l.body.min.x, l.body.right(), rect.min.x, rect.max.x)
                .and_then(|(a, b)| vis(a, b, l.clip.min.x, l.clip.max.x));
            let soft_vis = vis(soft.x, soft.right(), rect.min.x, rect.max.x);
            let arrow_vis = vis(arrow.x, arrow.x + arrow.w, rect.min.x, rect.max.x);
            let sb_vis = vis(sb.x, sb.right(), rect.min.x, rect.max.x);
            assert!(
                arrow.x >= soft.x - 0.01,
                "w={w} cw={cw}: 钩子 x {:.2} 落到软折段左缘 {:.2} 之外",
                arrow.x,
                soft.x
            );
            assert!(
                !overlaps(body_vis, soft_vis),
                "w={w} cw={cw}: 可见文字踩进软折段"
            );
            assert!(
                !overlaps(arrow_vis, sb_vis),
                "w={w} cw={cw}: 钩子压到滚动条"
            );
            assert!(
                !overlaps(arrow_vis, body_vis),
                "w={w} cw={cw}: 钩子压到文字"
            );
            m.blank = w % 2 == 0;
            m.timestamp = w % 3 == 0;
        }
    }
}

#[test]
fn no_panel_size_can_clip_outside_itself() {
    // 极端尺寸（比边栏窄、比一格矮）：三条约束可以退化，但**裁剪区绝不许
    // 越出面板**——这是「区域重叠」的底线。
    let mut m = MarginState::default();
    for (w, h) in [(40.0, 30.0), (96.0, 60.0), (160.0, 90.0), (2.0, 2.0)] {
        for combo in 0..32u32 {
            m.blank = combo & 1 != 0;
            m.number = combo & 2 != 0;
            m.fold = combo & 4 != 0;
            m.symbol = combo & 8 != 0;
            m.timestamp = combo & 16 != 0;
            let r = rect_at(11.0, 23.0, w, h);
            let l = layout(r, CELL_W, CELL_H, m);
            assert!(l.clip.width() >= 0.0 && l.clip.height() >= 0.0, "裁剪区反了");
            assert!(
                l.clip.min.x >= r.min.x - 0.01
                    && l.clip.max.x <= r.max.x + 0.01
                    && l.clip.min.y >= r.min.y - 0.01
                    && l.clip.max.y <= r.max.y + 0.01,
                "{w}x{h} m{combo}: 裁剪区 {:?} 越出面板 {r:?}",
                l.clip
            );
        }
    }
}

#[test]
fn body_starts_after_the_gutter_at_the_panel_origin() {
    let l = layout(rect_at(37.0, 53.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
    assert!((l.body_origin().x - (37.0 + PAD + l.margin_width())).abs() < 0.01);
    assert!((l.body_origin().y - (53.0 + PAD)).abs() < 0.01);
    assert!((l.body_origin().x - l.segments[3].x).abs() < 0.01);
}

#[test]
fn gutter_segments_and_body_tile_contiguously() {
    let l = default_layout();
    // 边栏三段 + 正文左缘：这一段必须严丝合缝（正文左缘 = 装订线右缘）。
    for pair in l.segments.windows(2).take(3) {
        assert!(
            (pair[0].right() - pair[1].x).abs() < 0.01,
            "{:?} 右缘 {:.3} != {:?} 左缘 {:.3}",
            pair[0].kind,
            pair[0].right(),
            pair[1].kind,
            pair[1].x
        );
    }
    // 正文 → 软折段之间是 `padding.x` + 固定一格气口：后者是软折钩子与
    // 最后一个字之间的呼吸位，宽窗下再多出余数本身。
    let seam = l.padding.x + GAP * CELL_W;
    assert!(
        (l.segments[4].x - l.segments[3].right() - seam).abs() < 0.01,
        "正文与软折段之间 = 余数 + 一格气口"
    );
    assert!(
        l.segments[4].x - l.segments[3].right() >= GAP * CELL_W - 0.01,
        "无论窗口多窄，软折钩子都不许贴住正文最后一列"
    );
}

#[test]
fn soft_wrap_marker_sits_right_after_the_last_column() {
    let l = default_layout();
    let body = l.segments[3];
    let soft = l.segments[4];
    // 软折段锚在滚动条左侧一格：与改造前的像素位置相同。
    assert!((soft.width - CELL_W).abs() < 0.01, "软折段常驻一格");
    assert!((soft.right() - l.segments[5].x).abs() < 0.01, "软折段紧贴滚动条");
    // 正文与软折段之间 = 固定一格气口 + 余数。
    assert!((soft.x - body.right() - l.padding.x - GAP * CELL_W).abs() < 0.01);
    assert!(l.padding.x >= 0.0 && l.padding.x < CELL_W);
    assert!(
        l.soft_wrap_x() - body.right() >= GAP * CELL_W - 0.01,
        "软折钩子至少离正文一格，否则窄窗下会看着像压住了最后一个字"
    );
}

#[test]
fn wrap_arrow_stays_inside_its_one_cell_segment() {
    // 回归：箭头横向曾按 cell_h 定宽，等宽字体下 cell_h > cell_w，右半边
    // 伸进紧邻的滚动条被滑块压掉（用户截图实锤）。现在横宽只认 cell_w。
    for (cw, ch) in [(7.3, 17.9), (8.0, 16.0), (12.0, 24.0), (4.0, 20.0)] {
        let g = super::wrap_arrow_geom(700.0, egui::vec2(cw, ch), 100.0);
        assert!(g.x >= 700.0, "{cw}x{ch}: 箭头不能画进正文");
        assert!(
            g.x + g.w <= 700.0 + cw + 0.01,
            "{cw}x{ch}: 箭头右缘 {:.3} 越过软折段右缘 {}，会压滚动条",
            g.x + g.w,
            700.0 + cw
        );
        assert!((g.top - (100.0 + ch * 0.22)).abs() < 0.01);
        assert!((g.bot - (100.0 + ch * 0.78)).abs() < 0.01);
    }
}

#[test]
fn scrollbar_right_edge_extends_past_the_panel_into_the_margin() {
    let l = default_layout();
    let sb = l.segments[5];
    assert_eq!(sb.kind, SegmentKind::Scrollbar);
    assert!((sb.right() - (800.0 + PANEL_MARGIN_INSET)).abs() < 0.01);
    assert!((sb.width - SB_W).abs() < 0.01);
}

#[test]
fn scrollbar_is_always_present_regardless_of_history() {
    // 布局不读历史：滚动条常显，正文列数与轨道宽度都不随历史跳变。
    let a = layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
    let b = layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
    assert_eq!(a.segments[5].width, b.segments[5].width);
    assert_eq!(a.body_cols(), b.body_cols());
}

#[test]
fn resize_keeps_fixed_segments_constant_and_stretches_only_the_body() {
    let m = MarginState::default();
    let wide = layout(rect_at(0.0, 0.0, 1200.0, 420.0), CELL_W, CELL_H, m);
    let narrow = layout(rect_at(0.0, 0.0, 600.0, 420.0), CELL_W, CELL_H, m);
    for i in [0usize, 1, 2, 4, 5] {
        assert_eq!(wide.segments[i].width, narrow.segments[i].width, "段 {i} 不该随窗宽变");
    }
    assert!(wide.body_cols() > narrow.body_cols());
}

#[test]
fn recompute_is_idempotent_across_grow_and_shrink() {
    // 800 → 1200 → 800：余数不带进下一帧，回来必须逐字段相同。
    let m = MarginState::default();
    let a = layout(rect_at(0.0, 0.0, 800.0, 600.0), CELL_W, CELL_H, m);
    let _ = layout(rect_at(0.0, 0.0, 1200.0, 900.0), CELL_W, CELL_H, m);
    let b = layout(rect_at(0.0, 0.0, 800.0, 600.0), CELL_W, CELL_H, m);
    assert_eq!(a, b, "同输入必须同布局（无累积漂移）");
}

#[test]
fn font_change_recomputes_and_returns_to_the_same_layout() {
    let m = MarginState::default();
    let r = rect_at(0.0, 0.0, 1000.0, 700.0);
    let a = layout(r, 8.0, 16.0, m);
    let _ = layout(r, 9.5, 20.0, m);
    let b = layout(r, 8.0, 16.0, m);
    assert_eq!(a, b);
    assert_ne!(a.cols, layout(r, 9.5, 20.0, m).cols);
}

#[test]
fn tiny_panel_clips_instead_of_spilling_into_neighbours() {
    // 面板比一格还窄 / 还矮：正文矩形仍按一格算（网格必须合法），但裁剪区
    // 必须落在面板内 —— 这是「区域重叠」最后的闸门。
    let r = rect_at(10.0, 20.0, 40.0, 30.0);
    let l = layout(r, CELL_W, CELL_H, MarginState::default());
    assert!(l.clip.width() >= 0.0 && l.clip.height() >= 0.0);
    assert!(l.clip.min.x >= r.min.x && l.clip.max.x <= r.max.x + 0.01, "裁剪区越出面板");
    assert!(l.clip.min.y >= r.min.y && l.clip.max.y <= r.max.y + 0.01);
    assert!(l.body.width() >= l.clip.width() && l.body.height() >= l.clip.height());
}

#[test]
fn the_clip_gives_the_last_glyph_a_little_room_past_the_grid() {
    // 正常尺寸下裁剪区的左 / 上 / 下仍与正文逐像素相同，只有右界多出
    // `GLYPH_SLACK` 格：等宽字体的墨迹可以比 advance 宽，严格压格线会把
    // 满行最后一列的右半笔削掉（`B` → `E`）。
    let l = default_layout();
    assert_eq!(l.clip.min, l.body.min);
    assert!((l.clip.max.y - l.body.max.y).abs() < 0.01);
    let slack = l.clip.max.x - l.body.max.x;
    assert!(
        (slack - CELL_W * GLYPH_SLACK).abs() < 0.01,
        "正常尺寸的右界放宽量应当正好是一份 GLYPH_SLACK，实得 {slack:.3}"
    );
    // 放宽之后仍然够不到软折钩子（至少留 1pt）。
    assert!(l.clip.max.x <= l.soft_wrap_x() - 1.0 + 0.01);
}

#[test]
fn padding_is_the_leftover_outside_the_body() {
    let l = default_layout();
    // 余数只许留在正文之外：正文右缘之后、软折段之前的那条缝。
    // 缝 = `padding.x` + 固定一格气口（钩子与字的呼吸位）。
    assert!(
        (l.segments[4].x - l.body.right() - l.padding.x - GAP * CELL_W).abs() < 0.01
    );
    assert!(l.padding.x >= 0.0 && l.padding.y >= 0.0);
    assert!(l.padding.x < CELL_W && l.padding.y < CELL_H);
}

#[test]
fn bin_has_no_softwrap_or_scrollbar_and_stays_inside_the_panel() {
    let l = TerminalLayout::compute(LayoutInput {
        rect: rect_at(0.0, 0.0, 800.0, 420.0),
        cell_w: CELL_W,
        cell_h: CELL_H,
        margin: MarginState::default(),
        last_line: 100,
        bin: true,
    });
    assert_eq!(l.segments[4].width, 0.0, "bin 无软折段");
    assert_eq!(l.segments[5].width, 0.0, "bin 无滚动条");
    assert!(l.body.right() <= 800.0 - PAD + 0.01, "bin 正文不许铺出面板");
    assert!((l.segments[3].right() - l.body.right()).abs() < 0.01);
}
