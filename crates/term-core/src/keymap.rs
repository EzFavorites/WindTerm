//! 每类终端的按键预设：**同一枚键，选了哪个终端类型就发哪个类型的字节**。
//!
//! # 三个模式位的分工（互相不影响）
//!
//! - **终端类型**决定「这一枚键是哪一串」：F5 是 `CSI 15~`（xterm）还是 `CSI 17~`
//!   （vt420），方向键是 `ESC [ A` 还是 `ESC O A` 还是 `ESC A`。
//! - **`DECCKM`（`application_cursor_keys`）只决定方向键**（vt52 除外：它自成家族，
//!   方向键恒为 `ESC A..D`）。
//! - **`DECNKM`（`application_keypad_keys`）只决定数字小键盘**：Normal 档发字面
//!   字符（`0`..`9`、`*`、`+`…），Application 档发该类型 terminfo 里那一串转义。
//!   程序要数字，就得发数字。
//!
//! # 两枚不随 DECNKM 变的小键盘键
//!
//! DEC 的公开参考明确写了 6 键编辑小键盘（Insert / Delete / Home / End / PgUp /
//! PgDn）「不受 DECCKM 或 DECKPNM / DECKPAM 影响」。所以这六个键进的是
//! [`Table`] 的 `home` / `end` / `insert` / `delete` / `pageup` / `pagedown` 字段，
//! 由类型的 terminfo 条目（`khome` / `kend` / `kich1` / `kdch1` / `kpp` / `knp`）
//! 给出，`application_keypad_keys` 对它们无效。
//!
//! # 表来源（逐格钉在 `keymap_tests.rs`）
//!
//! 1. `infocmp -1 <term>`：`kcuu1` / `ka1` / `kb2` / `kc1` / `ka3` / `kc3` /
//!    `kent` / `khome` / `kel` / `khome` / `kend` / `kpp` / `knp` / `kich1` /
//!    `kdch1` / `kf1..kf12` / `kcbt` / `kprv`；
//! 2. DEC / xterm 公开控制序列参考里两张表：「VT102 / VT220 application keypad」
//!    （数字小键盘的 Normal / Application 两档，以及每枚键在 VT100 上是否存在）
//!    与「VT220 6-key editing keypad」（上面那六个不受 DECNKM 影响的键）。
//!
//! # 表里没有的键：不发字节（`None`），**不**退回 xterm 档位
//!
//! 退回 xterm 档位正是本模块要修掉的那个 bug：选了 `vt100` 的会话按 F5，
//! 发出的 `CSI 15~` 是 vt220 之后才有的编码，VT100 的 terminfo 里根本没有它，
//! 远端读到的只是一个它不认识的序列，按键看起来「没反应」且毫无报错。
//! `None` 让调用方（UI）这一帧什么都不写，行为可观测、可解释。vt220 的 F5 是
//! 典型例子——它的 terminfo 里确实没有 `kf5`（VT220 把 F1–F5 留给了本机功能），
//! 于是 `f5` 返回 `None`。vt52 的 terminfo 条目里**没有任何小键盘键**（只有 `kbs`
//! 与四个方向键），于是 `keypad 0` 在 vt52 上返回 `None`。

use crate::keys::normalize_name;
use crate::term_type::TerminalType;

const VT52_ARROWS: [&str; 4] = ["\x1bA", "\x1bB", "\x1bC", "\x1bD"];
const SS3_ARROWS: [&str; 4] = ["\x1bOA", "\x1bOB", "\x1bOC", "\x1bOD"];
const CSI_ARROWS: [&str; 4] = ["\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D"];

/// 数字小键盘的 Normal 档字面字符：运算符 `* + , - . /` 与数字 `0`..`9`。
const OP_LITERALS: [&str; 6] = ["*", "+", ",", "-", ".", "/"];
const OP_NAMES: [&str; 6] = ["keypad*", "keypad+", "keypad,", "keypad-", "keypad.", "keypad/"];
const DIGIT_LITERALS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// 数字小键盘的**应用档**预设。`None` = 这个类型没有这枚键。
///
/// 索引：`digit[i]` 是数字键 `i`，`op[j]` 与 [`OP_NAMES`] 同序。
/// 只有类型表里真的给了这枚键才有值——两档都发转义的那几枚（vt100 的 `0`/`1`/`2`）
/// 与只在应用档才有意义的键，全在这里。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Keypad {
    digit: [Option<&'static str>; 10],
    op: [Option<&'static str>; 6],
    enter: Option<&'static str>,
}

impl Keypad {
    /// 数字键：Normal 档发字面数字，Application 档发预设里的转义。
    /// 类型没给这枚键时 Application 档返回 `None`，Normal 档照发字面数字。
    fn digit_bytes(&self, digit: usize, application: bool) -> Option<&'static str> {
        if application {
            self.digit[digit]
        } else {
            Some(DIGIT_LITERALS[digit])
        }
    }

    /// 运算符：Normal 档发字面字符，Application 档发预设里的转义。
    fn operator(&self, idx: usize, application: bool) -> Option<&'static str> {
        if application {
            self.op[idx]
        } else {
            Some(OP_LITERALS[idx])
        }
    }
}

/// 一枚终端类型的全部按键预设。空串 = 这个类型没有这个键。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Table {
    arrow_normal: [&'static str; 4],
    arrow_app: [&'static str; 4],
    /// 6 键编辑小键盘的 Home / End：**不随 DECNKM 变**。
    home: &'static str,
    end: &'static str,
    insert: &'static str,
    delete: &'static str,
    pageup: &'static str,
    pagedown: &'static str,
    /// F1..F12。空串 = 这个类型没有这枚功能键。
    function: [&'static str; 12],
    shift_tab: &'static str,
    keypad: Option<Keypad>,
}

impl Table {
    fn arrow(&self, idx: usize, application_cursor_keys: bool) -> &'static str {
        if application_cursor_keys {
            self.arrow_app[idx]
        } else {
            self.arrow_normal[idx]
        }
    }
}

fn present<const N: usize>(vals: &[&'static str]) -> [Option<&'static str>; N] {
    let mut out = [None; N];
    for (i, v) in vals.iter().enumerate().take(N) {
        out[i] = if v.is_empty() { None } else { Some(*v) };
    }
    out
}

/// 组装数字小键盘一档预设。一个键都没有时返回 `None`：
/// `None` 比「几乎全空的 `Keypad`」诚实，也让「vt52 没有小键盘」直接可断言。
fn keypad(digit: &[&'static str], op: &[&'static str], enter: &'static str) -> Option<Keypad> {
    if digit.iter().all(|s| s.is_empty()) && op.iter().all(|s| s.is_empty()) && enter.is_empty() {
        return None;
    }
    Some(Keypad {
        digit: present(digit),
        op: present(op),
        enter: if enter.is_empty() { None } else { Some(enter) },
    })
}

/// 6 键编辑小键盘（不随 DECNKM 变）+ 功能键，给 xterm 家族的类型用。
fn editing_keys() -> (&'static str, &'static str, &'static str, &'static str, &'static str, &'static str) {
    ("\x1b[1~", "\x1b[4~", "\x1b[2~", "\x1b[3~", "\x1b[5~", "\x1b[6~")
}

/// 这个类型有没有数字小键盘预设（`TerminalType::keypad_preset` 的同源断言）。
/// 委托给类型表而不是抄一份名单：抄了就会与键表漂移。
pub fn has_keypad(term: TerminalType) -> bool {
    table_for(term).and_then(|t| t.keypad).is_some()
}
/// xterm 家族的数字小键盘应用档（DEC 参考表的 xterm / VT220-keypad 一列，
/// 并按本机 terminfo 覆盖：`kb2=\EOE`、`khome=\EOH`、`kend=\EOF`）。
fn xterm_keypad() -> Option<Keypad> {
    keypad(
        &["\x1b[2~", "\x1bOF", "\x1b[B", "\x1b[6~", "\x1b[D", "\x1bOE", "\x1b[C", "\x1bOH", "\x1b[A", "\x1b[5~"],
        &["\x1bOj", "\x1bOk", "\x1bOl", "\x1bOm", "\x1b[3~", "\x1bOo"],
        "\x1bOM",
    )
}

/// 键名 → 送往 PTY 的字节。认不出来、或该类型没有这个键，返回 `None`。
///
/// `None` 的两种含义在 UI 那边不作区分：「不是我们认识的键名」与
/// 「这个终端类型没有这个键」。两种都不该写字节。
///
/// 修饰键组合（`ctrl+x` / `alt+x`）走 `crate::keys::key_bytes`，
/// 与本类型无关——`TerminalType` 不改变控制字符的编码。
pub fn key_bytes_for(
    term: TerminalType,
    name: &str,
    application_cursor_keys: bool,
    application_keypad_keys: bool,
) -> Option<String> {
    let name = normalize_name(name);
    // 基础控制字符与终端类型无关：`dumb` 也认 CR / TAB / SP / BS。
    let basic = match name.as_str() {
        "enter" | "return" | "cr" => "\r",
        "tab" => "\t",
        "space" => " ",
        "esc" | "escape" => "\x1b",
        "backspace" | "bs" => "\x7f",
        _ => "",
    };
    if !basic.is_empty() {
        return Some(basic.to_string());
    }
    let table = table_for(term)?;
    let bytes = match name.as_str() {
        "up" => table.arrow(0, application_cursor_keys),
        "down" => table.arrow(1, application_cursor_keys),
        "right" => table.arrow(2, application_cursor_keys),
        "left" => table.arrow(3, application_cursor_keys),
        "home" => table.home,
        "end" => table.end,
        "insert" | "ins" => table.insert,
        "delete" | "del" => table.delete,
        "pageup" | "pgup" | "prior" => table.pageup,
        "pagedown" | "pgdn" | "next" => table.pagedown,
        "shift+tab" | "backtab" => table.shift_tab,
        n if n.len() >= 2 && n.starts_with('f') && n[1..].chars().all(|c| c.is_ascii_digit()) => table
            .function
            .get(n[1..].parse::<usize>().ok()? - 1)
            .copied()
            .unwrap_or(""),
        _ => keypad_bytes(&table, &name, application_keypad_keys)?,
    };
    if bytes.is_empty() {
        None
    } else {
        Some(bytes.to_string())
    }
}

/// 数字小键盘键名 → 字节。不是小键盘键名时返回 `None`（调用方继续往下找）。
fn keypad_bytes(table: &Table, name: &str, application: bool) -> Option<&'static str> {
    let keypad = table.keypad?;
    if let Some(rest) = name.strip_prefix("keypad ") {
        let digit = rest.chars().next()?.to_digit(10)? as usize;
        if digit > 9 {
            return None;
        }
        return keypad.digit_bytes(digit, application);
    }
    if name == "keypadenter" {
        return Some(if application {
            keypad.enter.unwrap_or("\r")
        } else {
            "\r"
        });
    }
    if name.starts_with("keypad") {
        let idx = OP_NAMES.iter().position(|n| *n == name)?;
        return keypad.operator(idx, application);
    }
    None
}

/// 类型 → 它的整张预设。`TerminalType` 是封闭枚举，认不出的值不会到这里。
fn table_for(term: TerminalType) -> Option<Table> {
    let (home, end, insert, delete, pageup, pagedown) = editing_keys();
    Some(match term {
        // vt52 自成家族：方向键恒为 `ESC A..D`（不受 DECCKM 影响），
        // 没有功能键、没有编辑键；terminfo 里也没有小键盘键，于是整张给 `None`。
        TerminalType::Vt52 => Table {
            arrow_normal: VT52_ARROWS,
            arrow_app: VT52_ARROWS,
            home: "",
            end: "",
            insert: "",
            delete: "",
            pageup: "",
            pagedown: "",
            function: ["", "", "", "", "", "", "", "", "", "", "", ""],
            shift_tab: "",
            keypad: None,
        },
        // vt100 / vt102：DECCKM 对它只有 SS3 一档，所以两档都是 SS3；
        // 没有 6 键编辑小键盘（Insert / Home / PgUp 是 VT220 才有的）。
        // 数字小键盘只给 terminfo 点名了的五枚数字键（`ka1=\EOq`(7) `ka3=\EOs`(9)
        // `kb2=\EOr`(8) `kc1=\EOp`(0) `kc3=\EOn`(6)）与 `kent=\EOM`；
        // 其余数字键与运算符 terminfo 没给，于是**不发**（`*` `+` `/` 那几枚
        // 在 DEC 参考表里也标着 VT100 没有）。
        TerminalType::Vt100 | TerminalType::Vt102 => Table {
            arrow_normal: SS3_ARROWS,
            arrow_app: SS3_ARROWS,
            home: "",
            end: "",
            insert: "",
            delete: "",
            pageup: "",
            pagedown: "",
            function: [
                "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1bOt", "\x1bOu", "\x1bOv",
                "\x1bOl", "\x1bOw", "\x1bOx", "", "",
            ],
            shift_tab: "",
            keypad: keypad(&["", "", "", "", "", "", "", "\x1bOq", "\x1bOr", "\x1bOs"], &["", "", "", "", "", ""], "\x1bOM"),
        },
        // vt220：方向键两档都是 CSI（DECCKM 对它没有 SS3 替代形式）；
        // F1–F4 是 SS3，F6 起是 CSI nn~；terminfo 里**没有 `kf5`**——VT220 把
        // F1–F5 留给本机功能，所以 F5 返回 `None`。
        TerminalType::Vt220 => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: CSI_ARROWS,
            home,
            end,
            insert,
            delete,
            pageup,
            pagedown,
            function: [
                "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "", "\x1b[17~", "\x1b[18~",
                "\x1b[19~", "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
            ],
            shift_tab: "",
            keypad: xterm_keypad(),
        },
        // vt320：DECCKM 有 SS3 应用档（`smkx` 带 `\E[?1h`）。
        // 数字小键盘取 vt320 自己那套 SS3 字母：`kc1=\EOq`(1) `kc3=\EOs`(3)
        // `ka1=\EOw`(7) `ka3=\EOy`(9)——与 vt100 那套字母表不同，两族互不通用，
        // 所以这里只给 terminfo 点名了的五枚数字键。
        TerminalType::Vt320 => vt300_table([
            "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "", "\x1b[17~", "\x1b[18~", "\x1b[19~",
            "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
        ]),
        // vt340 与 vt320 同属 DEC VT300 家族。本机 terminfo 的 vt340 条目是精简
        // 副本（缺 `kf5` / `kf10..12`），编辑键与数字小键盘按 vt320 的取值，
        // 功能键缺的照缺。
        TerminalType::Vt340 => vt300_table([
            "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "", "\x1b[17~", "\x1b[18~", "\x1b[19~",
            "\x1b[20~", "", "", "",
        ]),
        // vt420 / vt520：方向键两档都是 CSI；F1–F4 是 SS3，F5 起是 CSI nn~
        // （vt420 的 F5 = `CSI 17~`，比 vt220 的 F6 低一位）。
        TerminalType::Vt420 | TerminalType::Vt520 => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: CSI_ARROWS,
            home,
            end,
            insert,
            delete,
            pageup,
            pagedown,
            function: [
                "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[17~", "\x1b[18~",
                "\x1b[19~", "\x1b[20~", "\x1b[21~", "\x1b[29~", "", "",
            ],
            shift_tab: "",
            keypad: xterm_keypad(),
        },
        // ansi：只有 `khome=\E[H` 与方向键，没有功能键、没有小键盘、没有编辑键。
        TerminalType::Ansi => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: CSI_ARROWS,
            home: "\x1b[H",
            end: "",
            insert: "",
            delete: "",
            pageup: "",
            pagedown: "",
            function: ["", "", "", "", "", "", "", "", "", "", "", ""],
            shift_tab: "\x1b[Z", // `kcbt=\E[Z`
            keypad: None,
        },
        // linux：F1–F5 是罕见的 `CSI [ X`（两个 CSI 前缀），其余按本机 terminfo。
        TerminalType::Linux => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: CSI_ARROWS,
            home,
            end,
            insert,
            delete,
            pageup,
            pagedown,
            function: [
                "\x1b[[A", "\x1b[[B", "\x1b[[C", "\x1b[[D", "\x1b[[E", "\x1b[17~",
                "\x1b[18~", "\x1b[19~", "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
            ],
            shift_tab: "\x1b[Z",
            keypad: xterm_keypad(),
        },
        TerminalType::Screen | TerminalType::Screen256 => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: SS3_ARROWS,
            home,
            end,
            insert,
            delete,
            pageup,
            pagedown,
            function: [
                "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[15~", "\x1b[17~",
                "\x1b[18~", "\x1b[19~", "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
            ],
            shift_tab: "\x1b[Z",
            keypad: xterm_keypad(),
        },
        // tty：没有 terminfo 条目，没有任何特殊键（基础控制字符仍可用）。
        TerminalType::Tty => blank_table(),
        // dumb：无图形、无特殊键。
        TerminalType::Dumb => blank_table(),
        // xterm / xterm-256color：Home / End 取 DECCKM 的 Normal 档（`CSI H` /
        // `CSI F`），与本仓 `keys::key_bytes` 既有的字节逐字一致。
        TerminalType::Xterm | TerminalType::Xterm256 => Table {
            arrow_normal: CSI_ARROWS,
            arrow_app: SS3_ARROWS,
            home: "\x1b[H",
            end: "\x1b[F",
            insert,
            delete,
            pageup,
            pagedown,
            function: [
                "\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS", "\x1b[15~", "\x1b[17~",
                "\x1b[18~", "\x1b[19~", "\x1b[20~", "\x1b[21~", "\x1b[23~", "\x1b[24~",
            ],
            shift_tab: "\x1b[Z",
            keypad: xterm_keypad(),
        },
    })
}

/// vt320 / vt340 共用骨架：方向键 Normal = CSI、Application = SS3，编辑键与
/// 数字小键盘取 vt320 的 terminfo 值（`khome=\E[1~` `kel=\E[4~` `kich1=\E[2~`
/// `kdch1=\E[3~` `kpp=\E[5~` `knp=\E[6~`），反 Tab 是 `kprv=\E[Z`。
fn vt300_table(function: [&'static str; 12]) -> Table {
    let (home, end, insert, delete, pageup, pagedown) = editing_keys();
    Table {
        arrow_normal: CSI_ARROWS,
        arrow_app: SS3_ARROWS,
        home,
        end,
        insert,
        delete,
        pageup,
        pagedown,
        function,
        shift_tab: "\x1b[Z",
        keypad: keypad(
            &["", "\x1bOq", "", "\x1bOs", "", "\x1bOu", "", "\x1bOw", "", "\x1bOy"],
            &["", "", "", "", "", ""],
            "\x1bOM",
        ),
    }
}

fn blank_table() -> Table {
    Table {
        arrow_normal: ["", "", "", ""],
        arrow_app: ["", "", "", ""],
        home: "",
        end: "",
        insert: "",
        delete: "",
        pageup: "",
        pagedown: "",
        function: ["", "", "", "", "", "", "", "", "", "", "", ""],
        shift_tab: "",
        keypad: None,
    }
}
