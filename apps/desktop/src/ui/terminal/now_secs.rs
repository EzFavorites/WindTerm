//! 当前 Unix 纪元秒。`term-core` 不读钟，时钟由宿主注入
//! `CommandHistory::push`。
//!
//! 可见性放到 `pub(super)`：`paste.rs` 也要用它算命令行时间（那边的
//! `commit_paste` 是粘贴的落地点），所以放到 `ui::terminal` 这一层，
//! 但不再往外散——窗口级的历史写入只走这两处。
//!
//! 从 `pane.rs` 拆出（2026-12-04）：六段布局重构后 pane.rs 逼近门禁 4j 的
//! 500 代码行上限，这个与 pane 绘制无关的纯时钟函数移到独立文件。

/// 当前 Unix 纪元秒（`SystemTime` 失败时回落 0）。
pub(super) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
