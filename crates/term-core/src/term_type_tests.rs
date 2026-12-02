//! `term_type` 的测试：类型往返、未知串回落、能力位、默认值。
//!
//! 按仓库规矩，一个主题一个 `*_tests.rs`，文件内函数数量尽量少。
//! 能力位断言直接钉在本模块的语义上：颜色深度、DECCKM / DECNKM 支持、
//! VT52 家族、功能键、小键盘。

use crate::config;
use crate::term_type::{all, from_term, TerminalType};

#[test]
fn term_types_roundtrip_and_default() {
    // `config::TERM_TYPES` 的每个串 `from_term` 之后 `as_str` 回来等于原串。
    for &s in &config::TERM_TYPES {
        let t = from_term(s);
        assert_eq!(t.as_str(), s, "TERM_TYPES 里 {s} 的往返不一致");
    }
    // 认不出的串回落默认（与 `DEFAULT_TERM` 一致）。
    let t = from_term("not-a-terminal");
    assert_eq!(t, TerminalType::Xterm256);
    assert_eq!(t.as_str(), config::DEFAULT_TERM);
    // Default 与今天等价。
    assert_eq!(TerminalType::default(), TerminalType::Xterm256);
    // 大小写不敏感、首尾空白忽略。
    assert_eq!(from_term(" VT100 "), TerminalType::Vt100);
}

#[test]
fn capability_bits_match_the_type_tables() {
    // 每个类型都有 as_str，且两两不同（类型名是唯一键）。
    let mut seen: Vec<&str> = Vec::new();
    for t in all() {
        assert!(!seen.contains(&t.as_str()), "{} 重复", t.as_str());
        seen.push(t.as_str());
    }


    // VT52：独立语法家族，无 DEC 私有模式、无 DECCKM、无功能键。
    assert!(TerminalType::Vt52.is_vt52_family());
    assert!(!TerminalType::Vt52.has_dec_private_modes());
    assert!(!TerminalType::Vt52.supports_cursor_keys_mode());
    assert!(!TerminalType::Vt52.has_function_keys());
    // vt52 的 terminfo 条目没有小键盘键。
    assert!(!TerminalType::Vt52.keypad_preset());

    // DEC 系主流：有 DECCKM / DEC 私有模式 / 功能键。
    for t in [
        TerminalType::Vt100,
        TerminalType::Vt102,
        TerminalType::Vt220,
        TerminalType::Vt320,
        TerminalType::Vt340,
        TerminalType::Vt420,
        TerminalType::Vt520,
        TerminalType::Xterm,
        TerminalType::Xterm256,
    ] {
        assert!(t.has_dec_private_modes(), "{} 该有 DEC 私有模式", t.as_str());
        assert!(t.supports_cursor_keys_mode(), "{} 该有 DECCKM", t.as_str());
        assert!(t.has_function_keys(), "{} 该有功能键", t.as_str());
    }

    // xterm 家族 + DEC 系有数字小键盘；ansi / tty / dumb 没有。
    for t in [
        TerminalType::Vt100,
        TerminalType::Vt102,
        TerminalType::Vt220,
        TerminalType::Vt320,
        TerminalType::Vt340,
        TerminalType::Vt420,
        TerminalType::Vt520,
        TerminalType::Linux,
        TerminalType::Screen,
        TerminalType::Screen256,
        TerminalType::Xterm,
        TerminalType::Xterm256,
    ] {
        assert!(t.keypad_preset(), "{} 该有小键盘预设", t.as_str());
    }
    for t in [TerminalType::Ansi, TerminalType::Tty, TerminalType::Dumb] {
        assert!(!t.keypad_preset(), "{} 不该有小键盘预设", t.as_str());
    }

    // 颜色深度。
    assert_eq!(TerminalType::Xterm256.colors(), 256);
    assert_eq!(TerminalType::Screen256.colors(), 256);
    assert_eq!(TerminalType::Linux.colors(), 256);
    assert_eq!(TerminalType::Xterm.colors(), 8);
    assert_eq!(TerminalType::Vt100.colors(), 8);
    assert_eq!(TerminalType::Dumb.colors(), 0);
}

#[test]
fn max_colours_pins_every_type() {
    // 无颜色：最原始机型与 dumb。
    for t in [TerminalType::Vt52, TerminalType::Vt220, TerminalType::Vt320, TerminalType::Dumb] {
        assert_eq!(t.max_colours(), 0, "{} 该无颜色", t.as_str());
    }
    // 早期 ANSI：8 色。
    for t in [TerminalType::Vt100, TerminalType::Vt102, TerminalType::Ansi, TerminalType::Tty] {
        assert_eq!(t.max_colours(), 8, "{} 该 8 色", t.as_str());
    }
    // Sixel 机型：4 色调色板。
    for t in [TerminalType::Vt340, TerminalType::Vt420, TerminalType::Vt520] {
        assert_eq!(t.max_colours(), 4, "{} 该 4 色", t.as_str());
    }
    // 现代终端：真彩色。
    for t in [
        TerminalType::Linux,
        TerminalType::Screen,
        TerminalType::Screen256,
        TerminalType::Xterm,
        TerminalType::Xterm256,
    ] {
        assert_eq!(t.max_colours(), 1 << 24, "{} 该真彩色", t.as_str());
    }
}

