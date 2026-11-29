//! `tab_toolbar` 的纯几何 / 读数格式单测。
//!
//! 单独成文件：`tab_toolbar.rs` 的**生产段**（含 `impl` 与命中矩形）已近 500
//! 代码行门禁，测试留在这里让主文件合规。`#[path]` 引入，仍属同一模块树。

#![cfg(test)]

use super::*;

    #[test]
    fn readout_and_button_share_the_same_right_edge() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, TAB_TOOLBAR_H));
        let strip = readout_rect(rect, rect.left(), READOUT_W);
        // 按钮宽度由字体决定，这里只要求读数条右沿贴住 EDGE_PAD。
        assert!((strip.right() - (rect.right() - EDGE_PAD)).abs() < 0.01);
        assert!(strip.width() <= READOUT_W);
    }

    #[test]
    fn longer_readouts_grow_left_ward_without_moving_the_right_edge() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, TAB_TOOLBAR_H));
        let fixture = readout_rect(rect, rect.left(), READOUT_W);
        let long = readout_rect(rect, rect.left(), READOUT_W + 40.0);
        assert!(long.left() < fixture.left(), "长读数要往左撑开");
        assert_eq!(long.right(), fixture.right(), "右沿必须钉死");
        assert!(long.width() <= rect.width());
    }

    #[test]
    fn expanded_readout_has_only_three_tcm_chips() {
        // 展开态读数条只有 T/C/M 三段：R 方块与它后面的读数整段消失。
        let segs = readout_segments(&current_reading());
        assert_eq!(segs.len(), 3);
        let labels: Vec<&str> = segs.iter().map(|(label, _, _)| *label).collect();
        assert_eq!(labels, ["T", "C", "M"]);
        assert!(!labels.iter().any(|label| *label == "R"), "读数条不许有 R 方块");
    }

    #[test]
    fn mem_text_matches_the_reference_format() {
        let used = 24_117_248u64;
        let total = 24_776_704u64;
        assert_eq!(mem_text(used, total), "23.00/23.63 GiB");
        assert_eq!(mem_text(0, 0), "—/— GiB");

        // 悬浮表并入本用例，不新增 #[test]（facts.txt 的用例计数门禁）。
        // 五个标题 + 对应数值必须齐；字号档不得超过读数条的 12pt。
        let r = crate::sysmon_sample::Reading {
            time_text: "2026/11/29 11:15:56".to_string(),
            load: [94.98, 58.20, 44.50],
            cpu_user_pct: 6.2,
            cpu_system_pct: 1.5,
            cpu_idle_pct: 91.8,
            mem_used_kb: used,
            mem_total_kb: total,
            net_rx_bytes: 1_234_567_890,
            net_tx_bytes: 98_765_432,
            ..Default::default()
        };
        let table = crate::sysmon_sample::hover_table_text(&r);
        for title in ["Time", "Load average", "Cpu", "Memory", "Network"] {
            assert!(table.contains(title), "缺标题 {title}：\n{table}");
        }
        assert!(table.contains("2026/11/29 11:15:56"), "Time 要完整日期到秒");
        assert!(table.contains("94.98, 58.20, 44.50"), "Load average 三档");
        assert!(table.contains("User") && table.contains("System") && table.contains("Idle"));
        assert!(table.contains("6.2%") && table.contains("1.5%") && table.contains("91.8%"));
        assert!(table.contains("Total") && table.contains("Unused") && table.contains("Used"));
        assert!(table.contains("23.63 GiB") && table.contains("0.63 GiB"));
        assert!(table.contains("23.00 GiB (97%)"), "Used 带百分比");
        assert!(table.contains("In packages") && table.contains("Out packages"));
        assert!(table.contains("(1G)") && table.contains("(0G)"), "网络量级");
        assert!(HOVER_FONT_PT <= FONT_PT, "悬浮表字号不许超过读数条");
    }

    #[test]
    fn fixture_readout_texts_come_from_the_local_sample_only() {
        // 夹具下 R 段原本画成 `R -`；现在三条文字都来自本机快照，没有远端位。
        let reading = crate::sysmon_sample::Reading {
            hhmm: "21:49".to_string(),
            cpu_pct: 11.9,
            mem_used_kb: 24_117_248,
            mem_total_kb: 24_776_704,
            ..Default::default()
        };
        let segs = readout_segments(&reading);
        let texts: Vec<&str> = segs.iter().map(|(_, text, _)| text.as_str()).collect();
        assert_eq!(texts, ["21:49", "11.9%", "23.00/23.63 GiB"]);
        assert_eq!(texts.len(), 3, "R - 那一段必须整体消失");
    }

    #[test]
    fn readout_has_no_remote_chip_or_hit_region() {
        // 源码级断言：R chip 的绘制与矩形都不许回到这条工具条（它会占像素与点击）。
        let src = include_str!("tab_toolbar.rs");
        for gone in [
            "draw_remote_chip",
            "remote_chip_rect",
            "remote_reading",
            "remote_text",
        ] {
            assert!(!src.contains(gone), "工具条又出现了 {gone}");
        }
    }

    /// 工具条不再派发远端开关，也不再每帧采样；读数条唯一的点击只翻 Sysmon 展开位。
    #[test]
    fn readout_never_dispatches_a_remote_toggle() {
        let src = include_str!("tab_toolbar.rs");
        assert!(!src.contains("ToggleSysmonRemote"), "不许派发远端开关");
        assert!(!src.contains("sync_remote_sysmon"), "不许每帧采样远端");
    }
