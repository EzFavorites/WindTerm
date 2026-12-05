//! 一个打开的终端 tab 的全部状态。
//!
//! 为什么单独一个文件：`mod.rs` 已经顶到验收的 500 行上限（`scripts/verify.sh`），
//! 而 `Tab` 是它里面唯一「只描述数据、不带绘制逻辑」的块（之后 `mod.rs` 只剩装配与
//! `draw`）。搬出来属于纯移动：字段一字未改，`mod.rs` 用 `pub use tab::Tab;` 保持
//! `crate::ui::Tab` 这个路径不变，20 处调用点一个都不用改。
//!
//! 注意字段可见性：`Tab` 的字段原本在 `ui` 模块内可见，搬到子模块后必须显式写成
//! `pub(in crate::ui)`，否则 `ui::terminal::*` / `ui::panels::*` 这些**兄弟**模块
//! 就读不到了（Rust 的私有是「本模块及后代」，不含兄弟）。

use std::sync::Arc;

use eframe::egui;
use term_app::selection::Selections;
use term_core::automation::Evaluator;
use term_app::viewport::Viewport;
use term_core::grid::{GridSnapshot, ScreenImage};
use term_core::session::SessionConfig;
use term_core::session_runtime::SessionId;
use term_session::SessionPool;

/// An open terminal tab. 只留标识 + 只读快照，零 OS 资源。
pub struct Tab {
    /// 控制面（ADR-0019）。此前这里是 `Option<SupervisorHandle>`，tab 直接握
    /// 线程 / 队列 / 邮箱；现在动作一律经它落到同一个会话对象上。
    pub(in crate::ui) pool: Arc<SessionPool>,
    /// 本 tab 绑定的会话；`None` = 已断开或夹具要静态画面（对应旧 `handle.is_some()`）。
    pub(in crate::ui) session: Option<SessionId>,
    /// 已经送给内核的调色板；`None` = 还没送过（新会话 / 断线重连后）。
    ///
    /// 内核默认拿内置 xterm 的色应答 `OSC 4/10/11`，而用户选的主题只有宿主知道。
    /// 用「送过的那份」做比对而不是听事件：稳态每帧比一次值，零命令；
    /// 断线时 `session` 变 `None`，这里跟着清空，重连后自动补发。
    pub(in crate::ui) sent_palette: Option<term_core::theme::Palette>,
    /// 本 tab 的**恒在逻辑身份**，独立于存活态铸造。
    ///
    /// 断连 / 重连都不改变；是窗口态 `open_order` / `active` / `pending_activation`
    /// 的身份键。`Tab.session` 是 `Option`（存活态）、`Tab.id` 是 egui 焦点 id
    /// （投影态），二者都随存活 / 重排漂移，不能稳定标识「这条逻辑会话」，故另立此字段。
    pub(in crate::ui) identity: SessionId,
    /// What this tab runs.
    pub(in crate::ui) config: SessionConfig,
    /// 只读屏幕快照，由 [`Tab::poll`] 更新。
    pub snapshot: GridSnapshot,
    /// 本 tab 的终端类型（`TERM` 值对应的能力集）。会话配置的 `term` 建标签时
    /// 定格，之后不再变（`TerminalType` 决定这一端的按键预设与 DA 应答档位）。
    pub(in crate::ui) term_type: term_core::term_type::TerminalType,
    /// 最近一次按范围请求的只读事实窗口（回看/选区/搜索共用通道）。
    /// 此后它是回看时的渲染来源。
    pub screen: Option<ScreenImage>,
    /// 本帧真正画在屏上的事实窗口（贴底 = 快照派生，回看 = 范围窗口裁切）。
    ///
    /// 它是一份**派生值**，不是权威状态：每帧由 `ensure_view` 重算。
    /// 之所以留在 tab 上，是因为查找与 reducer 也要读同一个窗口——
    /// 「用户看到的那一屏」只能有一个定义，否则搜索与渲染会各算一屏。
    pub view: ScreenImage,
    /// 回看视口（贴底时跟随输出）。
    pub viewport: Viewport,
    /// 选区锚在内容行号上，滚动不跟着漂。
    ///
    /// 此后这里是**一批**选区（`Selections`：若干段区间 + 活动下标 + 锁位）。
    /// 它不进 `ViewState`：选区是每帧从事实窗口推导的视图数据（拖动时每帧都变），
    /// 而 `ViewState` 只装领域语义、只能由 `reduce` 写。9 条集合命令改的正是它，
    /// 落地在 `ui/terminal/pane.rs`（那里才拿得到本帧的事实窗口）。
    pub selections: Selections,
    /// 鼠标最后一次点击的**焦点行**：`(LineSlice::row, 列)`，与选区同一把尺子
    /// （`row` 相对当前网格，滚动不漂）。
    ///
    /// 原版黄金样板里它是**独立指示器**：正文整行淡底跟它，而边栏条带 / 品红
    /// 行号 / 光标块跟光标。在回看区点一行时两者分离是设计，不是错位
    /// （样板的图三）。`None` = 本次会话还没点过 → 正文底色回落到光标段。
    pub(in crate::ui) focus: Option<(i64, usize)>,
    /// 最近一次范围请求与当时的版本，避免每帧重复上行。
    ///
    /// 存 [`ViewRange`](term_core::coords::ViewRange) 而不是裸 `Range<i64>`：
    /// 这个值唯一的作用就是和下一帧算出的 `viewport.rows()` 比较，
    /// 两边同一套类型，「拿绝对行号跟视口行比」这种错装配不进去。
    pub(in crate::ui) last_request: Option<(term_core::coords::ViewRange, u64)>,
    /// 预览用事实窗口槽（悬停滚动条时的历史快照），与 `screen` **物理隔离**
    /// （ADR-0028）。绝不与 `screen` / `view` / `last_request` 共用：否则一帧内
    /// 两份 `Event::Screen` 只剩一份，真实视口会退化成空白帧。
    pub(in crate::ui) preview_screen: Option<ScreenImage>,
    /// 预览请求的去重键（range + version），与 `last_request` **并列、独立判据**
    /// （ADR-0028）。不跟着 `last_request` 的复位点（goto / fold）走——预览是
    /// 临时 chrome，它有自己的 staleness 生命周期。
    pub(in crate::ui) preview_last_request: Option<(term_core::coords::ViewRange, u64)>,
    /// 这条会话连接时用过的凭据**引用**（内存里，不落盘）。
    ///
    /// 文件面板与隧道都是「连上之后还要再开一条连接」的消费者，没有它就得
    /// 再问用户一次密码——而那时用户正在看文件列表，问密码等于说「刚才那次不算」。
    /// 系统 `ssh` 会话没有这个值（凭据在子进程手里），面板据此显示原因而不是硬连。
    ///
    /// 值是 `term_ssh::AuthMethod` 形状，但密码 / 口令 / 交互答案是
    /// `vaultref:` 引用，明文只在 `dialogs::vault` 的运行时寄存器里活到建连
    /// 那一刻，锁屏 / 断线即清。真正建连时由 `options_for` 解析引用；取不到
    /// 就明确报错，不再让一份密码在标签页里活完整个会话。
    pub(in crate::ui) auth: Option<term_ssh::AuthMethod>,
    /// 本 tab 的输入行缓冲。把按键字节重建成「回车前那一行」，
    /// 回车时吐出，由窗口级 `CommandHistory` 记录。纯内存，不落盘（落盘见后续）。
    pub(in crate::ui) input_line: term_core::input_line::InputLine,
    /// S1：IME 预编辑串（中文输入的「拼音串」，尚未提交）。
    ///
    /// 归 tab 而不是窗口：每条会话各有自己的输入行，切标签时各自的预编辑串
    /// 该跟着自己的光标。归窗口会让「在 A 标签打了一半拼音就切到 B」时，
    /// 那半截串漂到 B 的光标上。
    ///
    /// 它**不进 Grid**——提交前内核一无所知，所以取消不需要任何回滚。
    pub(in crate::ui) ime: crate::ui::terminal::ime::ImeOverlay,
    /// Focus id so keyboard events reach this tab only.
    pub(in crate::ui) id: egui::Id,
    /// 最近一次往 PTY 写字（＝一次输入）的时刻。
    ///
    /// `Text ▸ Hide cursor when typing` 的判据：最近 500ms 内有输入就先不画光标。
    /// 记在**写入口**（[`Tab::write`]）而不是绘制时扫事件表：`write` 是键盘、
    /// 粘贴、同步输入、tmux、右键菜单那条粘贴路径的**唯一**漏斗，一处记下就
    /// 全都有了；而扫事件表既要知道哪些事件算输入，又会随浮层多出分支。
    ///
    /// 为什么是 `Cell` 而不是 `&mut self`：`write` 有九处调用点，其中
    /// `effects::send_command` / `PasteSelection` 手上只有 `&self.tabs.get(..)`。
    /// 「刚才敲过键盘」是一条瞬时观测值，不是会话状态——为了它把九处借用都改成
    /// 可变借用，等于让「读一下输入时刻」变成「必须独占整个标签」。
    pub(in crate::ui) last_input_at: std::cell::Cell<Option<std::time::Instant>>,
    /// 这条会话的显示方式：字符网格还是十六进制转储（`Mode ▸ Hex Edit`）。
    ///
    /// 归 tab 而不是 `ViewState`：同一个窗口里两个标签可以一个看日志、一个调
    /// 串口，要它们同时是 hex 没有道理。
    ///
    /// **出厂恒为 `Text`，切换不落盘**（用户定死的行为：「View 可以切当前会话的
    /// 显示方式，但是不会保存」）。所以没有「重开同名会话还是上次那个模式」——
    /// 那张按会话名索引的 `Prefs.session_modes` 已经删掉，留着就是第二个写者。
    /// 落地见 `ui/effects.rs::toggle_hex_mode`。
    pub(in crate::ui) mode: term_runtime::prefs::DisplayMode,
    /// 这条会话的 hex 显示参数：进制 / 列数 / 连写分组 / 加宽周期 / 斑马线。
    ///
    /// 两层模型里它属于**当前会话**这一层：初值在建标签时从
    /// `Prefs.hex_*` 与 `Prefs.alternate_column_bg`（设置 ▸ Binary 页，那份是
    /// 「默认参数」）拷一份，`View ▸ Hex *` 只改这一个标签、**不落盘**。
    ///
    /// 斑马线（`zebra`）也在这里，不是窗口上的一个 bool：它和那四个排版数
    /// 是同一个设置页上的同类参数，只能有一套语义——否则勾一下就会当场改掉
    /// 所有已开标签，而同页四个数字只影响新标签。
    ///
    /// 所以同一个窗口里两个标签可以各排各的：一个 16 进制 16 列看日志，
    /// 另一个 2 进制 8 列调串口。这也是它不放在 `TerminalWindow` 上的原因。
    pub(in crate::ui) hex: crate::ui::terminal::HexParams,
    /// 这条会话的**空白与符号可视化**参数：行尾 `$` / 参考列 / 缩进参考线 /
    /// 折行标记 / 五档空白符号 / 光标行底色。
    ///
    /// 与 [`Tab::hex`] 完全同一套两层模型：初值在建标签时从 `Prefs` 的
    /// `view_*` / `text_highlight_caret_line` 拷一份（设置页写的那份是「默认
    /// 参数」），`View ▸ *` / `Text ▸ HighlightCaretLine` 只改这一个标签、
    /// **不落盘**。所以同一个窗口里两个标签可以一个画参考线一个不画。
    ///
    /// 为什么不放 `ViewState`：它跟 `hex` / `mode` 一样是「每条会话一份」的显示
    /// 参数，进 `ViewState` 就变成整窗一份——分屏时两个窗格只能同开同关。
    /// 出厂六项全关，五张视觉基线靠这一条守住。
    pub(in crate::ui) marks: crate::ui::terminal::MarksParams,
    /// 触发器 Highlight 命中的绝对行号。投影态，重启即清；不进选区、不进复制。
    pub(in crate::ui) trigger_highlight_rows: Vec<i64>,
    /// Modem 自动触发的扫描态（跨块滚动尾 + 本帧请求）。投影态，不落盘。
    pub(in crate::ui) modem: crate::ui::modem_auto::TabState,
    /// 这条会话的**调试覆盖层**开关（`Mode ▸ Debug Mode`）。
    ///
    /// 与 [`Tab::mode`] / [`Tab::hex`] / [`Tab::marks`] 完全同一套两层模型：归 tab
    /// 而不是 `ViewState`，**出厂 false，切换不落盘**——所以没有「上次那个状态」，
    /// 重启后新窗口一律是关的。落地见 `ui/effects.rs::toggle_debug_mode`
    /// （同一开关还会按需起 `debug_log_active` 记录的那份排障日志）。
    ///
    /// 它**不进** `DisplayMode`：那是**互斥排版**（`pane_body.rs` 的 if/else 二选
    /// 一），而调试覆盖是**叠加**——两者正交，能同时成立。`bin` 是一个被 13 处
    /// 分叉消费的派生 bool，往那个枚举加第三态等于让 13 处每一处重新回答「Debug
    /// 算不算 bin」，而调试覆盖层一处都不用改。
    ///
    /// 读者只有一个：`ui/terminal/pane_overlays.rs` 的 `if !bin && tab.debug`，
    /// 它去调 `debug_paint::paint`。`bin` 下整块跳过（hex 视图没有字符格坐标系）。
    pub(in crate::ui) debug: bool,
    /// Debug Mode 期间我们是否真的起了那份原始字节排障日志。
    /// 用户已有常规会话日志时不抢那个唯一的日志槽，关掉 Debug 时也不该停它。
    pub(in crate::ui) debug_log_active: bool,
    /// 本地模式下 Vim 导航键的解析状态（数字前缀 / 挂起的 `g`）。
    pub(in crate::ui) vim: term_app::vim::VimState,
    /// 本标签是不是**只读查看**态（`Window ▸ Local Mode`，2026-11-19）。
    ///
    /// 只读 = 四条一起成立，缺一条就不叫只读：
    ///
    /// 1. **不写 PTY**：[`Tab::write`] 与 [`Tab::write_paste`] 直接早退，键盘 /
    ///    粘贴 / 鼠标上报 / 工具面板 / 快捷命令一条都发不出去；
    /// 2. **不自动滚动**：视口钉在 [`Tab::local_hold`] 那个绝对行上，新输出只进
    ///    历史、不把画面推走（用户自己滚动照常，滚到哪就冻在哪）；
    /// 3. **触发器不执行**：`poll` 跳过整个求值段，`SendText` / `RunCommand`
    ///    这类副作用一条都不落地；
    /// 4. **脚本不执行**：新脚本不让起，已经在跑的当场取消。
    ///
    /// 归 tab 而不是 `ViewState`：同一个窗口里可以一个标签冻着看日志、另一个
    /// 照常敲，进 `ViewState` 就变成整窗只读。**不落盘**——与 `debug` 同款：
    /// 只读是临时查看态，重启后一律回到可输入，否则用户会以为终端坏了。
    pub(in crate::ui) local_mode: bool,
    /// `Text.ToggleWordWrap`：本标签是否把逻辑行按 wrap column 软折成多段。
    ///
    /// 与 `mode` / `debug` / `local_mode` 同类：只表达「用户点了」，显示态属于
    /// **每个标签**——同一窗口里一个标签软折、另一个不折，进 `ViewState` 就
    /// 变成整窗一份。**不落盘**：重开标签一律回到出厂（关），与另三个开关同款。
    pub(in crate::ui) word_wrap: bool,
    /// 本标签当前**折起来**的区间集合，坐标是历史绝对行（`HistoryRow`）。
    ///
    /// 归 tab 而不是 `ViewState`：与 `mode` / `hex` / `marks` 同一条理由——同一个
    /// 窗口里两个标签可以一个收着输出、一个摊开看，进 `ViewState` 就变成整窗一份。
    ///
    /// 折的是哪一段不由用户手选，而由**输入行**推导（[`Tab::fold_inputs`] +
    /// `term_app::folds::blocks_from_inputs`）：两次输入之间那段输出是一个块，
    /// 命令行本身是块的折叠头，永远可见。所以这里存的是「已经折了哪些块」，
    /// 不是「打算折哪些」——块是从输入行算出来的，本字段只记用户的实际动作。
    pub(in crate::ui) folds: term_app::folds::Folds,
    /// 本会话的**终端行过滤器**状态（`grep` / `grep -v`）。
    ///
    /// 归 tab 而不是 `ViewState`：与 [`Tab::folds`] / [`Tab::marks`] 同款——
    /// 同一个窗口里两个标签、分屏两个 pane 可以各过滤各的，互不串味；进
    /// `ViewState` 就变成整窗一份全局过滤。
    ///
    /// 只存用户的选择（开没开 / 查询 / 模式 / 大小写 / 正则），**不存命中集合、
    /// 不存计数**：命中每帧由 `term_app::filter::hidden_rows` 从 `(状态, 事实窗口)`
    /// 现算，过滤发生在渲染前最后一步 `ScreenImage::drop_rows`
    /// （见 `ui/terminal/setup.rs::ensure_view`），`LineSlice.row` 原样保留、
    /// 行号与时间戳带洞不重排。状态只由 `term_app::filter::reduce` 写，
    /// 投影层从 `ui/effects.rs::apply_filter` 对本标签落地。**不落盘**。
    pub(in crate::ui) filter: term_app::state::FilterState,
    /// 本会话过滤输入框的**控件缓冲**（`egui::TextEdit` 受控输入）。
    ///
    /// 与 [`Tab::filter`]`.query` 分工：`filter_input` 是正在敲的那份，`query`
    /// 是已提交参与过滤的那份；受控输入时一次 `SetQuery` 同步两者。归 tab 而不是
    /// 窗口：分屏 / 多标签时每条会话保留自己的查询与缓冲，互不覆盖。
    /// 不进 `ViewState`、不落盘。
    pub(in crate::ui) filter_input: String,
    /// 本会话最近提交过的过滤查询（最近在前、去重、上限 16）。
    ///
    /// 与 [`Tab::filter`] / [`Tab::filter_input`] 同属一条会话：分屏 / 多标签
    /// 各存各的，互不串味。只由 `FilterAction::Commit` 记录，**不进 `ViewState`、
    /// 不落盘**；逐字符的 `SetQuery` 不写这里，否则 "e"/"er"/"err" 都会成为历史。
    pub(in crate::ui) filter_history: Vec<String>,
    /// 本帧的诊断（`kept/hidden` + 正则错误），由 `ensure_view` 在 `drop_rows`
    /// **之前**用同一次编译算好写入。UI 只读这一份，不再二次编译；`None` = 本会话
    /// 还没画过一帧（没有 `ensure_view` 算过），UI 按「不过滤」读。
    pub(in crate::ui) filter_diag: Option<term_app::filter::FilterDiag>,
    /// 用户在本标签里敲过回车的那些行（历史绝对行，升序去重）。
    ///
    /// [`Tab::fold_inputs`] 的第二数据源：`snapshot.blocks`（OSC 133）为空——也就是
    /// shell 没装提示符集成——时靠它兜底，否则折叠在默认配置下永远无块可折，
    /// 那九条命令就又变成按了没反应的假开关。
    ///
    /// 用 `RefCell` 的理由与 [`Tab::last_input_at`] 的 `Cell` 相同：[`Tab::write`]
    /// 有九处调用点，其中若干只有 `&self`。记一行输入不是会话状态，是一条观测值。
    pub(in crate::ui) input_rows: std::cell::RefCell<Vec<term_core::coords::HistoryRow>>,
    /// 用户敲过并回显的命令文本（绝对行, 原文）。Outline 大纲要列"每一条敲过的
    /// 命令"，而 `snapshot.blocks` 只给行号、文本得回当前屏找——滚出屏的命令就丢了。
    /// 这份缓存跟着标签走，与 `input_rows` 同一类观测值，不进领域状态。
    pub(in crate::ui) command_texts: std::cell::RefCell<Vec<(i64, String)>>,
    /// 触发器 `LocalSendLine` 动作的落地队列：绘制期只攒命令，帧末由窗口层写入
    /// 底带 Shell 面板。与远端 `SendLine` 共用 `apply_trigger` 这一个执行器。
    pub(in crate::ui) pending_local_sends: Vec<String>,
    /// 这个标签从**创建那一刻**起收到的原始字节流（hex 视图的唯一数据源）。
    ///
    /// 与 `mode` 无关，这是本轮设计的关键：tap 在 `tab_from` 里无条件挂上，
    /// 环的寿命 = 标签的寿命。切 Text/Bin 只换渲染器——既不重挂 tap，也不清环。
    /// 想改成「切到 Bin 才挂 / 才清」的，先读 `bin_spec` 模块头那段：那正是
    /// 「切过去屏幕是空的」那个 bug 的成因。
    pub(in crate::ui) raw: crate::ui::terminal::bin_spec::RawLog,
    /// 本 tab 的 tmux 控制模式状态。只喂本会话的字节流，
    /// 普通会话全 Passthrough 不进 active，tmux 会话 `%begin` 自动置位。
    pub(in crate::ui) tmux: term_app::tmux::ControlMode,
    /// 跨 chunk 行缓冲：tmux 控制行可能被任意切成块，这里攒到 `\n` 才算一行。
    pub(in crate::ui) tmux_pending: Vec<u8>,
    /// 本 tab 的触发器求值器。与会话同生命周期（`poll` 里按 Connect/Disconnect
    /// 事件 reset），跨 chunk 的尾巴 / 冷却表 / 一次性事件都留在这里。规则本身
    /// 来自 `Prefs`（经窗口缓存成 `TerminalWindow.triggers`），不进 per-tab 状态。
    pub(in crate::ui) triggers: Evaluator,
    /// 求值器产出的副作用意图：求值与写分离，tab 只排队，窗口层统一派发。
    /// `owner` / `priority` 随意图一起带走，仲裁器（下一任务）从同一处接入。
    pub(in crate::ui) pending_intents: Vec<crate::ui::terminal::trigger_dispatch::FrameIntent>,
    /// 上次收到输出的时间戳（Unix 秒），供 `Signal::Idle` 计算安静时长。
    pub(in crate::ui) last_output_secs: Option<u64>,
    /// 最近一次**连上**的时刻（Unix 秒，与 `last_output_secs` 同口径）。
    ///
    /// 与 `just_connected` 分工：后者是一次性边沿，会被
    /// `take_just_connected()` 取走清掉；这里必须**持续保留**到 ⓘ 属性浮层
    /// 打开（浮层还要算 Elapsed Time）。断开时不清——原版保留最后一次连接时间。
    pub(in crate::ui) connected_at: Option<u64>,
    /// 上一帧会话是否存活。仅用于在 `poll` 里检测 Connect / Disconnect 跳变——
    /// 跳变时 reset 求值器，保证「重连后 Connect 再次触发、断开后 Disconnect 再次触发」。
    pub(in crate::ui) was_live: bool,
    /// 本帧是不是「刚刚连上」的那一帧。`poll` 在 Connect 跳变处置位，窗口层
    /// 用 `take_just_connected()` **取走并清掉**。
    ///
    /// 为什么不用 `log_status().phase == Off` 代替：用户手动 `Stop` 之后那一条
    /// 每一帧都是 `Off`，按状态判会立刻自动重开，变成界面与自己打架。
    /// 边沿只来一次，这才是「连上时按设置开一份」的正确时点。
    pub(in crate::ui) just_connected: bool,
    /// 自动重连的下一次尝试时刻（`now_secs()` 口径），`None` = 没有待办。
    pub(in crate::ui) auto_reconnect_at: Option<u64>,
    /// 本次断开已经退避了几次（最多 4 次，连上后清零）。
    pub(in crate::ui) auto_reconnect_attempts: u8,
    /// 显式 Disconnect 的标签不自动重连：用户亲手断开就是不要它再连。
    pub(in crate::ui) auto_reconnect_blocked: bool,

    // ── N：恢复时注入的运行态（持久化只存，不主动读；restore_layout 里写入）──
    /// 待恢复的 scroll_top（0 = 历史顶部，history_len = 贴底）。
    /// `restore_layout` 从 `SavedTab.scroll_top` 读入；`Tab::poll` 中首帧应用后清 None。
    pub(in crate::ui) restore_scroll_top: Option<u64>,
    /// 待恢复的 history_len（行数）。
    /// `restore_layout` 从 `SavedTab.history_len` 读入；首帧应用时给 `viewport.clamp()` 用。
    pub(in crate::ui) restore_history_len: Option<u64>,
}

/// 「刚敲过键盘」的静默期：这段时间内不画光标。
///
/// 500ms 是「手在打字」与「手停下来看输出」的分界：短了打字时光标照闪（等于没
/// 开），长了每次停顿都要等半秒才看到光标回到眼前。
pub(in crate::ui) const TYPING_QUIET: std::time::Duration = std::time::Duration::from_millis(500);

impl Tab {
    /// 把宿主当前主题送进内核（只影响 `OSC 4/10/11` 的应答）。
    ///
    /// 每帧调用一次。三条判据各有用处：
    /// - 没有会话 → 清掉「送过的那份」，重连后必然重发；
    /// - 送过且相同 → 直接返回，稳态零命令（主题切换是低频操作）；
    /// - 发送失败 → 不清标记，下一帧再试。
    pub(in crate::ui) fn sync_palette(&mut self, palette: &term_core::theme::Palette) {
        let Some(sid) = self.session else {
            self.sent_palette = None;
            return;
        };
        if self.sent_palette.as_ref() == Some(palette) {
            return;
        }
        if self.pool.set_palette(sid, palette.clone()) {
            self.sent_palette = Some(palette.clone());
        }
    }

    /// 折叠算块用的输入行（历史绝对行，升序）。
    ///
    /// 两个数据源，**优先 shell 的 OSC 133**：提示符集成报上来的 `command_start`
    /// 是权威的，行号由内核在标记落点时记下，不受换行 / 重排影响；没装集成时
    /// `snapshot.blocks` 是空表，退回 [`Tab::note_input_lines`] 逐次攒下的那几行。
    ///
    /// 为什么不合并两份：两边都会给出「命令行所在行」，合并要靠行距去重，而
    /// 两条相邻输入行在折叠语义里是**合法**的（中间没有输出，不产生块），
    /// 去重时把真的相邻两条并掉，或者把同一条拆成两条，都是错的。取其一更稳：
    /// 有权威源就不猜。
    pub(in crate::ui) fn fold_inputs(&self) -> Vec<term_core::coords::HistoryRow> {
        let from_shell = term_app::blocks::command_rows(&self.snapshot.blocks);
        if from_shell.is_empty() {
            self.input_rows.borrow().clone()
        } else {
            from_shell
        }
    }

    /// 光标所在的**历史绝对行**；快照的网格行先夹进本屏行数。
    ///
    /// 夹取是必须的：resize / 恢复的中间态里 `cursor.0` 可能指到比 `rows` 更远的
    /// 地方，那样算出来的绝对行会落在内容之外，折叠块就会凭空多出一段。
    ///
    /// **基准必须是 `scroll_base()`（= `base + history`），不能只加 `history`**：
    /// 未封顶时 `base` 恒 0，两种写法数值相同所以看不出错；scrollback 封顶之后
    /// `base` 才推进，只加 `history` 会把光标绝对行算小，折叠族据此判「光标落在
    /// 哪个命令块里」就会整体错位。与 U6（侧表 `base` 不推进）同源，是那一刀
    /// 漏下的一处换算——和 `pane.rs` 的行号列宽、`margin.rs` 的折叠头判定同一类。
    ///
    /// 折叠族（`ui/effects/fold.rs`）也读这一份：它要判「光标落在哪个块里」，
    /// 换算口径必须与本文件逐字一致，所以那边调这个方法而不是自己再写一遍
    /// （两份 `scroll_base + min(cursor, rows - 1)` 迟早会漂）。
    pub(in crate::ui) fn cursor_abs_row(&self) -> Option<term_core::coords::HistoryRow> {
        let grid = self
            .snapshot
            .cursor
            .0
            .min(self.snapshot.rows.saturating_sub(1));
        term_core::coords::HistoryRow::new(self.snapshot.scroll_base() + grid as i64)
    }

    /// 记下「用户刚敲了回车」——命令行就在光标现在这一行。
    ///
    /// 调用点在键盘漏斗里 `input_line.feed` 之后。一次回车最多完成一行输入
    /// （回车键只有一个字节），所以这里固定记一行，不需要按行数摊开。
    ///
    /// # 为什么记光标行
    ///
    /// 回车那一瞬间光标还停在刚敲完的命令行上（shell 的回应是之后才到的），
    /// 所以「输入行行号」就是此刻的光标绝对行。往后每来一字节输出，这一行只会
    /// 往历史里沉，绝对行号不变——这正是折叠块需要的性质。
    ///
    /// # 为什么跳过备用屏
    ///
    /// 备用屏（`snapshot.alt`）里跑的是一次全屏 TUI：`vim` 里按回车是换行，
    /// `less` 里是翻页，都不是「提交一条命令」。照记不误的话，用户在全屏程序里
    /// 敲一阵就会攒出一串以随机位置为头的假块，`Fold All` 一把折下去全是乱的。
    pub(in crate::ui) fn note_input_line(&self) {
        if self.snapshot.alt {
            return;
        }
        if let Some(row) = self.cursor_abs_row() {
            self.push_input_row(row.get());
        }
    }

    /// 记下「刚粘贴进来 `lines` 行」。
    ///
    /// 与 [`Tab::note_input_line`] 的分工只在**方向**：键盘回车时内容已经回显完，
    /// 光标在命令行之**后**；粘贴时字节刚写进 PTY、回显还没回来，光标还在粘贴段
    /// 的第一行上。所以这里从光标行**往下**数。
    ///
    /// 数错方向的后果不是少记一行，而是整段记到上一屏去：多行粘贴后 `Fold All`
    /// 会折出一堆与内容对不上的块。
    pub(in crate::ui) fn note_pasted_lines(&self, lines: usize) {
        if lines == 0 || self.snapshot.alt {
            return;
        }
        let Some(first) = self.cursor_abs_row() else {
            return;
        };
        for i in 0..lines as i64 {
            let Some(raw) = first.get().checked_add(i) else {
                break;
            };
            self.push_input_row(raw);
        }
    }

    /// 追加一行输入行号：只在**严格变大**时追加。
    ///
    /// `input_rows` 必须升序去重——折叠算块靠相邻两行的差，重复或倒序会让
    /// `blocks_from_inputs` 跳过整对，块就少了一个。
    /// 记一条刚敲完的命令文本。同一行只记一次；上限防止长跑会话无界增长。
    pub(in crate::ui) fn note_command_text(&self, row: i64, text: String) {
        let mut cache = self.command_texts.borrow_mut();
        if cache.last().is_some_and(|(r, _)| *r == row) {
            return;
        }
        cache.push((row, text));
        if cache.len() > 1024 {
            cache.remove(0);
        }
    }

    fn push_input_row(&self, raw: i64) {
        let Some(row) = term_core::coords::HistoryRow::new(raw) else {
            return;
        };
        let mut rows = self.input_rows.borrow_mut();
        if rows.last().is_none_or(|prev| *prev < row) {
            rows.push(row);
        }
    }

    /// 折叠区间换算成**视口行**（`ViewRow` 的裸值），渲染与导航共用这一份。
    ///
    /// 折叠存的是历史绝对行（滚动不漂），而渲染、鼠标、`viewport.jump_to_row`
    /// 说的都是视口行（`0` = 贴底时的屏首）。换算只走 `term_core::coords` 这一个
    /// 出口——本函数存在的意义就是不让第二份 `row - history` 出现在 UI 里。
    ///
    /// 返回 `(start, end)` 闭区间对，升序（`Folds` 保证区间有序不重叠）。
    pub(in crate::ui) fn fold_view_regions(&self) -> Vec<(i64, i64)> {
        let history = self.snapshot.history as u64;
        self.folds
            .regions()
            .iter()
            .map(|r| {
                (
                    term_core::coords::history_to_view(r.start(), history).get(),
                    term_core::coords::history_to_view(r.end(), history).get(),
                )
            })
            .collect()
    }

    /// 光标因「刚敲过键盘」还要藏多久。`None` = 现在就该画。
    ///
    /// 用 `Instant` 而不是 egui 的 `i.time`：写入口（`Tab::write`）手上没有
    /// `ui`，而这个差值只需要「两个时刻之间的差」，不参与任何需要可复现的
    /// 决策（截图夹具里没有输入，永远是 `None`）。
    pub(in crate::ui) fn typing_pause_left(&self) -> Option<std::time::Duration> {
        let at = self.last_input_at.get()?;
        let elapsed = at.elapsed();
        (elapsed < TYPING_QUIET).then(|| TYPING_QUIET - elapsed)
    }

    // ── N：恢复运行态（首帧应用，仅执行一次）──

    /// 若有待恢复的 scroll_top/history_len，应用到 viewport 并清空。
    ///
    /// - `restore_scroll_top`：视口顶端在历史中的绝对行号（0 = 顶部，history_len = 贴底）
    /// - `restore_history_len`：该 tab 保留的历史行数
    /// - 调用时机：存活会话在 `tab_from` 后立即调用；断开会话在 `poll_activation_connect` 连上后调用
    /// - 只执行一次：应用后把两个字段设为 `None`，防止重复应用
    pub(in crate::ui) fn maybe_apply_restore(&mut self) {
        let Some(scroll_top) = self.restore_scroll_top.take() else {
            return;
        };
        let history_len = self.restore_history_len.take().unwrap_or(0);
        // 从 scroll_top + history_len 换算 scroll
        self.viewport.apply_scroll_top(scroll_top, history_len);
        // history_len 作为上限给 viewport.clamp() 用（内核历史可能比保存时短）
        self.viewport.clamp(history_len as i64);
    }
}

/// RAII 兜底：`Tab` 被丢弃时把会话一起收口。
///
/// # 为什么现在才加
///
/// 定的是「先保留可证伪回归、后上 RAII」。已经
/// 把四条显式关闭路径（`close_tab` / `close_all_tabs` / `delete_session_config` /
/// `replace_tabs`）逐一改成「先 `close()` 再丢」，每条都有自己的可证伪测试，前提
/// 因此成立：这一层只负责「以后谁写了第五条路径、忘了 `close()`」。
///
/// # 为什么不会重复关
///
/// [`Tab::close`] 是幂等的：`session.take()` 之后 `session` 是 `None`，再调不会
/// 走到 `pool.close`。所以「显式 close + Drop」双保险的代价只有一次
/// `raw.detach()`（它自己也是幂等的）。`pool.close` 对不在册的 id 返回 `false`，
/// 不会 panic。
///
/// # 为什么要先看 `panicking()`
///
/// `SessionPool::detach_tap` / `close` 内部对表锁 `.expect("sessions 锁")`。panic
/// 展开期间若那把锁已被毒化（panic 正是在持锁的临界区里发生的），Drop 里的
/// `.expect` 会二次 panic——**Drop 中的二次 panic 是 `abort`**，等于把一次可恢复
/// 的 panic 升级成整个进程硬死，正在写的日志也跟着毁。进程本来就要退了，漏掉这
/// 一次回收是可接受的代价，换成 abort 则不是。
impl Drop for Tab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        self.close();
    }
}

// `Drop for Tab` 的回归单测单独放一个文件，与 `shell/tab_strip_lifecycle_tests.rs`
// 同一套做法（`#[path]` + `lifecycle_test_support` 共享夹具）：本文件只描述数据、
// 不装测试帮手，四条用例连同注释塞进来会让它读起来像两件事。
#[cfg(test)]
#[path = "tab_drop_tests.rs"]
mod drop_tests;

#[cfg(test)]
#[path = "tab_abs_row_tests.rs"]
mod abs_row_tests;
