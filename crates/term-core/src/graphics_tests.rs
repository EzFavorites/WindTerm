//! 线画字符集的判据：整张映射表逐条命中，区间外原样返回。

use crate::graphics::{dec_special_graphics, CharsetPair};
use vte::ansi::{CharsetIndex, StandardCharset};

/// 0x5F..=0x7E 每一格都必须真的换字，不是「看着像」。
#[test]
fn every_line_drawing_position_maps_to_a_real_glyph() {
    let table: [(char, char); 32] = [
        ('_', ' '),
        ('`', '◆'),
        ('a', '▒'),
        ('b', '\u{2409}'),
        ('c', '\u{240C}'),
        ('d', '\u{240D}'),
        ('e', '\u{240A}'),
        ('f', '°'),
        ('g', '±'),
        ('h', '\u{2424}'),
        ('i', '\u{240B}'),
        ('j', '┘'),
        ('k', '┐'),
        ('l', '┌'),
        ('m', '└'),
        ('n', '┼'),
        ('o', '⎺'),
        ('p', '⎻'),
        ('q', '─'),
        ('r', '⎼'),
        ('s', '⎽'),
        ('t', '├'),
        ('u', '┤'),
        ('v', '┴'),
        ('w', '┬'),
        ('x', '│'),
        ('y', '≤'),
        ('z', '≥'),
        ('{', 'π'),
        ('|', '≠'),
        ('}', '£'),
        ('~', '·'),
    ];
    for (input, want) in table {
        assert_eq!(dec_special_graphics(input), want, "输入 {input:?}");
    }
}

#[test]
fn characters_outside_the_range_pass_through() {
    // 区间下界之下（0x41..=0x5E 与 '@'）一律原样：线画字符集不改它们。
    for ch in ['A', 'Z', '[', '\\', ']', '^', '?', '@', ' ', '\t', '\n', '\u{ff}', '中'] {
        assert_eq!(dec_special_graphics(ch), ch, "输入 {ch:?}");
    }
    // 0x5F 恰好在区间下界：它的映射结果是空格，不能拿这个反推「未命中」。
    assert_ne!(dec_special_graphics('_'), '_');
}

#[test]
fn g0_and_g1_are_independent_and_si_so_switches() {
    let mut cs = CharsetPair::default();
    assert_eq!(cs.active_charset(), StandardCharset::Ascii);

    // `ESC ( 0` 只改 G0，活动档默认就是 G0，所以立即可见。
    cs.set(CharsetIndex::G0, StandardCharset::SpecialCharacterAndLineDrawing);
    assert_eq!(cs.map('q'), '─', "活动档默认 G0，立即吃到线画字符");

    // `SO` 选 G1（此时仍是 ASCII），`SI` 选回 G0 才吃到线画字符。
    cs.set(CharsetIndex::G1, StandardCharset::Ascii);
    cs.select(CharsetIndex::G1);
    assert_eq!(cs.map('x'), 'x');
    cs.select(CharsetIndex::G0);
    assert_eq!(cs.map('x'), '│');
    cs.select(CharsetIndex::G0);
    assert_eq!(cs.map('~'), '·');

    // 活动档回到 ASCII 之后，同一字符不再被映射。
    cs.set(CharsetIndex::G0, StandardCharset::Ascii);
    cs.select(CharsetIndex::G0);
    assert_eq!(cs.map('q'), 'q');
}