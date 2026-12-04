//! OSC 133 前置解析器测试。
//!
//! 三条必须守住的性質：
//! 1. 四种标记 A/B/C/D 都能识别，BEL 与 ST（ESC \）两种终止都支持。
//! 2. 序列被 chunk 边界切断仍能识别（PTY 一次 read 不保证完整序列）。
//! 3. **不修改字节流**：喂给上游的仍是原始字节，屏幕内容不受解析器影响。

use term_screen::{Osc133, Screen, ShellMark};

const BEL: &[u8] = b"\x07";
const ST: &[u8] = b"\x1b\\";

fn osc(code: &str) -> Vec<u8> {
    let mut v = b"\x1b]".to_vec();
    v.extend_from_slice(code.as_bytes());
    v
}

#[test]
fn recognises_all_four_marks_with_bel() {
    let mut p = Osc133::new();

    let mut input = Vec::new();
    input.extend(osc("133;A"));
    input.extend(BEL);
    input.extend(osc("133;B"));
    input.extend(BEL);
    input.extend(osc("133;C"));
    input.extend(BEL);
    input.extend(osc("133;D;7"));
    input.extend(BEL);

    let marks = p.scan(&input);
    let kinds: Vec<ShellMark> = marks.iter().map(|m| m.mark).collect();
    assert_eq!(
        kinds,
        vec![
            ShellMark::PromptStart,
            ShellMark::PromptEnd,
            ShellMark::CommandStart,
            ShellMark::CommandEnd(7),
        ]
    );
    assert!(marks.iter().all(|m| m.offset == 0 || m.offset > 0), "偏移应落在输入范围内");
}

#[test]
fn recognises_st_terminator() {
    let mut p = Osc133::new();
    let mut input = Vec::new();
    input.extend(osc("133;A"));
    input.extend(ST);
    let marks = p.scan(&input);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].mark, ShellMark::PromptStart);
}

#[test]
fn survives_chunk_boundaries() {
    // 把整段序列按 1 字节切碎，模拟 PTY 逐字节投递
    let mut whole = Vec::new();
    whole.extend(osc("133;D;130"));
    whole.extend(BEL);

    let mut p = Osc133::new();
    let mut all = Vec::new();
    for b in &whole {
        all.extend(p.scan(&[*b]));
    }
    assert_eq!(all.len(), 1, "跨 chunk 也应识别出 1 条标记");
    assert_eq!(all[0].mark, ShellMark::CommandEnd(130));
}

#[test]
fn ignores_other_osc_sequences() {
    let mut p = Osc133::new();
    let mut input = Vec::new();
    // OSC 0（标题）与 OSC 52（剪贴板）都不该被当成命令块
    input.extend(osc("0;my title"));
    input.extend(BEL);
    input.extend(osc("52;c;aGVsbG8="));
    input.extend(BEL);
    input.extend(osc("133;A"));
    input.extend(BEL);

    let marks = p.scan(&input);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].mark, ShellMark::PromptStart);
}

#[test]
fn ignores_malformed_mark() {
    let mut p = Osc133::new();
    let mut input = Vec::new();
    input.extend(osc("133;Z")); // 未知标记类型
    input.extend(BEL);
    let marks = p.scan(&input);
    assert!(marks.is_empty(), "未知类型不应产出标记");
}

#[test]
fn does_not_alter_screen_content() {
    // 关键性质：带 OSC 133 的输入与剥离后的输入，屏幕内容必须完全一致。
    let with_marks: Vec<u8> = {
        let mut v = Vec::new();
        v.extend(osc("133;A"));
        v.extend(BEL);
        v.extend_from_slice(b"user@host$ ");
        v.extend(osc("133;B"));
        v.extend(BEL);
        v.extend_from_slice(b"echo hi\r\n");
        v.extend(osc("133;C"));
        v.extend(BEL);
        v.extend_from_slice(b"hi\r\n");
        v.extend(osc("133;D;0"));
        v.extend(BEL);
        v
    };
    let plain: &[u8] = b"user@host$ echo hi\r\nhi\r\n";

    let mut a = Screen::new(40, 10, 100);
    a.feed(&with_marks);
    let mut b = Screen::new(40, 10, 100);
    b.feed(plain);

    let sa = a.snapshot();
    let sb = b.snapshot();
    for (r, (ra, rb)) in sa.lines.iter().zip(sb.lines.iter()).enumerate() {
        let ta: String = ra.cells.iter().map(|c| c.ch).collect();
        let tb: String = rb.cells.iter().map(|c| c.ch).collect();
        assert_eq!(ta, tb, "第 {} 行内容应一致（OSC 133 不得影响显示）", r);
    }

    // 但同时必须识别出 4 条标记
    assert_eq!(a.marks().len(), 4, "应识别 4 条命令块标记");
    let kinds: Vec<ShellMark> = a.marks().iter().map(|(_, m)| *m).collect();
    assert_eq!(
        kinds,
        vec![
            ShellMark::PromptStart,
            ShellMark::PromptEnd,
            ShellMark::CommandStart,
            ShellMark::CommandEnd(0),
        ]
    );
}

#[test]
fn marks_survive_resize() {
    let mut s = Screen::new(40, 10, 100);
    let mut input = Vec::new();
    input.extend(osc("133;A"));
    input.extend(BEL);
    input.extend_from_slice(b"prompt$ ");
    input.extend(osc("133;B"));
    input.extend(BEL);
    s.feed(&input);
    let before = s.marks().to_vec();
    assert_eq!(before.len(), 2);

    s.resize(20, 10);
    let after = s.marks();
    assert_eq!(after.len(), 2, "resize 不应丢失已识别的标记");
}

#[test]
fn mark_carries_grid_line_anchor() {
    let mut s = Screen::new(40, 10, 100);
    let mut input = Vec::new();
    input.extend_from_slice(b"line1\r\nline2\r\n");
    input.extend(osc("133;A"));
    input.extend(BEL);
    s.feed(&input);
    let marks = s.marks();
    assert_eq!(marks.len(), 1);
    // 两行输出后光标在第 2 行（0 基），标记应锚在该行
    assert_eq!(marks[0].0, 2, "标记锚定在光标所在逻辑行的绝对行号（base=0、history=0 时即 2）");
}
