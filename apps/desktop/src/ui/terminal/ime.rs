//! S1：IME 预编辑串 overlay。
//!
//! # 为什么是 overlay，而不是「临时写进 Grid 再擦掉」
//!
//! 终端不是文本框：Grid 上的每一次写入都会连带触发四套状态——
//! scrollback 追加、`RowMeta` 的绝对行号分配、时间戳打点、OSC 133 行身份。
//! 预编辑串若走 Grid，ESC 取消时就要把这四套反向同步一遍；中途一旦 Commit，
//! 时间戳已经贴在一条「从未真正存在过的行」上了。
//!
//! overlay 把预编辑串**完全隔离在内核之外**：Grid 里从头到尾没有它的痕迹，
//! 所以「取消后零残留」不是靠回滚保证的，而是结构上不可能有残留。
//!
//! # 数据流
//!
//! ```text
//! winit -> egui::Event::Ime   （eframe::App::raw_input_hook，pass 之前）
//!    ├─ Preedit { text, active_range_chars } -> set_preedit（只记状态）
//!    ├─ Commit(text)                        -> take_commit -> Tab::write（UTF-8）
//!    └─ （没有 DeleteSurrounding：egui 0.35 不提供，见 S1 §2.2 的裁定）
//!                ↓
//!     绘制层在光标 cell 处叠加画预编辑串（不碰 Grid）
//! ```
//!
//! # 与焦点 / 备用屏的关系
//!
//! - 焦点不在终端（用户正在对话框里打字）：**一个事件都不拦**，交回 egui。
//! - 备用屏（vim / less）：`IMEAllowed(false)`，且切屏时清空 overlay——
//!   alt 屏没有「命令行输入行」可以锚定，候选框飘在屏幕中间毫无意义。

use std::ops::Range;

/// 预编辑串状态。挂在 `Tab` 上：每条会话各有一份，切标签时各自保留。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct ImeOverlay {
    /// 当前预编辑串。空串 = IME 未激活。
    text: String,
    /// 转换段（正在转换的字符范围，按 **char** 计）。
    active: Option<Range<usize>>,
    /// 锚点：该 overlay 挂在哪个网格坐标上。
    ///
    /// 每次 `Preedit` 都重新取，不缓存——IME 激活期间用户仍可能移动光标、
    /// 输出仍在滚动。用上一次的坐标画，预编辑串会漂到别的行上。
    anchor: (usize, usize),
}

impl ImeOverlay {
    pub(in crate::ui) fn new() -> Self {
        Self::default()
    }

    pub(in crate::ui) fn is_active(&self) -> bool {
        !self.text.is_empty()
    }

    pub(in crate::ui) fn text(&self) -> &str {
        &self.text
    }

    pub(in crate::ui) fn active_range(&self) -> Option<Range<usize>> {
        self.active.clone()
    }

    pub(in crate::ui) fn anchor(&self) -> (usize, usize) {
        self.anchor
    }

    /// 更新预编辑串。`anchor` 由调用方从**当前**光标位置取。
    pub(in crate::ui) fn set_preedit(
        &mut self,
        text: String,
        active: Option<Range<usize>>,
        anchor: (usize, usize),
    ) {
        // 越界的 active_range 会让绘制层 panic（切片越界）；egui 的契约是
        // char 索引，但输入法偶有按字节报的，先夹一遍比事后崩掉好。
        let chars = text.chars().count();
        let active = active.map(|r| r.start.min(chars)..r.end.min(chars)).filter(|r| {
            // 空 range 是合法的（光标位置），但 end < start 不是。
            r.start <= r.end
        });
        self.text = text;
        self.active = active;
        self.anchor = anchor;
    }

    /// 丢弃预编辑串（ESC 取消 / 切屏 / 失焦）。Grid 无需回滚——它本来就没被写过。
    pub(in crate::ui) fn clear(&mut self) {
        self.text.clear();
        self.active = None;
    }
}

/// 一次 `raw_input_hook` 里从事件队列**摘出来**的 IME 事件。
///
/// 摘出来（而不是在原地处理）是为了让「消费事件」与「落到哪条会话」分开：
/// 前者是纯函数、可单测；后者需要窗口状态（哪条会话有焦点、是不是备用屏）。
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct ImeBatch {
    /// 最后一次 `Preedit`。一帧内可能来好几条（逐字母更新），只认最后一条——
    /// 中间态没有任何人看得见。
    pub(in crate::ui) preedit: Option<(String, Option<Range<usize>>)>,
    /// 本帧要提交的文本（多条 `Commit` 按到达顺序拼接）。
    ///
    /// 拼接而不是只留最后一条：连续输入两个词时 egui 可能在同一帧送来
    /// 两次 `Commit`，丢掉第一条就是丢字。
    pub(in crate::ui) commit: String,
    /// 本帧出现过 `Preedit("")`（IME 被撤销）。
    pub(in crate::ui) cleared: bool,
}

impl ImeBatch {
    pub(in crate::ui) fn is_empty(&self) -> bool {
        self.preedit.is_none() && self.commit.is_empty() && !self.cleared
    }
}

/// 从事件队列里摘走 IME 事件，返回它们的内容。
///
/// **摘走而不是只读**：终端不是 `TextEdit`，egui 内建的 IME 逻辑会去找一个
/// 「当前获得焦点的文本框」把 `Commit` 塞进去；找不到就丢掉，或者更糟——
/// 塞进某个同帧的对话框输入框。把事件从队列里移走，等于对 egui 说
/// 「这一帧的 IME 由我处理」。
///
/// 副作用只有一处：`events` 里的 `Event::Ime` 会被移除，其余事件（含与 IME
/// 无关的 `Event::Text`）原样保留、顺序不变。
pub(in crate::ui) fn take_ime_events(events: &mut Vec<egui::Event>) -> ImeBatch {
    let mut batch = ImeBatch::default();
    let mut kept = Vec::with_capacity(events.len());
    for event in events.drain(..) {
        match event {
            egui::Event::Ime(ime) => match ime {
                // `Enabled` / `Disabled` 在 0.35 已弃用且不再产生，只能落到
                // 通配分支；这里显式列出是为了让「将来 egui 加了新变体」
                // 变成编译警告而不是静默丢弃。
                #[allow(deprecated)]
                egui::ImeEvent::Enabled | egui::ImeEvent::Disabled => {},
                egui::ImeEvent::Preedit { text, active_range_chars } => {
                    if text.is_empty() {
                        // 空串 = IME 被撤销。记成 cleared，由调用方清 overlay。
                        batch.cleared = true;
                        batch.preedit = None;
                    } else {
                        batch.cleared = false;
                        batch.preedit = Some((text, active_range_chars));
                    }
                }
                egui::ImeEvent::Commit(text) => {
                    if !text.is_empty() {
                        batch.commit.push_str(&text);
                    }
                    // 提交后预编辑串自然结束；不必单独记 cleared——
                    // 调用方看到 commit 就会清 overlay。
                    batch.cleared = true;
                    batch.preedit = None;
                }
            },
            other => kept.push(other),
        }
    }
    *events = kept;
    batch
}

#[cfg(test)]
#[path = "ime_tests.rs"]
mod tests;
