//! 终端类型（`TERM` 值）与其能力位。
//!
//! # 为什么这是一个类型而不是一个字符串
//!
//! 会话配置里的 `term` 是一个字符串（`xterm-256color` 之类），它有两个用途：
//! 一是对远端申报「我是谁」（PTY 的 `TERM=` 环境变量、SSH 的 `env` 请求），
//! 二是决定**本地这一端发什么字节**——F1 是 `ESC O P` 还是 `CSI 29~`，方向键在
//! 应用光标模式下是 `ESC O A` 还是 `ESC [ A`，小键盘在应用档位是 `ESC O q` 还是
//! 数字 `1`。
//!
//! 这两件事过去只用字符串做了第一件，第二件完全靠调用方自己猜：于是选了
//! `vt52` 的会话发出去的仍然是 xterm 的按键字节，远端按自己的 terminfo 绑键，
//! 收到的序列它不认——按键看起来「没反应」，而且什么错误都没有。
//!
//! 本模块把字符串变成类型（[`TerminalType`]），能力位集中在这里，
//! 按键预设见 [`crate::keymap`]，内核的 DECNKM / DA 应答读这里。
//!
//! # 键表来源
//!
//! 终端类型名称与 terminfo 的键表是公开事实（见 `README.md` 的 clean-room 边界），
//! 本机 `infocmp -1 <term>` 实测得出，逐项钉在 `keymap_tests.rs` 里。
//! 远端机器可能**没有** `vt340` / `vt420` / `vt520` 的 terminfo 条目——那是远端的事：
//! 用户选了类型，我们按该类型的按键预设发字节，不再退回默认的 xterm 档位。

/// 与 `crate::config::TERM_TYPES` 一一对应的终端类型。
///
/// 变体名去掉 terminfo 串里的 `-`（`xterm-256color` → [`Xterm256`]）：
/// Rust 标识符不能带连字符，而 `as_str()` 仍然给出真正的 `TERM` 值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalType {
    Vt52,
    Vt100,
    Vt102,
    Vt220,
    Vt320,
    /// Sixel 图形机型。本片只登记类型与能力位，不实现 Sixel 图形。
    Vt340,
    Vt420,
    Vt520,
    Ansi,
    Linux,
    Screen,
    Screen256,
    Tty,
    /// 无图形、无特殊键、无颜色：`dumb` 的按键预设整张是空的。
    Dumb,
    Xterm,
    /// 默认类型（与 `config::DEFAULT_TERM` 一致）。
    Xterm256,
}

impl Default for TerminalType {
    fn default() -> Self {
        Self::Xterm256
    }
}

impl TerminalType {
    /// 颜色深度（调色板项数；24 位色用 256 以上的值区分）。
    pub fn colors(self) -> u16 {
        match self {
            Self::Xterm256 | Self::Screen256 | Self::Linux => 256,
            Self::Vt52 | Self::Dumb => 0,
            Self::Vt100 | Self::Vt102 | Self::Vt220 | Self::Vt320 | Self::Vt340
            | Self::Vt420 | Self::Vt520 | Self::Ansi | Self::Screen | Self::Xterm
            | Self::Tty => 8,
        }
    }

    /// 最大颜色数（调色板项数；24 位真彩色按 `1 << 24` 计）。
    ///
    /// 用于 `COLORTERM` 门控：0 色（无颜色）、4 色（Sixel 调色板）、8 色
    /// 都不设 `COLORTERM`；256 色及以上（含真彩色）设 `COLORTERM=truecolor`。
    ///
    /// 与 [`Self::colors`] 的分工：`colors` 是能力位（早期 VT 一律 8），
    /// `max_colours` 按机型细化——VT52/220/320 单色、VT340/420/520 的 Sixel
    /// 调色板只有 4 色、现代 xterm / screen / linux 支持真彩色。
    pub fn max_colours(self) -> usize {
        match self {
            // 无颜色：最原始的机型与 `dumb`。
            Self::Vt52 | Self::Vt220 | Self::Vt320 | Self::Dumb => 0,
            // 早期 ANSI：8 色。
            Self::Vt100 | Self::Vt102 | Self::Ansi | Self::Tty => 8,
            // Sixel 机型：4 色调色板。
            Self::Vt340 | Self::Vt420 | Self::Vt520 => 4,
            // 现代终端：256 色 / 真彩色。
            Self::Linux | Self::Screen | Self::Screen256 | Self::Xterm | Self::Xterm256 => 1 << 24,
        }
    }
    /// 是否支持 DEC 私有模式（`CSI ? Ps h/l`）。VT52 家族只认自己的语法，
    /// `dumb` / `tty` 什么都不认。
    pub fn has_dec_private_modes(self) -> bool {
        !matches!(self, Self::Vt52 | Self::Dumb | Self::Tty)
    }

    /// 是否认识 `DECCKM`（`CSI ? 1 h/l`，方向键 Normal / Application 两档）。
    /// VT52 自成家族（方向键恒为 `ESC A..D`），`ansi` / `dumb` / `tty` 没有该模式。
    pub fn supports_cursor_keys_mode(self) -> bool {
        matches!(
            self,
            Self::Vt100
                | Self::Vt102
                | Self::Vt220
                | Self::Vt320
                | Self::Vt340
                | Self::Vt420
                | Self::Vt520
                | Self::Linux
                | Self::Screen
                | Self::Screen256
                | Self::Xterm
                | Self::Xterm256
        )
    }

    /// 是否认识 `DECNKM`（`ESC =` / `ESC >`，小键盘 Normal / Application 两档）。
    /// 小键盘预设存在的类型才有这两档——`ansi` / `dumb` / `tty` 的表里根本没有小键盘。
    pub fn supports_keypad_mode(self) -> bool {
        self.keypad_preset()
    }

    /// 是否是纯 VT52 语法家族：方向键与小键盘都走 `ESC X`，不受 DECCKM / DECNKM 影响。
    pub fn is_vt52_family(self) -> bool {
        matches!(self, Self::Vt52)
    }

    /// 是否有 F1–F12 预设。`VT52` 没有功能键；`dumb` / `ansi` / `tty` 的表里没有。
    pub fn has_function_keys(self) -> bool {
        matches!(
            self,
            Self::Vt100
                | Self::Vt102
                | Self::Vt220
                | Self::Vt320
                | Self::Vt340
                | Self::Vt420
                | Self::Vt520
                | Self::Linux
                | Self::Screen
                | Self::Screen256
                | Self::Xterm
                | Self::Xterm256
        )
    }

    /// 是否有数字小键盘预设。
    ///
    /// 与 `keymap` 的表同源（委托过去），不在这边再抄一份名单：抄了就会与
    /// 键表漂移，而「vt52 没有小键盘」这类断言恰恰要钉死在那张表上。
    pub fn keypad_preset(self) -> bool {
        crate::keymap::has_keypad(self)
    }
}

/// `TERM` 字符串 → 类型。大小写不敏感；认不出来回落到默认（[`TerminalType::Xterm256`]，
/// 与 `config::DEFAULT_TERM` 一致）。
pub fn from_term(s: &str) -> TerminalType {
    all().into_iter().find(|&t| t.as_str().eq_ignore_ascii_case(s.trim())).unwrap_or_default()
}

/// 所有终端类型，顺序与 `from_term` 的查找顺序一致。
pub fn all() -> [TerminalType; 16] {
    [
        TerminalType::Vt52,
        TerminalType::Vt100,
        TerminalType::Vt102,
        TerminalType::Vt220,
        TerminalType::Vt320,
        TerminalType::Vt340,
        TerminalType::Vt420,
        TerminalType::Vt520,
        TerminalType::Ansi,
        TerminalType::Linux,
        TerminalType::Screen,
        TerminalType::Screen256,
        TerminalType::Tty,
        TerminalType::Dumb,
        TerminalType::Xterm,
        TerminalType::Xterm256,
    ]
}

impl TerminalType {
    /// `TERM` 值（下拉框显示的那串）。与 `config::TERM_TYPES` 一一对应。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vt52 => "vt52",
            Self::Vt100 => "vt100",
            Self::Vt102 => "vt102",
            Self::Vt220 => "vt220",
            Self::Vt320 => "vt320",
            Self::Vt340 => "vt340",
            Self::Vt420 => "vt420",
            Self::Vt520 => "vt520",
            Self::Ansi => "ansi",
            Self::Linux => "linux",
            Self::Screen => "screen",
            Self::Screen256 => "screen-256color",
            Self::Tty => "tty",
            Self::Dumb => "dumb",
            Self::Xterm => "xterm",
            Self::Xterm256 => "xterm-256color",
        }
    }
}
