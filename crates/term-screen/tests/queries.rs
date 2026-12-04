//! S3：终端查询序列的应答。
//!
//! 这些用例只关心一件事——**远端发来的查询，会不会得到一条格式正确、内容
//! 与本终端实际状态相符的应答**。应答主体由上游生成（DA / DSR / CPR /
//! DECRQM / `CSI 18t`），颜色与像素两类要宿主补内容，本文件把两类都钉住。
//!
//! 为什么值得单独一个文件：这类应答的失败形态是**静默降级**——程序等不到
//! 应答就退回 16 色、退回按字符排版的图像、或者干脆不显示。屏幕上不会报错，
//! 只会「看起来不太对」。没有这些断言，回归时没有任何信号。

use term_core::pixel::CellPixels;
use term_screen::Screen;

/// 喂一段查询，取回应答。
fn ask(bytes: &[u8]) -> String {
    let mut s = Screen::new(80, 24, 100);
    s.feed(bytes);
    s.take_replies()
}

#[test]
fn da1_reports_vt220() {
    assert_eq!(ask(b"\x1b[c"), "\x1b[?6c");
    assert_eq!(ask(b"\x1b[0c"), "\x1b[?6c");
}

#[test]
fn da2_reports_a_versioned_identity() {
    let out = ask(b"\x1b[>c");
    // 形如 `\x1b[>0;10;1c`——版本号随上游变化，只钉形状。
    assert!(out.starts_with("\x1b[>"), "DA2 前缀不对：{out:?}");
    assert!(out.ends_with("c"), "DA2 结尾不对：{out:?}");
    let body = &out[3..out.len() - 1];
    let parts: Vec<&str> = body.split(';').collect();
    assert_eq!(parts.len(), 3, "DA2 应有三段：{out:?}");
    assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()), "DA2 段必须是数字：{out:?}");
}

#[test]
fn dsr_reports_ready_and_cpr_reports_cursor() {
    assert_eq!(ask(b"\x1b[5n"), "\x1b[0n");

    // 先把光标挪到第 10 行第 20 列（1-based），CPR 应答必须与之相符。
    let out = ask(b"\x1b[10;20H\x1b[6n");
    assert_eq!(out, "\x1b[10;20R");
}

#[test]
fn decrqm_reports_the_actual_mode_state() {
    // 默认关：`CSI ?1$p` → `ESC[?1;2$y`（2 = reset）。
    let off = ask(b"\x1b[?1$p");
    assert_eq!(off, "\x1b[?1;2$y");
    // 置位后应是 1（set）。
    let on = ask(b"\x1b[?1h\x1b[?1$p");
    assert_eq!(on, "\x1b[?1;1$y");
}

#[test]
fn color_query_is_answered_with_the_palette_value() {
    // `OSC 4;1;?` 问调色板第 1 项（红）。应答形如
    // `ESC]4;1;rgb:rrrr/gggg/bbbbBEL`（或 ST 结尾）。
    let out = ask(b"\x1b]4;1;?\x07");
    assert!(out.starts_with("\x1b]4;1;rgb:"), "颜色应答前缀不对：{out:?}");
    assert!(out.ends_with('\x07') || out.ends_with("\x1b\\"), "颜色应答结尾不对：{out:?}");

    // 前景色（OSC 10）走的是 NamedColor::Foreground（index 256），
    // 它不在 0..=255 的调色板里——这条钉住「别把 256 当成调色板项」。
    let fg = ask(b"\x1b]10;?\x07");
    assert!(fg.starts_with("\x1b]10;rgb:"), "前景色应答前缀不对：{fg:?}");
}

#[test]
fn color_query_prefers_an_explicitly_set_value() {
    // 先用 OSC 4 把第 1 项改成纯蓝，再问——必须报这个蓝，不是主题的蓝。
    let mut s = Screen::new(80, 24, 100);
    s.feed(b"\x1b]4;1;#0000ff\x07");
    let _ = s.take_replies();
    s.feed(b"\x1b]4;1;?\x07");
    let out = s.take_replies();
    assert!(out.contains("rgb:0000/0000/ffff"), "显式设过的颜色应优先：{out:?}");
}

/// U7：宿主设过的调色板要真的出现在应答里。
///
/// 这条是「接线是否到位」的**内核侧**判据：`set_palette` 之前那些测试只是
/// 证明「格式对」，不证明「报的是用户选的色」。默认回退（内置 xterm）安全，
/// 但答错色会让 `vim --clean` 的 `termguicolors`、`tmux` 的配色探测按错色渲染。
#[test]
fn color_query_reports_the_host_palette_after_set_palette() {
    use term_core::grid::Rgb;
    use term_core::theme::Palette;

    let mut s = Screen::new(80, 24, 100);
    // 先确认基线是内置回退，不是宿主色——否则下面的断言可能因为「本来就是
    // 这个色」而蒙对。
    s.feed(b"\x1b]11;?\x07");
    let before = s.take_replies();
    assert!(before.starts_with("\x1b]11;rgb:"), "背景色应答前缀不对：{before:?}");

    // 换一份可辨认的主题：背景 01/02/03、第 4 号 ANSI 色 09/08/07。
    let mut p = Palette::builtin("default");
    p.default_bg = Rgb::new(1, 2, 3);
    p.default_fg = Rgb::new(4, 5, 6);
    p.ansi[4] = Rgb::new(9, 8, 7);
    s.set_palette(p);

    s.feed(b"\x1b]11;?\x07"); // OSC 11 = 背景
    let bg = s.take_replies();
    assert!(
        bg.contains("rgb:0101/0202/0303"),
        "背景色必须报宿主主题，而不是内置回退：{bg:?}（设之前是 {before:?}）"
    );

    s.feed(b"\x1b]10;?\x07"); // OSC 10 = 前景
    let fg = s.take_replies();
    assert!(fg.contains("rgb:0404/0505/0606"), "前景色必须报宿主主题：{fg:?}");

    s.feed(b"\x1b]4;4;?\x07"); // OSC 4 = 调色板第 4 项
    let ansi = s.take_replies();
    assert!(ansi.contains("rgb:0909/0808/0707"), "ANSI 4 必须报宿主主题：{ansi:?}");
}

/// 显式设过的颜色优先于宿主主题（`OSC 4;n;#rrggbb` 之后查询）。
///
/// 与上一条一起才构成完整判据：`set_palette` 换的是**回退值**，
/// 不是「覆盖远端已经明确指定过的项」。上游 `Colors` 表优先级更高，
/// 这条守住那个顺序——接反了会让程序自己设的色被主题顶掉。
#[test]
fn host_palette_does_not_override_explicit_colours() {
    use term_core::grid::Rgb;
    use term_core::theme::Palette;

    let mut s = Screen::new(80, 24, 100);
    let mut p = Palette::builtin("default");
    p.ansi[1] = Rgb::new(1, 1, 1);
    s.set_palette(p);

    s.feed(b"\x1b]4;1;#0000ff\x07"); // 远端显式把第 1 项设成纯蓝
    let _ = s.take_replies();
    s.feed(b"\x1b]4;1;?\x07");
    let out = s.take_replies();
    assert!(
        out.contains("rgb:0000/0000/ffff"),
        "显式设过的颜色必须压过宿主主题：{out:?}"
    );
}

#[test]
fn pixel_size_query_uses_the_cell_metrics() {
    let mut s = Screen::new(80, 24, 100);
    // 没给像素时：应答里是 0（「不知道」），而不是一个编出来的数。
    s.feed(b"\x1b[14t");
    let unknown = s.take_replies();
    assert_eq!(unknown, "\x1b[4;0;0t", "未知像素时应报 0");

    // 给了 8×16 的格子后：24 行 × 16 = 384，80 列 × 8 = 640。
    s.set_cell_pixels(CellPixels::new(8, 16));
    s.feed(b"\x1b[14t");
    assert_eq!(s.take_replies(), "\x1b[4;384;640t");
}

#[test]
fn char_size_query_reports_rows_and_cols() {
    // `CSI 18t` 由上游直接生成，不经宿主补内容——这条钉住「别把它也拦下来」。
    assert_eq!(ask(b"\x1b[18t"), "\x1b[8;24;80t");
}

#[test]
fn unknown_sequences_produce_no_reply() {
    // 防误伤：不是查询的序列不该冒出应答字节，否则远端会把它们当输入。
    assert_eq!(ask(b"\x1b[999z"), "");
    assert_eq!(ask(b"plain text\r\n"), "");
}
