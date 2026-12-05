use super::*;
use super::super::terminal_layout::{number_cols, FOLD_COLS, GAP, MAX_NUMBER_COLS, STAMP_COLS};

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
    let mut vt = term_io::kernel::UpstreamKernel::with_size(20, 4, 100);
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
    let mut v = term_io::kernel::UpstreamKernel::with_size(80, 4, 100);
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
    ctx.run_ui(raw,|ui| { egui::CentralPanel::default().show(ui, |ui| {
            let r = ui.available_rect_before_wrap();
            paint(
                ui.painter(),
                m,
                met,
                r,
                r.min.y,
                10.0,
                20.0,
                image,
                snap,
                &Folds::new(),
                font,
                None,
                r.max.x - 20.0,
                wrap_cfg,
            );
        });
    })
}

#[test]
fn number_column_grows_in_three_cell_steps() {
    // 9 行也要 3 格：否则第 10 行一出现，整列会整体右跳一格。
    assert_eq!(number_cols(8), 3);
    assert_eq!(number_cols(99), 3);
    assert_eq!(number_cols(100), 3);
    // 行号 = 绝对行号 + 1，所以 998 是第 999 行，仍是一位数三格。
    assert_eq!(number_cols(998), 3);
    assert_eq!(number_cols(999), 4);
    assert_eq!(number_cols(1_000), 4);
    // 极端长跑仍要留出正文。
    assert_eq!(number_cols(10_000_000), MAX_NUMBER_COLS);
}

#[test]
fn width_follows_enabled_columns() {
    let cell = 10.0;
    let mut m = MarginState::default();
    // 默认开时间戳：0.5 留白 + 10 时间戳 + 1 间隙 + 行号 3 + 符号前间隙 2
    // + 符号 1 + 右边距 1 = 18.5 格。
    assert_eq!(MarginMetrics::new(&m, cell, 20).width, 185.0);
    // 关掉时间戳省下 11 格：0.5 + 3 + 2 + 1 + 1 = 7.5 格。
    m.timestamp = false;
    assert_eq!(MarginMetrics::new(&m, cell, 20).width, 75.0);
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
    // 没有自己打点的行沿用最近的上一条：黄金样板里每一可视行都有时刻，
    // 空行 / 同批补写的行不该在左栏打出洞。
    assert_eq!(stamp_at(&snap, 102), Some(3_723));
    assert_eq!(stamp_at(&snap, 105), Some(3_723));
    // 比表里最老的一行还早（被 scrollback 裁掉）没有可信时刻：留空。
    assert_eq!(stamp_at(&snap, 99), None);
    assert!(is_wrapped(&snap, 101));
    assert!(!is_wrapped(&snap, 100));
    // 没有 OSC 133 集成时一个提示符都不该冒出来（不能猜）。
    assert!(!is_prompt(&snap, 100));
}

#[test]
fn every_row_at_or_after_the_first_mark_carries_a_stamp() {
    // 黄金样板口径：每一可视行都有时刻。内核只给「本批写过且有内容」的
    // 行打点，同批的空行 / 后续补写的行沿用最近的上一条，左边栏不留洞。
    let mut snap = GridSnapshot::empty(20, 4);
    snap.row_times = vec![(0, 3_723), (3, 3_724)];
    for abs in 0..=8 {
        assert!(stamp_at(&snap, abs).is_some(), "第 {abs} 行不该空着");
    }
    assert_eq!(stamp_at(&snap, 0), Some(3_723));
    assert_eq!(stamp_at(&snap, 2), Some(3_723), "沿用上一条");
    assert_eq!(stamp_at(&snap, 3), Some(3_724), "自己的打点优先");
    assert_eq!(stamp_at(&snap, 7), Some(3_724), "一直沿用到下一条打点");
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

#[test]
fn hard_wrap_continuations_get_dash_when_soft_wrap_is_off() {
    // 软折关掉时内核仍按 cols 硬折，`wraps` 表照记每个续段。边栏必须只在
    // **逻辑行首行**发数字行号、续行一律画 `-`——否则「软折关」会让一条长行
    // 冒出 13 个独立行号。这条从已失效的 `margin_tests.rs` 里救回来（那份
    // 外挂文件早已没有任何 `mod` 声明，从未被编译过）。
    let mut v = term_io::kernel::UpstreamKernel::with_size(40, 20, 100);
    v.stamp_row(3_723);
    let mut line = b"echo ".to_vec();
    line.extend(std::iter::repeat_n(b'a', 500));
    line.push(b'\n');
    v.process(&line);
    let s = v.snapshot(1);
    // 505 字节 / 40 列 = 13 行 → 12 条续行（行号 1..=12，第 0 行是首段）。
    assert_eq!(s.wraps, (1..=12).collect::<Vec<i64>>(), "内核按 40 列硬折出 13 行");
    let img = s.to_screen_image();
    let m = MarginState::default();
    let met = MarginMetrics::new(&m, 10.0, s.rows as i64 - 1);
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0))),
        ..Default::default()
    };
    let font = egui::FontId::proportional(14.0);
    // 预热一帧：egui 首帧量不到字体度量，直接断言会拿到空字形。
    let _warm = ctx_run_margin(&img, &s, &m, &met, &font, raw.clone(), term_app::wrap::WrapConfig::char_default(false));
    let out = ctx_run_margin(&img, &s, &m, &met, &font, raw, term_app::wrap::WrapConfig::char_default(false));
    let texts: Vec<String> = out.shapes.iter().filter_map(|c| match &c.shape {
        egui::Shape::Text(t) => Some(t.galley.text().to_string()),
        _ => None,
    }).collect();
    let nums: Vec<&String> = texts.iter()
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()))
        .collect();
    assert_eq!(nums, vec!["1"], "只有逻辑行首行显示数字行号");
    assert_eq!(texts.iter().filter(|t| t.as_str() == "-").count(), 12, "12 个硬折续行一律画 `-`");
    assert!(!texts.iter().any(|t| t == "~"), "续行不再画 `~`");
}
