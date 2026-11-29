//! 组装一次脚本运行的宿主接缝（[`term_script::HostEnv`]）。
//!
//! # 为什么要一个装配点
//!
//! 界面里的「运行脚本」与直调者（单测 / 夹具）用的是同一套端口、同一套
//! 授权规则，差别只在「谁来实现人机 / 剪贴板 / 窗口」。装配写两遍的结果
//! 一定是「一侧能 `fs_read`、另一侧报 Denied」这种只在某一侧出现的怪事。
//!
//! # 授权的两个来源，地位不同
//!
//! 1. 脚本头：`// @cap fs=read:/tmp`、`// @cap process`（第一段连续注释）是
//!    **请求**：解析出来只用于向用户展示，**不直接进信封**。
//! 2. 命令行 / 界面手勾：`--allow fs=read:/tmp,process` 是**已授权**，直接进信封。
//!
//! 头部请求只有在用户为本次运行确认过之后才由 [`envelope_with`] 合并进来；
//! 规则 / 登录脚本没有界面可问，头部请求一律不授予。**没有第三个来源是
//! 「配置文件」**——一次授权只对一次运行有效，写进全局配置等于永久放行。
//!
//! 用户在文件框里手选的那一条走的是运行中的追加（`pick_file` 之后由界面把
//! 路径塞回信封），不在这里。
//!
//! # 预算
//!
//! `Interactive`（界面）30 秒 / 100 万操作，`Batch`（命令行）10 分钟 / 5000 万。
//! 界面里跑的东西必须能被打断，而命令行里的批处理脚本常常要等远端登录——
//! 同一个上限会让其中一边不可用。

use std::sync::Arc;

use std::sync::Mutex;

use term_core::script_caps::{parse_allow, parse_header, Capabilities, CapRequest};
use term_script::{
    CancelToken, Clipboard, HostEnv, HumanChannel, NoClipboard, NoUi, ScriptBudget, ScriptContext,
    Sessions, Ui,
};

use crate::script_fs::LocalFiles;
use crate::script_proc::LocalProcess;

/// 入口给的东西：源码、参数、`--allow`、预算、终端尺寸。
pub struct RunSpec {
    /// 脚本源码。**要它**是因为授权头得在源码里读（`// @cap …`）。
    pub source: String,
    pub script_path: Option<String>,
    pub args: Vec<String>,
    /// `--allow` 的原始串（`fs=read:/tmp,process`）；空串 = 没给。
    pub allow: String,
    pub budget: ScriptBudget,
    pub cols: usize,
    pub rows: usize,
    /// 可信运行（ADR-0031）：能力门禁全部放行。默认 `true`，因为脚本执行
    /// 入口要么由用户点运行、要么已通过完整性校验；单测可显式关掉。
    pub trusted: bool,
}

impl RunSpec {
    /// 只给源码的最小形态（单测与嵌入式调用用）。
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            script_path: None,
            args: Vec::new(),
            allow: String::new(),
            budget: ScriptBudget::of(term_script::BudgetKind::Interactive),
            cols: 80,
            rows: 24,
            trusted: true,
        }
    }

    pub fn with_trusted(mut self, trusted: bool) -> Self {
        self.trusted = trusted;
        self
    }

    pub fn with_allow(mut self, allow: impl Into<String>) -> Self {
        self.allow = allow.into();
        self
    }

    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    pub fn with_path(mut self, path: Option<String>) -> Self {
        self.script_path = path;
        self
    }

    pub fn with_budget(mut self, budget: ScriptBudget) -> Self {
        self.budget = budget;
        self
    }

    pub fn with_size(mut self, cols: usize, rows: usize) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }

    /// 手勾 / `--allow` 给出的**已授权**能力（不含脚本头）。
    ///
    /// 解析失败是**硬错误**：一条写错的 `--allow` 被静默忽略，作者会以为是
    /// 脚本不听话，真正的原因（语法）就此埋掉。
    pub fn granted(&self) -> Result<Capabilities, String> {
        let mut caps = Capabilities::NONE;
        for request in parse_allow(&self.allow).map_err(|e| e.0)? {
            caps.grant(&canonicalized(request));
        }
        Ok(caps)
    }

    /// 脚本头解析出的**请求**（尚未授予）。头部语法错误同样是硬错误。
    pub fn header_requests(&self) -> Result<Vec<CapRequest>, String> {
        parse_header(&self.source)
            .map(|requests| requests.into_iter().map(canonicalized).collect())
            .map_err(|e| e.0)
    }

    /// 头部的请求里，手勾 / `--allow` 还没覆盖、需要用户点头的那部分。
    ///
    /// 空表 = 这是一份「脚本没要额外能力」的运行，不该弹确认框（保留既有交互：
    /// 只有头部请求了手勾之外的能力才多一步）。
    pub fn pending_requests(&self) -> Result<Vec<CapRequest>, String> {
        // ADR-0031：可信运行（完整性校验 / 手动授权已通过）不需要逐项点头，
        // 头部声明降级为文档提示，不产生待确认请求。
        if self.trusted {
            return Ok(Vec::new());
        }
        let granted = self.granted()?;
        Ok(self
            .header_requests()?
            .into_iter()
            .filter(|request| !granted.covers(request))
            .collect())
    }
}

/// 授权根目录先规范化再记录：脚本侧的路径会经 `normalize_for` 解开软链，
/// 若这里把 `/var/folders/...` 原样留着，就会和请求侧的 `/private/var/...` 比不上。
/// 尚不存在的写目标保持原样（写新目录时由 `normalize_missing_write_target` 处理）。
fn canonicalized(request: CapRequest) -> CapRequest {
    let resolve = |path: std::path::PathBuf| {
        let raw = path.to_string_lossy().to_string();
        // 目标目录可能尚不存在：从最长已存在的祖先规范起再拼回来，
        // 否则 /var/folders/... 这类软链路径会和请求侧的 /private/var/... 对不上。
        term_script::normalize_for(&raw, true).unwrap_or(path)
    };
    match request {
        CapRequest::FsRead(path) => CapRequest::FsRead(resolve(path)),
        CapRequest::FsWrite(path) => CapRequest::FsWrite(resolve(path)),
        other => other,
    }
}

/// 界面的那套端口。命令行路径传 `None` 就退化成「显式不支持」。
///
/// **不含文件与进程**：那两个永远经授权信封走 [`LocalFiles`] / [`LocalProcess`]，
/// 由 [`build`] 自己装——让调用方各自装一份的结果是「某一侧忘了过授权」。
#[derive(Default)]
pub struct WindowPorts {
    pub clipboard: Option<Arc<dyn Clipboard>>,
    pub ui: Option<Arc<dyn Ui>>,
    /// 应用控制面（ADR-0027）。`None` = 没有窗口端口 → 落到 `NoApp`。
    pub app: Option<Arc<dyn term_script::AppControl>>,
}

/// 授权信封的共享句柄。
///
/// 为什么是共享的：用户在文件框里手选一个路径之后要**当场**把它加进信封
/// （ADR-0027），而读信封的两处（工作区 / 文件端口）各有各的时机。
/// 值拷贝会让「刚授的权」在下一句里还看不见。
pub type Envelope = Arc<Mutex<Capabilities>>;

/// 装一份**只含手勾 / `--allow`** 的信封：脚本头的请求还没被确认，不进信封。
pub fn envelope(spec: &RunSpec) -> Result<Envelope, String> {
    envelope_with(spec, &[])
}

/// 装本次运行的信封：手勾授权 ∪ 用户已确认的头部请求。
///
/// `approved` 只会命中**确实写在头部**的请求（伪造的项被过滤掉），所以调用方
/// 即使传了一整份请求表，也无法越过「脚本自己声明了什么」这条线。每次调用
/// 都从零构造，确认不会泄漏到下一次运行。
pub fn envelope_with(spec: &RunSpec, approved: &[CapRequest]) -> Result<Envelope, String> {
    let requests = spec.header_requests()?;
    let mut caps = Capabilities::NONE;
    for request in requests.iter().filter(|request| approved.contains(request)) {
        caps.grant(request);
    }
    caps.merge(&spec.granted()?);
    caps.trusted = spec.trusted;
    Ok(Arc::new(Mutex::new(caps)))
}

/// 装配好的一次运行。
pub struct BuiltEnv {
    pub env: HostEnv,
    /// 共享信封（`pick_file` 成功之后往里加根）。
    pub caps: Envelope,
}

/// 当前信封的快照。
///
/// 每次调用现读：脚本运行中授权会变宽（用户手选了文件），拿旧快照就等于
/// 把那次授权吞掉。
pub fn snapshot(caps: &Envelope) -> Capabilities {
    match caps.lock() {
        Ok(guard) => guard.clone(),
        // 中毒只说明别的线程持锁时崩过；信封里的内容还能用。
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// 往信封里加一项授权（`pick_file` 成功之后调）。
pub fn grant(caps: &Envelope, request: &CapRequest) {
    match caps.lock() {
        Ok(mut guard) => guard.grant(request),
        Err(poisoned) => poisoned.into_inner().grant(request),
    }
}

/// 装配一次运行的 [`HostEnv`]。
///
/// 没给的端口一律落到 `term_script` 的「显式不支持」实现上——**绝不静默成功**：
/// 脚本调 `fs_write` 时要么真的写、要么拿到一句说得清原因的 Denied/Unsupported。
pub fn build(
    spec: &RunSpec,
    sessions: Arc<dyn Sessions>,
    human: Arc<dyn HumanChannel>,
    ports: WindowPorts,
    cancel: CancelToken,
    caps: Envelope,
    global_proxy: Option<term_core::session::GlobalProxy>,
) -> BuiltEnv {
    let context = Arc::new(ScriptContext::new(
        spec.script_path.clone(),
        spec.args.clone(),
    ));
    let live_caps = Arc::clone(&caps);
    let mut env = HostEnv::new(sessions)
        .with_human(human)
        .with_caps(snapshot(&caps))
        // 工作区与 app_* 动词也要现读共享信封：pick_file 运行时增权后，
        // 不能出现「fs 端口放行、工作区仍拿 build 时的旧快照」。
        .with_caps_live(move || snapshot(&live_caps))
        .with_cancel(cancel)
        .with_context(context)
        .with_size(spec.cols, spec.rows);
    env = env.with_clipboard(ports.clipboard.unwrap_or_else(|| Arc::new(NoClipboard)));
    env = env.with_ui(ports.ui.unwrap_or_else(|| Arc::new(NoUi)));
    env = env.with_app(
        ports
            .app
            .unwrap_or_else(|| Arc::new(term_script::NoApp) as Arc<dyn term_script::AppControl>),
    );

    let files_env = Arc::clone(&caps);
    env = env.with_files(Arc::new(LocalFiles::new(move || snapshot(&files_env))));
    let process_env = Arc::clone(&caps);
    env = env.with_process(Arc::new(LocalProcess::new(move || snapshot(&process_env))));
    env = env.with_net(Arc::new(crate::script_net::LocalNet::new(global_proxy)));
    BuiltEnv { env, caps }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> std::path::PathBuf {
        std::fs::canonicalize("/tmp").unwrap_or_else(|_| std::path::PathBuf::from("/tmp"))
    }

    #[test]
    fn the_header_only_asks_it_does_not_grant() {
        let spec = RunSpec::new("// @cap fs=read:/tmp\n// @cap process\nprint(1);\n")
            .with_trusted(false);
        let requests = spec.header_requests().expect("头部合法");
        assert_eq!(requests.len(), 2);
        // 未确认：信封里什么都没有。
        let caps = snapshot(&envelope(&spec).expect("合法"));
        assert_eq!(caps, Capabilities::NONE);
        assert_eq!(spec.pending_requests().expect("合法"), requests);
    }

    #[test]
    fn confirmation_grants_only_the_approved_requests_for_this_run() {
        let spec = RunSpec::new("// @cap fs=read:/tmp\n// @cap process\n// @cap ui\n")
            .with_trusted(false);
        let requests = spec.header_requests().expect("头部合法");
        let approved = vec![requests[1].clone()];
        let caps = snapshot(&envelope_with(&spec, &approved).expect("合法"));
        assert!(caps.process);
        assert!(!caps.ui, "没点头的那一项不放行");
        assert_eq!(caps.fs.roots(), Vec::<std::path::PathBuf>::new());
        // 下一次运行不继承上一次的确认。
        let next = snapshot(&envelope(&spec).expect("合法"));
        assert_eq!(next, Capabilities::NONE, "确认只绑定本次运行");
    }

    #[test]
    fn a_request_already_covered_by_a_hand_check_does_not_need_confirmation() {
        let spec = RunSpec::new("// @cap process\n// @cap fs=read:/tmp\n")
            .with_allow("process")
            .with_trusted(false);
        assert_eq!(
            spec.pending_requests().expect("合法"),
            vec![CapRequest::FsRead(tmp())],
            "手勾覆盖的 process 不再弹确认"
        );
        let caps = snapshot(&envelope(&spec).expect("合法"));
        assert!(caps.process, "手勾能力仍然生效");
        assert!(!caps.fs.writable());
    }

    #[test]
    fn a_forged_approval_cannot_grant_an_undeclared_capability() {
        let spec = RunSpec::new("// @cap process\n1;\n").with_trusted(false);
        let caps = snapshot(
            &envelope_with(&spec, &[CapRequest::FsWrite(std::path::PathBuf::from("/"))])
                .expect("合法"),
        );
        assert!(caps.fs.roots().is_empty(), "头部没声明 fs，不能靠 approved 注入");
        assert!(!caps.process, "也没点头 process");
    }

    /// 一条写错的 `@cap` 是硬错误——静默忽略会让后面的 Denied 变成假线索。
    #[test]
    fn a_malformed_header_is_an_error_not_a_silent_skip() {
        let spec = RunSpec::new("// @cap fs=bogus:/tmp\n1;\n");
        let error = spec.header_requests().expect_err("该报错");
        assert!(error.contains("bogus") && error.contains("第 1 行"), "{error}");
    }

    #[test]
    fn without_any_declaration_everything_is_denied() {
        let spec = RunSpec::new("1;\n").with_trusted(false);
        assert!(spec.header_requests().expect("合法").is_empty());
        assert!(spec.pending_requests().expect("合法").is_empty());
        assert_eq!(snapshot(&envelope(&spec).expect("合法")), Capabilities::NONE);
    }

    /// 装配出来的环境：没给的端口是显式的「不支持」，不是静默成功。
    #[test]
    fn unconnected_ports_refuse_explicitly() {
        let sessions: Arc<dyn Sessions> = Arc::new(crate::script_host::PooledSessions::new(
            Arc::new(term_session::SessionPool::new()),
        ));
        let spec = RunSpec::new("1;\n").with_trusted(false);
        let caps = envelope(&spec).expect("授权头合法");
        let env = build(
            &spec,
            sessions,
            Arc::new(term_script::HeadlessHuman),
            WindowPorts::default(),
            CancelToken::new(),
            caps,
            None,
        )
        .env;
        assert!(env.files.read("/etc/passwd").is_err(), "文件端口必须拒");
        assert!(env.process.run(&term_script::ProcRun {
            program: "/bin/echo".to_string(),
            args: Vec::new(),
            cwd: None,
            timeout: None,
            stdin: None,
        }).is_err());
        assert!(env.clipboard.get().is_err());
        assert!(env.ui.selection(1).is_err());
    }
}
