//! 双内核对照：同一批字节流分别喂给自研 `term-core::vt::Terminal` 与上游
//! `alacritty_terminal`，逐格比较可见网格、光标、模式与标题。
//!
//! 这是迁移的**唯一判据**。两种结果都有明确含义：
//!
//! - 两边一致：该行为可以安全迁到上游内核。
//! - 两边不一致：差异点就是迁移风险，必须逐项裁定「上游更正确」还是「需适配补偿」，
//!   裁定结果写进 `terminal-refactor-05-deepwater.md` / `06-open-issues.md`。
//!
//! 注意：本测试**不要求现在全绿**。它的第一个价值是**列出差异清单**——
//! 用 `DIFF_REPORT=1 cargo test -p term-screen --test kernel_diff -- --nocapture`
//! 打印全部差异；直接 `cargo test` 只断言「差异集合与登记基线一致」。
//! 这样迁移过程中新增的差异会立刻暴露，而已裁定的差异不会反复报红。

use term_core::grid::{Attrs, Colour, CursorShape};
use term_core::vt::Terminal;
use term_screen::{CellColour, CursorKind, Screen, Snapshot};

const COLS: usize = 40;
const ROWS: usize = 10;
const HISTORY: usize = 100;

/// 与 `apps/desktop/src/golden.rs` 的用例保持一致——同一批输入，两个内核各跑一遍。
fn cases() -> Vec<(&'static str, Vec<u8>)> {
    let mut v: Vec<(&'static str, Vec<u8>)> = vec![
        ("plain_text", b"hello\nworld\nthird\r\n".to_vec()),
        ("cursor_addressing", b"\x1b[3;7HX\x1b[2;2HY\x1b[1;1HZ\x1b[10;40HW".to_vec()),
        ("sgr_colours", b"\x1b[31mR\x1b[42mG\x1b[38;5;196mS\x1b[38;2;1;2;3mT\x1b[0mZ".to_vec()),
        ("text_attrs", b"\x1b[1mB\x1b[2mD\x1b[3mI\x1b[4mU\x1b[7mV\x1b[9mS\x1b[0mN".to_vec()),
        ("erase_and_clear", b"abcdef\x1b[2K\x1b[1;1HXY\x1b[2JQ\x1b[K".to_vec()),
        ("wide_cjk", "中文 abc\nconsecutive 中文文 tail\n".as_bytes().to_vec()),
        ("alt_screen", b"main\x1b[?1049h\x1b[2J\x1b[Halt\x1b[?1049l".to_vec()),
        ("device_queries", b"\x1b[6n\x1b[c\x1b[18t\x1b[5nx".to_vec()),
        ("osc_title", b"\x1b]0;my title\x07text\x1b]2;icon title\x07".to_vec()),
        ("control_chars", b"a\rb\nc\td\x08e\x08f\n\rgh".to_vec()),
        ("save_restore_cursor", b"\x1b[2;3H\x1b7\x1b[8;9HS\x1b8R".to_vec()),
        ("scroll_region", b"top\x1b[2;5r\x1b[5;1Hl1\r\nl2\r\nl3\r\nl4\r\nl5".to_vec()),
    ];

    let mut scroll = String::new();
    for i in 1..=15 {
        scroll.push_str(&format!("line {i}\r\n"));
    }
    v.push(("scroll_off_top", scroll.into_bytes()));

    let mut wrap = "X".repeat(95);
    wrap.push_str("\r\nEND");
    v.push(("auto_wrap", wrap.into_bytes()));

    v
}

/// 统一成可比较的表示：每行文本 + 每格颜色/属性/宽字符位。
#[derive(Debug, PartialEq, Eq)]
struct LineRepr {
    text: String,
    marks: Vec<(usize, String)>,
}

fn core_lines(t: &Terminal) -> Vec<LineRepr> {
    let mut out = Vec::with_capacity(t.grid.len());
    for row in t.grid.iter() {
        let mut text = String::with_capacity(row.len());
        let mut marks = Vec::new();
        for (i, cell) in row.iter().enumerate() {
            text.push(cell.ch);
            let attr_bits = attr_bits_of(cell.attrs);
            if cell.fg != Colour::Default
                || cell.bg != Colour::Default
                || attr_bits != 0
                || cell.wide
            {
                marks.push((i, format!("{:?}/{:?}/{}/{}", cell.fg, cell.bg, attr_bits, cell.wide)));
            }
        }
        out.push(LineRepr { text, marks });
    }
    out
}

fn screen_lines(s: &Snapshot) -> Vec<LineRepr> {
    let mut out = Vec::with_capacity(s.lines.len());
    for row in &s.lines {
        let mut text = String::with_capacity(row.cells.len());
        let mut marks = Vec::new();
        for (i, cell) in row.cells.iter().enumerate() {
            text.push(cell.ch);
            if cell.fg != CellColour::Default
                || cell.bg != CellColour::Default
                || cell.attrs != 0
                || cell.wide
            {
                marks.push((i, format!("{:?}/{:?}/{}/{}", cell.fg, cell.bg, cell.attrs, cell.wide)));
            }
        }
        out.push(LineRepr { text, marks });
    }
    out
}

fn attr_bits_of(a: Attrs) -> u16 {
    let mut bits = 0u16;
    if a.contains(Attrs::BOLD) {
        bits |= 1 << 0;
    }
    if a.contains(Attrs::DIM) {
        bits |= 1 << 1;
    }
    if a.contains(Attrs::ITALIC) {
        bits |= 1 << 2;
    }
    if a.contains(Attrs::UNDERLINE) {
        bits |= 1 << 3;
    }
    if a.contains(Attrs::BLINK) {
        bits |= 1 << 4;
    }
    if a.contains(Attrs::INVERSE) {
        bits |= 1 << 5;
    }
    if a.contains(Attrs::HIDDEN) {
        bits |= 1 << 6;
    }
    if a.contains(Attrs::STRIKE) {
        bits |= 1 << 7;
    }
    bits
}

fn core_cursor_kind(s: CursorShape) -> &'static str {
    match s {
        CursorShape::Block => "Block",
        CursorShape::Underline => "Underline",
        CursorShape::Beam => "Beam",
        CursorShape::HollowBlock => "HollowBlock",
    }
}

fn screen_cursor_kind(s: CursorKind) -> &'static str {
    match s {
        CursorKind::Block => "Block",
        CursorKind::Underline => "Underline",
        CursorKind::Beam => "Beam",
        CursorKind::HollowBlock => "HollowBlock",
        CursorKind::Hidden => "Hidden",
    }
}

fn compare(name: &str) -> Vec<String> {
    let Some((_, bytes)) = cases().into_iter().find(|(n, _)| *n == name) else {
        return vec![format!("[{}] 未登记的用例", name)];
    };

    let mut core = Terminal::new(COLS, ROWS, HISTORY);
    core.process(&bytes);

    let mut up = Screen::new(COLS, ROWS, HISTORY);
    up.feed(&bytes);
    let snap = up.snapshot();

    let mut diffs = Vec::new();

    let cl = core_lines(&core);
    let sl = screen_lines(&snap);
    if cl.len() != sl.len() {
        diffs.push(format!("[{}] 行数 自研={} 上游={}", name, cl.len(), sl.len()));
    } else {
        for (r, (a, b)) in cl.iter().zip(sl.iter()).enumerate() {
            if a != b {
                diffs.push(format!(
                    "[{}] 第 {} 行\n    自研: {:?}\n    上游: {:?}",
                    name, r, a, b
                ));
            }
        }
    }

    if core.cursor_row != snap.cursor_row || core.cursor_col != snap.cursor_col {
        diffs.push(format!(
            "[{}] 光标 自研=({},{}) 上游=({},{})",
            name, core.cursor_row, core.cursor_col, snap.cursor_row, snap.cursor_col
        ));
    }

    let ck = core_cursor_kind(core.cursor_shape);
    let sk = screen_cursor_kind(snap.cursor_kind);
    if ck != sk {
        diffs.push(format!("[{}] 光标形状 自研={} 上游={}", name, ck, sk));
    }

    if core.in_alt_screen() != snap.alt_screen {
        diffs.push(format!(
            "[{}] alt 屏 自研={} 上游={}",
            name,
            core.in_alt_screen(),
            snap.alt_screen
        ));
    }

    let core_title = core.title.clone();
    let up_title = snap.title.clone().unwrap_or_default();
    if core_title != up_title {
        diffs.push(format!(
            "[{}] 标题 自研={:?} 上游={:?}",
            name, core_title, up_title
        ));
    }

    diffs
}

/// 打印全部差异清单（不判失败）。迁移讨论时用它看全景。
#[test]
fn list_all_differences() {
    if std::env::var_os("DIFF_REPORT").is_none() {
        return;
    }
    let mut total = 0;
    for (name, _) in cases() {
        let d = compare(name);
        if !d.is_empty() {
            total += d.len();
            println!("── {} ──", name);
            for line in d {
                println!("{}", line);
            }
        }
    }
    println!("\n合计差异 {} 条", total);
}

/// 差异集合必须与登记基线一致。新增差异 = 语义漂移，必须显式登记。
#[test]
fn differences_match_baseline() {
    // 空集合表示「两个内核在这 15 个用例上完全一致」。
    // 若某用例确有已裁定的合理差异，把用例名加进本列表并在
    // `terminal-refactor-06-open-issues.md` 记一条裁定理由。
    const KNOWN_DIVERGENT: &[&str] = &[];

    let mut unexpected = Vec::new();
    for (name, _) in cases() {
        let d = compare(name);
        if d.is_empty() {
            continue;
        }
        if !KNOWN_DIVERGENT.contains(&name) {
            unexpected.extend(d);
        }
    }

    assert!(
        unexpected.is_empty(),
        "发现 {} 条未登记的双内核差异（新增差异即语义漂移）：\n{}\n\
         处置：判定上游行为是否更正确 → 修适配层，或把用例名登记进 \
         KNOWN_DIVERGENT 并记录裁定理由。",
        unexpected.len(),
        unexpected.join("\n")
    );
}
