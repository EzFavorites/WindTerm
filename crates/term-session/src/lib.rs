//! `term-session` — 协议无关的**会话控制面**（ADR-0019）。
//!
//! 全仓**唯一**的会话所有者库：按 tab 聚合 `Session`，对外暴露能力面
//! 方法（`open` / `send` / `screen` / `state` / `wait_register` /
//! `close` / `list`）。交互式 UI、脚本引擎、前台 API / MCP 与规则注入
//! 全部只经这里触达会话；任何客户端不得自持远端会话（那就是「静默执行」，
//! 本 crate 的存在正是为了让这类分叉在类型层面不可能，ADR-0030）。
//!
//! 协议无关（ADR-0019 §B.14 最高原则）：本 crate 的公开 API 里**不出现**
//! SSH / SFTP / 隧道等协议专有概念。本地 PTY 会话由 [`SessionPool::open`]
//! 直接拉起；其余协议由应用层建好 `TermChannel` 经 [`SessionPool::open_with_channel`]
//! 注入——协议差异只存在于通道实现里，控制面对此一无所知。
//!
//! 线程模型（ADR-0019 §B.3）：[`SessionPool`] 是 `&self` 的、可跨线程
//! 共享（UI 线程 / 脚本线程 / 桥接线程各持 `Arc<SessionPool>`）；
//! 每个 `Session` 包在自己的 `Mutex` 里，与 `term-io` 的
//! `Arc<Mutex>` 风格一致。零 `.await`、不声明 tokio（ADR-0017 笼子）。
//!
//! # 为什么登录方案（OneKey）的解析在这一层
//!
//! `SessionConfig` 里有一个 `onekey` 字段（方案名），而方案本身会把用户名与
//! 当前系统的私钥覆盖进会话。这件事**必须在控制面做**，不能留给各客户端：
//!
//! - 系统 `ssh` 那条路径（`builtin_ssh = false`）由本 crate 直接 `spawn`，
//!   应用层根本不经手命令行，只有在这里覆盖才轮得到它；
//! - 内置客户端那条路径要拿覆盖后的用户名 / 私钥去组装认证，应用层在
//!   `open_with_channel` 之前就得先问一次（[`SessionPool::onekey_for`]）。
//!
//! 于是「同一个会话名，换个客户端就少一个登录方案」这个分叉在这里被堵住：
//! 解析只有 [`SessionPool::resolve_onekey`] 一处，两条路径都从它出来。
//! 这一条不违反「协议无关」——`onekey` 是 `SessionConfig` 自己的字段，
//! 与 `builtin_ssh` / `proxy_jump` 一样，控制面本来就在读。

pub mod sysmon;
pub mod sysmon_parse;

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use term_core::automation::signal::Lifecycle;
use term_core::channel::TermChannel;
use term_core::coords::ViewRange;
use term_core::grid::{GridSnapshot, ScreenImage};
use term_core::onekey::OneKey;
use term_core::session::{ConfigError, GlobalProxy, Protocol, SessionConfig};
use term_core::session_runtime::{
    ClipboardRequest, LogStatus, OutputReader, Session, SessionId, SessionState, SessionStatus,
    WaitError, WaitRegistration,
};
use term_io::supervisor::{
    spawn, spawn_exec, spawn_with_channel, RawControl, SupervisedSession, SupervisorHandle,
};

/// 应用层通道工厂的失败分类。
///
/// 控制面**不认识** SSH / SFTP / 隧道，但必须能把「为什么没建出通道」按
/// 类别送回调用方：这三类分别对应「去解锁」「改会话」「查网络」三种动作，
/// 拍平成字符串就会把脚本作者唯一能看到的那句话变成一团浆糊。
/// 这是分类，不是协议知识——三个名字里没有任何协议专有概念。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelFailure {
    /// 凭据在保险库里，而这条路径没有解过锁。
    NeedsVault { session: String },
    /// 会话配置 / 认证方式不被支持，用户要改的是会话本身。
    Unsupported(String),
    /// 通道建立失败（DNS / TCP / 握手 / 认证被拒）。
    Connect(String),
}

impl fmt::Display for ChannelFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChannelFailure::NeedsVault { session } => {
                write!(f, "会话 {session} 需要解锁保险库")
            }
            ChannelFailure::Unsupported(why) => f.write_str(why),
            ChannelFailure::Connect(why) => write!(f, "通道连接失败：{why}"),
        }
    }
}

impl std::error::Error for ChannelFailure {}

/// 通道工厂：把「按这份配置建一条字节通道」这件事交给应用层。
///
/// 此前控制面只会说 `BuiltinChannelNeedsInjection`，于是每个客户端
/// 都得自己 `match` 协议、自己拿凭据、自己调 `open_with_channel`——控制面
/// 号称「唯一会话所有者」，却把最重要的那类会话推给了调用方。
/// 现在工厂由应用层在启动时注册一次；控制面依旧零协议知识（签名里只有
/// `SessionConfig` 与 `TermChannel`），`open ` 成了所有客户端的唯一入口。
pub type ChannelFactory = dyn Fn(
        &SessionConfig,
        usize,
        usize,
    ) -> Result<Box<dyn TermChannel>, ChannelFailure>
    + Send
    + Sync;

/// `open` 的失败方式。每一条都是**给用户看的话**，不是给日志看的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// 会话配置不足以起会话（缺主机名 / 设备路径）。
    Config(ConfigError),
    /// 通道起不来（没有 `$SHELL`、外部客户端不存在……）。
    Spawn(String),
    /// 需要应用层注入通道、但工厂没装上来。
    ///
    /// 它只在「客户端还没注册工厂」时出现；脚本 / 桥接靠这一臂
    /// 明确报告「装忘了一步」，而不是看到一句含糊的连接失败。
    BuiltinChannelNeedsInjection,
    /// 工厂建通道失败，原因保留分类（见 [`ChannelFailure`]）。
    Channel(ChannelFailure),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Config(e) => write!(f, "{e}"),
            OpenError::Spawn(msg) => write!(f, "起会话失败：{msg}"),
            OpenError::BuiltinChannelNeedsInjection => f.write_str(
                "该会话需要应用层注入字节通道，但通道工厂尚未注册",
            ),
            OpenError::Channel(failure) => write!(f, "{failure}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// 控制面里的一个条目：配置的名字（展示用）+ 会话本体。
struct Entry {
    name: String,
    session: Arc<Mutex<dyn Session>>,
    /// W3：原始字节旁路的控制端。会话本体在这里是 `dyn Session`，借不回
    /// `SupervisorHandle`；这一份在 `insert` 时就取好，透传旁路登记用。
    raw: RawControl,
    /// 非破坏性 tee 的控制端（hex 视图的字节来源）。与 `raw` 是同一个
    /// 控制端的两个克隆，分开存只为让「哪条通路归谁」在字段名上就看得出来
    /// ——两者语义相反（改道 vs 复制），混用一个字段最容易在改动时被搞错。
    tap: RawControl,
}

/// 仲裁 scope 号的进程内分配源。单调、不回收——与 `Arc::as_ptr` 相反，
/// 池释放后地址可被下一个池复用，号不会（见 [`SessionPool::scope_id`]）。
static NEXT_SCOPE_ID: AtomicU64 = AtomicU64::new(1);

/// 会话控制面：`SessionId → Arc<Mutex<dyn Session>>` 的唯一登记处。
///
/// `&self` 的方法 + 内部 `Mutex`：一个 [`SessionPool`] 可以被 UI 线程、
/// 脚本线程、桥接线程同时持有（各持 `Arc`），无需外部加锁。
pub struct SessionPool {
    /// 进程内唯一的池身份，供上层把会话 id 抬到全局唯一的仲裁键。
    /// 不是地址：地址在池释放后会被复用，历史上正是这一点让跨测试的
    /// owner 串台（旧池的 P3 owner 压住新池同号会话的写）。
    scope_id: u64,
    sessions: Mutex<HashMap<SessionId, Entry>>,
    /// 应用层注册的通道工厂，只装一次、装完只读（无需表锁）。
    factory: OnceLock<Arc<ChannelFactory>>,
    /// 登录方案表（`Prefs.onekeys` 的一份运行期副本）。
    ///
    /// 与 `factory` 不同，这份**可以反复灌**：工厂是代码（装两次就是两个实现
    /// 在抢同一件事），方案是数据（用户改完一个方案就该立刻生效）。
    onekeys: Mutex<Vec<OneKey>>,
    /// Preferences ▸ Proxy 的运行期副本；会话没配代理时回落到它。
    global_proxy: Mutex<Option<GlobalProxy>>,
    /// 会话生命周期事件的钩子；触发器求值层在这里挂上来。
    event_sink: Mutex<Option<Arc<dyn Fn(Lifecycle) + Send + Sync>>>,
}

/// ADR-0024：让会话名在池内唯一（名字是**寻址键**，歧义必须在插入时消掉）。
///
/// 规则：`base`、`base-2`、`base-3`… 与「同名文件不覆盖」同一条思路——
/// 既不静默顶掉别人的名字，也不报错让调用方自己想新名字（脚本里
/// `session_open("cat")` 连开两条是很自然的事）。
///
/// 后缀用 `-2` 而不是 `(2)`：名字要进 JSON 参数与脚本字符串，
/// 带空格的名字每次都要转义，是这个接口上不必要的摩擦。
///
/// 注意这是「遍历现有名字找第一个空位」，所以用户手工起的 `cat-2`
/// 也会被算作占用：再来一条 `cat` 会拿到 `cat-3`，不会撞车。
fn unique_session_name(map: &HashMap<SessionId, Entry>, base: &str) -> String {
    let taken = |candidate: &str| map.values().any(|e| e.name == candidate);
    if !taken(base) {
        return base.to_string();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}-{n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// 取一把锁；**中毒时照常取回里面的数据**，不 panic。
///
/// 中毒只说明「曾经有线程持锁时 panic 过」，不说明登记表的条目或会话状态
/// 不能读。本 crate 跑在 UI / 脚本 / 桥接三条线程上，为这一条脏事实 abort
/// 整个 GUI，是拿最贵的代价换最小的确定性（与 `Capture::reader_mut`
/// 把「登记器缺失」从 expect 改成显式 `Closed` 同源）。
///
/// 登记表与每条会话的加锁**全部**经这里，不再留「锁中毒就 expect」的第二套
/// 写法：少一条漏网，就少一个「别的线程崩过之后所有按钮都炸」的入口。
fn lock_or_recover<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl SessionPool {
    pub fn new() -> Self {
        Self {
            scope_id: NEXT_SCOPE_ID.fetch_add(1, Ordering::Relaxed),
            sessions: Mutex::new(HashMap::new()),
            factory: OnceLock::new(),
            onekeys: Mutex::new(Vec::new()),
            global_proxy: Mutex::new(None),
            event_sink: Mutex::new(None),
        }
    }

    /// 本池的进程内唯一 scope 号（单调分配，释放后不回收）。
    ///
    /// 仲裁器按会话隔离状态，而会话 id 只保证池内寻址；把本号与会话 id
    /// 混成仲裁键，不同池 / 不同会话互不串，同一池同一会话仍稳定。
    /// 绝不用 `Arc::as_ptr`：地址在池 drop 后可被新池复用，旧池残留的
    /// owner 会压住新池同 id 会话——测试中已观察到这种跨测试串台。
    pub fn scope_id(&self) -> u64 {
        self.scope_id
    }

    /// 灌入登录方案表（OneKeys）。**可重复调用**，后一次覆盖前一次。
    ///
    /// 谁会调：界面在构造时灌一次、每次落盘 OneKeys 编辑页之后再灌一次；
    /// 脚本与 API 路径在开会话前从 `prefs` 读一次。
    /// 没灌过时表是空的——等价于「所有会话都没选方案」，不是错误。
    pub fn set_onekeys(&self, schemes: Vec<OneKey>) {
        *lock_or_recover(&self.onekeys) = schemes;
    }

    /// 会话 `onekey` 字段选中的**可用**方案（`None` = 没选 / 不存在 / 已停用）。
    ///
    /// 返回克隆而不是引用：方案表在 `Mutex` 后面，借出去就得让调用方持锁
    /// 拼认证参数。方案是小结构（几个字符串），克隆比跨锁借更省心。
    pub fn onekey_for(&self, name: &str) -> Option<OneKey> {
        let schemes = lock_or_recover(&self.onekeys);
        OneKey::active(&schemes, name).cloned()
    }

    /// 把会话选中方案的应用到配置上（返回克隆，不改调用方的配置）。
    ///
    /// **全仓唯一的 OneKey 落地处**：界面、脚本、桥接三条路径的连接都从这里
    /// 拿到覆盖后的用户名 / 私钥。方案里留空的字段回落会话自己的值，
    /// 停用的方案与会话没选等价（`OneKey::active` 那一处判定）。
    ///
    /// 凭据不在这里：密码与键盘交互应答属于保险库，控制面不认识保险库。
    /// 应用层拿 [`onekey_for`](Self::onekey_for) 自己去配。
    pub fn resolve_onekey(&self, config: &SessionConfig) -> SessionConfig {
        let schemes = lock_or_recover(&self.onekeys);
        match OneKey::active(&schemes, &config.onekey) {
            Some(scheme) => scheme.apply_to(config),
            None => config.clone(),
        }
    }

    /// 注册通道工厂。第二次调用会明确失败，而不是悄悄换掉前一个实现——
    /// 两个客户端各装一份工厂，等于「同一个会话名两次跑出两种行为」，
    /// 那正是 ADR-0018 要禁的分叉。
    pub fn set_channel_factory(&self, factory: Arc<ChannelFactory>) -> Result<(), String> {
        self.factory
            .set(factory)
            .map_err(|_| "会话通道工厂已经注册过了".to_string())
    }

    /// 起一条会话的**唯一入口**。
    ///
    /// - PTY 承载的会话（本地 shell、系统 `ssh` / `telnet` / `nc` / `cu`）：
    ///   与这一层出现之前完全一致，直接 `spawn`；
    /// - 需要应用层注入通道的会话（内置 SSH）：调用 [`SessionPool::set_channel_factory`]
    ///   注册的工厂，拿回 `TermChannel` 后走同一个 `open_with_channel` 监管路径。
    ///
    /// **绝不静默退化成系统 `ssh`**（行为分叉），也绝不假装成功。没装工厂时
    /// 仍报 [`OpenError::BuiltinChannelNeedsInjection`]：脚本 / 桥接靠这个分类
    /// 说清「漏装了一步」，既有失败分类单测因此不动。
    ///
    /// OneKey 在这里先落地（[`resolve_onekey`](Self::resolve_onekey)）：系统
    /// `ssh` 的命令行由 `SpawnPlan` 从这份配置拼出来，**不在这一句之前覆盖，
    /// 那条路径上的方案就永远读不到**——它不经过任何应用层代码。
    /// 灌入 Preferences ▸ Proxy 的全局默认。构造时一次，设置页改完再推一次。
    pub fn set_global_proxy(&self, proxy: Option<GlobalProxy>) {
        let mut guard = lock_or_recover(&self.global_proxy);
        *guard = proxy;
    }

    /// 当前全局代理（`Preferences ▸ Proxy` 推进来的那份）。脚本 `request()`
    /// 在装配时读它，保证界面 / 脚本 / API 的连接路径不会一边走代理一边直连。
    pub fn global_proxy(&self) -> Option<GlobalProxy> {
        lock_or_recover(&self.global_proxy).clone()
    }

    /// 注册 BeforeConnect / BeforeDisconnect 的求值钩子。重复注册以最后一次为准。
    pub fn set_event_sink(&self, sink: Option<Arc<dyn Fn(Lifecycle) + Send + Sync>>) {
        let mut guard = lock_or_recover(&self.event_sink);
        *guard = sink;
    }

    fn fire_event(&self, event: Lifecycle) {
        if let Some(sink) = lock_or_recover(&self.event_sink).as_ref() {
            sink(event);
        }
    }

    /// 会话自己没配代理就套上全局默认，再过 OneKey 覆盖。
    fn resolve_proxy(&self, config: &SessionConfig) -> SessionConfig {
        let mut resolved = config.clone();
        resolved.apply_global_proxy(lock_or_recover(&self.global_proxy).as_ref());
        resolved
    }

    pub fn open(&self, config: &SessionConfig, cols: usize, rows: usize) -> Result<SessionId, OpenError> {
        self.fire_event(Lifecycle::BeforeConnect);
        let config = &self.resolve_onekey(&self.resolve_proxy(config));
        if config.protocol == Protocol::Ssh && config.builtin_ssh {
            let Some(factory) = self.factory.get() else {
                return Err(OpenError::BuiltinChannelNeedsInjection);
            };
            let channel = factory(config, cols, rows).map_err(OpenError::Channel)?;
            return Ok(self.open_with_channel(config, cols, rows, channel));
        }
        let handle = spawn(config.clone(), cols, rows)
            .map_err(|e| OpenError::Spawn(e.to_string()))?;
        Ok(self.insert(config.name.clone(), handle))
    }

    /// 起一个一次性命令会话（`desk local exec` 的落点，也是测试夹具）。
    pub fn open_exec(&self, command: &str, cols: usize, rows: usize) -> Result<SessionId, OpenError> {
        let handle = spawn_exec(command, cols, rows)
            .map_err(|e| OpenError::Spawn(e.to_string()))?;
        Ok(self.insert(command.to_string(), handle))
    }

    /// **协议注入点**：应用层（desk）建好通道递进来。原生 SSH 将来走这里
    /// ——`term-ssh::SshChannel` 实现 `TermChannel`，由应用层建立
    /// （凭据、主机密钥策略都是应用策略），控制面只管监管它。
    /// 与 `term_io::supervisor::spawn_with_channel` 同一接缝。
    ///
    /// 同样先过 [`resolve_onekey`](Self::resolve_onekey)：`open` 那一支已经把
    /// 覆盖后的配置递过来了（再套一次是幂等的），而界面那条**直接注入通道**的
    /// 路径是自己先解析的——它在建通道之前就要用方案里的用户名去认证。
    /// 两条路都从这里收口，谁也不会绕开方案。
    pub fn open_with_channel(
        &self,
        config: &SessionConfig,
        cols: usize,
        rows: usize,
        channel: Box<dyn TermChannel>,
    ) -> SessionId {
        let config = &self.resolve_onekey(&self.resolve_proxy(config));
        let handle = spawn_with_channel(config.clone(), cols, rows, channel);
        self.insert(config.name.clone(), handle)
    }

    fn insert(&self, name: String, handle: SupervisorHandle) -> SessionId {
        // 先取旁路控制端再交出 handle：`session ` 借出去的是 `dyn Session`，
        // 之后没有第二条路能拿回具体句柄。
        let raw = handle.raw_control();
        let tap = handle.raw_control();
        let session: Arc<Mutex<dyn Session>> = Arc::new(Mutex::new(SupervisedSession::new(handle)));
        let id = lock_or_recover(&session).id();
        let mut map = self.entries();
        // ADR-0024：名字是**寻址键**，所以必须池内唯一。冲突时按
        // `base`、`base-2`、`base-3`… 排下去——与「同名文件不覆盖」同一条
        // 思路：不静默顶掉别人的名字，也不报错让调用方自己去想新名字
        // （脚本里 `session_open("cat")` 连开两条是很自然的事）。
        let name = unique_session_name(&map, &name);
        map.insert(
            id,
            Entry {
                name,
                session,
                raw,
                tap,
            },
        );
        id
    }

    fn with<R>(&self, id: SessionId, f: impl FnOnce(&mut dyn Session) -> R) -> Option<R> {
        let map = self.entries();
        let entry = map.get(&id)?;
        let mut guard = lock_or_recover(&entry.session);
        Some(f(&mut *guard))
    }

    /// 往会话写字节。会话不存在返回 `false`（调用方自行决定怎么呈现）。
    pub fn send(&self, id: SessionId, bytes: &[u8]) -> bool {
        self.with(id, |s| s.write(bytes)).is_some()
    }

    /// **原始字节旁路**：把这条会话的输出整块改道到 `sink`（字节级传输协议
    /// X/Y/Z Modem 的入口）。返回 `false` = 会话不在册（不是「登记失败」）。
    ///
    /// 语义全在会话线程里，这里只是透传；三条都不是 bug：
    /// 1. **屏幕冻结是对的**——旁路期间字节不进 VT，快照不更新、`version`
    ///    不涨。传输进度由界面自己画，屏幕本来就不该动。
    /// 2. **结束时恢复**：调 [`detach_raw`](Self::detach_raw) 之后到达的字节
    ///    重新进 VT。
    /// 3. **对话回包不参与**——VT 没吃到字节，自然没有回包，这里也不补写
    ///    任何东西到通道。
    pub fn attach_raw(&self, id: SessionId, sink: Sender<Vec<u8>>) -> bool {
        // 先把控制端克隆出来再放开表锁：`attach` 要等会话线程的 ack，
        // 攥着表锁等会挡住其它控制面调用。
        let raw = {
            let map = self.entries();
            match map.get(&id) {
                Some(e) => e.raw.clone(),
                None => return false,
            }
        };
        raw.attach(sink);
        true
    }

    /// 撤销原始字节旁路：之后的字节重新进 VT（屏幕恢复更新）。返回 `false`
    /// = 会话不在册。
    pub fn detach_raw(&self, id: SessionId) -> bool {
        let raw = {
            let map = self.entries();
            match map.get(&id) {
                Some(e) => e.raw.clone(),
                None => return false,
            }
        };
        raw.detach();
        true
    }

    /// **非破坏性 tee**：把这条会话输出的一份拷贝喂给 `sink`（hex 视图的
    /// 字节来源）。返回 `false` = 会话不在册（不是「登记失败」）。
    ///
    /// 与 [`attach_raw`](Self::attach_raw) 语义**相反**，两句话就能分清：
    /// - raw 是**改道**：VT 不吃，屏幕冻结（字节级协议用）；
    /// - tap 是**复制**：VT 照吃，屏幕正常前进（hex 视图用）。
    ///
    /// 阻塞到会话线程 ack 为止——调用方拿到 `true` 之后才清本地环，
    /// 「挂上之后再清」的顺序才不会丢字节。
    pub fn attach_tap(&self, id: SessionId, sink: Sender<Vec<u8>>) -> bool {
        // 同 attach_raw：先克隆控制端再放开表锁，攥着表锁等 ack 会挡住
        // 其它控制面调用。
        let tap = {
            let map = self.entries();
            match map.get(&id) {
                Some(e) => e.tap.clone(),
                None => return false,
            }
        };
        tap.attach_tap(sink);
        true
    }

    /// 摘掉 tee。VT 从未停过，所以没有生效时刻需要对（幂等）。返回 `false`
    /// = 会话不在册。
    pub fn detach_tap(&self, id: SessionId) -> bool {
        let tap = {
            let map = self.entries();
            match map.get(&id) {
                Some(e) => e.tap.clone(),
                None => return false,
            }
        };
        tap.detach_tap();
        true
    }

    /// 当前屏幕快照；`None` = 会话不存在或已结束到没有事实可取。
    pub fn screen(&self, id: SessionId) -> Option<GridSnapshot> {
        self.with(id, |s| s.screen())?
    }

    pub fn state(&self, id: SessionId) -> Option<SessionState> {
        self.with(id, |s| s.state())
    }

    pub fn facets(&self, id: SessionId) -> Option<Vec<term_core::session_runtime::FacetKind>> {
        self.with(id, |s| s.facets())
    }

    /// 登记一次输出等待（腿 A 脚本的原语；见 `term_core::session_runtime`）。
    pub fn wait_register(
        &self,
        id: SessionId,
        pattern: &str,
    ) -> Result<Box<dyn WaitRegistration>, WaitError> {
        let reg = self
            .with(id, |s| s.wait_register(pattern))
            .ok_or(WaitError::Closed)??;
        Ok(reg)
    }

    /// 登记一个输出读取器（`read` / `read_until` 的捕获源；先登记后消费）。
    pub fn reader_register(&self, id: SessionId) -> Result<Box<dyn OutputReader>, WaitError> {
        let reg = self
            .with(id, |s| s.reader_register())
            .ok_or(WaitError::Closed)??;
        Ok(reg)
    }

    /// **脚本线程接缝**：把会话本体借出去（克隆 `Arc`，不转移所有权）。
    ///
    /// 为什么需要这条缝：`term_script::ScriptEngine::run` 要的是
    /// `Arc<Mutex<dyn Session>>`——脚本原语（`send` / `wait` / `read`）由 Rhai
    /// 的全局函数闭包捕获会话后逐个调用，中间隔着解释器，没法折成
    /// `&self` 的控制面调用。
    ///
    /// 边界（ADR-0019 §B.3）：拿到的仍是**注册表里那一个**会话对象（同一个
    /// `Arc`），不是副本；关闭、列举、状态查询仍然只有控制面能做。
    /// 换句话说这条缝让脚本线程**用**会话，不让它**拥有**会话。
    /// 会话不存在返回 `None`——不悄悄新建一个来顶替。
    pub fn session(&self, id: SessionId) -> Option<Arc<Mutex<dyn Session>>> {
        let map = self.entries();
        Some(Arc::clone(&map.get(&id)?.session))
    }

    /// 控制面清单：`(id, 会话名, 状态)`。桥接的 `session_list` 直接用它。
    pub fn list(&self) -> Vec<(SessionId, String, SessionState)> {
        let map = self.entries();
        let mut rows: Vec<_> = map
            .iter()
            .map(|(id, e)| {
                let st = lock_or_recover(&e.session).state();
                (*id, e.name.clone(), st)
            })
            .collect();
        rows.sort_by_key(|(id, _, _)| *id);
        rows
    }

    /// 按**会话名**查 id（ADR-0024 的寻址入口）。
    ///
    /// 名字池内唯一（[`SessionPool::insert`] 保证），所以这里不需要处理歧义。
    /// 查不到返回 `None`——不模糊匹配、不忽略大小写：寻址打空必须报错，
    /// 「差一个字符却打中了别的会话」是这类 API 最贵的错。
    pub fn resolve(&self, name: &str) -> Option<SessionId> {
        let map = self.entries();
        map.iter()
            .find(|(_, e)| e.name == name)
            .map(|(id, _)| *id)
    }

    /// 会话的**寻址名**（开会话时定下，唯一，之后不随界面改名而变）。
    ///
    /// 为什么要单独一个查询：`open*` 返回的是 id，而唯一化可能把 `cat` 变成
    /// `cat-2`——调用方必须拿真名回去寻址，否则会打中另一条会话。
    pub fn name(&self, id: SessionId) -> Option<String> {
        self.entries().get(&id).map(|e| e.name.clone())
    }

    /// 取登记表锁；中毒时照常取回数据（见 [`lock_or_recover`]）。
    ///
    /// 全表的读 / 写路径统一走这里：此前只有寻址两条
    /// （[`resolve`](Self::resolve) / [`name`](Self::name)）不 panic，其余
    /// 13 处「锁中毒就 expect」会在别的线程崩过之后把 GUI 一起带走。
    fn entries(&self) -> MutexGuard<'_, HashMap<SessionId, Entry>> {
        lock_or_recover(&self.sessions)
    }

    // ── 驱动界面需要的门面（ADR-0019 档 1.1：desk 不再自己持句柄） ─────
    //
    // 这一组是「只有界面要」的方法：脚本与桥接读屏幕事实就够，不需要推事件、
    // 不需要开日志、不需要每帧读缓存快照。它们放在控制面上，是为了让
    // `apps/desktop` 的 tab 只持一个 `SessionId`——句柄只有一个主人。

    /// 事件泵：把本帧到达的事件并进会话，返回**是否有新事实**。
    /// `None` = 会话不在册。
    pub fn poll(&self, id: SessionId) -> Option<bool> {
        self.with(id, |s| s.poll())
    }

    /// 上一次 [`poll`](SessionPool::poll) 之后缓存的快照——**不产生往返**。
    ///
    /// 与 [`screen`](SessionPool::screen) 的区别是代价：那个要去问
    /// 会话线程要一屏（发命令 + 等应答），这个只读已经收下的那一帧。
    /// 界面每帧用它；脚本 / 桥接用 `screen`。
    pub fn snapshot(&self, id: SessionId) -> Option<GridSnapshot> {
        self.with(id, |s| s.snapshot())?
    }

    /// 运行时状态（连接 / 存活 / 退出文本）。`None` = 会话不在册。
    pub fn status(&self, id: SessionId) -> Option<SessionStatus> {
        self.with(id, |s| s.status())
    }

    /// 调整终端尺寸。返回 `false` = 会话不在册（不是「尺寸没变」）。
    pub fn resize(&self, id: SessionId, cols: usize, rows: usize) -> bool {
        self.with(id, |s| s.resize(cols, rows)).is_some()
    }

    /// 带 cell 像素的 resize（`CSI 14t` / `TIOCSWINSZ` 用）。
    ///
    /// 与 [`resize`](Self::resize) 并存而不是替换：脚本与桥接只关心行列，
    /// 它们没有字体度量，逼它们编一个像素值是错的。
    pub fn resize_pixels(
        &self,
        id: SessionId,
        cols: usize,
        rows: usize,
        cell: term_core::pixel::CellPixels,
    ) -> bool {
        self.with(id, |s| s.resize_pixels(cols, rows, cell)).is_some()
    }

    /// 请求任意行区间的只读事实窗口（回看 / 选区 / 查找共用）。
    /// 结果从 [`screen_window`](SessionPool::screen_window) 取。
    pub fn request_range(&self, id: SessionId, range: ViewRange) -> bool {
        self.with(id, |s| s.request_range(range)).is_some()
    }

    /// P：请求一份预览用只读事实窗口（悬停滚动条时的历史快照）。第二通道，
    /// 与 [`request_range`](SessionPool::request_range) 物理隔离（ADR-0026）。
    /// 结果从 [`preview_window`](SessionPool::preview_window) 取。
    pub fn request_preview_range(&self, id: SessionId, range: ViewRange) -> bool {
        self.with(id, |s| s.request_preview_range(range)).is_some()
    }

    /// 上一次范围请求的结果。`None` = 会话不在册，或这条会话不提供回看。
    pub fn screen_window(&self, id: SessionId) -> Option<ScreenImage> {
        self.with(id, |s| s.screen_window())?
    }

    /// P：上一次预览范围请求的结果。`None` = 会话不在册，或这条会话不提供预览。
    pub fn preview_window(&self, id: SessionId) -> Option<ScreenImage> {
        self.with(id, |s| s.preview_window())?
    }

    /// 注入唤醒回调：有输出时叫醒界面。返回 `false` = 会话不在册。
    pub fn set_wakeup(&self, id: SessionId, wake: Arc<dyn Fn() + Send + Sync>) -> bool {
        self.with(id, |s| s.set_wakeup(wake)).is_some()
    }

    /// 清屏。返回 `false` = 会话不在册。
    pub fn clear(&self, id: SessionId) -> bool {
        self.with(id, |s| s.clear()).is_some()
    }

    /// 把宿主当前的调色板交给内核（只影响 `OSC 4/10/11` 的应答）。
    ///
    /// 返回 `false` = 会话不在册。发送失败**不重试**：宿主每帧会再比对一次
    /// 「送过的是不是当前主题」，自然补发，不需要这里记状态。
    pub fn set_palette(&self, id: SessionId, palette: term_core::theme::Palette) -> bool {
        self.with(id, |s| s.set_palette(palette)).is_some()
    }

    /// `Clear Scrollback`：只丢历史，屏幕留着。
    pub fn clear_scrollback(&self, id: SessionId) -> bool {
        self.with(id, |s| s.clear_scrollback()).is_some()
    }

    /// `Clear All`：清屏 + 清历史。
    pub fn clear_all(&self, id: SessionId) -> bool {
        self.with(id, |s| s.clear_all()).is_some()
    }

    /// 会话日志的当前状态。
    pub fn log_status(&self, id: SessionId) -> Option<LogStatus> {
        self.with(id, |s| s.log_status())
    }

    /// 取走本帧的 `OSC 52` 请求。策略与窗口系统都在 UI 层，这里只搬运。
    pub fn take_clipboard_requests(&self, id: SessionId) -> Vec<ClipboardRequest> {
        self.with(id, |s| s.take_clipboard_requests()).unwrap_or_default()
    }

    /// 回送用户批准的剪贴板文本，供 VT 编码成 `OSC 52` 应答写回 PTY。
    pub fn answer_clipboard(&self, id: SessionId, text: String) {
        let _ = self.with(id, |s| s.answer_clipboard(text));
    }

    /// 开始记录到 `dir` 下。文件名 / 行格式 / 覆盖方式 / 大小上限在 `opts` 里
    /// （配置面只有 `term_core::log_opts` 一份）。
    pub fn start_log(
        &self,
        id: SessionId,
        dir: PathBuf,
        session: &str,
        opts: &term_core::log_opts::LogOptions,
    ) -> bool {
        self.with(id, |s| s.start_log(dir, session, opts)).is_some()
    }

    pub fn stop_log(&self, id: SessionId) -> bool {
        self.with(id, |s| s.stop_log()).is_some()
    }

    pub fn pause_log(&self, id: SessionId) -> bool {
        self.with(id, |s| s.pause_log()).is_some()
    }

    pub fn resume_log(&self, id: SessionId) -> bool {
        self.with(id, |s| s.resume_log()).is_some()
    }

    /// 往该会话的当前日志追加一行诊断标记。没在记录时是空操作。
    pub fn log_note(&self, id: SessionId, text: &str) {
        let _ = self.with(id, |s| s.log_note(text));
    }

    /// 关闭并移除一个会话。返回它之前是否存在。
    pub fn close(&self, id: SessionId) -> bool {
        self.fire_event(Lifecycle::BeforeDisconnect);
        let mut map = self.entries();
        match map.remove(&id) {
            Some(entry) => {
                lock_or_recover(&entry.session).close();
                true
            }
            None => false,
        }
    }
}

impl Default for SessionPool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::channel::TermChannel;
    use term_core::coords::ViewRow;

    struct DummyChannel;
    impl TermChannel for DummyChannel {
        fn drain(&mut self) -> Vec<u8> { Vec::new() }
        fn write(&mut self, _: &[u8]) {}
        fn resize(&mut self, _: usize, _: usize) {}
        fn poll(&mut self) -> Option<String> { None }
        fn finished(&self) -> bool { false }
        fn close(&mut self) {}
        fn description(&self) -> &str { "dummy" }
    }

    #[test]
    fn lifecycle_events_fire_before_open_and_close() {
        let pool = SessionPool::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        pool.set_event_sink(Some(Arc::new(move |on| {
            sink_seen.lock().unwrap().push(on);
        })));
        let cfg = SessionConfig::new(Protocol::Ssh);
        let id = pool.open_with_channel(&cfg, 20, 3, Box::new(DummyChannel));
        pool.close(id);
        assert_eq!(*seen.lock().unwrap(), vec![Lifecycle::BeforeDisconnect]);
        // open 的 BeforeConnect 由 open() 入口触发；open_with_channel 是接缝，
        // 不在这里重复触发，否则内置 SSH 会报两次。
        assert!(pool.open(&cfg, 20, 3).is_err(), "没有工厂时必须有明确失败");
        assert_eq!(*seen.lock().unwrap(),
            vec![Lifecycle::BeforeDisconnect, Lifecycle::BeforeConnect]);
    }
    use std::time::Duration;

    #[test]
    fn a_poisoned_table_still_serves_every_path() {
        // 锁中毒不是「表坏了」：只是曾经有线程持锁时 panic 过，数据仍在。
        // 前只有 resolve / name 两条能穿过它，其余 13 处会把 GUI
        // 一起带走。这里把表侧 / 会话侧 / 写路径各走一遍，钉死收口后的行为。
        let pool = Arc::new(SessionPool::new());
        // 仲裁 scope 号必须跨池唯一、同池稳定：地址会在池释放后被复用，
        // 单调号不会（正是旧实现跨测试 owner 串台的成因）。
        let other = SessionPool::new();
        assert_ne!(pool.scope_id(), other.scope_id(), "不同池必须拿到不同 scope");
        assert_eq!(pool.scope_id(), pool.scope_id(), "同一池的 scope 必须稳定");
        let mut cfg = SessionConfig::new(Protocol::Shell);
        cfg.name = "poison-me".to_string();
        let id = pool.open(&cfg, 80, 24).expect("起 shell 会话");

        let p = Arc::clone(&pool);
        let joined = std::thread::spawn(move || {
            let _guard = p.sessions.lock().unwrap();
            panic!("故意毒锁");
        })
        .join();
        assert!(joined.is_err(), "这条线程必须真的 panic 过");
        assert!(pool.sessions.is_poisoned(), "登记表锁确实中毒");

        // 表侧：列举 / 按名寻址 / 按 id 取名字 / 借出会话。
        assert_eq!(pool.list().len(), 1);
        assert_eq!(pool.resolve("poison-me"), Some(id));
        assert_eq!(pool.name(id).as_deref(), Some("poison-me"));
        assert!(pool.session(id).is_some());

        // 会话侧：with  连着两把锁（表 + 会话本体）都要能穿过。
        assert!(pool.state(id).is_some());
        assert!(pool.send(id, b"echo ok\n"));

        // 写路径：中毒的表也照样能摘条目，不是只读降级。
        assert!(pool.close(id));
        assert!(pool.list().is_empty());
    }

    #[test]
    fn an_exec_session_flows_end_to_end() {
        // 第一刀的验收形状：起会话 → wait 命中 → 屏幕上有事实 → 关闭。
        // 命令先睡一小段再输出：wait 是「先登记后消费」，瞬时 printf 会在
        // wait_register 之前就把输出喂完并退出，监管通道断开后 wait 收到
        // Closed（CI 的 Linux 上进程起得快，稳定复现）。留一个登记窗口，
        // 输出后再保持会话存活片刻，让命中与后续状态查询都在册。
        let pool = SessionPool::new();
        let id = pool
            .open_exec("sleep 0.3; printf 'hello ctl-plane\\n'; sleep 1", 80, 24)
            .expect("起 exec 会话");

        let w = pool
            .wait_register(id, "hello ctl-plane")
            .expect("登记等待");
        let m = w.wait(Duration::from_secs(5)).expect("命中");
        assert_eq!(m.text_upto, "hello ctl-plane");

        // 命中后屏幕上也应有同样的文本（快照直通，不依赖 UI 的邮箱）。
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if pool
                .screen(id)
                .is_some_and(|s| s.screen_text().contains("hello ctl-plane"))
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "屏幕上没等到输出");
            std::thread::sleep(Duration::from_millis(10));
        }
        // 一次性命令在 wait 命中时往往已经退出：Alive / Finished 都合法，
        // 唯独不该「查不到状态」——会话必须还在控制面的登记里。
        assert!(pool.state(id).is_some(), "状态查询应有响应");
        assert!(pool.list().iter().any(|(i, _, _)| *i == id), "会话应在册");
        assert!(pool.close(id), "关闭存在的会话应返回 true");
        assert!(!pool.list().iter().any(|(i, _, _)| *i == id), "关闭后应移出");
    }

    #[test]
    fn a_local_shell_session_lists_with_its_config_name() {
        let pool = SessionPool::new();
        let mut cfg = SessionConfig::new(Protocol::Shell);
        cfg.name = "ctl-shell".to_string();
        let id = pool.open(&cfg, 80, 24).expect("起 shell 会话");

        let rows = pool.list();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, id);
        assert_eq!(rows[0].1, "ctl-shell");
        assert_eq!(rows[0].2, SessionState::Alive);
        pool.close(id);
    }

    #[test]
    fn builtin_ssh_is_refused_instead_of_silently_degraded() {
        // 行为分叉是 ADR-0018 修掉的 bug 的根源形态：这里钉住「内置 SSH
        // 不许静默换成系统 ssh」——控制面直接拒绝，等应用层注入通道。
        let pool = SessionPool::new();
        let cfg = SessionConfig::new(Protocol::Ssh); // builtin_ssh = true
        let err = pool.open(&cfg, 80, 24).unwrap_err();
        assert_eq!(err, OpenError::BuiltinChannelNeedsInjection);
        assert!(pool.list().is_empty(), "拒绝后不得留下半个会话");
    }

    #[test]
    fn operations_on_an_unknown_session_are_honest_nones() {
        let pool = SessionPool::new();
        assert!(!pool.send(999, b"x"));
        assert!(pool.screen(999).is_none());
        assert!(pool.state(999).is_none());
        assert!(pool.facets(999).is_none());
        let err = match pool.wait_register(999, "x") {
            Err(e) => e,
            Ok(_) => panic!("未知会话的登记应当失败"),
        };
        assert_eq!(err, WaitError::Closed);
        // 界面门面同一套口径：查不到就是 None / false，不造默认值。
        assert!(pool.poll(999).is_none());
        assert!(pool.snapshot(999).is_none());
        assert!(pool.status(999).is_none());
        assert!(pool.log_status(999).is_none());
        assert!(pool.screen_window(999).is_none());
        assert!(!pool.resize(999, 80, 24));
        assert!(!pool.request_range(999, ViewRange::new(ViewRow::new(0), ViewRow::new(1))));
        assert!(!pool.clear(999));
        assert!(!pool.stop_log(999));
        assert!(!pool.close(999));
        // W3：原始字节旁路对未知会话同样是诚实的 false（不是「登记失败」）。
        let (sink, _rx) = std::sync::mpsc::channel();
        assert!(!pool.attach_raw(999, sink));
        assert!(!pool.detach_raw(999));
        // tee 同一口径：会话不在册就是诚实的 false。
        let (sink, _rx) = std::sync::mpsc::channel();
        assert!(!pool.attach_tap(999, sink));
        assert!(!pool.detach_tap(999));
    }

    #[test]
    fn the_frame_pump_caches_the_snapshot_without_a_round_trip() {
        // 界面每帧走的是 poll → snapshot：poll 说有新事实才取快照，
        // 取的是已经收下的那一帧（不去问会话线程要）。
        // 命令先睡一小段再输出、输出后保持存活片刻：瞬时 printf 会在控制面
        // 第一次 poll 之前就跑完退出，监管通道断开后快照永远到不了屏幕
        // （CI 的 Linux 上进程起得快，稳定复现）。留出登记窗口与存活窗口，
        // 与 an_exec_session_flows_end_to_end 同一条理由。
        let pool = SessionPool::new();
        let id = pool
            .open_exec("sleep 0.3; printf 'alpha\\n'; sleep 1", 80, 24)
            .expect("起会话");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if pool.poll(id).unwrap_or(false)
                && pool
                    .snapshot(id)
                    .is_some_and(|s| s.screen_text().contains("alpha"))
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "屏幕上没等到 alpha");
            std::thread::sleep(Duration::from_millis(10));
        }

        // 泵完之后 snapshot 仍然给得出同一帧：它是缓存读，不是一次性事件。
        assert!(
            pool.snapshot(id).is_some_and(|s| s.screen_text().contains("alpha")),
            "缓存快照不该在 poll 之后失效"
        );
        // 状态也得能报（这条会话是 exec，退出后 connected 仍为真）。
        let status = pool.status(id).expect("状态");
        assert!(status.connected, "起过 PTY 就该是 connected");
        pool.close(id);
    }

    #[test]
    fn the_log_switch_really_opens_a_file_and_reports_it() {
        // 「已接线＝有效果」：开关返回 true 不算，文件得真的在，状态得真的变。
        let pool = SessionPool::new();
        // 用活得住的命令：`printf` 会立刻退出，`LogStart` 就赶不上会话线程了。
        let id = pool.open_exec("cat", 80, 24).expect("起会话");

        let dir = std::env::temp_dir().join(format!("term-session-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opts = term_core::log_opts::LogOptions::default();
        assert!(pool.start_log(id, dir.clone(), "unit", &opts), "开关应当被受理");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            // 关键：日志状态是**事件**报上来的，必须经 `poll` 才会进缓存——
            // 这正好证明「状态由泵推动」而不是每帧去问会话线程。
            pool.poll(id);
            if pool.log_status(id).is_some_and(|s| {
                s.is_recording() && s.path.as_ref().is_some_and(|p| p.exists())
            }) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "日志文件没开出来");
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(pool.stop_log(id));
        pool.close(id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_local_pty_reports_no_capabilities() {
        // 协议无关原则的钉子：能力是会话报告的 facet，控制面不假设。
        let pool = SessionPool::new();
        let id = pool.open_exec("true", 80, 24).expect("起会话");
        assert!(pool.facets(id).unwrap().is_empty());
        pool.close(id);
    }

    #[test]
    fn the_script_seam_hands_out_the_same_session_not_a_copy() {
        // 脚本线程拿到的是登记表里那一个对象：同 id，且经它写进去的字节
        // 从控制面看得见。若这里换成「拷一份配置新建会话」，第二条断言必挂。
        let pool = SessionPool::new();
        let id = pool
            .open_exec("cat", 80, 24)
            .expect("起 cat 会话（回显便于观察写入）");

        let handle = pool.session(id).expect("借出会话");
        assert_eq!(handle.lock().expect("会话锁").id(), id, "必须是同一个会话");

        handle.lock().expect("会话锁").write(b"seam\n");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if pool
                .screen(id)
                .is_some_and(|s| s.screen_text().contains("seam"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "经借出的句柄写入的字节，控制面上应看得见"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        pool.close(id);
        assert!(
            pool.session(id).is_none(),
            "关闭之后这条缝也要跟着关上，不许借出一个孤儿"
        );
    }

    // ── 控制面本体认「需要注入通道」的会话 ──────────────────────

    /// 测试用的假通道：只在第一次 `drain` 给一行字，之后安静。
    /// 它不认识任何协议——控制面就该只见到这种东西。
    struct StubChannel {
        banner: Option<&'static [u8]>,
        closed: bool,
    }

    impl TermChannel for StubChannel {
        fn drain(&mut self) -> Vec<u8> {
            self.banner.take().map(|b| b.to_vec()).unwrap_or_default()
        }
        fn write(&mut self, _bytes: &[u8]) {}
        fn resize(&mut self, _cols: usize, _rows: usize) {}
        fn poll(&mut self) -> Option<String> {
            None
        }
        fn finished(&self) -> bool {
            self.closed
        }
        fn close(&mut self) {
            self.closed = true;
        }
        fn description(&self) -> &str {
            "stub channel"
        }
    }

    fn stub_factory() -> Arc<ChannelFactory> {
        Arc::new(|_cfg, _cols, _rows| {
            Ok(Box::new(StubChannel {
                banner: Some(b"built by factory\r\n"),
                closed: false,
            }) as Box<dyn TermChannel>)
        })
    }

    #[test]
    fn the_pool_opens_a_builtin_session_through_the_registered_factory() {
        //  的正题：客户端不必自己 match 协议、不必自己调
        // `open_with_channel`，`open ` 一个入口就能把内置会话开起来。
        let pool = SessionPool::new();
        pool.set_channel_factory(stub_factory()).expect("首次注册");
        let mut cfg = SessionConfig::new(Protocol::Ssh);
        cfg.name = "factory-ssh".to_string();
        let id = pool.open(&cfg, 80, 24).expect("工厂建出的通道应当被监管起来");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if pool
                .screen(id)
                .is_some_and(|s| s.screen_text().contains("built by factory"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "工厂通道的字节必须真的进 VT"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(pool.list().len(), 1);
        assert_eq!(pool.list()[0].1, "factory-ssh");
        pool.close(id);
    }

    #[test]
    fn registering_a_second_factory_is_refused() {
        // 两个客户端各装一份 = 同名会话两种行为（ADR-0018 的分叉）。
        let pool = SessionPool::new();
        assert!(pool.set_channel_factory(stub_factory()).is_ok());
        assert!(pool.set_channel_factory(stub_factory()).is_err());
    }

    #[test]
    fn factory_failures_keep_their_category_and_leave_no_session() {
        let pool = SessionPool::new();
        pool.set_channel_factory(Arc::new(|cfg, _cols, _rows| {
            Err(ChannelFailure::NeedsVault {
                session: cfg.name.clone(),
            })
        }))
        .expect("注册");
        let mut cfg = SessionConfig::new(Protocol::Ssh);
        cfg.name = "prod".to_string();
        let err = pool.open(&cfg, 80, 24).unwrap_err();
        assert_eq!(
            err,
            OpenError::Channel(ChannelFailure::NeedsVault {
                session: "prod".to_string()
            })
        );
        assert!(err.to_string().contains("prod"), "{err}");
        assert!(pool.list().is_empty(), "失败不许留半个会话");
    }

    #[test]
    fn without_a_factory_the_old_failure_category_is_unchanged() {
        // 脚本与 API 路径靠这一臂报告「漏装了一步」；
        // 既有失败分类单测因此一条都不用改。
        let pool = SessionPool::new();
        let cfg = SessionConfig::new(Protocol::Ssh);
        assert_eq!(
            pool.open(&cfg, 80, 24).unwrap_err(),
            OpenError::BuiltinChannelNeedsInjection
        );
    }

    fn onekey(name: &str, enabled: bool) -> OneKey {
        OneKey {
            name: name.to_string(),
            username: "ops".to_string(),
            identity_files: [
                "/keys/linux".to_string(),
                "/keys/macos".to_string(),
                "/keys/win".to_string(),
            ],
            enabled,
            ..OneKey::default()
        }
    }

    #[test]
    fn a_system_ssh_command_line_carries_the_onekey_login() {
        // 这一条是「下沉到控制面」的判据：系统 `ssh` 的命令行由 `SpawnPlan`
        // 从配置拼出来，应用层根本不碰它。方案要是不在 `open` 之前落地，
        // 这条路径就永远没有 `-l` / `-i`——而这正是用户报的那个缺口。
        let pool = SessionPool::new();
        pool.set_onekeys(vec![onekey("prod", true)]);
        let mut cfg = SessionConfig::new(Protocol::Ssh);
        // `SessionConfig::new(Ssh)` 默认走内置客户端；这里要的是系统 ssh 那条。
        cfg.builtin_ssh = false;
        cfg.onekey = "prod".to_string();
        cfg.system = "macos".to_string();
        cfg.host = "example.com".to_string();
        cfg.username = String::new();

        let resolved = pool.resolve_onekey(&cfg);
        match resolved.spawn_plan().expect("命令行应当能拼出来") {
            term_core::session::SpawnPlan::External(argv) => {
                assert!(
                    argv.windows(2).any(|w| w == ["-l", "ops"]),
                    "方案的用户名要进命令行：{argv:?}"
                );
                assert!(
                    argv.windows(2).any(|w| w == ["-i", "/keys/macos"]),
                    "按 system=macos 取第二列私钥：{argv:?}"
                );
            }
            // `SpawnPlan` 没有 `Debug`（它只服务于 spawn），所以这里不打印它。
            _ => panic!("系统 ssh 应当是一条外部命令"),
        }
        // 原配置一个字都不动：覆盖发生在克隆上，落盘的仍是「选了方案 prod」。
        assert!(cfg.username.is_empty());
    }

    #[test]
    fn a_disabled_or_unset_scheme_leaves_the_command_line_alone() {
        let pool = SessionPool::new();
        pool.set_onekeys(vec![onekey("prod", false)]);
        let mut cfg = SessionConfig::new(Protocol::Ssh);
        cfg.builtin_ssh = false;
        cfg.onekey = "prod".to_string();
        cfg.username = "local".to_string();
        cfg.identity_file = "/local/key".to_string();

        // 停用 = 连接时跳过（保留编辑内容），与没选等价。
        assert!(pool.onekey_for("prod").is_none());
        let resolved = pool.resolve_onekey(&cfg);
        assert_eq!(resolved.username, "local");
        assert_eq!(resolved.identity_file, "/local/key");

        // 表没灌过时同理：不是错误，就是「没有方案」。
        let empty = SessionPool::new();
        let resolved = empty.resolve_onekey(&cfg);
        assert_eq!(resolved.username, "local");
        assert_eq!(resolved.identity_file, "/local/key");
    }
}
