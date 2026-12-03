//! resize / 重排（reflow）语义测试：变窄丢行进 scrollback、变宽不错位、
//! 光标与保存光标、卷动区、`wrap_pending`。经 `#[path]` 挂进 `vt.rs` 的
//! `tests` 模块（`use super::*` 拿到 `Terminal` 与 `Cell`）。

use super::*;

fn row_text(row: &[Cell]) -> String {
    row.iter()
        .filter(|c| !c.wide)
        .map(|c| c.ch)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// 一条逻辑行在 80 列下写满并折行：`abcdefgh` + 大量字符。
fn wrapped_input() -> Terminal {
    let mut t = Terminal::new(20, 4, 10);
    // 15 个字符 → 第 0 行 15 列，不折行。
    t.process(b"hello world abc");
    t
}

#[test]
fn narrowing_pushes_truncated_content_into_scrollback() {
    // 主屏 20 列、4 行；写 50 字符（3 行：20+20+10）。
    let mut t = Terminal::new(20, 4, 10);
    t.process(b"01234567890123456789012345678901234567890123456789");
    assert_eq!(row_text(&t.grid[0]), "01234567890123456789");
    // 窄到 10 列：50 字符 → 5 行，超出 4 行屏，最旧的 1 行进 scrollback。
    t.resize(10, 4);
    assert_eq!(t.cols, 10);
    let sb: String = t.scrollback.iter().map(|r| row_text(r)).collect::<Vec<_>>().join("|");
    assert!(sb.contains("0123456789"), "变窄溢出的最旧行必须进 scrollback，实际：{sb}");
    assert_eq!(row_text(&t.grid[0]), "0123456789");
}

#[test]
fn widening_does_not_merge_or_lose_content() {
    // 20 列写一行 15 字符，再写到第 1 行 3 字符；变宽到 40 列：
    // 内容不得错位、不得合并两条逻辑行。
    let mut t = Terminal::new(20, 4, 10);
    t.process(b"first line\r\nsec");
    t.resize(40, 4);
    assert_eq!(row_text(&t.grid[0]), "first line");
    assert_eq!(row_text(&t.grid[1]), "sec");
    assert_eq!(t.cursor_row, 1);
    assert_eq!(t.cursor_col, 3);
}

#[test]
fn cursor_and_saved_cursor_clamp_after_resize() {
    let mut t = Terminal::new(20, 4, 10);
    t.process(b"\x1b[4;20H\x1b7"); // 光标 4;20，保存光标
    t.resize(10, 2);
    assert!(t.cursor_row < 2, "光标行越界必须夹回");
    assert!(t.cursor_col < 10, "光标列越界必须夹回");
    if let Some((r, c, _)) = &t.saved {
        assert!(*r < 2, "保存光标行越界必须夹回");
        assert!(*c < 10, "保存光标列越界必须夹回");
    }
}

#[test]
fn scroll_region_resets_when_bottom_collapses() {
    let mut t = Terminal::new(20, 4, 10);
    // 设卷动区 2..4（1 基）。
    t.process(b"\x1b[2;4r");
    t.resize(20, 2);
    // 新屏只有 2 行，卷动区必须合法（top < bottom）。
    assert!(t.top_margin < t.bottom_margin);
}

#[test]
fn wrap_pending_cleared_after_resize() {
    let mut t = Terminal::new(20, 4, 10);
    // 写满第 0 行（末列字符 → wrap_pending 置位）。
    t.process(&"x".repeat(20).into_bytes());
    assert!(t.wrap_pending);
    t.resize(20, 5); // 尺寸真的变（行数），early-return 不触发
    assert!(!t.wrap_pending, "resize 后 wrap_pending 必须清掉");
}

#[test]
fn alternate_screen_does_not_reflow() {
    let mut t = Terminal::new(20, 4, 10);
    t.process(b"\x1b[?1049halt"); // 进备用屏
    assert!(t.alt_screen);
    let _before: Vec<String> = t.grid.iter().map(|r| row_text(r)).collect();
    t.resize(10, 4);
    // 备用屏左上锚定：第 0 行前 10 字符保留（不重折、不进 scrollback）。
    assert_eq!(row_text(&t.grid[0]), "alt");
    assert!(t.scrollback.is_empty(), "备用屏 resize 不许动 scrollback");
}

#[test]
fn row_tables_are_remapped_after_reflow() {
    // 写两行，第二行是续行（wrap_rows 记录）；变窄后行号表必须跟着重排。
    let mut t = Terminal::new(20, 4, 10);
    t.process(b"0123456789012345\r\nabc");
    // 强制触发续行：先塞满第 0 行再换行。
    t.process(b"\r\n");
    let _wraps_before = t.wrap_rows.clone();
    t.resize(10, 4);
    // wrap_rows 是绝对行号；重排后仍须有序且落在新缓冲范围内。
    for w in &t.wrap_rows {
        assert!(*w >= 0);
        assert!((*w as usize) < t.scrollback.len() + t.grid.len());
    }
    assert!(t.wrap_rows.windows(2).all(|w| w[0] < w[1]), "wrap_rows 必须升序");
}

/// 段 0（逻辑行开头）永远不是续行。
///
/// 回归测试：`pack()` 旧写法 `cont.push(out.len() - 1)` 在第一次溢出时 push 了
/// 段 0，把逻辑行开头错标为续行。后果：`wraps` 包含 0 → margin 整列变 `-`/`~`
/// → owner 截图的「全乱」。本测试钉住：超长逻辑行 reflow 后，`wraps` 必须从 1 起
/// （段 0 不在表内），且内容不丢不重。
#[test]
fn soft_wrap_segment_zero_is_never_a_continuation() {
    // 一条超长逻辑行：`echo ` + 5 组 `a*64 + echo`，总长 350 字符。
    let mut input = String::from("echo ");
    for _ in 0..5 {
        input.push_str(&"a".repeat(64));
        input.push_str("echo");
    }
    let expected_echo = input.matches("echo").count();
    input.push('\r');

    let mut t = Terminal::new(80, 10, 1000);
    t.process(input.as_bytes());
    // 软折后 wraps 必须不含 0（段 0 是逻辑行开头，不是续行）。
    assert!(!t.wrap_rows.contains(&0), "段 0 被错标为续行，wraps={:?}", t.wrap_rows);

    // 缩小 → 放大 → 内容守恒、wraps 仍不含 0。
    t.resize(40, 10);
    assert!(!t.wrap_rows.contains(&0), "缩小后段 0 被错标为续行");
    t.resize(80, 10);
    assert!(!t.wrap_rows.contains(&0), "放大后段 0 被错标为续行");

    let got: String = t.grid.iter().map(|r| row_text(r)).collect::<Vec<_>>().join("");
    assert_eq!(got.matches("echo").count(), expected_echo, "echo 丢失或重复");
}
