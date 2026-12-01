//! 每帧**统一前置阶段**：锁屏输入边界 / 模态键盘吞入 / 全局快捷键门控 /
//! 偏好版本号同步。
//!
//! 这些事过去散在 `mod.rs::draw` 顶部，顺序还不对——`handle_global_shortcuts`
//! 跑在 `lock.locked` 判断之前，锁着的时候快捷键照样开火。收口到一处之后，
//! `draw` 顶部只剩一次调用，锁屏成为真正的输入边界（只让 `draw_lock` 处理自己的键）。

use eframe::egui;

use crate::ui::*;

impl TerminalWindow {
    /// 帧首的一次性前置处理。返回 `true` = 本帧已经画完（锁屏），`draw` 直接收尾。
    pub(in crate::ui) fn pre_update_gate(&mut self, ctx: &egui::Context) -> bool {
        // 空闲超时先判：这一帧刚派发的 Lock 立刻生效，不留一帧空窗。
        self.poll_lock_timeout(ctx);
        if self.view.lock.locked {
            // 锁屏是凭据边界：后台隧道 / Filer 仍可调用 resolve_auth，
            // 必须把运行时明文与重建副本一并清掉，否则锁屏期间还能重建密码。
            crate::ui::dialogs::vault::clear_runtime_secrets();
            // 锁屏是**用户键盘输入**的边界，但不是「后台脚本与界面之间的
            // 非键盘往返」的边界：触发器脚本不会因为屏幕锁了就停。若把这几条
            // 队列连同整帧一起跳过，脚本的 app_* 会在 2 秒后误报 Timeout，
            // 脚本面板也会卡在「在跑」。它们不画模态、不吃按键，先消费掉。
            // `poll_script_ask` 仍留在解锁后的帧：ask/pick 需要用户应答，
            // 锁屏期间弹模态会破坏输入边界。
            self.drain_app_requests();
            self.drain_script_activated();
            self.poll_script();
            self.poll_script_panel();
            // 锁屏是输入边界：不派发全局快捷键、不吞键。
            // 密码框需要的 Enter 与字符由 `draw_lock` 自己处理。
            self.draw_lock(ctx);
            return true;
        }
        self.confirm_pre_update(ctx);
        self.paste_pre_update(ctx);
        self.handle_global_shortcuts(ctx);
        self.sync_prefs_rev(ctx);
        self.eat_modal_keys(ctx);
        false
    }

    /// 把「盘上偏好写过了」同步成窗口上的 `prefs_rev`。
    ///
    /// `save_prefs` 的调用点散在十几个文件里，逐处 `self.prefs_rev += 1` 既改不完
    /// 也会漏。写口 `term_profile::prefs::save` 在成功时推进全局 generation，
    /// 这里每帧只取一次——版本号因此仍是「每次成功写入 +1」，但只归正在绘制的
    /// 窗口所有：测试里直接 `app_snapshot()` 不会读到别的用例写盘留下的数字。
    pub(in crate::ui) fn sync_prefs_rev(&mut self, ctx: &egui::Context) {
        let generation = term_profile::prefs::write_generation();
        if generation != self.prefs_rev {
            let bumped = generation > self.prefs_rev;
            self.prefs_rev = generation;
            if bumped {
                ctx.request_repaint();
            }
        }
        // 同一帧可能既有启动期迁移丢弃项，又有写盘失败（两者都只提示一次）。
        // 先都取到局部表里再拼成一条：过去后者直接覆盖前者，且前者已被 take
        // 掉，那条提示就永久丢了。两个槽都取走即清空，不会下一帧重复弹。
        let mut notices = Vec::new();
        if let Some(note) = crate::ui::dialogs::shortcuts::take_startup_migration_notice() {
            notices.push(note);
        }
        if let Some(err) = term_profile::prefs::last_save_error() {
            notices.push(err.message().to_string());
            term_profile::prefs::clear_last_save_error();
        }
        if !notices.is_empty() {
            // commit_note 同时抬到前景 Notice（错误类不会被普通提示冲掉）。
            self.commit_note(Some(notices.join("\n")));
            ctx.request_repaint();
        }
    }

    /// 模态期间的键盘收口：灰罩只吞鼠标，键盘在这里按**白名单**统一处理。
    ///
    /// 白名单里的弹窗带 `TextEdit`，键盘必须原样交给它们（连 Esc/Enter 都由
    /// 控件自己的 `DialogKeys` 契约解释）；不在白名单的纯确认弹窗独占键盘，
    /// 剩下的 `Key` / `Text` / `Paste` 一律吃掉，不让它穿过灰罩漏进终端。
    fn eat_modal_keys(&self, ctx: &egui::Context) {
        if !should_eat(self.modal_dialog_open(), keyboard_whitelist(self)) {
            return;
        }
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                )
            });
        });
    }
}

/// 吞键盘的唯一判据：有模态、且那个模态不在「键盘归自己」的白名单里。
fn should_eat(modal: bool, whitelisted: bool) -> bool {
    modal && !whitelisted
}

/// 带输入框 / 需要自己解释键盘的模态。漏一个，那个弹窗的打字就废了——
/// 所以清单按「有 TextEdit 或自定义键盘契约」逐项列全，而不是按 `DialogId` 猜。
fn keyboard_whitelist(win: &TerminalWindow) -> bool {
    let v = &win.view;
    // 与 `dialogs/shortcuts.rs` 的 `overlay_open` **同源**：`show_shortcuts` /
    // `show_tmux` 这两个浮层既吃键盘（在 `overlay_open` 里），又带自己的
    // `TextEdit`（快捷键重绑 / tmux 改名与发送），所以必须同时留在白名单——
    // 否则它们的 ↑/↓/打字会在事件层被 `eat_modal_keys` 吞掉，pane 无从感知。
    v.show_settings
        || v.show_new_session
        || v.show_triggers
        || v.show_onekeys
        || v.show_quick_commands
        || v.show_shortcuts
        || v.show_tmux
        || v.show_log_settings
        || v.show_preview
        || v.show_profile_choice
        || win.pending_paste.is_some()
        || win.xfer_prompt.is_some()
        || win.script_ask.is_some()
        || win.connector.is_some()
        || win.tunnel_editor.is_some()
        || win.filer.has_modal()
        || win.script_manager.is_some()
        || win.script_editor.is_some()
        || win.onekeys_edit.as_ref().is_some_and(|e| e.new_scheme_modal)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// 带字节记录通道的窗口：一帧真 `draw`（含前置门控），方向键字节可读。
    fn byte_window(
        ctx: &egui::Context,
        rec: &std::sync::Arc<ByteRec>,
    ) -> crate::ui::TerminalWindow {
        let pool = std::sync::Arc::new(term_session::SessionPool::new());
        let ch = Box::new((**rec).clone()) as Box<dyn term_runtime::channel::TermChannel>;
        let tab = crate::ui::terminal::make_tab_with_channel(
            &pool,
            term_core::session::SessionConfig::new(term_core::session::Protocol::Shell),
            ch,
            egui::Id::new(("focus_e2e", 0)),
            ctx,
        );
        crate::ui::lifecycle_test_support::window_with(pool, ctx, vec![tab])
    }

    /// 点击终端区（与既有 `click_terminal` 同一条路径），再按方向键，断言 PTY 收到字节。
    #[test]
    fn arrow_keys_reach_the_pty_after_clicking_the_terminal() {
        crate::ui::lifecycle_test_support::with_temp_profile(|| {
            let ctx = egui::Context::default();
            let rec = std::sync::Arc::new(ByteRec::default());
            let mut win = byte_window(&ctx, &rec);

            let pos = egui::Pos2::new(640.0, 400.0);
            let click = vec![
                egui::Event::PointerMoved(pos),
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
            ];
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 760.0),
                    )),
                    events: click,
                    ..Default::default()
                },
                |ctx| win.draw(ctx),
            );
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 760.0),
                    )),
                    ..Default::default()
                },
                |ctx| win.draw(ctx),
            );
            eprintln!("DEBUG focused={:?} tabs={} session_none={}", ctx.memory(|m| m.focused()), win.tabs.len(), win.tabs[0].session.is_none());
            assert!(
                ctx.memory(|m| m.focused().is_some()),
                "终端必须先真的拿到焦点——否则方向键进不了 PTY"
            );

            // 按 ↑：过滤已生效，字节必须是 ESC [ A（DECCKM 关着）。
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 760.0),
                    )),
                    events: vec![key_event(egui::Key::ArrowUp)],
                    ..Default::default()
                },
                |ctx| win.draw(ctx),
            );
            assert_eq!(rec.written(), b"\x1b[A", "按 ↑ 后 PTY 必须收到方向键字节");
            assert!(
                ctx.memory(|m| m.focused().is_some()),
                "按 ↑ 后焦点必须还在终端——egui 不许把方向键拿去跳焦点"
            );

            // 再按 ↓：连续移动仍保持焦点，字节是 ESC [ B。
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 760.0),
                    )),
                    events: vec![key_event(egui::Key::ArrowDown)],
                    ..Default::default()
                },
                |ctx| win.draw(ctx),
            );
            assert_eq!(rec.written(), b"\x1b[A\x1b[B", "连续按 ↓ 也必须进 PTY");
            assert!(
                ctx.memory(|m| m.focused().is_some()),
                "连续按 ↓ 后焦点必须还在终端"
            );
        });
    }

    /// 焦点在 chrome 控件时按 ↑：不写 PTY（方向键只在终端里有焦点时进 PTY）。
    #[test]
    fn arrow_keys_do_not_reach_the_pty_when_focus_is_elsewhere() {
        crate::ui::lifecycle_test_support::with_temp_profile(|| {
            let ctx = egui::Context::default();
            let rec = std::sync::Arc::new(ByteRec::default());
            let mut win = byte_window(&ctx, &rec);
            // 不给终端焦点，直接按 ↑。
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 760.0),
                    )),
                    events: vec![key_event(egui::Key::ArrowUp)],
                    ..Default::default()
                },
                |ctx| win.draw(ctx),
            );
            assert_eq!(rec.written(), b"", "没有终端焦点时 ↑ 不许写 PTY");
        });
    }

    /// 灰罩吞鼠标不吞键盘：只有「模态 + 不在白名单」这一格才吞键盘。
    /// 白名单覆盖不全时，带输入框的弹窗会被这一刀割掉——四格里那两格必须保持 false。
    #[test]
    fn only_a_non_whitelisted_modal_eats_the_keyboard() {
        assert!(should_eat(true, false));
        assert!(!should_eat(true, true));
        assert!(!should_eat(false, false));
        assert!(!should_eat(false, true));

        // 同一枚裸 Enter 走完整 draw()：前置门控里锁屏 / 确认弹窗要读它，
        // 连接态要留给 PTY，断开态才归重连。全局快捷键的收集判据必须是
        // disconnect_banner_visible——终端自己抢焦点会让任何依赖
        // `wants_keyboard_input()` 的摘键方案失效（本用例 ③ 专测这一点）。
        fn enter() -> egui::Event {
            egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }
        }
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
        /// 点一下终端区：真实用户打字前都会先点窗格，这里照同样的路径让
        /// `pane.rs::resp.request_focus()` 生效，下一帧终端才真的持有焦点。
        fn click_terminal() -> Vec<egui::Event> {
            let pos = egui::Pos2::new(640.0, 400.0);
            vec![
                egui::Event::PointerMoved(pos),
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
            ]
        }
        fn window(ctx: &egui::Context) -> TerminalWindow {
            use crate::ui::lifecycle_test_support::{fake_tab, window_with, CloseCount};
            let pool = std::sync::Arc::new(term_session::SessionPool::new());
            window_with(
                pool.clone(),
                ctx,
                vec![fake_tab(&pool, ctx, 0, &CloseCount::default())],
            )
        }

        crate::ui::lifecycle_test_support::with_temp_profile(|| {
            let ctx = egui::Context::default();

            // ① 确认弹窗：Enter = CANCEL_DEFAULT（No），不重连也不漏进 PTY。
            let mut win = window(&ctx);
            win.confirm.pending = Some(crate::ui::dialogs::confirm::ConfirmClose::Tab(
                win.tabs[0].identity,
            ));
            let baseline = win.reconnect.next_gen();
            frame(&mut win, &ctx, vec![enter()]);
            assert!(win.confirm.pending.is_none(), "确认弹窗的 Enter 必须走到 CANCEL_DEFAULT");
            assert!(!win.reconnect.stale(baseline), "确认弹窗的 Enter 不该重连");

            // ② 锁屏：先给密码框焦点，再按 Enter 提交并解锁。
            let mut win = window(&ctx);
            win.view.lock.locked = true;
            frame(&mut win, &ctx, Vec::new());
            win.lock_password = "correct-horse-battery-staple".into();
            frame(&mut win, &ctx, vec![enter()]);
            assert!(!win.view.lock.locked, "锁屏 Enter 必须能提交密码并解锁");

            // ③ 命令面板（浮层）：Enter 由面板自己的 `key_pressed` 解释并关窗，
            //    全局快捷键既不派发也不吞掉它；连着的时候也绝不重连。
            let mut win = window(&ctx);
            win.view.command_palette.visible = true;
            win.palette_input = "=1+1".into();
            let baseline = win.reconnect.next_gen();
            frame(&mut win, &ctx, vec![enter()]);
            assert!(!win.view.command_palette.visible, "命令面板的 Enter 必须照旧关窗");
            assert!(!win.reconnect.stale(baseline), "命令面板的 Enter 不该重连");

            // ④ 连接态 + **终端真的持有焦点**：真 PTY 里敲 HELLO_MARK + Enter，
            //    屏幕出现回显（命令已执行），重连代数与 connector 都不动。
            //    这格正是前三轮修复的失效点：打字时 `ctx.wants_keyboard_input()`
            //    为 true，旧代码因此从不摘键，裸 Return 被全局快捷键派发。
            let pool = std::sync::Arc::new(term_session::SessionPool::new());
            let tab = crate::ui::lifecycle_test_support::real_shell_tab(&pool, &ctx, 7);
            let sid = tab.session.expect("真 shell 标签必须持有会话");
            let mut win = crate::ui::lifecycle_test_support::window_with(
                pool.clone(), &ctx, vec![tab],
            );
            let baseline = win.reconnect.next_gen();
            frame(&mut win, &ctx, click_terminal());
            frame(&mut win, &ctx, Vec::new());
            assert!(
                ctx.memory(|m| m.focused().is_some()),
                "终端必须先真的拿到焦点——否则这一格没有覆盖根因"
            );
            frame(
                &mut win,
                &ctx,
                vec![egui::Event::Text("HELLO_MARK".to_owned()), enter()],
            );
            crate::ui::lifecycle_test_support::eventually("真终端回显 HELLO_MARK", || {
                pool.screen(sid).is_some_and(|snap| {
                    // 回显只是 tty 逐字吐出的那一行；Enter 抵达 PTY 后 shell 还会
                    // 再把名字吐一遍（command not found），两行同时出现才算 \r 到了。
                    snap.screen_text()
                        .lines()
                        .filter(|line| line.contains("HELLO_MARK"))
                        .count()
                        >= 2
                })
            });
            assert!(!win.reconnect.stale(baseline), "连接态在真终端打字 Enter 不重连");
            assert!(win.connector.is_none(), "连接态 Enter 不许起 connector");

            // ⑤ 断开态：banner 可见，Enter 才归重连。
            win.tabs[0].close();
            let baseline = win.reconnect.next_gen();
            frame(&mut win, &ctx, vec![enter()]);
            assert!(win.reconnect.stale(baseline), "断开态 Enter 才重连");
        });
    }

    /// 脚本编辑器带 `TextEdit`，开着时必须留在白名单里；关掉后不能再占白名单。
    #[test]
    fn script_editor_is_whitelisted_only_while_open() {
        let ctx = egui::Context::default();
        let pool = std::sync::Arc::new(term_session::SessionPool::new());
        let mut win = crate::ui::lifecycle_test_support::window_with(pool, &ctx, Vec::new());

        win.open_script_editor(None, None);
        assert!(keyboard_whitelist(&win));

        win.close_script_editor();
        assert!(!keyboard_whitelist(&win));
    }
}
