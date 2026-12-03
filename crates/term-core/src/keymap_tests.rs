//! `keymap` 的字节级测试：把 terminfo / DEC 公开参考表逐格钉死。
//!
//! 每类终端 × {方向键 Normal/Application, F1, F5, Home, End, PgUp, PgDn,
//! Insert, 小键盘 1 / Enter / `/`}，外加「vt220 打开 DECCKM 之后方向键仍是
//! `ESC [ A`」这条与现有代码最直接的差别。

use crate::keymap::{has_keypad, key_bytes_for};
use crate::term_type::TerminalType;

fn kb(term: TerminalType, name: &str) -> Option<String> {
    key_bytes_for(term, name, false, false)
}
fn kb_app(term: TerminalType, name: &str) -> Option<String> {
    key_bytes_for(term, name, true, true)
}

/// 方向键两档。`DECCKM` 只改方向键；vt52 自成家族。
#[test]
fn arrows_follow_type_and_decckm() {
    // vt52：两档都是 `ESC A..D`。
    for app in [false, true] {
        assert_eq!(key_bytes_for(TerminalType::Vt52, "up", app, false).as_deref(), Some("\x1bA"));
        assert_eq!(key_bytes_for(TerminalType::Vt52, "down", app, false).as_deref(), Some("\x1bB"));
        assert_eq!(key_bytes_for(TerminalType::Vt52, "left", app, false).as_deref(), Some("\x1bD"));
        assert_eq!(key_bytes_for(TerminalType::Vt52, "right", app, false).as_deref(), Some("\x1bC"));
    }
    // vt100 / vt102：两档都是 SS3。
    for app in [false, true] {
        assert_eq!(key_bytes_for(TerminalType::Vt100, "up", app, false).as_deref(), Some("\x1bOA"));
    }
    // xterm-256color：Normal = CSI，Application = SS3（现有代码的既有行为）。
    assert_eq!(kb(TerminalType::Xterm256, "up").as_deref(), Some("\x1b[A"));
    assert_eq!(key_bytes_for(TerminalType::Xterm256, "up", true, false).as_deref(), Some("\x1bOA"));
    // **vt220：打开 DECCKM 之后方向键仍是 `ESC [ A`**（与现有代码最直接的差别）。
    assert_eq!(key_bytes_for(TerminalType::Vt220, "up", false, false).as_deref(), Some("\x1b[A"));
    assert_eq!(key_bytes_for(TerminalType::Vt220, "up", true, false).as_deref(), Some("\x1b[A"));
    // vt420 / vt520：同上，两档都是 CSI。
    assert_eq!(key_bytes_for(TerminalType::Vt420, "up", true, false).as_deref(), Some("\x1b[A"));
    // dumb：没有方向键。
    assert_eq!(kb(TerminalType::Dumb, "up"), None);
}

/// 功能键：类型决定「F1 是不是 SS3」「F5 是哪一串」。
#[test]
fn function_keys_follow_type() {
    // F1：除 ansi/dumb/vt52 外都是 SS3 P。
    assert_eq!(kb(TerminalType::Xterm256, "f1").as_deref(), Some("\x1bOP"));
    assert_eq!(kb(TerminalType::Vt100, "f1").as_deref(), Some("\x1bOP"));
    assert_eq!(kb(TerminalType::Vt220, "f1").as_deref(), Some("\x1bOP"));
    // F5：xterm = CSI 15~；vt100 = SS3 t；vt220 = None（terminfo 没有 kf5）；
    // vt420 = CSI 17~；linux = CSI [ E。
    assert_eq!(kb(TerminalType::Xterm256, "f5").as_deref(), Some("\x1b[15~"));
    assert_eq!(kb(TerminalType::Vt100, "f5").as_deref(), Some("\x1bOt"));
    assert_eq!(kb(TerminalType::Vt220, "f5"), None, "vt220 没有 kf5，必须返回 None 而不是退回 xterm");
    assert_eq!(kb(TerminalType::Vt420, "f5").as_deref(), Some("\x1b[17~"));
    assert_eq!(kb(TerminalType::Linux, "f5").as_deref(), Some("\x1b[[E"));
    // vt100 的 F10 = SS3 x（terminfo），F11/F12 没有 → None。
    assert_eq!(kb(TerminalType::Vt100, "f10").as_deref(), Some("\x1bOx"));
    assert_eq!(kb(TerminalType::Vt100, "f11"), None);
}

/// 编辑键（6 键编辑小键盘）：**不随 DECNKM 变**，只随类型。
#[test]
fn editing_keys_follow_type_not_decnkm() {
    // vt220 起有编辑键；vt100/vt52 没有。
    for app in [false, true] {
        assert_eq!(key_bytes_for(TerminalType::Vt220, "home", false, app).as_deref(), Some("\x1b[1~"));
        assert_eq!(key_bytes_for(TerminalType::Vt220, "end", false, app).as_deref(), Some("\x1b[4~"));
        assert_eq!(key_bytes_for(TerminalType::Vt220, "insert", false, app).as_deref(), Some("\x1b[2~"));
        assert_eq!(key_bytes_for(TerminalType::Vt220, "delete", false, app).as_deref(), Some("\x1b[3~"));
        assert_eq!(key_bytes_for(TerminalType::Vt220, "pageup", false, app).as_deref(), Some("\x1b[5~"));
        assert_eq!(key_bytes_for(TerminalType::Vt220, "pagedown", false, app).as_deref(), Some("\x1b[6~"));
    }
    // xterm-256color：Home/End 是 `CSI H` / `CSI F`（与 keys::key_bytes 既有行为一致）。
    assert_eq!(kb(TerminalType::Xterm256, "home").as_deref(), Some("\x1b[H"));
    assert_eq!(kb(TerminalType::Xterm256, "end").as_deref(), Some("\x1b[F"));
    // vt420 的 Home = CSI 1~（terminfo），不是 xterm 的 CSI H。
    assert_eq!(kb(TerminalType::Vt420, "home").as_deref(), Some("\x1b[1~"));
    // ansi 只有 Home = CSI H，没有 End / PgUp。
    assert_eq!(kb(TerminalType::Ansi, "home").as_deref(), Some("\x1b[H"));
    assert_eq!(kb(TerminalType::Ansi, "end"), None);
    // dumb 没有编辑键。
    assert_eq!(kb(TerminalType::Dumb, "home"), None);
}

/// 数字小键盘：Normal 档发字面字符，Application 档发该类型的转义。
#[test]
fn keypad_follows_type_and_decnkm() {
    // xterm-256color：Normal = 字面数字；Application = SS3 字母 / CSI。
    assert_eq!(kb(TerminalType::Xterm256, "keypad 1").as_deref(), Some("1"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad 1").as_deref(), Some("\x1bOF"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad 5").as_deref(), Some("\x1bOE"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad 7").as_deref(), Some("\x1bOH"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad 9").as_deref(), Some("\x1b[5~"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad 0").as_deref(), Some("\x1b[2~"));
    // 运算符：Normal = 字面，Application = SS3。
    assert_eq!(kb(TerminalType::Xterm256, "keypad+").as_deref(), Some("+"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad+").as_deref(), Some("\x1bOk"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypad/").as_deref(), Some("\x1bOo"));
    // 小键盘 Enter：Normal = CR，Application = kent。
    assert_eq!(kb(TerminalType::Xterm256, "keypadenter").as_deref(), Some("\r"));
    assert_eq!(kb_app(TerminalType::Xterm256, "keypadenter").as_deref(), Some("\x1bOM"));

    // vt100：terminfo 只给了 0/6/7/8/9 与 kent；1..5 不发（不替它编）。
    assert_eq!(kb_app(TerminalType::Vt100, "keypad 7").as_deref(), Some("\x1bOq"));
    assert_eq!(kb_app(TerminalType::Vt100, "keypad 8").as_deref(), Some("\x1bOr"));
    assert_eq!(kb_app(TerminalType::Vt100, "keypad 9").as_deref(), Some("\x1bOs"));
    assert_eq!(kb_app(TerminalType::Vt100, "keypad 1"), None);
    assert_eq!(kb(TerminalType::Vt100, "keypad 1").as_deref(), Some("1"), "Normal 档照发字面数字");

    // vt320：数字键 1/3/5/7/9 是 vt320 自己的 SS3 字母。
    assert_eq!(kb_app(TerminalType::Vt320, "keypad 1").as_deref(), Some("\x1bOq"));
    assert_eq!(kb_app(TerminalType::Vt320, "keypad 3").as_deref(), Some("\x1bOs"));
    assert_eq!(kb_app(TerminalType::Vt320, "keypad 5").as_deref(), Some("\x1bOu"));
    assert_eq!(kb_app(TerminalType::Vt320, "keypad 7").as_deref(), Some("\x1bOw"));
    assert_eq!(kb_app(TerminalType::Vt320, "keypad 9").as_deref(), Some("\x1bOy"));

    // vt52 没有小键盘键。
    assert_eq!(kb(TerminalType::Vt52, "keypad 1"), None);
    // dumb 也没有。
    assert_eq!(kb(TerminalType::Dumb, "keypad 1"), None);
}

/// 基础控制字符与类型无关；表里没有的键不退回 xterm 档位。
#[test]
fn basics_are_type_independent_and_missing_is_none() {
    for t in [TerminalType::Vt52, TerminalType::Dumb, TerminalType::Ansi] {
        assert_eq!(kb(t, "enter").as_deref(), Some("\r"), "{} 的 Enter", t.as_str());
        assert_eq!(kb(t, "tab").as_deref(), Some("\t"), "{} 的 Tab", t.as_str());
        assert_eq!(kb(t, "backspace").as_deref(), Some("\x7f"), "{} 的 Backspace", t.as_str());
    }
    // vt220 的 F5 是 None，而不是退回 xterm 的 CSI 15~（本模块要修的核心 bug）。
    assert_eq!(kb(TerminalType::Vt220, "f5"), None);
    // dumb / tty / ansi 没有 F1。
    assert_eq!(kb(TerminalType::Dumb, "f1"), None);
    assert_eq!(kb(TerminalType::Tty, "f1"), None);
    assert_eq!(kb(TerminalType::Ansi, "f1"), None);
}

/// `has_keypad` 与键表同源：vt52 / ansi / tty / dumb 没有，DEC 系有。
#[test]
fn has_keypad_matches_the_type_tables() {
    assert!(!has_keypad(TerminalType::Vt52));
    assert!(has_keypad(TerminalType::Vt100));
    assert!(has_keypad(TerminalType::Vt220));
    assert!(has_keypad(TerminalType::Vt320));
    assert!(has_keypad(TerminalType::Xterm256));
    assert!(!has_keypad(TerminalType::Ansi));
    assert!(!has_keypad(TerminalType::Dumb));
    assert!(!has_keypad(TerminalType::Tty));
}

/// 大小写与分隔符归一：`KEYPAD 1` / `KeyPad 1` 与 `keypad 1` 同键。
#[test]
fn names_are_case_and_separator_insensitive() {
    assert_eq!(kb(TerminalType::Xterm256, "KEYPAD 1"), kb(TerminalType::Xterm256, "keypad 1"));
    assert_eq!(kb(TerminalType::Xterm256, "KeyPad 1"), kb(TerminalType::Xterm256, "keypad 1"));
    // `keypad_1` 的 `_` 归一成 `+`，变成 `keypad+1`，不是小键盘键名 → 与 `keypad 1` 不同。
    assert_ne!(kb(TerminalType::Xterm256, "keypad_1"), kb(TerminalType::Xterm256, "keypad 1"));
    assert_eq!(kb(TerminalType::Xterm256, "PgUp"), kb(TerminalType::Xterm256, "pageup"));
    assert_eq!(kb(TerminalType::Xterm256, "SHIFT+TAB"), kb(TerminalType::Xterm256, "shift+tab"));
}
