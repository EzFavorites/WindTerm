//! 终端键盘漏斗的**键名映射与字节决策**（纯函数，零 `egui` 状态）。
//!
//! `pane.rs` 只有 `&mut TerminalWindow` 与 `&mut Tab`，键盘事件要在那个借用下
//! 逐个转字节；这一层把「`egui::Key` + 终端类型 + 两个 DEC 档位 → 字节」的
//! 决策从 `pane.rs` 抽出来，让它在没有窗口的单测里也能钉死。门控条件（焦点、
//! 浮层可见性、只读、待粘贴）**原样留在 `pane.rs`**——那是另一片 worker 的
//! 领地，这里不碰。
//!
//! # 两档 DEC 模式的分工
//!
//! [`term_core::keymap::key_bytes_for`] 是唯一权威：终端类型决定「这枚键
//! 是哪一串」，`DECCKM` 只管方向键，`DECNKM` 只管小键盘。本文件只做
//! `egui::Key` → `keymap` 键名的翻译，以及 Backspace / Delete 的 config 覆盖
//! （那是会话级的用户偏好，不属于任何终端类型的预设）。
//!
//! # egui 0.29 的小键盘限制
//!
//! egui 0.29 把主排与小键盘的 `0`..`9`、`+ - / . ,` 收成**同一个**
//! `Key::Num0..9` / `Key::Plus` 等（`egui-winit` 把 winit 的 `location` 丢弃），
//! 无法区分。所以那些键不映射到 `keypad *`——否则在 DECNKM Application 档下
//! 主排敲 `1` 也会发出 `ESC OF`，普通终端不这样。它们走 `Event::Text`
//! （字面字符，DECNKM Normal 档的正确字节）；Application 档的 `keypad *`
//! 由脚本 / 桥接经 `keymap::key_bytes_for` 发（那里有名字、有档位）。
//! F1–F12 / Home / End / PgUp / PgDn / Insert 是 egui 里**唯一**的键，能区分，
//! 所以本片把它真正接到 `keymap`——这就是「让功能键发出去」的可观察结果。

use term_core::term_type::TerminalType;

/// `egui::Key` → `keymap` 的键名（`keys::known_names` 的拼写）。
///
/// 认不出的键（字母、数字、标点、F13+、Cmd 组合）返回 `None`：
/// 那类键走 `Event::Text`（macOS Option 也在那里给最终字符），或由上层
/// 的选区 / 补全判定先一步消费。
pub(crate) fn egui_key_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key as K;
    Some(match key {
        K::Enter => "enter",
        K::Backspace => "backspace",
        K::Delete => "delete",
        K::Tab => "tab",
        K::Escape => "esc",
        K::Space => "space",
        K::ArrowUp => "up",
        K::ArrowDown => "down",
        K::ArrowRight => "right",
        K::ArrowLeft => "left",
        K::Home => "home",
        K::End => "end",
        K::PageUp => "pageup",
        K::PageDown => "pagedown",
        K::Insert => "insert",
        K::F1 => "f1",
        K::F2 => "f2",
        K::F3 => "f3",
        K::F4 => "f4",
        K::F5 => "f5",
        K::F6 => "f6",
        K::F7 => "f7",
        K::F8 => "f8",
        K::F9 => "f9",
        K::F10 => "f10",
        K::F11 => "f11",
        K::F12 => "f12",
        // 数字与运算符（主排 + 小键盘共用 `Num*` / `Plus` / `Minus` / `Slash` /
        // `Period` / `Comma`；egui 没有 `Asterisk` 键）。egui 0.29 不区分小键盘，
        // `Event::Text` 会给最终字符，所以这里不映射。
        _ => return None,
    })
}

/// 一枚 `egui::Key` → 送往 PTY 的字节（`None` = 这帧什么都不写）。
///
/// Backspace / Delete 走会话配置覆盖（`backspace_sends` / `delete_sends`），
/// 其余键名走 `keymap::key_bytes_for` 按终端类型与两个 DEC 档位决定。
pub(crate) fn key_bytes(
    key: egui::Key,
    term: TerminalType,
    application_cursor_keys: bool,
    application_keypad_keys: bool,
    backspace_sends: usize,
    delete_sends: usize,
) -> Option<String> {
    // Backspace / Delete 的 config 覆盖优先：那是「用户想让它发什么」，不是
    // 终端类型的预设，`keymap` 的默认 `\x7f` / `ESC[3~` 只是 Automatic 那一档。
    match key {
        egui::Key::Backspace => {
            return Some(term_core::keys::backspace_bytes(backspace_sends).to_string())
        }
        egui::Key::Delete => {
            return Some(term_core::keys::delete_bytes(delete_sends).to_string())
        }
        _ => {}
    }
    let name = egui_key_name(key)?;
    term_core::keymap::key_bytes_for(
        term,
        name,
        application_cursor_keys,
        application_keypad_keys,
    )
}
