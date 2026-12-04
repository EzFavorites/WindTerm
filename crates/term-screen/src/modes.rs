//! 宿主控制入口：清屏、模式开关、TERM 声明、剪贴板应答。
//!
//! 这些方法都改变内核状态，但**不喂用户数据**——它们由宿主（会话菜单、
//! 配置面板、清屏命令）调用，而不是由远端字节流触发。集中在一处便于核对
//! 「宿主能改的到底有哪些」，也避免它们混进 `feed` 那条热路径里。

use term_core::term_type::TerminalType;

use crate::Screen;

impl Screen {
    /// 清屏（ED2 + 光标归位），与自研内核 `clear()` 同义。
    ///
    /// 用标准转义序列而不是直接改 Grid：上游的 Grid 没有公开的清屏入口，
    /// 而 `CSI 2J` 是它本来就要正确处理的东西——走同一条解析路径，
    /// 屏幕状态、`WRAPLINE`、模式位都会被一并维护。
    pub fn clear(&mut self) {
        self.feed(b"\x1b[2J\x1b[H");
    }

    /// 清历史，保留可见区（`CSI 3J`）。
    pub fn clear_scrollback(&mut self) {
        self.feed(b"\x1b[3J");
    }

    /// 清屏并清历史。
    pub fn clear_screen_and_scrollback(&mut self) {
        self.feed(b"\x1b[2J\x1b[3J\x1b[H");
    }

    /// 应答剪贴板查询（OSC 52 读请求）。
    ///
    /// 本期 OSC 52 已移出范围（见 `terminal-refactor-b-debt.md`），此处仅保留
    /// 接口形状：宿主拿到 `take_clipboard_query` 后调用本方法，空实现，
    /// 不会写出任何字节。启用 OSC 52 时在此把内容编码进 `replies`。
    pub fn answer_clipboard(&mut self, _text: &str) {}

    /// 设置自动换行（DECAWM）。
    ///
    /// 用 `CSI ?7h` / `CSI ?7l` 而不是直接改 `TermMode`：上游没有公开的
    /// `mode_mut()`，而这两个序列是 `TermMode::LINE_WRAP` 的正规入口。
    pub fn set_autowrap(&mut self, on: bool) {
        self.autowrap = on;
        self.feed(if on { b"\x1b[?7h" } else { b"\x1b[?7l" });
    }

    pub fn autowrap(&self) -> bool {
        self.autowrap
    }

    /// 设置应用光标键（DECSET 1）。
    ///
    /// 走 `CSI ?1h/l` 而不是改内部字段：真正决定按键编码的是上游
    /// `TermMode::APP_CURSOR`，这里只是它的正规写入入口。
    pub fn set_application_cursor_keys(&mut self, on: bool) {
        self.app_cursor_keys = on;
        self.feed(if on { b"\x1b[?1h" } else { b"\x1b[?1l" });
    }

    pub fn application_cursor_keys(&self) -> bool {
        self.app_cursor_keys
    }

    /// 设置应用小键盘（DECNKM，`ESC =` / `ESC >`）。
    pub fn set_application_keypad_keys(&mut self, on: bool) {
        self.app_keypad_keys = on;
        self.feed(if on { b"\x1b=" } else { b"\x1b>" });
    }

    pub fn application_keypad_keys(&self) -> bool {
        self.app_keypad_keys
    }

    /// 声明终端类型。
    ///
    /// 只存不改行为：本期范围已锁定 `xterm-256color` 单条主路径，上游的
    /// ANSI/VT 超集状态机对全部现代 TERM 都适用，区别只在 `$TERM` 环境变量
    /// （由 PTY 层注入）与 terminfo 声明。`vt52` 的 `ESC A..D` 语法不在本期。
    pub fn set_term_type(&mut self, t: TerminalType) {
        self.term_type = t;
    }

    pub fn term_type(&self) -> TerminalType {
        self.term_type
    }

}
