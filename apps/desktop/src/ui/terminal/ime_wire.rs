//! S1 的**接线**：把 `raw_input_hook` 里摘下的 IME 事件落到「持焦点的那条会话」。
//!
//! 与 `ime.rs` 分开是因为两件事的依赖完全不同：那边是纯状态（可无头单测），
//! 这边要读窗口焦点、备用屏标志、只读态——都是只有 `TerminalWindow` 才知道的事。
//! 混在一起会让纯逻辑的测试被迫拉起一个窗口。
//!
//! # 什么时候**不**接管 IME
//!
//! 三条例外，全都会把事件原样留在队列里，交回 egui：
//!
//! | 情形 | 理由 |
//! |---|---|
//! | 焦点不在终端 surface | 用户正在对话框 / 搜索框里打字，那是 egui 的 `TextEdit` 的地盘 |
//! | 备用屏（vim / less） | 没有「命令行输入行」可锚定，候选框会飘在屏幕中央 |
//! | 只读查看（`Window ▸ Local Mode`） | 一个字节都不会发出去，预编辑串等于许诺一个做不到的动作 |
//!
//! 注意「不接管」不是「不清理」：备用屏 / 只读态下若还留着上次的预编辑串，
//! 它会一直画在光标旁边，直到用户切回来。所以这两条分支都先 `clear()`。

use crate::ui::terminal::ime;
use crate::ui::terminal::tab_slot;
use crate::ui::TerminalWindow;

impl TerminalWindow {
    /// 帧首接管 IME 事件。
    ///
    /// 由 `eframe::App::raw_input_hook` 调用——那一处是 egui 唯一允许
    /// 「在 pass 开始前改原始输入」的地方。放到 `draw` 里就晚了：
    /// egui 的内建 IME 逻辑已经在 `begin_pass` 里消费过一遍。
    pub(crate) fn consume_ime(
        &mut self,
        ctx: &egui::Context,
        raw: &mut egui::RawInput,
    ) {
        // 焦点判定用上一帧记下的那对值：`raw_input_hook` 在 pass 之前跑，
        // 此刻 `memory` 里还是上一帧的焦点。一帧的延迟在这里无害——
        // 用户切焦点与开始打拼音之间隔着人的反应时间。
        let focused = ctx.memory(|m| m.focused());
        let on_terminal = matches!(
            (focused, self.pane_focus_id),
            (Some(f), Some(p)) if f == p
        );
        if !on_terminal {
            return;
        }
        let Some(slot) = self.pane_focus_slot else {
            return;
        };
        let Some(tab) = tab_slot::tab_of(&mut self.tabs, &mut self.shell_tabs, slot) else {
            return;
        };

        // 例外 2、3：不接管，但要清掉残留（理由见文件头）。
        //
        // 只有「确实有残留」时才发 `IMEAllowed(false)`：进入 alt 屏后这条分支
        // 每帧都跑到，无条件发命令等于每帧往视口命令队列塞一条废消息。
        if tab.local_mode || tab.snapshot.alt {
            if tab.ime.is_active() {
                tab.ime.clear();
                ctx.send_viewport_cmd(egui::ViewportCommand::IMEAllowed(false));
            }
            return;
        }

        let batch = ime::take_ime_events(&mut raw.events);
        if batch.is_empty() {
            return;
        }

        // 锚点取**当前**光标：IME 激活期间输出仍在滚，缓存上一帧的位置会让
        // 预编辑串漂到别的行。
        if let Some((text, active)) = batch.preedit {
            let anchor = tab.snapshot.cursor;
            tab.ime.set_preedit(text, active, anchor);
        }

        if !batch.commit.is_empty() {
            // 提交的是**最终 UTF-8**：拼音的中间态一个字节都不曾进 PTY，
            // 远端因此看不到「ni hao」这样的过渡串。
            tab.ime.clear();
            tab.write(batch.commit.as_bytes());
        } else if batch.cleared {
            // ESC 取消：Grid 没被写过，清 overlay 就是全部。
            tab.ime.clear();
        }
    }
}
