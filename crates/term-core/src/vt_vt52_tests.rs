//! `vt` 内核的 VT52 接收侧与鼠标门控测试。
//!
//! 按仓库规矩，一个主题一个文件，这里钉两件事：
//! 1. `Vt52` 收到 `ESC A` / `ESC B` / `ESC C` / `ESC D` 会真的挪光标，
//!    其他类型收到同样的字节什么都不会发生；
//! 2. `dumb` / `ansi` / VT100 / VT102 这些不支持鼠标报告的终端，收到
//!    `ESC [ ? 1000 h` 之类的 DECSET 时不接受——`mouse_reporting` 恒为 false。

use crate::mouse_report::MouseMode;
use crate::term_type::TerminalType;
use crate::vt::Terminal;

fn typed(term: TerminalType) -> Terminal {
    let mut t = Terminal::new(80, 24, 100);
    t.set_term_type(term);
    t
}

/// 把光标放到屏中央，四个方向各推一次，看它落回哪一格。
fn move_cursor(term: TerminalType, seq: &[u8]) -> (usize, usize) {
    let mut t = typed(term);
    // 先定位到 (10, 10)，之后每一步都只有一个方向的位移。
    t.process(b"\x1b[11;11H");
    t.process(seq);
    (t.cursor_row, t.cursor_col)
}

#[test]
fn vt52_esc_codes_move_the_cursor() {
    assert_eq!(move_cursor(TerminalType::Vt52, b"\x1bA"), (9, 10), "ESC A = 上");
    assert_eq!(move_cursor(TerminalType::Vt52, b"\x1bB"), (11, 10), "ESC B = 下");
    assert_eq!(move_cursor(TerminalType::Vt52, b"\x1bC"), (10, 11), "ESC C = 右");
    assert_eq!(move_cursor(TerminalType::Vt52, b"\x1bD"), (10, 9), "ESC D = 左");
}

#[test]
fn vt52_cursor_moves_stack_and_carry_a_split_esc() {
    let mut t = typed(TerminalType::Vt52);
    t.process(b"\x1b[11;11H");
    // 连发：上 2 行、右 3 列。
    t.process(b"\x1bA\x1bA\x1bC\x1bC\x1bC");
    assert_eq!((t.cursor_row, t.cursor_col), (8, 13));
    // `ESC` 与它的字符落在两次 process 里：PTY 的读边界是随机的。
    let mut t2 = typed(TerminalType::Vt52);
    t2.process(b"\x1b[11;11H");
    t2.process(b"\x1b");
    t2.process(b"A");
    assert_eq!((t2.cursor_row, t2.cursor_col), (9, 10), "切开的 ESC A 必须仍生效");
    t2.process(b"\x1bC");
    assert_eq!((t2.cursor_row, t2.cursor_col), (9, 11), "下一段接着挪");
}

#[test]
fn other_terminal_types_ignore_the_vt52_codes() {
    // 非 VT52 家族不认这一套：`A` / `B` / `C` 直接丢掉，光标一步都不挪。
    // `ESC D` 是 VT100 的 IND（换行加滚动），vte 按真语义实现它，单独断言在下面。
    for term in [
        TerminalType::Vt100,
        TerminalType::Vt220,
        TerminalType::Xterm,
        TerminalType::Xterm256,
        TerminalType::Ansi,
        TerminalType::Dumb,
    ] {
        for seq in [b"\x1bA", b"\x1bB", b"\x1bC"] {
            assert_eq!(
                move_cursor(term, seq),
                (10, 10),
                "{} 收到 {:?} 不该挪光标",
                term.as_str(),
                seq
            );
        }
    }
    // `ESC D`（IND）：非 VT52 的语义是换行，光标真的下移一行。钉在这里免得哪天
    // 误把它改成 VT52 的左移。
    for term in [TerminalType::Vt100, TerminalType::Xterm256] {
        assert_eq!(
            move_cursor(term, b"\x1bD"),
            (11, 10),
            "{} 的 ESC D 是 IND",
            term.as_str()
        );
    }
}

#[test]
fn vt52_leftover_escape_sequences_still_work() {
    // 改写只动 `ESC A..D`，别的 `ESC` 序列（`ESC =` / `ESC c`）要原样放行。
    let mut t = typed(TerminalType::Vt52);
    t.process(b"\x1b=");
    assert!(t.application_keypad_keys, "ESC = 必须仍置位 DECNKM");
    t.process(b"\x1b>");
    assert!(!t.application_keypad_keys, "ESC > 必须仍复位 DECNKM");
    // `ESC c` 不是光标码，必须原样交给 `vte`：笔态与鼠标档位都要复位。
    t.process(b"\x1b[31m\x1b[?1003h\x1b=");
    assert!(t.application_keypad_keys);
    t.process(b"\x1bc");
    assert!(!t.application_keypad_keys, "ESC c 必须仍复位 DECNKM");
    // 光标码与别的 `ESC` 序列混在一批里时，两样都要照旧。
    let mut t2 = typed(TerminalType::Vt52);
    t2.process(b"\x1b[11;11H\x1b=\x1bA\x1bD");
    assert!(t2.application_keypad_keys, "混批里的 ESC = 必须仍生效");
    assert_eq!((t2.cursor_row, t2.cursor_col), (9, 9), "混批里的 ESC A / ESC D 必须仍生效");
}

/// 不支持鼠标报告的终端不接受这一整族模式。
#[test]
fn mouse_reporting_is_refused_by_types_that_cannot_report() {
    for term in [
        TerminalType::Dumb,
        TerminalType::Ansi,
        TerminalType::Vt100,
        TerminalType::Vt102,
    ] {
        // 把三种档位与两种编码都点一遍：没有一个能开起来。
        for seq in [
            b"\x1b[?1000h",
            b"\x1b[?1002h",
            b"\x1b[?1003h",
            b"\x1b[?1005h",
            b"\x1b[?1006h",
            b"\x1b[?1015h",
        ] {
            let mut t = typed(term);
            t.process(seq);
            assert!(
                !t.mouse_reporting,
                "{} 收到 {:?} 后 mouse_reporting 必须仍为 false",
                term.as_str(),
                seq
            );
            assert_eq!(
                t.snapshot(1).mouse_mode,
                MouseMode::Off,
                "{} 的档位必须停在 Off",
                term.as_str()
            );
        }
    }
}

#[test]
fn mouse_reporting_still_works_where_the_terminal_can_report() {
    let mut t = typed(TerminalType::Xterm256);
    assert!(!t.mouse_reporting, "出厂必须关着");
    t.process(b"\x1b[?1000h");
    assert!(t.mouse_reporting, "xterm-256color 收到 ?1000h 必须接受");
    assert_eq!(t.snapshot(1).mouse_mode, MouseMode::Clicks);
    t.process(b"\x1b[?1000l");
    assert!(!t.mouse_reporting, "?1000l 必须关掉");
}
