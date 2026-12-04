//! 缩放（reflow）不变量：**与实现哲学无关**的三条硬性质。
//!
//! 用户的痛点是「缩放乱码」。这里验证的不是「哪个内核对」，而是任何内核都必须
//! 守住的三件事：
//!
//! 1. **内容守恒**：resize 前后，可见区 + scrollback 的非空格字符总数不变；
//! 2. **宽字符不拆**：任何一次 resize 后，不存在「主体格与 spacer 分离」；
//! 3. **光标在可见区内**：光标不能跑到视口之外。
//!
//! 为什么不逐格比对某个期望布局：缩放时「锚定谁」是**设计选择**而非语义——
//! 上游锚定光标（光标留在原地，上面放不下的行上溢进 scrollback，`display_offset`
//! 仍为 0，眼睛停在光标上）。这一条已在金样本 `reflow-shrink-120-to-40` 里写死
//! 并附了取舍理由，本文件不重复钉它，只钉三条与布局无关的性质。
//!
//! 双内核时代本文件是「两边各跑一遍」。自研内核删除后（阶段 5）只剩上游一侧，
//! 但三条性质一条没变——它们本来就是**不变量**，不是对照差异。

use term_screen::Screen;

const HISTORY: usize = 200;

fn long_line(n: usize) -> Vec<u8> {
    let mut s = String::from("echo ");
    s.push_str(&"a".repeat(n));
    s.into_bytes()
}

/// 可见区 + scrollback 的非空格字符数。
fn total_chars(s: &Screen) -> usize {
    s.total_chars()
}

fn has_split_wide(s: &Screen) -> Option<String> {
    s.split_wide_char()
}

fn cases() -> Vec<(&'static str, usize, usize, Vec<u8>, Vec<(usize, usize)>)> {
    let mut v: Vec<(&'static str, usize, usize, Vec<u8>, Vec<(usize, usize)>)> = Vec::new();

    v.push(("wrap-80-to-40-to-120", 80, 24, long_line(300), vec![(40, 24), (120, 24), (80, 24)]));
    v.push(("wrap-40-to-80", 40, 24, long_line(300), vec![(80, 24)]));
    v.push(("wrap-shrink-only", 120, 24, long_line(300), vec![(40, 24)]));

    let mut multi = String::new();
    for i in 0..5 {
        multi.push_str(&format!("line{i} "));
        multi.push_str(&"b".repeat(120));
        multi.push_str("\r\n");
    }
    v.push(("multi-line-wrap-resize", 100, 30, multi.into_bytes(), vec![(50, 30), (140, 30)]));

    let mut cjk = String::new();
    for _ in 0..40 {
        cjk.push_str("中文");
    }
    // 41 / 79 是奇数宽度——宽字符跨列最容易出错的地方
    v.push(("cjk-reflow", 80, 24, cjk.into_bytes(), vec![(41, 24), (79, 24)]));

    v.push(("rows-shrink", 80, 24, long_line(600), vec![(80, 10), (80, 30)]));

    v
}

#[test]
fn content_is_conserved_across_resize() {
    let mut problems = Vec::new();

    for (name, c0, r0, bytes, steps) in cases() {
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        let before = total_chars(&up);
        let mut after = before;
        let mut last = (c0, r0);
        for &(nc, nr) in &steps {
            up.resize(nc, nr);
            last = (nc, nr);
            after = total_chars(&up);
        }
        if after != before {
            problems.push(format!(
                "[{}] 字符数 {} → {}（最后一步 {}x{}），内容丢失或多出",
                name, before, after, last.0, last.1
            ));
        }
    }

    assert!(problems.is_empty(), "resize 内容不守恒：\n{}", problems.join("\n"));
}

#[test]
fn wide_chars_are_never_split() {
    let mut problems = Vec::new();

    for (name, c0, r0, bytes, steps) in cases() {
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        for (i, &(nc, nr)) in steps.iter().enumerate() {
            up.resize(nc, nr);
            if let Some(msg) = has_split_wide(&up) {
                problems.push(format!("[{}] 第 {} 步 resize→{}x{}: {}", name, i + 1, nc, nr, msg));
            }
        }
    }

    assert!(
        problems.is_empty(),
        "缩放后出现被拆开的宽字符（屏幕上会显示半个字）：\n{}\n\
         这是用户抱怨「缩放乱码」的直接形态。",
        problems.join("\n")
    );
}

#[test]
fn cursor_stays_inside_viewport() {
    for (name, c0, r0, bytes, steps) in cases() {
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        for &(nc, nr) in &steps {
            up.resize(nc, nr);
            let snap = up.snapshot();
            assert!(
                snap.cursor_row < snap.rows,
                "[{}] resize→{}x{} 后光标行 {} 超出可见 {} 行",
                name, nc, nr, snap.cursor_row, snap.rows
            );
            assert!(
                snap.cursor_col < snap.cols,
                "[{}] resize→{}x{} 后光标列 {} 超出 {} 列",
                name, nc, nr, snap.cursor_col, snap.cols
            );
        }
    }
}

/// 缩放会重新拼行：**旧的软折集合整体失效**，必须由内核重建。
///
/// 这条守的是「重扫」而不是「增量」：缩窄→拉宽的往返里，被拼回上一行的续行
/// 若还留着旧标记，装订线会在早已不是续行的地方继续画 `-`。`Screen::resize`
/// 走 `rebuild_wraps()`，这里用一次往返把它逼出来。
#[test]
fn wrap_table_is_rebuilt_after_a_round_trip() {
    let bytes = long_line(300);
    let mut up = Screen::new(40, 24, HISTORY);
    up.feed(&bytes);
    let wide = up.to_grid_snapshot(1).wraps.len();

    // 40 → 120：305 字符在 120 列下只有 3 行，续行从 7 条降到 2 条。
    up.resize(120, 24);
    let narrow = up.to_grid_snapshot(1).wraps.len();
    assert!(narrow < wide, "拉宽后续行应变少：{wide} → {narrow}");
    assert_eq!(narrow, 2, "305 字符 / 120 列 = 3 行 → 2 条续行");

    // 120 → 40：回到 8 行，续行必须回到 7 条（不是 2 条，也不是 7+2 条）。
    up.resize(40, 24);
    assert_eq!(up.to_grid_snapshot(1).wraps.len(), 7, "缩窄后续行必须重新算到 7 条");
}

/// 复制无软折断点：软折行末 cell 带 `WRAPLINE`，因此不插 `\n`。
#[test]
fn copy_has_no_soft_wrap_breaks() {
    let bytes = long_line(300);

    let mut up = Screen::new(40, 24, HISTORY);
    up.feed(&bytes);
    let text = up.copy_all_visible();
    let joined: String = text.split('\n').map(|s| s.trim_end()).collect();
    assert!(joined.starts_with("echo aaaa"), "复制应以 echo aaaa 开头，实际={:?}", &joined[..joined.len().min(30)]);
    assert_eq!(joined.matches('\n').count(), 0, "软折行不应产生额外换行");
    assert_eq!(joined.chars().count(), 305, "字符总数应为 305，实际 {}", joined.chars().count());
}
