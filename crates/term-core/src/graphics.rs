//! DEC Special Graphics（线画字符集，`ESC ( 0` / `ESC ) 0` 指给 G0 / G1）。
//!
//! 为什么单开一个文件：`vt.rs` 已经超了 500 代码行的门禁（登记在
//! `scripts/verify.sh` 的 `CRATES_SZ_DEBT` 里），而这张表本身就占 30 多行，
//! 塞进去会把接线挤得更难读。这里只做两件纯计算的事——字符映射与字符集对
//! 的记账——`vt.rs` 的 `put()` 在每个字符落格前问一句「当前活动字符集把它
//! 换成什么」。
//!
//! 映射值与 `vte` 0.15.0 的 `StandardCharset::SpecialCharacterAndLineDrawing`
//! 逐个一致，这样「按 vte 解析出来的语义」与「本仓自己存的字符集状态」不会
//! 给出两套画面。`_` 是空格、`` ` `` 是菱形，这两条历来有争议（Windows
//! Terminal 就为此报过 issue #2049），这里跟 vte 走，不自行发明。
//!
//! 只有 0x5F（`_`）..=0x7E（`~`）这 32 个 ASCII 码位被映射；其余一律原样
//! 返回，包括 0x41..0x5E、0x7F 以上以及非 ASCII——线画字符集在原版里也只是
//! 改这一小段。

use vte::ansi::{CharsetIndex, StandardCharset};

/// 线画字符集里的一个字符（VT100 `ESC ( 0` 之后）。
///
/// `ch` 落在 0x5F..=0x7E 时换成对应的线画 / 符号字形；否则原样返回。
pub fn dec_special_graphics(ch: char) -> char {
    if (0x5F..=0x7E).contains(&(ch as u8)) {
        match ch {
            '_' => ' ',
            '`' => '◆',
            'a' => '▒',
            'b' => '\u{2409}', // HT
            'c' => '\u{240C}', // FF
            'd' => '\u{240D}', // CR
            'e' => '\u{240A}', // LF
            'f' => '°',
            'g' => '±',
            'h' => '\u{2424}', // NEL
            'i' => '\u{240B}', // VT
            'j' => '┘',
            'k' => '┐',
            'l' => '┌',
            'm' => '└',
            'n' => '┼',
            'o' => '⎺',
            'p' => '⎻',
            'q' => '─',
            'r' => '⎼',
            's' => '⎽',
            't' => '├',
            'u' => '┤',
            'v' => '┴',
            'w' => '┬',
            'x' => '│',
            'y' => '≤',
            'z' => '≥',
            '{' => 'π',
            '|' => '≠',
            '}' => '£',
            '~' => '·',
            _ => ch,
        }
    } else {
        ch
    }
}

/// 四个图形字符集中的两个（G0 / G1）与「当前用哪一个」。
///
/// `SI`(0x0F) 选 G0、`SO`(0x0E) 选 G1；`ESC ( X` 写 G0、`ESC ) X` 写 G1，
/// 两者互不干扰——`ESC ( 0` 之后仍然可以 `SI` 回到 ASCII。G2 / G3 只有
/// `ESC *` / `ESC +` 能写，`vte` 不解析它们，这里也不留空位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharsetPair {
    g0: StandardCharset,
    g1: StandardCharset,
    active: CharsetIndex,
}

impl CharsetPair {
    /// 把字符按**当前活动**字符集映射一次。ASCII 档是恒等映射。
    pub fn map(&self, ch: char) -> char {
        match self.active_charset() {
            StandardCharset::Ascii => ch,
            StandardCharset::SpecialCharacterAndLineDrawing => dec_special_graphics(ch),
        }
    }

    /// `configure_charset` 的目标：G0 / G1 之外的是 G2 / G3，没有位可写。
    pub fn set(&mut self, index: CharsetIndex, charset: StandardCharset) {
        match index {
            CharsetIndex::G0 => self.g0 = charset,
            CharsetIndex::G1 => self.g1 = charset,
            _ => {}
        }
    }

    /// `SI` / `SO` 选中的一档。
    pub fn select(&mut self, index: CharsetIndex) {
        match index {
            CharsetIndex::G0 => self.active = CharsetIndex::G0,
            CharsetIndex::G1 => self.active = CharsetIndex::G1,
            _ => {}
        }
    }

    pub fn active_charset(&self) -> StandardCharset {
        match self.active {
            CharsetIndex::G0 => self.g0,
            CharsetIndex::G1 => self.g1,
            CharsetIndex::G2 | CharsetIndex::G3 => StandardCharset::Ascii,
        }
    }
}

#[cfg(test)]
#[path = "graphics_tests.rs"]
mod graphics_tests;