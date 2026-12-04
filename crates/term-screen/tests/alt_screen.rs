//! S2：备用屏的宿主状态适配。
//!
//! 上游 `Term` 在切 alt screen 时交换 `grid` 与 `inactive_grid`，而 `display_offset`
//! 存在 `Grid` **内部**，所以主屏的滚动位置天然随切换保存与恢复——这一项不需要
//! 任何代码。真正要自己管的是「内核不知道的三样」：
//!
//! 1. `RowMeta` 侧表（行号 / 时间戳 / OSC 133 标记落点）；
//! 2. 折叠区间（`Folds`，在 UI 层）；
//! 3. IME 可用性（S1 的 `IMEAllowed`）。
//!
//! 本文件钉住前两样在本 crate 能观测到的部分（第三样在 `apps/desktop` 的
//! `ime_wire.rs`，那里才有焦点）。

use alacritty_terminal::term::TermMode;
use term_screen::Screen;

const ENTER_ALT: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT: &[u8] = b"\x1b[?1049l";

/// 上游天然保存两套滚动位置：切屏再切回来，`display_offset` 与进入前相等。
///
/// 这条不需要我们写代码，但必须有一条断言——它是 S2 整节的前提，
/// 一旦上游改掉这个行为，下面「我们把宿主状态双份化」的设计理由就变了。
#[test]
fn display_offset_survives_a_round_trip_through_alt() {
    let mut s = Screen::new(20, 4, 100);
    // 灌 20 行，把前面的推进历史。
    for i in 0..20 {
        s.feed(format!("line {i}\r\n").as_bytes());
    }
    let before = s.scroll_offset();
    assert!(before == 0, "刚灌完输出应在底部，实际 {before}");

    s.feed(ENTER_ALT);
    assert!(s.in_alt_screen(), "前提：确实进了 alt 屏");
    s.feed(b"\x1b[2J\x1b[Hvim full screen");
    s.feed(LEAVE_ALT);
    assert!(!s.in_alt_screen(), "前提：确实退出了 alt 屏");

    assert_eq!(s.scroll_offset(), before, "主屏滚动位置应原样恢复");
}

/// 主屏内容与它的语义表在 alt 屏期间不动，退出后逐行对得上。
#[test]
fn the_primary_row_table_is_not_touched_while_in_alt() {
    let mut s = Screen::new(20, 4, 100);
    s.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n");
    let primary_newest = s.meta().newest();
    let primary_marks = s.meta().marks().len();
    assert!(primary_marks > 0, "前提：主屏有一条 OSC 133 标记");

    s.feed(ENTER_ALT);
    // alt 屏里拼命输出，主屏那张表不该跟着长。
    for i in 0..30 {
        s.feed(format!("alt line {i}\r\n").as_bytes());
    }
    assert!(s.in_alt_screen());
    // 注意 `meta()` 此刻返回的是 **alt 表**，所以要看「切回来之后」的值。
    s.feed(LEAVE_ALT);

    assert_eq!(s.meta().newest(), primary_newest, "主屏最新行号不该被 alt 输出推动");
    assert_eq!(
        s.meta().marks().len(),
        primary_marks,
        "主屏标记数不该变（alt 屏的标记落在自己的表里）"
    );
}

/// 第二次进 alt 屏时，上一轮的 alt 语义表已清空——不留上一次的折叠头。
#[test]
fn entering_alt_twice_starts_from_a_clean_table() {
    let mut s = Screen::new(20, 4, 100);
    s.feed(ENTER_ALT);
    s.feed(b"\x1b]133;A\x07first alt");
    let first_len = s.meta().len();
    s.feed(LEAVE_ALT);

    s.feed(ENTER_ALT);
    // 刚进来还没输出：alt 表应是「只有可见区」的最小形状，不含上一轮的行。
    assert!(
        s.meta().len() <= first_len,
        "第二次进来不该继承上一轮的 alt 行（{} > {}）",
        s.meta().len(),
        first_len
    );
    assert_eq!(s.meta().marks().len(), 0, "上一轮的标记必须清掉");
}

/// RIS（`ESC c`）会清掉 `ALT_SCREEN` 标志但不走 `swap_alt`——
/// 轮询必须能发现这次翻转，否则界面会一直以为自己在 alt 屏。
#[test]
fn ris_clears_the_alt_flag_even_without_a_swap() {
    let mut s = Screen::new(20, 4, 100);
    s.feed(ENTER_ALT);
    assert!(s.in_alt_screen());
    s.feed(b"\x1bc");
    assert!(!s.in_alt_screen(), "RIS 之后必须回到主屏语义");
    assert!(
        s.mode().contains(TermMode::LINE_FEED_NEW_LINE) == false,
        "RIS 应把模式位复位"
    );
}

/// alt 屏里 `history_size` 为 0：滚轮不该能滚（没有历史可滚）。
///
/// 这一条决定了 T5「alt 屏禁用滚动」不需要额外状态机——上限天然是 0。
#[test]
fn alt_screen_has_no_scrollback() {
    let mut s = Screen::new(20, 4, 100);
    for i in 0..20 {
        s.feed(format!("line {i}\r\n").as_bytes());
    }
    s.feed(ENTER_ALT);
    let snap = s.snapshot();
    assert_eq!(snap.history, 0, "alt 屏的历史行数应为 0");
    assert_eq!(snap.display_offset, 0);
}
