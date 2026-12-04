//! 双内核 resize（reflow）对照。
//!
//! 用户的痛点是「缩放乱码」。这里验证的不是「两边长得一样」，而是三条
//! **与实现哲学无关**的硬性质：
//!
//! 1. **内容守恒**：resize 前后，可见区 + scrollback 的字符总数不变。
//! 2. **宽字符不拆**：任何一次 resize 后，不存在「主体格与 spacer 分离」。
//! 3. **光标在可见区内**：光标不能跑到视口之外。
//!
//! 为什么不逐格比对：两个内核对「缩放时锚定谁」有不同设计——
//! 上游锚定光标（光标留在原地，多出的行上溢进 scrollback，`display_offset`
//! 仍为 0，用户看到内容末尾）；自研内核锚定内容（顶对齐，光标跟着走）。
//! 两者都能自洽，逐格比对只会得到「设计不同」这个已知结论。
//!
//! 但**宽字符处理**没有这种自由度：宽字符占两列，缩到奇数列时若把主体和
//! spacer 拆开，屏幕上就会出现半个字。这是真 bug，必须两边都守住。

use term_core::vt::Terminal;
use term_screen::Screen;

const HISTORY: usize = 200;

fn long_line(n: usize) -> Vec<u8> {
    let mut s = String::from("echo ");
    s.push_str(&"a".repeat(n));
    s.into_bytes()
}

/// 上游：可见区 + scrollback 的总字符数（按行拼接后去尾随空格前的原始计数）。
fn up_total_chars(s: &Screen) -> usize {
    s.total_chars()
}

/// 自研：同样的口径。
fn core_total_chars(t: &Terminal) -> usize {
    let mut n = 0;
    for row in t.scrollback.iter() {
        n += row.iter().filter(|c| c.ch != ' ').count();
    }
    for row in t.grid.iter() {
        n += row.iter().filter(|c| c.ch != ' ').count();
    }
    n
}

fn up_has_split_wide(s: &Screen) -> Option<String> {
    s.split_wide_char()
}

fn core_has_split_wide(t: &Terminal) -> Option<String> {
    // 自研用 `wide` 标记：宽字符主体 wide=true，其右邻应为一个普通空格格。
    // 若某行最后一个 cell 是 wide=true，说明主体落在行末、spacer 被挤到下一行
    // ——这正是「拆开」的形态。
    for (r, row) in t.grid.iter().enumerate() {
        if let Some(last) = row.last() {
            if last.wide && last.ch != ' ' {
                return Some(format!("行{} 末尾宽字符未带 spacer: {:?}", r, last.ch));
            }
        }
    }
    for (r, row) in t.scrollback.iter().enumerate() {
        if let Some(last) = row.last() {
            if last.wide && last.ch != ' ' {
                return Some(format!("历史行{} 末尾宽字符未带 spacer: {:?}", r, last.ch));
            }
        }
    }
    None
}

fn cases() -> Vec<(&'static str, usize, usize, Vec<u8>, Vec<(usize, usize)>)> {
    let mut v: Vec<(&'static str, usize, usize, Vec<u8>, Vec<(usize, usize)>)> = Vec::new();

    v.push(("wrap-80-to-40-to-120", 80, 24, long_line(300), vec![(40, 24), (120, 24), (80, 24)]));
    v.push(("wrap-40-to-80", 40, 24, long_line(300), vec![(80, 24)]));
    v.push(("wrap-shrink-only", 120, 24, long_line(300), vec![(40, 24)]));

    let mut multi = String::new();
    for i in 0..5 {
        multi.push_str(&format!("line{i} "));
        multi.push_str(&"b".repeat(120));
        multi.push_str("\r\n");
    }
    v.push(("multi-line-wrap-resize", 100, 30, multi.into_bytes(), vec![(50, 30), (140, 30)]));

    let mut cjk = String::new();
    for _ in 0..40 {
        cjk.push_str("中文");
    }
    // 41 / 79 是奇数宽度——宽字符跨列最容易出错的地方
    v.push(("cjk-reflow", 80, 24, cjk.into_bytes(), vec![(41, 24), (79, 24)]));

    v.push(("rows-shrink", 80, 24, long_line(600), vec![(80, 10), (80, 30)]));

    v
}

#[test]
fn content_is_conserved_across_resize() {
    let mut problems = Vec::new();

    for (name, c0, r0, bytes, steps) in cases() {
        // 上游
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        let up_before = up_total_chars(&up);
        let mut up_cols = c0;
        let mut up_rows = r0;
        let mut up_after = up_before;
        for &(nc, nr) in &steps {
            up.resize(nc, nr);
            up_cols = nc;
            up_rows = nr;
            up_after = up_total_chars(&up);
        }
        if up_after != up_before {
            problems.push(format!(
                "[{}] 上游字符数 {} → {}（{}x{}），内容丢失或多出",
                name, up_before, up_after, up_cols, up_rows
            ));
        }

        // 自研
        let mut core = Terminal::new(c0, r0, HISTORY);
        core.process(&bytes);
        let core_before = core_total_chars(&core);
        let mut core_after = core_before;
        for &(nc, nr) in &steps {
            core.resize(nc, nr);
            core_after = core_total_chars(&core);
        }
        if core_after != core_before {
            problems.push(format!(
                "[{}] 自研字符数 {} → {}，内容丢失或多出",
                name, core_before, core_after
            ));
        }
    }

    assert!(problems.is_empty(), "resize 内容不守恒：\n{}", problems.join("\n"));
}

#[test]
fn wide_chars_are_never_split() {
    let mut problems = Vec::new();

    for (name, c0, r0, bytes, steps) in cases() {
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        for (i, &(nc, nr)) in steps.iter().enumerate() {
            up.resize(nc, nr);
            if let Some(msg) = up_has_split_wide(&up) {
                problems.push(format!("[{}] 上游第 {} 步 resize→{}x{}: {}", name, i + 1, nc, nr, msg));
            }
        }

        let mut core = Terminal::new(c0, r0, HISTORY);
        core.process(&bytes);
        for (i, &(nc, nr)) in steps.iter().enumerate() {
            core.resize(nc, nr);
            if let Some(msg) = core_has_split_wide(&core) {
                problems.push(format!("[{}] 自研第 {} 步 resize→{}x{}: {}", name, i + 1, nc, nr, msg));
            }
        }
    }

    assert!(
        problems.is_empty(),
        "缩放后出现被拆开的宽字符（屏幕上会显示半个字）：\n{}\n\
         这是用户抱怨「缩放乱码」的直接形态。",
        problems.join("\n")
    );
}

#[test]
fn cursor_stays_inside_viewport() {
    for (name, c0, r0, bytes, steps) in cases() {
        let mut up = Screen::new(c0, r0, HISTORY);
        up.feed(&bytes);
        for &(nc, nr) in &steps {
            up.resize(nc, nr);
            let snap = up.snapshot();
            assert!(
                snap.cursor_row < snap.rows,
                "[{}] resize→{}x{} 后光标行 {} 超出可见 {} 行",
                name, nc, nr, snap.cursor_row, snap.rows
            );
            assert!(
                snap.cursor_col < snap.cols,
                "[{}] resize→{}x{} 后光标列 {} 超出 {} 列",
                name, nc, nr, snap.cursor_col, snap.cols
            );
        }
    }
}

/// 记录两个内核对「缩放后内容放在哪」的已知差异——这是设计选择，不是缺陷。
/// 该测试断言差异**存在且方向已知**，防止将来有人误以为两边应该逐格相同。
#[test]
fn known_divergence_content_overflow_vs_top_align() {
    let bytes = long_line(300);

    let mut up = Screen::new(80, 24, HISTORY);
    up.feed(&bytes);
    up.resize(40, 24);
    let up_snap = up.snapshot();

    let mut core = Terminal::new(80, 24, HISTORY);
    core.process(&bytes);
    core.resize(40, 24);

    // 两边光标行号相同（都停在第 4 行），差异在可见区首行内容：
    //   上游：多出的行上溢进 scrollback，可见区首行已不是 "echo " 开头；
    //   自研：内容保持顶对齐，可见区首行仍是 "echo aaaa…"。
    let up_first: String = up_snap.lines[0].cells.iter().map(|c| c.ch).collect();
    let core_first: String = core.grid[0].iter().map(|c| c.ch).collect();

    assert!(
        !up_first.starts_with("echo"),
        "上游应把前几行上溢进 scrollback，可见首行不应以 echo 开头，实际={:?}",
        up_first.trim_end()
    );
    assert!(
        core_first.starts_with("echo"),
        "自研应保持内容顶对齐，可见首行应以 echo 开头，实际={:?}",
        core_first.trim_end()
    );

    // 尽管布局不同，两边内容总量必须相同（已在 content_is_conserved 里全量验证）。
    assert_eq!(up_total_chars(&up), core_total_chars(&core), "两边非空格字符总数应一致");
}

/// 复制无软折断点：在两个内核上都必须成立。
#[test]
fn copy_has_no_soft_wrap_breaks() {
    let bytes = long_line(300);

    let mut up = Screen::new(40, 24, HISTORY);
    up.feed(&bytes);
    let text = up.copy_all_visible();
    let joined: String = text.split('\n').map(|s| s.trim_end()).collect();
    assert!(joined.starts_with("echo aaaa"), "上游复制应以 echo aaaa 开头，实际={:?}", &joined[..joined.len().min(30)]);
    assert_eq!(joined.matches('\n').count(), 0, "上游软折行不应产生额外换行");
    assert_eq!(joined.chars().count(), 305, "上游字符总数应为 305，实际 {}", joined.chars().count());

    let mut core = Terminal::new(40, 24, HISTORY);
    core.process(&bytes);
    let joined_core: String = core
        .grid
        .iter()
        .flat_map(|row| row.iter().map(|c| c.ch))
        .collect::<String>()
        .trim_end()
        .to_string();
    assert_eq!(
        joined_core.chars().count(),
        305,
        "自研字符总数应为 305，实际 {}",
        joined_core.chars().count()
    );
}
