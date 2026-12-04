//! 金样本夹具执行器（规范 §5 的执行协议，单内核版本）。
//!
//! 读 `golden-samples/cases/*.json`，按 `actions` 顺序驱动 [`Screen`]，再与
//! `expect` 逐字段比对。夹具本身在 `../../golden-samples/`，**不属于任何 crate**：
//! 它是契约，换内核时一行都不用改。
//!
//! # 为什么按目录遍历而不是硬编码 16 个 case
//!
//! 硬编码清单会让「新增夹具忘了接测试」变成静默漏测；而且 `validate.py` 已经
//! 守住夹具集合与规范 §4 清单一致，这里只要「目录里有几份就跑几份」，两边口径
//! 天然不会漂。
//!
//! # 为什么期望值不来自内核
//!
//! 规范 §2：当前内核行为本身有错。若跑一遍它、把输出存成期望，等于把 bug 写成
//! 契约。所以这里的期望全是手算的（见 `bootstrap.py`）。本测试的价值就在于
//! 「手算 vs 内核」不一致时报出来——那是唯一的信号。
//!
//! # `pending_upstream_capture`
//!
//! 登记在这张表里的字段**不比对**（DA2 的版本串随上游变化、`CSI 14t` 依赖宿主
//! 给的像素）。它们是「已知的未知」，不是「已经对上了」。

use std::path::PathBuf;

use serde_json::Value;
use term_screen::{CellColour, CursorKind, RowMeta, RowRole, Screen};

/// 夹具目录。`CARGO_MANIFEST_DIR` = `crates/term-screen`。
fn cases_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../golden-samples/cases")
}

struct Run {
    screen: Screen,
    /// 已排空的应答流（宿主每批之后就该取走，否则会与下一批混在一起）。
    reply_stream: String,
    reply_count: usize,
    clipboard: Option<String>,
    failures: Vec<String>,
}

impl Run {
    fn fail(&mut self, msg: impl Into<String>) {
        self.failures.push(msg.into());
    }

    fn take_replies(&mut self) {
        let out = self.screen.take_replies();
        if !out.is_empty() {
            self.reply_count += 1;
            self.reply_stream.push_str(&out);
        }
    }

    fn apply(&mut self, action: &Value) {
        let ty = action.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "feed" => {
                let text = action.get("bytes").and_then(Value::as_str).unwrap_or("");
                let repeat = action.get("repeat").and_then(Value::as_u64).unwrap_or(1) as usize;
                for _ in 0..repeat {
                    self.screen.feed(text.as_bytes());
                    self.take_replies();
                }
            }
            "resize" => {
                let cols = action.get("cols").and_then(Value::as_u64).unwrap_or(80) as usize;
                let rows = action.get("rows").and_then(Value::as_u64).unwrap_or(24) as usize;
                self.screen.resize(cols, rows);
            }
            "scroll" => {
                let delta = action.get("delta").and_then(Value::as_i64).unwrap_or(0) as i32;
                self.screen.scroll_display(delta);
            }
            "select" => {
                // 复制口径见 `copy_all_visible`：软折行不插 `\n`，行末去尾空格。
                // 夹具里的 `clipboard` 一律**不含尾随换行**——真实剪贴板内容也不含，
                // 尾随换行是行分隔符带来的副作用，不该写进契约。
                let text = self.screen.copy_all_visible();
                self.clipboard = Some(text.trim_end_matches('\n').to_string());
            }
            "check" => {
                if let Some(exp) = action.get("expect") {
                    let mut f = Vec::new();
                    check_expect(&self.screen, exp, self.clipboard.as_deref(), &self.reply_stream,
                                 self.reply_count, &mut f);
                    self.failures.extend(f);
                }
            }
            other => self.fail(format!("未知 action 类型：{other}")),
        }
    }
}

/// 拿一整行文本（行末去尾空格，宽字符 spacer 不抄）。
///
/// spacer 跳过与 `Screen::copy_all_visible` 同一判据——夹具里的 `text` 写的是
/// **人眼看到的字**，不是网格里的格。若这里不跳，`"中文"` 在夹具里得写成
/// `"中 文"`，那才是把内部表示泄漏成契约。
fn row_text(screen: &Screen, row: usize) -> Option<String> {
    let snap = screen.snapshot();
    let r = snap.lines.get(row)?;
    let mut s = String::new();
    let mut after_wide = false;
    for c in &r.cells {
        if after_wide {
            after_wide = false;
            continue;
        }
        s.push(c.ch);
        after_wide = c.wide;
    }
    while s.ends_with(' ') {
        s.pop();
    }
    Some(s)
}

fn row_wraps(screen: &Screen, row: usize) -> Option<bool> {
    let snap = screen.snapshot();
    snap.lines.get(row).map(|r| r.cells.last().map(|c| c.wrapline).unwrap_or(false))
}

fn cell_flag_at(screen: &Screen, row: usize, col: usize) -> Option<(bool, bool)> {
    let snap = screen.snapshot();
    let cell = snap.lines.get(row)?.cells.get(col)?;
    Some((cell.wrapline, cell.wide))
}

/// 上游 `TermMode` 的名字 → 位。**未知名直接判失败**：夹具里的拼写错误若被静默
/// 当成「没这一位」，`mode_unset` 会恒绿。
fn mode_bit(name: &str) -> Option<alacritty_terminal::term::TermMode> {
    use alacritty_terminal::term::TermMode as M;
    Some(match name {
        "SHOW_CURSOR" => M::SHOW_CURSOR,
        "LINE_WRAP" => M::LINE_WRAP,
        "ALT_SCREEN" => M::ALT_SCREEN,
        "BRACKETED_PASTE" => M::BRACKETED_PASTE,
        "APP_CURSOR" => M::APP_CURSOR,
        "APP_KEYPAD" => M::APP_KEYPAD,
        "INSERT" => M::INSERT,
        "ORIGIN" => M::ORIGIN,
        "ALTERNATE_SCROLL" => M::ALTERNATE_SCROLL,
        "SGR_MOUSE" => M::SGR_MOUSE,
        "UTF8_MOUSE" => M::UTF8_MOUSE,
        "MOUSE_REPORT_CLICK" => M::MOUSE_REPORT_CLICK,
        "MOUSE_MOTION" => M::MOUSE_MOTION,
        "FOCUS_IN_OUT" => M::FOCUS_IN_OUT,
        _ => return None,
    })
}

fn shape_of(kind: CursorKind) -> &'static str {
    match kind {
        CursorKind::Block => "block",
        CursorKind::Underline => "underline",
        CursorKind::Beam => "beam",
        CursorKind::HollowBlock => "hollow_block",
        CursorKind::Hidden => "hidden",
    }
}

/// `RowMeta` 里的绝对行号 —— 可见区第 `row` 行（`display_offset == 0` 时）。
fn abs_of_visible(screen: &Screen, row: usize) -> i64 {
    let history = screen.snapshot().history;
    let offset = screen.scroll_offset();
    // 与 `Snapshot` 同口径：可见区第 r 行对应上游 `Line(r - offset)`。
    let line0 = row as i32 - offset as i32;
    screen.meta().abs_of(line0, history)
}

fn check_expect(
    screen: &Screen,
    exp: &Value,
    clipboard: Option<&str>,
    reply_stream: &str,
    reply_count: usize,
    out: &mut Vec<String>,
) {
    let pending: Vec<&str> = exp
        .get("pending_upstream_capture")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    if let Some(v) = exp.get("alt").and_then(Value::as_bool) {
        if screen.in_alt_screen() != v {
            out.push(format!("alt: 期望 {v}，实际 {}", screen.in_alt_screen()));
        }
    }
    if let Some(v) = exp.get("display_offset").and_then(Value::as_u64) {
        if screen.scroll_offset() as u64 != v {
            out.push(format!(
                "display_offset: 期望 {v}，实际 {}",
                screen.scroll_offset()
            ));
        }
    }
    if let Some(v) = exp.get("history").and_then(Value::as_u64) {
        if screen.snapshot().history as u64 != v {
            out.push(format!("history: 期望 {v}，实际 {}", screen.snapshot().history));
        }
    }
    if let Some(v) = exp.get("content_chars").and_then(Value::as_u64) {
        if screen.total_chars() as u64 != v {
            out.push(format!(
                "content_chars: 期望 {v}，实际 {}",
                screen.total_chars()
            ));
        }
    }
    if let Some(v) = exp.get("cursor_visible").and_then(Value::as_bool) {
        let actual = screen.snapshot().cursor_visible;
        if actual != v {
            out.push(format!("cursor_visible: 期望 {v}，实际 {actual}"));
        }
    }
    if let Some(v) = exp.get("cursor_shape").and_then(Value::as_str) {
        let actual = shape_of(screen.snapshot().cursor_kind);
        if actual != v {
            out.push(format!("cursor_shape: 期望 {v}，实际 {actual}"));
        }
    }
    if let Some(cur) = exp.get("cursor") {
        let snap = screen.snapshot();
        let line = cur.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
        let col = cur.get("col").and_then(Value::as_u64).unwrap_or(0) as usize;
        if snap.cursor_row != line || snap.cursor_col != col {
            out.push(format!(
                "cursor: 期望 ({line}, {col})，实际 ({}, {})",
                snap.cursor_row, snap.cursor_col
            ));
        }
    }
    if let Some(rows) = exp.get("visible_lines").and_then(Value::as_array) {
        for r in rows {
            let row = r.get("row").and_then(Value::as_u64).unwrap_or(0) as usize;
            let want = r.get("text").and_then(Value::as_str).unwrap_or("");
            match row_text(screen, row) {
                Some(actual) => {
                    if actual != want {
                        out.push(format!("row {row} 文本：期望 {want:?}，实际 {actual:?}"));
                    }
                }
                None => out.push(format!("row {row} 越界（rows={}）", screen.rows())),
            }
            if let Some(want_wrap) = r.get("wrap").and_then(Value::as_bool) {
                match row_wraps(screen, row) {
                    Some(actual) => {
                        if actual != want_wrap {
                            out.push(format!(
                                "row {row} wrap：期望 {want_wrap}，实际 {actual}"
                            ));
                        }
                    }
                    None => out.push(format!("row {row} 越界（rows={}）", screen.rows())),
                }
            }
        }
    }
    if let Some(modes) = exp.get("modes").and_then(Value::as_array) {
        for m in modes.iter().filter_map(Value::as_str) {
            match mode_bit(m) {
                Some(bit) => {
                    if !screen.mode().contains(bit) {
                        out.push(format!("模式 {m} 应为置位，实际未置位"));
                    }
                }
                None => out.push(format!("未知模式名 {m}（夹具拼写错误？）")),
            }
        }
    }
    if let Some(roles) = exp.get("row_roles").and_then(Value::as_array) {
        let meta: &RowMeta = screen.meta();
        for r in roles {
            let row = r.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let want = r.get("role").and_then(Value::as_str).unwrap_or("");
            let abs = abs_of_visible(screen, row);
            let actual = match meta.role(abs) {
                RowRole::Plain => "plain",
                RowRole::Continuation => "continuation",
                RowRole::Prompt => "prompt",
            };
            if actual != want {
                out.push(format!("row {row} 角色：期望 {want}，实际 {actual}"));
            }
        }
    }
    if let Some(v) = exp.get("command_block_count").and_then(Value::as_u64) {
        let n = screen.to_grid_snapshot(0).blocks.len() as u64;
        if n != v {
            out.push(format!("command_block_count：期望 {v}，实际 {n}"));
        }
    }
    if let Some(v) = exp.get("base_row").and_then(Value::as_i64) {
        let base = screen.meta().base();
        if base != v {
            out.push(format!("base_row：期望 {v}，实际 {base}"));
        }
    }
    if let Some(want) = exp.get("clipboard").and_then(Value::as_str) {
        match clipboard {
            Some(actual) if actual == want => {}
            Some(actual) => out.push(format!(
                "clipboard：期望 {} 字符，实际 {} 字符（前 60：{:?}）",
                want.chars().count(),
                actual.chars().count(),
                actual.chars().take(60).collect::<String>()
            )),
            None => out.push("clipboard：夹具要复制结果，但 actions 里没有 select".into()),
        }
    }
    if let Some(writes) = exp.get("pty_writes").and_then(Value::as_array) {
        // 有序子串：应答流里必须按这个次序出现这些片段。用「子串」而不是「逐段
        // 相等」，是因为上游可能在同一批里合并相邻应答；次序才是契约。
        let mut cursor = 0usize;
        for w in writes.iter().filter_map(Value::as_str) {
            match reply_stream[cursor..].find(w) {
                Some(pos) => cursor += pos + w.len(),
                None => out.push(format!(
                    "pty_writes：应答流里找不到（或次序不对）{w:?}；实际流 {:?}",
                    reply_stream
                )),
            }
        }
    }
    if let Some(asserts) = exp.get("assertions").and_then(Value::as_array) {
        for a in asserts {
            let op = a.get("op").and_then(Value::as_str).unwrap_or("");
            match op {
                "cell_flag" => {
                    let row = a.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let col = a.get("col").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let flag = a.get("flag").and_then(Value::as_str).unwrap_or("");
                    let absent = a.get("absent").and_then(Value::as_bool).unwrap_or(false);
                    match cell_flag_at(screen, row, col) {
                        Some((wrapline, wide)) => {
                            let has = match flag {
                                "WRAPLINE" => wrapline,
                                "WIDE_CHAR" => wide,
                                other => {
                                    out.push(format!(
                                        "cell_flag 不支持 {other}（快照层面没有这一位）"
                                    ));
                                    continue;
                                }
                            };
                            if has == absent {
                                out.push(format!(
                                    "cell_flag ({row},{col}) {flag}：期望 {}，实际 {}",
                                    if absent { "不带" } else { "带" },
                                    if has { "带" } else { "不带" }
                                ));
                            }
                        }
                        None => out.push(format!("cell_flag ({row},{col}) 越界")),
                    }
                }
                "no_split_wide_char" => {
                    if let Some(detail) = screen.split_wide_char() {
                        out.push(format!("no_split_wide_char：{detail}"));
                    }
                }
                "mode_set" | "mode_unset" => {
                    let name = a.get("mode").and_then(Value::as_str).unwrap_or("");
                    let want = op == "mode_set";
                    match mode_bit(name) {
                        Some(bit) => {
                            let has = screen.mode().contains(bit);
                            if has != want {
                                out.push(format!(
                                    "模式 {name}：期望 {}，实际 {}",
                                    if want { "置位" } else { "未置位" },
                                    if has { "置位" } else { "未置位" }
                                ));
                            }
                        }
                        None => out.push(format!("未知模式名 {name}")),
                    }
                }
                "pty_write_count_at_least" => {
                    let n = a.get("n").and_then(Value::as_u64).unwrap_or(0) as usize;
                    if reply_count < n {
                        out.push(format!("pty_write_count：期望至少 {n}，实际 {reply_count}"));
                    }
                }
                "abs_row_align" => {
                    let meta = screen.meta();
                    let snap = screen.snapshot();
                    let want = snap.history + snap.rows;
                    if meta.len() != want {
                        out.push(format!(
                            "abs_row_align：侧表 {} 行，网格 {} 行（history+rows）",
                            meta.len(),
                            want
                        ));
                    }
                    if !meta.is_empty() && meta.newest() - meta.base() + 1 != meta.len() as i64 {
                        out.push(format!(
                            "abs_row_align：绝对行号不连续（base {} .. newest {}，{} 行）",
                            meta.base(),
                            meta.newest(),
                            meta.len()
                        ));
                    }
                }
                "cell_fg" | "cell_bg" => {
                    let row = a.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let col = a.get("col").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let want = a.get("value").and_then(Value::as_str).unwrap_or("");
                    let snap = screen.snapshot();
                    let cell = snap.lines.get(row).and_then(|r| r.cells.get(col));
                    let Some(cell) = cell else {
                        out.push(format!("{op} ({row},{col}) 越界"));
                        continue;
                    };
                    let c = if op == "cell_fg" { cell.fg } else { cell.bg };
                    let actual = match c {
                        CellColour::Default => "default".to_string(),
                        CellColour::Indexed(i) => format!("indexed:{i}"),
                        CellColour::Rgb(r, g, b) => format!("rgb:{r},{g},{b}"),
                    };
                    if actual != want {
                        out.push(format!("{op} ({row},{col})：期望 {want}，实际 {actual}"));
                    }
                }
                other => out.push(format!("未知算子 {other}")),
            }
        }
    }

    if !pending.is_empty() {
        // 登记在案的字段不比对——写进失败信息没有意义，但要确认它们是**真的**
        // 待捕获项（名字必须在 expect 里出现过），否则「登记了但没人清」会烂在表里。
        for name in pending {
            let known = matches!(
                name,
                "da2_reply" | "csi14t_reply" | "ocolor_reply" | "pty_writes" | "title"
            );
            if !known {
                out.push(format!("pending_upstream_capture 里出现未知字段名 {name}"));
            }
        }
    }
}

#[test]
fn every_golden_case_holds_for_the_upstream_kernel() {
    let dir = cases_dir();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("读不到夹具目录 {}：{e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|e| e == "json").unwrap_or(false))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "夹具目录为空：{}", dir.display());

    let mut report = Vec::new();
    for path in &files {
        let raw = std::fs::read_to_string(path).expect("读夹具");
        let case: Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("{} 不是合法 JSON：{e}", path.display()));
        let id = case.get("id").and_then(Value::as_str).unwrap_or("");
        let setup = &case["setup"];
        let cols = setup.get("cols").and_then(Value::as_u64).unwrap_or(80) as usize;
        let rows = setup.get("rows").and_then(Value::as_u64).unwrap_or(24) as usize;
        let history = setup.get("history_size").and_then(Value::as_u64).unwrap_or(0) as usize;

        let mut run = Run {
            screen: Screen::new(cols, rows, history),
            reply_stream: String::new(),
            reply_count: 0,
            clipboard: None,
            failures: Vec::new(),
        };
        if let Some(actions) = case.get("actions").and_then(Value::as_array) {
            for a in actions {
                run.apply(a);
            }
        }
        check_expect(
            &run.screen,
            &case["expect"],
            run.clipboard.as_deref(),
            &run.reply_stream,
            run.reply_count,
            &mut run.failures,
        );

        if run.failures.is_empty() {
            report.push(format!("  ✓ {id}"));
        } else {
            report.push(format!("  ✗ {id}"));
            for f in &run.failures {
                report.push(format!("      {f}"));
            }
        }
    }

    let failed = report.iter().filter(|l| l.contains('✗')).count();
    if failed > 0 {
        panic!(
            "{} / {} 份金样本与上游内核对不上：\n{}",
            failed,
            files.len(),
            report.join("\n")
        );
    }
    println!("{} 份金样本全部通过", files.len());
}
