//! 上游类型 → 本 crate / `term-core` 值类型的映射。
//!
//! 全部是纯函数：没有状态、没有 IO，可以逐条单测。集中在一处是为了让
//! 「位序对齐」这类容易悄悄写错的约定只有一份实现——属性位必须与
//! `term-core::grid::Attrs` 同序，否则双内核对照会退化成「位序比对」。

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use term_core::grid::{Attrs, Colour};
use term_core::mouse_report::{MouseEncoding, MouseMode};

use crate::snapshot::{
    CellColour, CursorKind, ATTR_BLINK, ATTR_BOLD, ATTR_DIM, ATTR_HIDDEN, ATTR_INVERSE,
    ATTR_ITALIC, ATTR_STRIKE, ATTR_UNDERLINE,
};

/// 上游光标形状 → 本仓 `CursorKind`。
///
/// 五个变体各有一条独立分支，**没有 wildcard 兜底**——上游将来加形状会编译失败，
/// 这正是想要的（相比静默落到 `Block`）。
///
/// `HollowBlock` 的到达路径只有**配置**一条：`caretStyle = 2`（设置页「Rectangle」）
/// 经 `config::caret_style_to_shape_blink` 映射而来。DECSCUSR（`CSI Ps SP q`）
/// 到不了它——xterm-ctlseqs/VT520 只定义 `Ps = 0..6`，vte 对 7..9 走
/// `_ => { unhandled!(); return; }`（合规的无害忽略）。边界与证据见
/// `tests/cursor_style.rs` 的文件头，不要凭「枚举里有」推断它可达。
pub(crate) fn map_cursor(shape: CursorShape) -> CursorKind {
    match shape {
        CursorShape::Block => CursorKind::Block,
        CursorShape::Underline => CursorKind::Underline,
        CursorShape::Beam => CursorKind::Beam,
        CursorShape::HollowBlock => CursorKind::HollowBlock,
        CursorShape::Hidden => CursorKind::Hidden,
    }
}

/// `term_core::grid::Rgb` → 上游 `vte::ansi::Rgb`。
///
/// 回复颜色查询时方向是**反的**（主题在 `term-core`，应答要上游的类型），
/// 所以要有这一个逆函数。两个 `Rgb` 字段完全相同，但类型不同——不写显式
/// 转换就得在上游结构上做字段字面量，那会让「上游改了字段名」变成编译错误
/// 扩散到语义层。
pub(crate) fn rgb_to_upstream(c: term_core::grid::Rgb) -> alacritty_terminal::vte::ansi::Rgb {
    alacritty_terminal::vte::ansi::Rgb { r: c.r, g: c.g, b: c.b }
}

/// `CellColour`（本 crate 值类型）→ `term_core::grid::Colour`。
///
/// 两个枚举定义在各层自带一份，这里显式桥接：只有一处转换，才不会出现
/// 「快照里颜色对了、切片接口里颜色错了」的两套口径。
pub(crate) fn to_core_colour(c: CellColour) -> Colour {
    match c {
        CellColour::Default => Colour::Default,
        CellColour::Indexed(i) => Colour::Indexed(i),
        CellColour::Rgb(r, g, b) => Colour::Rgb(r, g, b),
    }
}

/// 属性位（`u16`）→ `term_core::grid::Attrs`。位序已严格对齐，逐位搬运即可。
pub(crate) fn to_core_attrs(bits: u16) -> Attrs {
    let mut a = Attrs::EMPTY;
    for (bit, flag) in [
        (ATTR_BOLD, Attrs::BOLD),
        (ATTR_DIM, Attrs::DIM),
        (ATTR_ITALIC, Attrs::ITALIC),
        (ATTR_UNDERLINE, Attrs::UNDERLINE),
        (ATTR_BLINK, Attrs::BLINK),
        (ATTR_INVERSE, Attrs::INVERSE),
        (ATTR_HIDDEN, Attrs::HIDDEN),
        (ATTR_STRIKE, Attrs::STRIKE),
    ] {
        if bits & bit != 0 {
            a.insert(flag);
        }
    }
    a
}

/// 上游鼠标报告档位 → term-core 枚举。
///
/// 判定顺序按「最具体的先」：1003 蕴含 1002 与 1000 的位，1002 又蕴含 1000，
/// 先判窄的才不会把 1003 误读成 1000。
pub(crate) fn map_mouse_mode(mode: TermMode) -> MouseMode {
    if mode.contains(TermMode::MOUSE_MOTION) {
        MouseMode::AllMotion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseMode::CellMotion
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseMode::Clicks
    } else {
        MouseMode::Off
    }
}

/// 上游鼠标编码 → term-core 枚举。
///
/// 1015（Urxvt 编码）上游没有对应位，落到默认 X10；这是已知差距，
/// 记录在 `terminal-refactor-b-debt.md`，不影响主路径（现代程序用 1006）。
pub(crate) fn map_mouse_encoding(mode: TermMode) -> MouseEncoding {
    if mode.contains(TermMode::SGR_MOUSE) {
        MouseEncoding::Sgr
    } else if mode.contains(TermMode::UTF8_MOUSE) {
        MouseEncoding::Utf8
    } else {
        MouseEncoding::X10
    }
}

/// 颜色映射。上游用 `Named(Foreground/Background)` 表示默认色，
/// 其余 named 色按索引 0–15 折算，与 terminfo 的 16 色语义一致。
pub(crate) fn map_colour(color: Color, is_fg: bool) -> CellColour {
    match color {
        Color::Spec(rgb) => CellColour::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => CellColour::Indexed(i),
        Color::Named(named) => match named {
            NamedColor::Foreground | NamedColor::Background => CellColour::Default,
            NamedColor::Cursor => CellColour::Default,
            other => {
                let idx = named_index(other, is_fg);
                match idx {
                    Some(i) => CellColour::Indexed(i),
                    None => CellColour::Default,
                }
            },
        },
    }
}

/// `NamedColor` 的判别值：0–15 是标准/亮色，256+ 是语义色。
pub(crate) fn named_index(color: NamedColor, _is_fg: bool) -> Option<u8> {
    let raw = color as i32;
    if (0..16).contains(&raw) {
        u8::try_from(raw).ok()
    } else {
        None
    }
}

/// 属性位映射。上游 `Flags` 含组合位（BOLD_ITALIC / DIM_BOLD），逐位判定。
pub(crate) fn map_attrs(flags: Flags) -> u16 {
    let mut bits = 0u16;
    if flags.contains(Flags::INVERSE) {
        bits |= ATTR_INVERSE;
    }
    if flags.contains(Flags::BOLD) {
        bits |= ATTR_BOLD;
    }
    if flags.contains(Flags::ITALIC) {
        bits |= ATTR_ITALIC;
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        bits |= ATTR_UNDERLINE;
    }
    if flags.contains(Flags::DIM) {
        bits |= ATTR_DIM;
    }
    if flags.contains(Flags::HIDDEN) {
        bits |= ATTR_HIDDEN;
    }
    if flags.contains(Flags::STRIKEOUT) {
        bits |= ATTR_STRIKE;
    }
    bits
}
