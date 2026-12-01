//! 终端键盘焦点归属的单测：方向键必须进 PTY（owner 症状 3）。
//!
//! 由 `pre_update_gate.rs` 的 `#[cfg(test)] #[path = "pre_update_gate_focus_tests.rs"]`
//! 挂回。与 `pre_update_gate.rs` 里 `mod tests` 的「模态吞键」主题分开——一个主题
//! 一个 `*_tests.rs`，键盘归属与模态吞键各占一份，不互相稀释判据。
//!
//! # 两条根因
//!
//! 1. egui 焦点锁：终端 pane 没有 `EventFilter` 时，按 ↑ 的那一帧帧末
//!    `Focus::end_pass` 会把焦点换到锥内最近的 chrome 控件（标签条 / 工具行 /
//!    快捷栏 / 状态栏 / 地址栏 / tmux 面板按钮）。下一帧起 `has_focus()` 为假，
//!    整块键盘被跳过——连字母也不再进 PTY。
//! 2. 全局快捷键的 `Up`→`Text.LineUp` / `Down`→`Text.LineDown` 两条出厂绑定：
//!    `handle_global_shortcuts` 跑在 `pane.rs` 的键盘块之前，终端有焦点时不挡它
//!    就会把 ↑/↓ 匹配成菜单动作并 `eat` 掉，方向键到不了 PTY。

use super::*;
use crate::ui::lifecycle_test_support::{window_with, with_temp_profile};

/// 记录写入字节的假通道：让「方向键确实进 PTY」成为可断言的客观事实。
/// `RecordingChannel`（lifecycle_test_support）的 `write` 是空操作，方向键
/// 字节到没到 PTY 只能靠它记下来。
///
/// `Clone` 只克隆内部 `Arc`：通道拿走一份，测试侧留一份读字节。
#[derive(Clone, Default)]
struct ByteRec(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl ByteRec {
    fn written(&self) -> Vec<u8> {
        self.0
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl term_runtime::channel::TermChannel for ByteRec {
    fn drain(&mut self) -> Vec<u8> {
        Vec::new()
    }
    fn write(&mut self, bytes: &[u8]) {
        if let Ok(mut g) = self.0.lock() {
            g.extend_from_slice(bytes);
        }
    }
    fn resize(&mut self, _cols: usize, _rows: usize) {}
    fn poll(&mut self) -> Option<String> {
        None
    }
    fn finished(&self) -> bool {
        false
    }
    fn close(&mut self) {}
    fn description(&self) -> &str {
        "byte-recorder"
    }
}

/// 一枚方向键 / Tab / Esc 按下。
fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// 一枚带修饰键的按键（Shift+↑ 用）。
fn key_event_mods(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// 带字节记录通道的窗口：一帧真 `draw`（含前置门控），方向键字节可读。
fn byte_window(ctx: &egui::Context, rec: &std::sync::Arc<ByteRec>) -> TerminalWindow {
    let pool = std::sync::Arc::new(term_session::SessionPool::new());
    let ch = Box::new((**rec).clone()) as Box<dyn term_runtime::channel::TermChannel>;
    let tab = crate::ui::terminal::make_tab_with_channel(
        &pool,
        term_core::session::SessionConfig::new(term_core::session::Protocol::Shell),
        ch,
        egui::Id::new(("focus_e2e", 0)),
        ctx,
    );
    window_with(pool, ctx, vec![tab])
}

/// 一帧真 `draw`（含前置门控），方向键字节可读。
fn frame(win: &mut TerminalWindow, ctx: &egui::Context, events: Vec<egui::Event>) {
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 760.0),
            )),
            events,
            ..Default::default()
        },
        |ctx| win.draw(ctx),
    );
}

/// 点击终端区（与既有 `click_terminal` 同一条路径），再按方向键，断言 PTY 收到字节。
///
/// 两条根因都被这一条钉住（见文件头注释）。两帧序列：点击 → 下一帧方向键，
/// 正是「`request_focus()` 下一帧才生效」的可证伪断言。
#[test]
fn arrow_keys_reach_the_pty_after_clicking_the_terminal() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);

        // 首帧：egui 需要先把 widget 注册进 focus_widgets_cache 才会响应点击
        // （`click_terminal` 的既有用例在 ①②③ 之后才点，这里单独补一帧）。
        frame(&mut win, &ctx, Vec::new());

        // 点终端（单击 = 主钮 press+release）。指针必须先移动到位（egui
        // 按帧差分指针位置，press 那帧才知道往哪点），再在同一帧 press+release。
        let pos = egui::Pos2::new(640.0, 400.0);
        frame(&mut win, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &mut win,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        // 下一帧：`request_focus` 已落地，pane 真的持有焦点，过滤生效
        // （`set_focus_lock_filter` 只在「上一帧也持有焦点」时写过滤，点击帧设的
        // 过滤下一帧的 `begin_pass` 才读得到，所以这里空跑一帧让过滤落地）。
        frame(&mut win, &ctx, Vec::new());
        assert!(
            ctx.memory(|m| m.focused().is_some()),
            "终端必须先真的拿到焦点——否则方向键进不了 PTY"
        );

        // 按 ↑：字节必须是 ESC [ A（DECCKM 关着）。过滤已生效，帧末不跳焦点。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        crate::ui::lifecycle_test_support::eventually("按 ↑ 后 PTY 收到字节", || {
            rec.written() == b"\x1b[A"
        });
        assert!(
            ctx.memory(|m| m.focused().is_some()),
            "按 ↑ 后焦点必须还在终端——egui 不许把方向键拿去跳焦点"
        );

        // 再按 ↓：连续移动仍保持焦点，字节是 ESC [ B。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowDown)]);
        crate::ui::lifecycle_test_support::eventually("按 ↓ 后 PTY 收到字节", || {
            rec.written() == b"\x1b[A\x1b[B"
        });
        assert!(
            ctx.memory(|m| m.focused().is_some()),
            "连续按 ↓ 后焦点必须还在终端"
        );
    });
}

/// 焦点在 chrome 控件时按 ↑：不写 PTY（方向键只在终端里有焦点时进 PTY）。
#[test]
fn arrow_keys_do_not_reach_the_pty_when_focus_is_elsewhere() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);
        // 不给终端焦点，直接按 ↑。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        // 没有终端焦点时 ↑ 不许写 PTY——但要等会话线程消费完命令再断言。
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(rec.written(), b"", "没有终端焦点时 ↑ 不许写 PTY");
    });
}

/// Shift+↑ 是外壳选择手势：不写 PTY（`select::key_to_op` 在键盘块里先命中）。
#[test]
fn shift_arrow_selects_instead_of_writing_to_the_pty() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);

        frame(&mut win, &ctx, Vec::new());
        let pos = egui::Pos2::new(640.0, 400.0);
        frame(&mut win, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &mut win,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(&mut win, &ctx, Vec::new());
        frame(
            &mut win,
            &ctx,
            vec![key_event_mods(
                egui::Key::ArrowUp,
                egui::Modifiers::SHIFT,
            )],
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(rec.written(), b"", "Shift+↑ 不许写 PTY（它是选择手势）");
    });
}

/// 地址栏编辑态点终端 → 焦点归终端（第 3 条：地址栏不再每帧自动夺回）。
#[test]
fn clicking_the_terminal_steals_focus_from_the_address_bar() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);

        frame(&mut win, &ctx, Vec::new());
        // 打开地址栏（Alt+D 等价入口），它会把焦点给输入框。
        win.open_address_bar("", None);
        frame(&mut win, &ctx, Vec::new());
        // 点终端。
        let pos = egui::Pos2::new(640.0, 400.0);
        frame(&mut win, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &mut win,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(&mut win, &ctx, Vec::new());
        // 下一帧焦点必须属于终端 pane（`pane_focus_id`），不是地址栏输入框。
        assert!(
            win.pane_focus_id
                .is_some_and(|id| ctx.memory(|m| m.focused() == Some(id))),
            "点了终端之后焦点必须属于终端，而不是地址栏输入框"
        );
        // 方向键随后进 PTY：地址栏不再每帧夺回焦点。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        crate::ui::lifecycle_test_support::eventually("地址栏失焦后 ↑ 进 PTY", || {
            rec.written() == b"\x1b[A"
        });
    });
}

/// 无候选时 ↑ 写 PTY；补全关闭/无候选时绝不吞 ↑（第 4 条：可见性与键盘同判据）。
/// 用真补全状态直接驱动：候选为空 → `popup_visible` 假 → ↑ 归 PTY。
#[test]
fn arrow_reaches_the_pty_when_completion_has_no_candidates() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);

        frame(&mut win, &ctx, Vec::new());
        let pos = egui::Pos2::new(640.0, 400.0);
        frame(&mut win, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &mut win,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(&mut win, &ctx, Vec::new());
        // 补全开着但候选为空（`popup_visible` 为假）：↑ 必须进 PTY。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        crate::ui::lifecycle_test_support::eventually("无候选时 ↑ 进 PTY", || {
            rec.written() == b"\x1b[A"
        });
    });
}

/// 有候选时 ↑ 选候选且**不**写 PTY；Esc 关闭后 ↑ 写 PTY（第 4 条）。
#[test]
fn arrows_select_the_candidate_when_the_popup_is_visible() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let rec = std::sync::Arc::new(ByteRec::default());
        let mut win = byte_window(&ctx, &rec);

        frame(&mut win, &ctx, Vec::new());
        let pos = egui::Pos2::new(640.0, 400.0);
        frame(&mut win, &ctx, vec![egui::Event::PointerMoved(pos)]);
        frame(
            &mut win,
            &ctx,
            vec![
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        frame(&mut win, &ctx, Vec::new());

        // 造一条真实候选：命令行历史里有 `git status`，输入行敲 `git st`，
        // `recompute` 同帧就会把它算出来（补全语义层的既有路径）。
        win.command_history.push("git status", 0);
        frame(&mut win, &ctx, vec![egui::Event::Text("git st".to_owned())]);

        // 有候选时 ↑：归补全（`popup_visible` 真），不写 PTY。断言用「结尾不是
        // ESC [ A」是因为之前的 `git st` 文本帧已写过字节，`rec` 是累计的。
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        let written = rec.written();

        assert!(
            !written.ends_with(b"\x1b[A"),
            "有候选时 ↑ 不许写 PTY（它归补全）；实际写进 {:?}",
            String::from_utf8_lossy(&written)
        );
        assert!(
            !win.completion_state.candidates().is_empty(),
            "输入 `git st` 后必须有候选——否则这一格没测到补全"
        );
        // Esc 关闭弹层；随后 ↑ 归 PTY。先清空输入行，否则 `recompute` 每帧
        // 都会从 `git st` 再算出候选，弹层一关又立刻弹回来。
        win.tabs[0].input_line.clear();
        frame(&mut win, &ctx, vec![key_event(egui::Key::Escape)]);
        frame(&mut win, &ctx, vec![key_event(egui::Key::ArrowUp)]);
        crate::ui::lifecycle_test_support::eventually("Esc 后 ↑ 进 PTY", || {
            rec.written() == b"git st\x1b[A"
        });
    });
}
