//! `vt` 内核的 DECNKM 与按类型的 DA 应答测试。
//!
//! 一个主题一个文件（仓库规矩），这里专门钉三件事：
//! 1. `ESC =` / `ESC >` 真的改 `application_keypad_keys`（DECKPAM / DECKPNM）；
//! 2. `ESC c`（RIS）把 DECNKM 复位；
//! 3. `identify_terminal` 按 `TerminalType` 回答不同的 DA 串，且默认
//!    （xterm-256color）逐字节不变。

use crate::term_type::TerminalType;
use crate::vt::Terminal;

fn feed(input: &str) -> Terminal {
    let mut t = Terminal::new(80, 24, 100);
    t.process(input.as_bytes());
    t
}

/// `ESC =` 置位 DECNKM；`ESC >` 复位；`ESC c` 复位。
#[test]
fn esc_equals_and_greater_toggle_keypad_mode() {
    let mut t = Terminal::new(80, 24, 100);
    assert!(!t.application_keypad_keys, "出厂必须是 Normal（numeric）档");

    t.process(b"\x1b=");
    assert!(t.application_keypad_keys, "ESC = (DECKPAM) 必须置位");

    t.process(b"\x1b>");
    assert!(!t.application_keypad_keys, "ESC > (DECKPNM) 必须复位");

    // RIS 全量复位。
    t.process(b"\x1b=");
    assert!(t.application_keypad_keys);
    t.process(b"\x1bc");
    assert!(!t.application_keypad_keys, "ESC c 必须把 DECNKM 复位");
}

/// DECNKM 与 DECCKM 互不影响：DECCKM 只改方向键档位，不碰小键盘。
#[test]
fn dec_nkm_is_independent_of_decckm() {
    let mut t = Terminal::new(80, 24, 100);
    // 打开 DECCKM（CSI ? 1 h）：方向键档位变，小键盘不变。
    t.process(b"\x1b[?1h");
    assert!(t.application_cursor_keys);
    assert!(!t.application_keypad_keys, "DECCKM 不该动 DECNKM");

    // 打开 DECNKM：小键盘变，方向键档位不变。
    t.process(b"\x1b=");
    assert!(t.application_keypad_keys);
    assert!(t.application_cursor_keys, "DECNKM 不该动 DECCKM");
}

/// 按类型的 DA 应答：默认串必须逐字节不变（金样本 / 既有测试钉住它）。
#[test]
fn da_answer_follows_terminal_type_and_default_is_unchanged() {
    // 默认（出厂）类型是 xterm-256color：今天的串，逐字节不变。
    let mut t = feed("\x1b[c");
    let reply = String::from_utf8(t.take_replies()).unwrap();
    assert_eq!(reply, "\x1b[?62;1;2;6;9;15;18;21;22c");

    // 按类型分档。
    let da_for = |term: TerminalType| {
        let mut t = Terminal::new(80, 24, 100);
        t.set_term_type(term);
        t.process(b"\x1b[c");
        String::from_utf8(t.take_replies()).unwrap()
    };
    assert_eq!(da_for(TerminalType::Vt52), "\x1b[?1c");
    assert_eq!(da_for(TerminalType::Vt100), "\x1b[?6c");
    assert_eq!(da_for(TerminalType::Vt102), "\x1b[?6c");
    assert_eq!(da_for(TerminalType::Vt220), "\x1b[?62;1c");
    assert_eq!(da_for(TerminalType::Vt320), "\x1b[?62;1c");
    assert_eq!(da_for(TerminalType::Vt340), "\x1b[?62;1;4c");
    assert_eq!(da_for(TerminalType::Vt420), "\x1b[?62;1;4c");
    assert_eq!(da_for(TerminalType::Vt520), "\x1b[?62;1;4c");
    // xterm 家族保持今天的串。
    assert_eq!(da_for(TerminalType::Xterm), "\x1b[?62;1;2;6;9;15;18;21;22c");
    assert_eq!(da_for(TerminalType::Xterm256), "\x1b[?62;1;2;6;9;15;18;21;22c");
    assert_eq!(da_for(TerminalType::Linux), "\x1b[?62;1;2;6;9;15;18;21;22c");
    assert_eq!(da_for(TerminalType::Screen), "\x1b[?62;1;2;6;9;15;18;21;22c");
    assert_eq!(da_for(TerminalType::Screen256), "\x1b[?62;1;2;6;9;15;18;21;22c");
}

/// DA2（`CSI > c`）：按类型回「型号 + 固件版本」，VT100 系沉默。
///
/// DA1 报能力集（上面那个测试），DA2 报型号——两档都按 [`TerminalType`] 分。
/// 这里逐类型钉住 DA2 的字节，含「VT100 系不回」这条沉默语义。
#[test]
fn da2_answer_follows_terminal_type_and_vt100_family_is_silent() {
    // `_` 参数是 vte 0.15 传的 CSI 中间字符：`CSI > c` 传 `Some('>')`。
    let da2_for = |term: TerminalType| {
        let mut t = Terminal::new(80, 24, 100);
        t.set_term_type(term);
        t.process(b"\x1b[>0c");
        String::from_utf8(t.take_replies()).unwrap()
    };
    // VT100 系没有 DA2：真终端对 `CSI > c` 沉默，我们也不回。
    assert_eq!(da2_for(TerminalType::Vt52), "");
    assert_eq!(da2_for(TerminalType::Vt100), "");
    assert_eq!(da2_for(TerminalType::Vt102), "");
    // VT220 系回型号 0（VT220 及其后代）。
    assert_eq!(da2_for(TerminalType::Vt220), "\x1b[>0;0;0c");
    assert_eq!(da2_for(TerminalType::Vt320), "\x1b[>0;0;0c");
    assert_eq!(da2_for(TerminalType::Vt340), "\x1b[>0;0;0c");
    assert_eq!(da2_for(TerminalType::Vt420), "\x1b[>0;0;0c");
    assert_eq!(da2_for(TerminalType::Vt520), "\x1b[>0;0;0c");
    // xterm 家族报 `> 41; 337; 0 c`（41 = xterm class，337 = patch level）。
    assert_eq!(da2_for(TerminalType::Xterm), "\x1b[>41;337;0c");
    assert_eq!(da2_for(TerminalType::Xterm256), "\x1b[>41;337;0c");
    assert_eq!(da2_for(TerminalType::Ansi), "\x1b[>41;337;0c");
    assert_eq!(da2_for(TerminalType::Dumb), "\x1b[>41;337;0c");
}
