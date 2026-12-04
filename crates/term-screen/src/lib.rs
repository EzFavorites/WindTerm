//! 目标内核适配器：把上游 `alacritty_terminal` 包成 WindTerm 需要的语义接口。
//!
//! 设计边界（对应 terminal-refactor-02-blueprint.md §2 的方案 B）：
//!
//! - **本 crate 允许**接触上游内核带入的 tty 相关依赖（`polling` / `rustix` /
//!   `signal-hook`），因为它是「内核隔离层」，不是纯语义层。
//! - **本 crate 不做 IO**：不读文件、不起线程、不碰 PTY。字节流由调用方喂进来，
//!   事件由事件代理转成值返回。真正的 PTY 读写属于 `term-io`。
//! - `term-core` 保持零副作用，只通过值类型与本 crate 的产物对接。
//!
//! 为什么需要这一层：上游 `Term` 是 `pub struct Term<T>`，读取屏幕必须走
//! `renderable_content().display_iter`（`GridIterator` 产出 `Indexed<&Cell>`），
//! 且模式、光标、标题分散在多个访问器上。直接让 UI 认识这些类型，会把上游的
//! 版本细节粘到渲染层；先在本层收口成 `Snapshot` 值类型，UI 只依赖快照。

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use term_core::term_type::TerminalType;

pub mod osc133;
pub use osc133::{MarkAt, MarkHit, Osc133, ShellMark};

pub mod semantics;
pub use semantics::{RowEntry, RowMeta, RowRole};

/// 屏幕尺寸：实现上游 `Dimensions`。
#[derive(Clone, Copy, Debug)]
pub struct ScreenSize {
    pub cols: usize,
    pub rows: usize,
    pub history: usize,
}

impl ScreenSize {
    pub fn new(cols: usize, rows: usize, history: usize) -> Self {
        Self { cols, rows, history }
    }
}

impl Dimensions for ScreenSize {
    fn total_lines(&self) -> usize {
        self.rows + self.history
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub mod mapping;
pub mod event;
pub use event::EventSink;
pub mod snapshot;
pub mod modes;
pub mod view;
pub use snapshot::{CellColour, CellSnap, CursorKind, RowSnap, Snapshot};


/// 屏幕适配器：持有上游 `Term` 与解析器。
pub struct Screen {
    term: Term<EventSink>,
    parser: Processor,
    sink: EventSink,
    size: ScreenSize,
    /// OSC 133 前置解析器：旁路观察，不改字节流。
    osc133: Osc133,
    /// 主屏的绝对行号侧表。命令块标记只存在这里（`RowMeta::note_mark`），
    /// 不另存一份：2026-11-30 删掉了 `Screen::marks` 那份平行的 `Vec`——
    /// 它只被两个单测读、从不清空，一条长 shell 会话就是一条只涨不落的表，
    /// 而内容与 `meta().marks()` 完全重复。
    meta_primary: RowMeta,
    /// 备用屏的绝对行号侧表。
    ///
    /// **必须与主屏分开**：上游切 alt screen 时交换 `grid` 与 `inactive_grid`，
    /// 两块屏幕的内容本来就不一样。若共用一张侧表，vim 全屏时的行号/时间戳
    /// 会写到主屏的行上，退出 vim 后整列都是串的。
    meta_alt: RowMeta,
    /// 当前是否在用备用屏那张表。
    meta_is_alt: bool,
    /// 上一批字节结束时的光标绝对行（用于圈定「本批可能写过的行」）。
    last_cursor_abs: Option<i64>,
    /// 累计喂入的字节数（状态栏 "Bytes received"）。
    received: u64,
    /// 自动换行开关（DECAWM 的宿主侧镜像，实际状态在上游 `TermMode`）。
    autowrap: bool,
    /// 应用光标键（DECSET 1）的宿主侧镜像。
    app_cursor_keys: bool,
    /// 应用小键盘（DECNKM）的宿主侧镜像。
    app_keypad_keys: bool,
    /// 声明的终端类型。只作记录，不改变解析行为（见 `set_term_type`）。
    term_type: TerminalType,
    /// 单 cell 的物理像素。`UNKNOWN` = 宿主还没量到（首帧 / 无渲染）。
    ///
    /// 只有一条查询（`CSI 14t` 文本区像素尺寸）用它，但那条查询在
    /// `chafa` / 图像协议 / `vim` 的像素级布局里是启动路径上的必修项。
    cell_px: term_core::pixel::CellPixels,
    /// 应答颜色查询（`OSC 4/10/11`）用的调色板。宿主可覆盖成当前主题。
    palette: term_core::theme::Palette,
    /// 上次同步时上游的「累计推出顶部行数」，用来算本批的差值。
    ///
    /// 为什么需要它：scrollback 封顶后 `history_size()` 恒定，上游只有自己的
    /// 累计计数器知道又挤出去了几行——那是 `vendor/alacritty_terminal` 的唯一
    /// 补丁（见该目录的 `PATCH.md`）。切屏时必须重设基准：主屏与备用屏是两个
    /// 独立的 `Grid`，各自的计数器从 0 起算。
    last_scrolled: u64,
    /// 待施加的批次时间戳（宿主 `stamp_row` 设置，`feed` 消费）。
    ///
    /// 不消费即清除是**刻意**的：自研内核的 `stamp_row` 同样会把时刻留在
    /// `now` 里供后续行沿用（`vt.rs:517` 的 `touch_row`）。一次喂进来的多行
    /// 输出属于同一批到达，理应共享同一个时刻，否则时间列会出现锯齿。
    pending_time: Option<u64>,
}

impl Screen {
    pub fn new(cols: usize, rows: usize, history: usize) -> Self {
        let sink = EventSink::new();
        let size = ScreenSize::new(cols, rows, history);
        let config = Config { scrolling_history: history, ..Config::default() };
        let term = Term::new(config, &size, sink.clone());
        let mut meta = RowMeta::new();
        // 冷启动先铺满可见区：UI 第一帧就要有行号列，不能等到第一次输出来。
        meta.sync(0, rows, None, 0);
        Self {
            term,
            parser: Processor::new(),
            sink,
            size,
            osc133: Osc133::new(),
            meta_primary: meta,
            meta_alt: RowMeta::new(),
            meta_is_alt: false,
            // 初始锚点必须是 0（光标起始行），不能留 `None`：
            // 首批字节可能一次写穿十几行，若只从「新增尾部行」开始判定，
            // 中间那些行既不是新增、又没被光标区间覆盖，软折标记就全丢了。
            last_cursor_abs: Some(0),
            received: 0,
            autowrap: true,
            app_cursor_keys: false,
            app_keypad_keys: false,
            term_type: TerminalType::Xterm256,
            cell_px: term_core::pixel::CellPixels::UNKNOWN,
            palette: term_core::theme::Palette::builtin("default"),
            last_scrolled: 0,
            pending_time: None,
        }
    }

    /// 设置下一批字节的到达时刻（宿主在 `feed` 之前调用）。
    ///
    /// 与自研内核 `stamp_row` 同义：时刻留在槽里，后续批次沿用，直到宿主
    /// 再次设置。这样「一次喂进来的多行」共享同一时刻，不会出现时间列锯齿。
    pub fn set_pending_time(&mut self, epoch_secs: u64) {
        self.pending_time = Some(epoch_secs);
    }

    /// 喂字节（不带时间戳；夹具与单测用）。
    pub fn feed(&mut self, bytes: &[u8]) {
        self.feed_with_time(bytes, self.pending_time);
    }

    /// 喂字节并为本批新产生的行打时间戳。
    ///
    /// `now` 是**整批共用**的一个时刻，不是每行一次。上游一万行输出若每行
    /// 取一次钟，就是一万次系统调用；按批取时误差在毫秒级，装订线上根本
    /// 看不出差别，却把开销从 O(行) 降到 O(批)。
    ///
    /// 先让 OSC 133 前置解析器旁听（**不改字节流**），再按标记偏移把同一段输入
    /// 分段推进给上游。分段而不是整段推进，是为了让每条标记的锚点取到
    /// 「它出现那一刻」的光标行——整段推进后光标可能已被若干 `\r\n` 推走。
    /// 字节顺序与原始输入完全一致，因此显示结果不受影响。
    ///
    /// 不 `pub`：唯一调用者是本文件的 [`feed`](Screen::feed)，时间戳一律经
    /// `set_pending_time` 挂上再喂——对外多开一个「随手传个 now」的口子，
    /// 只会让某条路径绕过待用槽，同一批字节出现两个时刻。
    fn feed_with_time(&mut self, bytes: &[u8], now: Option<u64>) {
        self.received += bytes.len() as u64;
        let hits = self.osc133.scan(bytes);
        if hits.is_empty() {
            self.parser.advance(&mut self.term, bytes);
            self.sync_meta(now);
            return;
        }

        let mut prev = 0usize;
        for hit in hits {
            let off = hit.offset.min(bytes.len()).max(prev);
            if off > prev {
                self.parser.advance(&mut self.term, &bytes[prev..off]);
                prev = off;
            }
            // 先让侧表追上「此刻」的 Grid 尺寸，再换算绝对行号：
            // 这一步之前若发生过裁剪，base 还没推进，标记会算到错误的号上。
            self.sync_meta(now);
            let line = self.term.grid().cursor.point.line.0;
            self.meta_mut().note_mark(hit.mark, line);
        }
        if prev < bytes.len() {
            self.parser.advance(&mut self.term, &bytes[prev..]);
        }
        self.sync_meta(now);
    }

    /// 把语义侧表对齐到当前 Grid 状态，并对新增行打时间戳、做软折判定。
    ///
    /// 三件事的顺序不能换：
    /// 1. 先切表（若这批字节切了 alt screen，后面的行号都要算到新表上）；
    /// 2. 再同步行数（裁剪 / 追加）；
    /// 3. 最后给**有内容的**新增行打时间戳。空行不打——`rows` 里绝大多数
    ///    格子还没被写过，一律盖时间会让时间列变成「整屏都有时间」。
    fn sync_meta(&mut self, now: Option<u64>) {
        self.switch_meta_side();

        let history = self.term.grid().history_size();
        let rows = self.term.screen_lines();
        let from = if self.meta().is_empty() { i64::MIN } else { self.meta().newest() + 1 };

        // 上游本批「推出顶部」的累计增量。**其中一部分是正常的行进历史**，
        // 由 `RowMeta::sync` 扣掉 `history` 的生长量之后才是净裁剪量。
        //
        // **必须减去 `history` 的生长量**：还没封顶时，滚出的行仍留在 Grid 的
        // 历史里，`history_size()` 的增长已经表达了这件事，侧表要跟着变长而不是
        // 丢掉头部。只有「封顶之后继续滚」才该当裁剪——那时 `history` 不动，
        // 差值才全部是净丢弃。不减这一项的话，一条 300 字符的长行在 8 行窗口里
        // 折行，就会把刚生成的首行当成「被裁掉」扔掉。
        let scrolled = self.term.grid().total_scrolled();
        let delta = scrolled.saturating_sub(self.last_scrolled);
        self.last_scrolled = scrolled;

        // `now` 不传给 sync：时间戳由下面按内容补，见 `fit_tail` 的注释。
        self.meta_mut().sync(history, rows, None, delta);

        // 扫描窗口 = 「本次新增的尾部行」 ∪ 「光标可能走过的区间」。
        //
        // 只用新增行是不够的：往**已有行**里写字（回显、`CSI H` 定位后重绘）
        // 不产生新行，此时窗口是空的，那一行就永远没有时间戳——界面上就是
        // 「有内容但没有时间」。光标区间补上这一段。
        let base = self.meta().base();
        let newest = self.meta().newest();
        let cursor_abs = Some(self.meta().abs_of(self.term.grid().cursor.point.line.0, history));
        let mut lo = from.max(base);
        let mut hi = newest;
        if let Some(c) = cursor_abs {
            lo = lo.min(c.max(base));
            hi = hi.max(c);
        }
        if let Some(p) = self.last_cursor_abs {
            lo = lo.min(p.max(base));
            hi = hi.max(p);
        }
        hi = hi.min(newest);
        lo = lo.max(base);

        for abs in lo..=hi {
            if now.is_some() && self.row_has_content(abs, history) {
                if let Some(t) = now {
                    self.meta_mut().stamp(abs, t);
                }
            }
            if self.row_continues(abs, history) {
                self.meta_mut().set_wrap(abs);
            }
        }
        self.last_cursor_abs = cursor_abs;
    }

    /// 该绝对行是否有可打印内容（判定「这一行真的被写过」）。
    fn row_has_content(&self, abs_row: i64, history: usize) -> bool {
        let grid = self.term.grid();
        let line0 = self.meta().line0_of(abs_row, history);
        if line0 < grid.topmost_line().0 || line0 > grid.bottommost_line().0 {
            return false;
        }
        let cols = self.term.columns();
        let line = Line(line0);
        (0..cols).any(|c| grid[Point::new(line, Column(c))].c != ' ')
    }

    /// 判断绝对行 `abs_row` 是否是上一条逻辑行的软折续行。
    ///
    /// 判据与复制口径同源：**上一行最后一个 cell 带 `WRAPLINE`**，说明下一行
    /// 是同一条逻辑行的延续。用 cell 标志而不是「行宽是否写满」，因为写满
    /// 恰好换行的那一行不带该标志。
    fn row_continues(&self, abs_row: i64, history: usize) -> bool {
        let grid = self.term.grid();
        let line0 = self.meta().line0_of(abs_row, history);
        if line0 <= grid.topmost_line().0 {
            return false;
        }
        let cols = self.term.columns();
        if cols == 0 {
            return false;
        }
        let prev = &grid[Point::new(Line(line0 - 1), Column(cols - 1))];
        prev.flags.contains(Flags::WRAPLINE)
    }

    /// resize 后全量重建软折表。
    ///
    /// reflow 会重新拼/拆行，旧的 `WRAPLINE` 集合整体失效；增量判定只能覆盖
    /// 新增的尾部行，所以这里必须扫一遍全部行。代价是 O(行数)——但 resize 时
    /// 上游 `Grid::resize` 本身也是 O(行数)，同量级。
    fn rebuild_wraps(&mut self) {
        let grid = self.term.grid();
        let history = grid.history_size();
        let rows = self.term.screen_lines();
        let top = grid.topmost_line().0;
        let cols = self.term.columns();
        if cols == 0 {
            return;
        }
        // 先把「哪些行是续行」算成一张纯数据表，再写回侧表——否则
        // `grid` 的不可变借用与 `meta_mut()` 的可变借用会打架。
        let mut continuations: Vec<i32> = Vec::new();
        for line0 in top..rows as i32 {
            if line0 <= top {
                continue;
            }
            let prev = &grid[Point::new(Line(line0 - 1), Column(cols - 1))];
            if prev.flags.contains(Flags::WRAPLINE) {
                continuations.push(line0);
            }
        }
        let meta = self.meta_mut();
        meta.clear_wraps();
        for line0 in continuations {
            let abs_row = meta.abs_of(line0, history);
            meta.set_wrap(abs_row);
        }
    }

    /// 已识别的 OSC 133 命令块标记，转给侧表（唯一持有者）。
    ///
    /// 曾经这里还有一份平行的 `Screen::marks` 与一个 `take_marks()` 排水口。
    /// 排水口一直没人调用，于是那份表在长会话里只涨不落；而它的内容本来就是
    /// `meta().marks()` 的拷贝。2026-11-30 两份一起删掉：标记只有一个来源。
    pub fn marks(&self) -> &[(i64, ShellMark)] {
        self.meta().marks()
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.size = ScreenSize::new(cols, rows, self.size.history);
        self.term.resize(self.size);
        // reflow 走**专用入口**：它让 `history` 变大，但那是旧行被拆开上溢，
        // 不是新输出。用 `sync` 会把整列绝对行号漂成负数。
        let history = self.term.grid().history_size();
        let rows_now = self.term.screen_lines();
        self.meta_mut().sync_reflow(history, rows_now);
        // reflow 后旧的 `WRAPLINE` 集合已不可信，全量重建。
        self.rebuild_wraps();
        // reflow 绕开了 `sync`，本批的 `history` 增量已经由 `sync_reflow`
        // 消化；把基准重设到当前值，免得下一次 `sync` 把 resize 期间的变化
        // 又算成一次「推出顶部」。
        self.last_scrolled = self.term.grid().total_scrolled();
    }

    /// 当前生效的那张语义表（主屏 / 备用屏）。
    pub fn meta(&self) -> &RowMeta {
        if self.meta_is_alt {
            &self.meta_alt
        } else {
            &self.meta_primary
        }
    }

    fn meta_mut(&mut self) -> &mut RowMeta {
        if self.meta_is_alt {
            &mut self.meta_alt
        } else {
            &mut self.meta_primary
        }
    }

    /// 若屏幕在上一批字节里切换过，切到对应的语义表。
    ///
    /// 进入备用屏时清空那张表：上游进入 alt screen 会清屏，残留的旧行号
    /// 会让第二次开 vim 时看到上一次的折叠头。切回主屏**不清**——主屏内容
    /// 是原样恢复的（这正是 alt screen 的意义），语义表也该原样恢复。
    fn switch_meta_side(&mut self) {
        let alt = self.in_alt_screen();
        if alt == self.meta_is_alt {
            return;
        }
        if alt {
            self.meta_alt.reset();
            // 换了屏，上一批的行号不再属于这张表。
            self.last_cursor_abs = None;
        }
        // 主屏与备用屏各有一个 `Grid`，各自的滚动计数器互不相干；不重设基准
        // 的话，切回来那一批会算出一个巨大的差值，整张侧表被推空。
        self.last_scrolled = self.term.grid().total_scrolled();
        self.meta_is_alt = alt;
    }

    /// 累计喂入的字节数。
    pub fn received(&self) -> u64 {
        self.received
    }

    pub fn sink(&self) -> &EventSink {
        &self.sink
    }

    /// 取走内核待写回 PTY 的应答字节。
    ///
    /// 三类应答汇成一条流：
    ///
    /// - 上游自己生成的（DA / DSR / CPR / DECRQM / `CSI 18t`），已经在
    ///   `sink.replies` 里；
    /// - `OSC 4/10/11` 颜色查询——上游只给 index 与格式化闭包，颜色得宿主填；
    /// - `CSI 14t` 文本区像素——上游给闭包，像素得宿主填。
    ///
    /// 后两类的先后顺序与到达顺序一致：它们各自独立解析，交错不影响语义，
    /// 但保持顺序能让抓包对照上游行为时不用脑内排序。
    pub fn take_replies(&mut self) -> String {
        let mut out = self.sink.take_replies();
        for (index, formatter) in self.sink.take_color_requests() {
            out.push_str(&formatter(self.query_color(index)));
        }
        for formatter in self.sink.take_size_requests() {
            out.push_str(&formatter(self.window_size()));
        }
        out
    }

    /// 设置单 cell 的物理像素（宿主在 resize 时一并给出）。
    ///
    /// 故意没有对称的 getter：像素只有两个读者（`CSI 14t` 应答与本文件的
    /// `window_size`），都在本文件里。2026-11-30 删掉了 `cell_pixels()`——
    /// 零调用方的 getter 会让人误以为「外面有人靠它算布局」。
    pub fn set_cell_pixels(&mut self, cell: term_core::pixel::CellPixels) {
        self.cell_px = cell;
    }

    /// 设置应答颜色查询用的调色板。
    ///
    /// **当前没有调用方**（2026-11-30 审查实测：全仓 0 处）。也就是说
    /// `OSC 4` / `OSC 10` / `OSC 11` 的查询应答今天报的是内置 xterm 那套色，
    /// 不是用户在设置里选的主题色。这不是崩溃级缺陷——回退值本身是安全的
    /// （见下），但「宿主传入当前主题」这句当时的设想没有落地，
    /// 已登记为 U7（`terminal-refactor-06-open-issues.md`）。接线顺序是：
    /// 宿主在开会话与主题切换时各发一次 → `term-io` 加 `Command::Palette`
    /// → 监管线程里 `vt.set_palette(p)`。
    ///
    /// 不设置时用内置 xterm 回退：宁可报告一套标准色，也不要把 0,0,0 报出去
    /// ——后者会让 `vim` 的 `termguicolors` 直接把界面刷成黑底黑字。
    pub fn set_palette(&mut self, palette: term_core::theme::Palette) {
        self.palette = palette;
    }

    /// 把查询到的颜色翻译成实际 RGB。
    ///
    /// 优先级照协议：`OSC 4/10/11` 显式设过的值（上游 `Colors` 里的 `Some`）
    /// 优先，其次才是主题调色板。
    fn query_color(&self, index: usize) -> alacritty_terminal::vte::ansi::Rgb {
        // 上游 `Colors` 只有 269 项；越界下标会 panic，所以先挡一道。
        if index < alacritty_terminal::term::color::COUNT {
            if let Some(c) = self.term.colors()[index] {
                return c;
            }
        }
        match index {
            0..=255 => mapping::rgb_to_upstream(self.palette.xterm256(index as u8)),
            // NamedColor::Background
            257 => mapping::rgb_to_upstream(self.palette.default_bg),
            // 256 = Foreground、258 = Cursor，其余 Dim*/BrightForeground 都用前景近似：
            // 这些项在 xterm-256color 下极少被查询，报一个同族的颜色比报黑色安全。
            _ => mapping::rgb_to_upstream(self.palette.default_fg),
        }
    }

    /// 组装 `CSI 14t` 应答要用的窗口尺寸。
    fn window_size(&self) -> alacritty_terminal::event::WindowSize {
        alacritty_terminal::event::WindowSize {
            num_lines: self.term.screen_lines().min(u16::MAX as usize) as u16,
            num_cols: self.term.columns().min(u16::MAX as usize) as u16,
            cell_width: self.cell_px.width,
            cell_height: self.cell_px.height,
        }
    }

    pub fn cols(&self) -> usize {
        self.term.columns()
    }

    pub fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    pub fn mode(&self) -> &TermMode {
        self.term.mode()
    }

    pub fn in_alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// 光标位置换算成「可见区行号」（0 = 可见区第一行）。
    pub fn cursor_visible_row(&self) -> usize {
        let offset = self.term.grid().display_offset() as i32;
        let line = self.term.grid().cursor.point.line.0 + offset;
        usize::try_from(line).unwrap_or(0)
    }

    /// 当前视口相对底部的位移（0 = 贴底跟随输出）。
    ///
    /// 直接指向上游 `Grid::display_offset`：它在 `Grid` 内部，因此随
    /// `swap_alt` 互换——主屏回看位置在进出 vim 后天然恢复，不需要我们存。
    pub fn scroll_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// 滚动视口。`delta` 正数 = 往历史看（`display_offset` 增加）。
    ///
    /// 只是把上游 `Term::scroll_display(Scroll::Delta)` 透出来。为什么不自己攒
    /// 一个 offset：工具条滚动、滚轮、键位（`Shift+PageUp`）都会走这一条，
    /// 自己存就会与内核内的 offset 分叉——两处同时改时，滚动条位置与屏幕内容
    /// 会各说各话。上游在 `display_offset == 0` 且 delta 为负时自动钳住，
    /// 不会滚过头。
    pub fn scroll_display(&mut self, delta: i32) {
        use alacritty_terminal::grid::Scroll;
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub fn cursor_col(&self) -> usize {
        self.term.grid().cursor.point.column.0
    }

    /// 可见区 + scrollback 的非空格字符总数。
    ///
    /// 用于缩放后的「内容守恒」断言：reflow 只应改变字符的**位置**，不应
    /// 增减字符。宽字符的 spacer 格是空格，天然不计入。
    pub fn total_chars(&self) -> usize {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        let mut n = 0;
        for l in top..=bottom {
            for c in 0..cols {
                if grid[Point::new(Line(l), Column(c))].c != ' ' {
                    n += 1;
                }
            }
        }
        n
    }

    /// 检查是否存在「被拆开的宽字符」。
    ///
    /// 判据：宽字符主体格（`WIDE_CHAR`）的右邻必须是 `WIDE_CHAR_SPACER`。
    /// 若主体落在行末（无右邻）或右邻不是 spacer，屏幕上就会画出半个字——
    /// 这正是「缩放乱码」最典型的形态。
    pub fn split_wide_char(&self) -> Option<String> {
        let grid = self.term.grid();
        let cols = self.term.columns();
        let top = grid.topmost_line().0;
        let bottom = grid.bottommost_line().0;
        for l in top..=bottom {
            for c in 0..cols {
                let cell = &grid[Point::new(Line(l), Column(c))];
                if !cell.flags.contains(Flags::WIDE_CHAR) {
                    continue;
                }
                if c + 1 >= cols {
                    return Some(format!("line {} col {} 宽字符落在行末，无 spacer 位", l, c));
                }
                let next = &grid[Point::new(Line(l), Column(c + 1))];
                if !next.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    return Some(format!(
                        "line {} col {} 宽字符右邻不是 spacer（是 {:?}）",
                        l, c, next.c
                    ));
                }
            }
        }
        None
    }

    /// 复制可见区全部内容，按 `WRAPLINE` 判据决定是否插入换行。
    ///
    /// 这就是「复制无多余断点」的实现原型：软折行末 cell 带 `WRAPLINE`，
    /// 因此不插 `\n`；只有真正的硬换行才断。
    ///
    /// **宽字符的 spacer 格跳过不抄**。一张「中文表格」复制出来变成「中 文 表 格」，
    /// 是复制路径上最容易发生、也最难被当成 bug 的失真：粘贴回去时中文之间的空格
    /// 是真实字符，`grep` / 参数解析全都会错。spacer 是宽字符右侧的占位格，它的
    /// `c` 恰好是 `' '`，只按格抄就会把它当空格。
    ///
    /// 判据用「前一格是宽字符」而不是「本格是 spacer」：`CellSnap` 是给渲染层的
    /// 值类型，没有 `WIDE_CHAR_SPACER` 位（渲染不需要它）；而宽字符恒占一格主体
    /// + 一格 spacer，所以「主体的下一格」必然是 spacer，这个推导等价且更省字段。
    pub fn copy_all_visible(&self) -> String {
        let snap = self.snapshot();
        let mut out = String::new();
        for row in &snap.lines {
            let mut line = String::new();
            let mut after_wide = false;
            for cell in &row.cells {
                if after_wide {
                    after_wide = false;
                    continue;
                }
                line.push(cell.ch);
                after_wide = cell.wide;
            }
            out.push_str(line.trim_end());
            let continues = row.cells.last().map(|c| c.wrapline).unwrap_or(false);
            if !continues {
                out.push('\n');
            }
        }
        out
    }
}

