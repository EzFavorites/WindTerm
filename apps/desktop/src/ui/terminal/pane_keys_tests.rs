//! `pane_keys` 的字节级测试：`egui::Key` + 类型 + 两个 DEC 档位 → 期望字节。
//!
//! 不重跑整个 UI：这里只钉纯决策函数，门控条件在 `pane.rs`（另一片 worker
//! 领地），不在本文件的范围。
use super::pane_keys::{egui_key_name, key_bytes};
use term_core::term_type::TerminalType;
fn kb(key: egui::Key, term: TerminalType) -> Option<String> {
    key_bytes(key, term, false, false, 0, 0)
}

/// F1–F12 / Home / End / PgUp / PgDn / Insert 在 UI 里真的能发出去，
/// 且按终端类型给出正确的字节（本片最重要的可观察结果）。
#[test]
fn function_and_editing_keys_reach_the_pty() {
    // xterm-256color：F1 = SS3 P，F5 = CSI 15~，Home/End = CSI H/F。
    assert_eq!(kb(egui::Key::F1, TerminalType::Xterm256).as_deref(), Some("\x1bOP"));
    assert_eq!(kb(egui::Key::F5, TerminalType::Xterm256).as_deref(), Some("\x1b[15~"));
    assert_eq!(kb(egui::Key::F12, TerminalType::Xterm256).as_deref(), Some("\x1b[24~"));
    assert_eq!(kb(egui::Key::Home, TerminalType::Xterm256).as_deref(), Some("\x1b[H"));
    assert_eq!(kb(egui::Key::End, TerminalType::Xterm256).as_deref(), Some("\x1b[F"));
    assert_eq!(kb(egui::Key::PageUp, TerminalType::Xterm256).as_deref(), Some("\x1b[5~"));
    assert_eq!(kb(egui::Key::PageDown, TerminalType::Xterm256).as_deref(), Some("\x1b[6~"));
    assert_eq!(kb(egui::Key::Insert, TerminalType::Xterm256).as_deref(), Some("\x1b[2~"));

    // vt52：没有功能键、没有编辑键 → None（不退回 xterm 档位）。
    assert_eq!(kb(egui::Key::F1, TerminalType::Vt52), None);
    assert_eq!(kb(egui::Key::Home, TerminalType::Vt52), None);
    // vt220：F5 没有 → None；F1 = SS3 P。
    assert_eq!(kb(egui::Key::F5, TerminalType::Vt220), None);
    assert_eq!(kb(egui::Key::F1, TerminalType::Vt220).as_deref(), Some("\x1bOP"));
    // vt420：F5 = CSI 17~。
    assert_eq!(kb(egui::Key::F5, TerminalType::Vt420).as_deref(), Some("\x1b[17~"));
    // dumb：什么都不发。
    assert_eq!(kb(egui::Key::F1, TerminalType::Dumb), None);
    assert_eq!(kb(egui::Key::Home, TerminalType::Dumb), None);
}

/// 方向键走 `DECCKM` 档位，且按类型分家族（vt52 恒 `ESC A`，vt220 恒 `CSI A`）。
#[test]
fn arrows_follow_type_and_decckm() {
    assert_eq!(kb(egui::Key::ArrowUp, TerminalType::Xterm256).as_deref(), Some("\x1b[A"));
    assert_eq!(
        key_bytes(egui::Key::ArrowUp, TerminalType::Xterm256, true, false, 0, 0).as_deref(),
        Some("\x1bOA")
    );
    // vt220：即使 DECCKM 打开仍是 CSI。
    assert_eq!(
        key_bytes(egui::Key::ArrowUp, TerminalType::Vt220, true, false, 0, 0).as_deref(),
        Some("\x1b[A")
    );
    // vt52：两档都是 `ESC A`。
    assert_eq!(kb(egui::Key::ArrowUp, TerminalType::Vt52).as_deref(), Some("\x1bA"));
    // dumb：没有方向键。
    assert_eq!(kb(egui::Key::ArrowUp, TerminalType::Dumb), None);
}

/// 基础控制字符：Enter = CR，Tab = HT，Esc = ESC，与类型无关。
#[test]
fn basics_are_type_independent() {
    for t in [TerminalType::Xterm256, TerminalType::Vt52, TerminalType::Dumb] {
        assert_eq!(kb(egui::Key::Enter, t).as_deref(), Some("\r"), "{:?}", t);
        assert_eq!(kb(egui::Key::Tab, t).as_deref(), Some("\t"), "{:?}", t);
        assert_eq!(kb(egui::Key::Escape, t).as_deref(), Some("\x1b"), "{:?}", t);
    }
}

/// Backspace / Delete 走 config 覆盖（会话偏好），不是终端类型预设。
#[test]
fn backspace_and_delete_use_the_config_override() {
    // Automatic（0）：Backspace = DEL，Delete = ESC[3~。
    assert_eq!(kb(egui::Key::Backspace, TerminalType::Xterm256).as_deref(), Some("\x7f"));
    assert_eq!(kb(egui::Key::Delete, TerminalType::Xterm256).as_deref(), Some("\x1b[3~"));
    // mode 1 = BS，mode 2 = ESC[3~（Backspace）。
    assert_eq!(
        key_bytes(egui::Key::Backspace, TerminalType::Xterm256, false, false, 1, 0).as_deref(),
        Some("\x08")
    );
    assert_eq!(
        key_bytes(egui::Key::Delete, TerminalType::Xterm256, false, false, 0, 1).as_deref(),
        Some("\x08")
    );
    // 越界回落 Automatic。
    assert_eq!(
        key_bytes(egui::Key::Backspace, TerminalType::Xterm256, false, false, 9, 9).as_deref(),
        Some("\x7f")
    );
}

/// 小键盘数字：egui 不区分主排与 numpad，`Key::Num1` 不映射到 `keypad 1`
/// （否则 DECNKM Application 档下主排 `1` 会发 `ESC OF`）。它走 `Event::Text`。
#[test]
fn numpad_digits_are_not_distinguished_by_egui() {
    assert_eq!(egui_key_name(egui::Key::Num1), None);
    assert_eq!(egui_key_name(egui::Key::Plus), None);
    // 所以 `Key::Num1` 在 DECNKM Application 档也不发转义——由 Text 事件发字面。
    assert_eq!(kb(egui::Key::Num1, TerminalType::Xterm256), None);
}
