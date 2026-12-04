//! 事件代理：把上游 `EventListener` 的回调收成**本 crate 的值**。
//!
//! 上游用 `send_event(&self, Event)` 回调，`&self` 决定了内部必须是可变共享
//! 容器。用 `Rc<RefCell<…>>` 而非 `Mutex`：终端状态天然单线程驱动（PTY 读
//! 线程喂字节，UI 读快照），跨线程同步应由调用方在边界处做，不该在这一层
//! 引入锁。

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::vte::ansi::Rgb;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// 单次喂字节过程中收集到的事件，转成值返回给调用方。
///
/// 上游用 `EventListener::send_event(&self, Event)` 回调；`&self` 决定了内部
/// 必须是可变共享容器。用 `Rc<RefCell<…>>` 而非 `Mutex`：终端状态天然单线程
/// 驱动（PTY 读线程把字节喂进来，UI 读快照），跨线程同步应由调用方在边界处做，
/// 不该在这一层引入锁。
#[derive(Clone, Default)]
pub struct EventSink {
    inner: Rc<RefCell<Captured>>,
}

#[derive(Default)]
struct Captured {
    replies: String,
    title: Option<String>,
    bell: bool,
    /// 累计响铃次数。`bell` 是「待消费的一次」，这个是**单调计数**——
    /// 宿主用它判断「这一轮喂字节有没有触发响铃」，而 `take_bell` 只能答
    /// 「有没有还没被取走的」。两者服务于不同的调用方。
    bell_count: u64,
    clipboard_store: Option<String>,
    clipboard_query: bool,
    exited: bool,
    child_exit: Option<i32>,
    cursor_blinking_changed: bool,
    /// `OSC 4/10/11` 颜色查询：带 index 与上游给的格式化闭包。
    ///
    /// **不能当场应答**：应答内容取决于「本终端实际用什么颜色」，那是宿主
    /// 的调色板，事件代理不该假装自己知道。收下来，由 `Screen::take_replies`
    /// 用真实配色填。
    color_requests: Vec<(usize, ColorFormatter)>,
    /// `CSI 14t` 文本区像素尺寸查询：应答取决于 cell 像素，同样由宿主提供。
    size_requests: Vec<SizeFormatter>,
}

/// `Event::ColorRequest` 携带的闭包类型。
pub type ColorFormatter = Arc<dyn Fn(Rgb) -> String + Sync + Send + 'static>;
/// `Event::TextAreaSizeRequest` 携带的闭包类型。
pub type SizeFormatter = Arc<dyn Fn(WindowSize) -> String + Sync + Send + 'static>;

impl EventSink {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取出并清空本次累积的应答字节（DA / DECRQM / DSR 等）。
    pub fn take_replies(&self) -> String {
        std::mem::take(&mut self.inner.borrow_mut().replies)
    }

    pub fn title(&self) -> Option<String> {
        self.inner.borrow().title.clone()
    }

    pub fn take_bell(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().bell)
    }

    /// 累计响铃次数（单调递增，不消费）。
    pub fn bell_count(&self) -> u64 {
        self.inner.borrow().bell_count
    }

    pub fn take_clipboard_store(&self) -> Option<String> {
        self.inner.borrow_mut().clipboard_store.take()
    }

    pub fn take_clipboard_query(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().clipboard_query)
    }

    pub fn exited(&self) -> bool {
        self.inner.borrow().exited
    }

    pub fn child_exit(&self) -> Option<i32> {
        self.inner.borrow().child_exit
    }

    pub fn cursor_blinking_changed(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().cursor_blinking_changed)
    }

    /// 取走待应答的颜色查询。
    pub fn take_color_requests(&self) -> Vec<(usize, ColorFormatter)> {
        std::mem::take(&mut self.inner.borrow_mut().color_requests)
    }

    /// 取走待应答的文本区尺寸查询。
    pub fn take_size_requests(&self) -> Vec<SizeFormatter> {
        std::mem::take(&mut self.inner.borrow_mut().size_requests)
    }
}

impl EventListener for EventSink {
    fn send_event(&self, event: Event) {
        let mut c = self.inner.borrow_mut();
        match event {
            Event::PtyWrite(text) => c.replies.push_str(&text),
            Event::Title(title) => c.title = Some(title),
            Event::ResetTitle => c.title = None,
            Event::Bell => {
                c.bell = true;
                c.bell_count += 1;
            },
            Event::ClipboardStore(_, text) => c.clipboard_store = Some(text),
            Event::ClipboardLoad(..) => c.clipboard_query = true,
            Event::Exit => c.exited = true,
            Event::ChildExit(status) => {
                c.child_exit = Some(status.code().unwrap_or(-1));
            },
            Event::CursorBlinkingChange => c.cursor_blinking_changed = true,
            // 这两支要宿主给内容（配色 / cell 像素）才能生成应答，先收着。
            Event::ColorRequest(index, formatter) => c.color_requests.push((index, formatter)),
            Event::TextAreaSizeRequest(formatter) => c.size_requests.push(formatter),
            // 其余（MouseCursorDirty / Wakeup）是 UI 侧提示，本层不消费。
            _ => {},
        }
    }
}

