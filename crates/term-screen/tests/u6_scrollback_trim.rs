//! U6：scrollback 封顶之后，行仍在被挤出顶部，而 `history_size()` 不再变化。
//!
//! 这是**唯一**需要上游配合的缺陷：`Grid` 既不暴露 `Storage::zero`（模长度回绕、
//! `truncate()` 还会归零），也不发滚动事件。补丁见
//! `vendor/alacritty_terminal/PATCH.md`，它给 `Grid` 加了一个累计计数器。
//!
//! 没这个计数器的表现（2026-12 之前）：侧表长度停在 `history + rows`，`base`
//! 永不推进，于是「第几行」冻结，时间戳 / 命令块 / 软折全部挂到早已滚走的那几行上。
//! 错位量随会话时长增长——一个跑了一天的 shell 会话，装订线整列都是错的。

use term_core::coords::{ViewRange, ViewRow};
use term_screen::Screen;

/// 逐行喂 `n` 行，第 `i` 行的到达时刻是 `t0 + i`。
///
/// 每行一条 `feed` 而不是一次喂完：`sync_meta` 的增量判定按批进行，
/// 一次喂完会让中间那些行的「本批新增」判定退化成同一批，掩盖逐行的行为。
/// 真实 PTY 也是一行一次 read（交互式 shell 的输出）。
fn feed_lines(s: &mut Screen, n: u64, t0: u64) {
    for i in 0..n {
        s.set_pending_time(t0 + i);
        s.feed(format!("L{i}\r\n").as_bytes());
    }
}

fn window(start: i64, end: i64) -> ViewRange {
    ViewRange::new(ViewRow::new(start), ViewRow::new(end))
}

fn time_at(times: &[(i64, u64)], abs: i64) -> Option<u64> {
    times.iter().find(|(r, _)| *r == abs).map(|(_, t)| *t)
}

/// 封顶后 `base` 必须继续推进，且**时间戳跟着内容走**。
///
/// 断言分两层：先钉 `base` 的推进量，再钉「可见区那一行的时间戳属于它自己的
/// 内容」。后者才是用户能看到的症状——前者只是它的成因。
///
/// `base = 29` 是手算的：40 行输出 + 1 个光标空行 = 41 行内容，侧表只留
/// `history(8) + rows(4) = 12` 条，于是被裁掉 `41 - 12 = 29` 条。
#[test]
fn the_timestamps_follow_the_content_after_the_cap() {
    // 可见 4 行 + 历史上限 8 → 侧表 12 条。
    let mut s = Screen::new(10, 4, 8);
    feed_lines(&mut s, 40, 1000);

    let snap = s.to_grid_snapshot(1);
    assert_eq!(snap.history, 8, "前提：历史已经封顶（否则这条测试没测到东西）");
    assert_eq!(snap.base, 29, "封顶后每滚一行 base 都要 +1；停在 0 就是 U6 复发");
    assert_eq!(snap.scroll_base(), 37, "scroll_base = base + history = 29 + 8");

    // 可见区第 0 行是 L37（40 行里倒数第 3 行），它的时刻必须是 1037。
    let img = s.slice_view(1, window(0, 4));
    assert_eq!(img.lines[0].text().trim(), "L37", "前提：可见区顶部确实是 L37");
    let abs = img.scroll_base() + img.lines[0].row;
    assert_eq!(abs, 37, "UI 口径（scroll_base + row）与快照口径必须同源");
    assert_eq!(
        time_at(&snap.row_times, abs),
        Some(1037),
        "第 45 行的时间戳必须是 L37 到达的时刻，不是 L8 那一批（1008）"
    );

    // 最后一条可见行是光标所在的空行：它没有内容，因此不该有时间戳。
    let last_abs = img.scroll_base() + img.lines[3].row;
    assert_eq!(img.lines[3].text().trim(), "", "前提：光标停在空行");
    assert_eq!(time_at(&snap.row_times, last_abs), None, "空行不打时间戳");
}

/// 未封顶时 `base` 必须保持 0：那一段的位移由 `history` 表达。
///
/// 这条防的是**重复计数**——上游计数器在「行进历史」时也会增长。若把它的
/// 增量直接当裁剪量，侧表就会一边变长（`history` 增长）一边丢头（`base` 推进），
/// 行号凭空翻倍。修这个问题时实测过一次：300 字符长行在 8 行窗口里折行，
/// 首行被当成「已裁掉」扔了。
#[test]
fn the_base_stays_put_while_the_history_still_grows() {
    let mut s = Screen::new(10, 4, 100);
    feed_lines(&mut s, 20, 1000);

    let snap = s.to_grid_snapshot(1);
    assert_eq!(snap.history, 17, "20 行 + 1 个光标空行 - 4 行可见 = 17 行历史");
    assert_eq!(snap.base, 0, "没封顶就没有「被裁掉」这回事");
    assert_eq!(snap.scroll_base(), 17);
    // L19 是最后一条有内容的行：它在绝对行 19（从 0 起，未裁剪）。
    assert_eq!(time_at(&snap.row_times, 19), Some(1019));
}

/// 命令块同样跟着内容走：提示符在哪一行，块头就得在哪一行。
///
/// `blocks` 的行号与 `row_times` 是两条完全独立的生产路径（前者来自 OSC 133
/// 前置解析器的锚点，后者来自侧表的时间戳），封顶后必须**同时**正确，
/// 只修一条的话另一条仍然错位。
#[test]
fn command_blocks_stay_anchored_after_the_cap() {
    let mut s = Screen::new(20, 4, 8);
    feed_lines(&mut s, 40, 1000);

    // 只发 PromptStart：`blocks_at` 会把未终止的块也 push 出去。
    s.set_pending_time(2000);
    s.feed(b"\x1b]133;A\x07$ ");

    let snap = s.to_grid_snapshot(1);
    assert_eq!(snap.blocks.len(), 1, "一个未终止的块");
    let prompt = snap.blocks[0].prompt_start;

    // 提示符写在光标所在行（第 3 行），绝对行号 = scroll_base + 3。
    assert_eq!(prompt, snap.scroll_base() + 3, "块头必须落在提示符那一行");
    // 那一行的内容确实是刚敲的提示符，而不是几十行之前的旧内容。
    let img = s.slice_view(1, window(0, 4));
    assert!(img.lines[3].text().starts_with('$'), "前提：提示符在当前行");
}

/// 进出备用屏不能把滚动基准弄丢：主屏与 alt 屏是两个独立的 `Grid`。
///
/// 计数器按 `Grid` 各自从 0 起算，切屏时若不重设基准，切回来那一批会算出一个
/// 巨大的差值，整张侧表被推空（表现为「从 vim 退出后装订线全没了」）。
#[test]
fn entering_and_leaving_the_alt_screen_keeps_the_counter_in_sync() {
    let mut s = Screen::new(10, 4, 8);
    feed_lines(&mut s, 40, 1000);
    let before = s.to_grid_snapshot(1).base;

    s.feed(b"\x1b[?1049h");
    // alt 屏里灌满（alt 没有历史，行只会原地覆盖）再退回。
    s.set_pending_time(1500);
    for i in 0..20u64 {
        s.feed(format!("A{i}\r\n").as_bytes());
    }
    s.feed(b"\x1b[?1049l");

    assert_eq!(s.to_grid_snapshot(1).base, before, "回到主屏时 base 不许跳变");

    s.set_pending_time(2000);
    s.feed(b"tail\r\n");
    assert_eq!(
        s.to_grid_snapshot(1).base,
        before + 1,
        "回来之后只该多滚一行"
    );
}
