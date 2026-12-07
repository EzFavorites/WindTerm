//! Filer 的写操作：新建目录 / 改名 / 删除 / 改权限。
//!
//! 为什么单独一个文件：`filer.rs` 是「数据与数据源」，`filer_view.rs` 是绘制，
//! 这个文件是**对远端改东西**——三件事的失败方式完全不同（路径不合法会在本地
//! 被拦下、权限不对由服务端拒绝、删非空目录由服务端拒绝），混进前两个文件里
//! 会让「哪些错误是本地判的、哪些是服务端说的」变得看不出来。
//!
//! # 一条纪律：界面不替服务端编理由
//!
//! 本地只拦**看得出来**的错（空名字、带 `/` 的段、非八进制权限）。其余一律
//! 交给 `term-sftp`，失败时把服务端原话（`Permission denied` 之类）原样显示。
//! 转述成「操作失败」等于把用户唯一能拿到的线索擦掉。
//!
//! # 入口是右键菜单，不是工具栏按钮
//!
//! 面板的路径栏已经有四颗按钮，再加一排会让整窗基线漂移；而这些动作本来就
//! 是「对着某一行做」的，右键那一行才是自然的入口。代价是**不可见**——
//! 所以 `docs/` 与菜单里都要写清楚；这里选择的是「不为了可见性去改九张基线」。

use super::*;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::window::{DialogId, DialogWindow};
use term_core::keys::paste_bytes_for;

/// 删整棵树的扫描文案：清单里目录数少算了一个根，`+1` 的换算单独放这里。
#[path = "filer_ops_tree_status.rs"]
mod tree_status;

/// 一次等着用户确认的写操作。
///
/// 全部用**绝对路径**存下来（而不是存行号 / 名字再回头查）：等用户点确认时
/// 列表可能已经刷新，按名字再查一次会指到别的东西上。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) enum FilerOp {
    /// 在当前目录下建一个目录。
    NewFolder { dir: String, name: String },
    /// 把 `from` 改名成同目录下的 `name`。
    Rename { from: String, name: String },
    /// 改权限位（八进制文本，如 `755`）。
    Chmod { path: String, mode: String },
    /// 删除一个文件或**空**目录。非空目录由服务端拒绝（我们不替它递归）。
    Delete { path: String, is_dir: bool },
    /// 删除**整棵树**：先扫描清单，用户显式确认后才逐条发 `RemoveFile` /
    /// `RemoveDir`。与 [`FilerOp::Delete`] 分开，是为了让破坏性更大的那一步
    /// 有自己的确认文案，且**不经过**「删空目录」那条轻量路径。
    DeleteTree { path: String },
}

/// 删整棵树前的扫描结果。跟着面板走，换会话 / 关面板时随 `Filer` 一起消失。
///
/// `entries: None` = 清单还没到（或扫描失败）；未到齐时确认按钮**必须不可点**，
/// 否则「先删文件后删目录」就没有依据，只剩一条删根目录的失败请求。
#[derive(Default)]
pub(in crate::ui) struct TreeDeleteScan {
    pub(in crate::ui) root: String,
    pub(in crate::ui) entries: Option<Vec<term_sftp::ScannedEntry>>,
    pub(in crate::ui) error: Option<String>,
}

impl TreeDeleteScan {
    fn begin(root: String) -> Self {
        Self {
            root,
            entries: None,
            error: None,
        }
    }
}

/// F7「把当前目录路径写进终端」的本地判据。纯值，便于单测。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum PathToTerminalBlock {
    /// 当前标签没有活着的会话——没地方写。
    NoSession,
    /// 只读查看（`Window ▸ Local Mode`）：键盘与工具面板都不许写 PTY。
    ReadOnly,
    /// 面板还不知道当前目录是什么。
    EmptyPath,
}

/// 能不能把路径送给当前终端。灰显理由随之一起给出来，不画假按钮。
pub(in crate::ui) fn path_to_terminal_blocker(
    path: &str,
    has_session: bool,
    read_only: bool,
) -> Option<PathToTerminalBlock> {
    if !has_session {
        Some(PathToTerminalBlock::NoSession)
    } else if read_only {
        Some(PathToTerminalBlock::ReadOnly)
    } else if path.trim().is_empty() {
        Some(PathToTerminalBlock::EmptyPath)
    } else {
        None
    }
}

/// 真正送到 PTY 的文本：整条路径、**不回车**。
///
/// 上游 WindTerm 的 F7 只是把路径摆到命令行上让用户接着敲命令；替他按 Enter 会把
/// 路径当成命令执行。这是**插入文本**，编码仍走 `paste_bytes_for`（与剪贴板粘贴
/// 同一份），不另造一条写 PTY 的漏斗；发命令的 Sender / 地址栏 / 脚本走原始字节。
pub(in crate::ui) fn path_to_terminal_text(path: &str) -> String {
    path.trim().to_string()
}

impl Filer {
    pub(in crate::ui) fn note_tree_delete_scan(
        &mut self,
        path: &str,
        entries: Vec<term_sftp::ScannedEntry>,
    ) {
        if let Some(scan) = self.tree_delete.as_mut() {
            if path == scan.root {
                scan.entries = Some(entries);
                scan.error = None;
            }
        }
    }

    pub(in crate::ui) fn fail_tree_delete_scan(&mut self, path: &str, message: &str) {
        if let Some(scan) = self.tree_delete.as_mut() {
            if path == scan.root {
                scan.error = Some(message.to_string());
            }
        }
    }
}

impl FilerOp {
    /// 窗口标题：用户得一眼看出自己正在改什么。
    pub(in crate::ui) fn heading(&self) -> &'static str {
        match self {
            FilerOp::NewFolder { .. } => "New folder",
            FilerOp::Rename { .. } => "Rename",
            FilerOp::Chmod { .. } => "Permissions",
            FilerOp::Delete { .. } => "Delete",
            FilerOp::DeleteTree { .. } => "Delete tree",
        }
    }

    /// 说明那一行：把**完整目标路径**摆出来（同名文件在不同目录里很常见）。
    pub(in crate::ui) fn body(&self) -> String {
        match self {
            FilerOp::NewFolder { dir, .. } => format!("Create a folder in {dir}"),
            FilerOp::Rename { from, .. } => format!("Rename {from}"),
            FilerOp::Chmod { path, .. } => format!("Change the mode of {path}"),
            FilerOp::Delete { path, is_dir } => {
                if *is_dir {
                    format!("Delete the empty folder {path}")
                } else {
                    format!("Delete the file {path}")
                }
            }
            FilerOp::DeleteTree { path } => {
                format!("Delete the whole tree at {path} and everything inside it")
            }
        }
    }

    /// 要不要输入框（删除只要确认，没有可填的东西）。
    pub(in crate::ui) fn wants_input(&self) -> bool {
        !matches!(self, FilerOp::Delete { .. } | FilerOp::DeleteTree { .. })
    }

    /// 确认按钮上写什么。删除必须写动词本身——「OK」在破坏性操作上太轻。
    pub(in crate::ui) fn confirm_label(&self) -> &'static str {
        match self {
            FilerOp::NewFolder { .. } => "Create",
            FilerOp::Rename { .. } => "Rename",
            FilerOp::Chmod { .. } => "Apply",
            FilerOp::Delete { .. } => "Delete",
            FilerOp::DeleteTree { .. } => "Delete tree",
        }
    }

    /// 输入框里预先填什么。
    pub(in crate::ui) fn seed(&self) -> String {
        match self {
            FilerOp::NewFolder { name, .. } | FilerOp::Rename { name, .. } => name.clone(),
            FilerOp::Chmod { mode, .. } => mode.clone(),
            FilerOp::Delete { .. } | FilerOp::DeleteTree { .. } => String::new(),
        }
    }
}

/// 名字的本地校验：只拦「一定错」的，不猜服务端的规则。
///
/// 返回的错误是给人看的一句话，不是错误码——这一层没有别的消费者。
pub(in crate::ui) fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("名字不能为空".to_string());
    }
    if name == "." || name == ".." {
        return Err("`.` 与 `..` 不是名字".to_string());
    }
    if name.contains('/') {
        return Err("名字里不能有 `/`（要换目录请用路径栏）".to_string());
    }
    if name.contains('\0') {
        return Err("名字里不能有 NUL".to_string());
    }
    Ok(())
}

/// 八进制权限文本 → 数值。接受 `755` 与 `0755`，拒绝一切别的。
///
/// 上限 `0o7777`：再大的位对 chmod 没有意义，而 `u32::from_str_radix` 会
/// 老老实实收下 `77777777`——写进协议只会被服务端拒，不如在本地就说清。
pub(in crate::ui) fn parse_mode(text: &str) -> Result<u32, String> {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix("0o").unwrap_or(trimmed);
    if digits.is_empty() || digits.len() > 4 || !digits.chars().all(|c| ('0'..='7').contains(&c)) {
        return Err(format!("`{trimmed}` 不是八进制权限位（例：755 / 0644）"));
    }
    let mode = u32::from_str_radix(digits, 8).map_err(|e| e.to_string())?;
    if mode > 0o7777 {
        return Err(format!("`{trimmed}` 超过 0o7777"));
    }
    Ok(mode)
}

/// 目录 + 名字 → 路径。根目录下不会拼出 `//name`。
pub(in crate::ui) fn join_path(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// 把用户填的值校验一遍，再变成「可以发给 `term-sftp` 的那一次调用」。
///
/// 抽成纯函数是为了**能测**：真正的发送要一条 SFTP 连接，而这里要守的是
/// 「坏输入在本地就被拦下，不打一个来回」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) enum OpRequest {
    Mkdir { path: String },
    Rename { from: String, to: String },
    Chmod { path: String, mode: u32 },
    RemoveFile { path: String },
    RemoveDir { path: String },
}

/// 校验用户输入并给出请求；`Err` 是要显示在窗口里的那句话。
pub(in crate::ui) fn plan(op: &FilerOp, input: &str) -> Result<OpRequest, String> {
    match op {
        FilerOp::NewFolder { dir, .. } => {
            let name = input.trim();
            validate_name(name)?;
            Ok(OpRequest::Mkdir {
                path: join_path(dir, name),
            })
        }
        FilerOp::Rename { from, .. } => {
            let name = input.trim();
            validate_name(name)?;
            let parent = term_sftp::parent(from).unwrap_or_else(|| "/".to_string());
            Ok(OpRequest::Rename {
                from: from.clone(),
                to: join_path(&parent, name),
            })
        }
        FilerOp::Chmod { path, .. } => Ok(OpRequest::Chmod {
            path: path.clone(),
            mode: parse_mode(input)?,
        }),
        FilerOp::Delete { path, is_dir } => Ok(if *is_dir {
            OpRequest::RemoveDir { path: path.clone() }
        } else {
            OpRequest::RemoveFile { path: path.clone() }
        }),
        // 整棵树不走「填个名字就发一条」的快路径：它要等的清单不在这里。
        FilerOp::DeleteTree { .. } => {
            Err("删除整棵树要先等扫描完成，再在确认窗里点「Delete tree」".to_string())
        }
    }
}

/// 把扫描到的整棵树变成一串**已经排好序**的既有请求。
///
/// 纯函数：不碰 `SftpHandle`、不看弹层状态，所以「先文件后后序目录」能被单测
/// 钉死。调用方只有在用户点了确认之后才允许拿它去发请求——这里故意不返回
/// 「直接执行」的闭包，避免谁在右键回调里顺手绕过确认。
pub(in crate::ui) fn plan_tree_delete(
    root: &str,
    entries: &[term_sftp::ScannedEntry],
) -> Result<Vec<OpRequest>, term_sftp::delete::PlanError> {
    Ok(term_sftp::delete::plan_tree_delete(root, entries)?
        .into_iter()
        .map(|step| match step {
            term_sftp::DeleteStep::File(path) => OpRequest::RemoveFile { path },
            term_sftp::DeleteStep::Dir(path) => OpRequest::RemoveDir { path },
        })
        .collect())
}

/// 这次操作改的是哪个目录下的东西——做完要刷新它。
pub(in crate::ui) fn refresh_dir(op: &FilerOp) -> String {
    match op {
        FilerOp::NewFolder { dir, .. } => dir.clone(),
        FilerOp::Rename { from, .. } => term_sftp::parent(from).unwrap_or_else(|| "/".to_string()),
        FilerOp::Chmod { path, .. } => term_sftp::parent(path).unwrap_or_else(|| "/".to_string()),
        FilerOp::Delete { path, .. } | FilerOp::DeleteTree { path } => {
            term_sftp::parent(path).unwrap_or_else(|| "/".to_string())
        }
    }
}

/// 弹层里能点的东西。先收集、后执行——绘制期间已经借了 `self.filer`。
enum PromptAction {
    None,
    Cancel,
    Confirm,
}

impl TerminalWindow {
    /// 右键菜单点了某一项：把弹层立起来。
    ///
    /// 删整棵树在这里**只发扫描请求**，一条删除都不发；清单回来后还要用户点
    /// 确认才会落地。扫描与确认分离是为了让「你到底要删多少东西」可见。
    pub(in crate::ui) fn begin_filer_op(&mut self, op: FilerOp) {
        self.filer.op_input = op.seed();
        self.filer.op_error = None;
        if let FilerOp::DeleteTree { path } = &op {
            match self.filer.handle.as_ref() {
                Some(handle) => {
                    handle.scan_tree(path);
                    self.filer.tree_delete = Some(TreeDeleteScan::begin(path.clone()));
                }
                None => self.filer.op_error = Some("文件面板还没连上，删不了整棵树".to_string()),
            }
        }
        self.filer.op = Some(op);
        self.ctx.request_repaint();
    }

    /// 画写操作的小弹层；用户确认就在这里真的发出去。
    pub(in crate::ui) fn draw_filer_prompt(&mut self, ctx: &egui::Context) {
        let Some(op) = self.filer.op.clone() else {
            return;
        };
        let mut action = PromptAction::None;
        // 输入框与错误提示都要可变借用，先摘出来，画完再放回去
        // （与 `draw_ssh_dialogs` 里「收集-后执行」同一个套路）。
        let mut input = std::mem::take(&mut self.filer.op_input);
        let error = self.filer.op_error.clone();
        // 标题只写动作名：正文已经把「改哪个路径」说清楚了，标题再抄一遍
        // 只会得到「New folder — Create a folder in /srv/www」这种重复。
        let title = op.heading().to_string();
        // 删整棵树要先看清规模：扫描没回来时确认按钮不可点，失败时把服务端
        // 原话留在窗里。判据只认当前 op 的那棵树，旧清单不能拿来删新目标。
        let (tree_status, tree_ready) = match (&op, self.filer.tree_delete.as_ref()) {
            (FilerOp::DeleteTree { path }, Some(scan)) if scan.root == *path => match &scan.error {
                Some(e) => (format!("扫描失败：{e}"), false),
                None => match &scan.entries {
                    Some(entries) => (tree_status::tree_scan_status(entries), true),
                    None => ("正在扫描整棵树…".to_string(), false),
                },
            },
            (FilerOp::DeleteTree { .. }, _) => ("正在扫描整棵树…".to_string(), false),
            _ => (String::new(), true),
        };

        DialogWindow::new(DialogId::FilerPrompt, &title).show(
            ctx,
            |ui| {
                ui.label(op.body());
                if matches!(op, FilerOp::DeleteTree { .. }) {
                    ui.label(&tree_status);
                }
                ui.add_space(6.0);
                let mut entered = false;
                if op.wants_input() {
                    let resp = ui.add(
                        TextEdit::singleline(&mut input)
                            .id(egui::Id::new("filer_op_input"))
                            .hint_text(match op {
                                FilerOp::Chmod { .. } => "755",
                                _ => "name",
                            }),
                    );
                    entered = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                }
                if let Some(e) = &error {
                    ui.add_space(4.0);
                    ui.colored_label(egui::Color32::from_rgb(0xE0, 0x6C, 0x6C), e);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        action = PromptAction::Cancel;
                    }
                    let confirm = ui.add_enabled(tree_ready, egui::Button::new(op.confirm_label()));
                    if confirm.clicked() || (entered && op.wants_input()) {
                        action = PromptAction::Confirm;
                    }
                });
            },
        );

        self.filer.op_input = input;
        match action {
            PromptAction::None => {}
            PromptAction::Cancel => {
                self.filer.op = None;
                self.filer.tree_delete = None;
                self.filer.op_input.clear();
                self.filer.op_error = None;
            }
            PromptAction::Confirm => {
                if let FilerOp::DeleteTree { path } = &op {
                    // 唯一的落地入口就是这一次点击：扫描、右键、绘制都不发删除。
                    let Some(mut scan) = self.filer.tree_delete.take() else {
                        self.filer.op_error = Some("树清单还没到，什么也没有删除".to_string());
                        return;
                    };
                    let Some(entries) = scan.entries.take() else {
                        self.filer.tree_delete = Some(scan);
                        self.filer.op_error = Some("树清单还没到，什么也没有删除".to_string());
                        return;
                    };
                    if scan.root != *path {
                        scan.entries = Some(entries);
                        self.filer.tree_delete = Some(scan);
                        self.filer.op_error = Some("树清单已经过期，什么也没有删除".to_string());
                        return;
                    }
                    match plan_tree_delete(path, &entries) {
                        Ok(reqs) => {
                            self.apply_filer_requests(reqs, refresh_dir(&op));
                            self.filer.op = None;
                            self.filer.op_input.clear();
                            self.filer.op_error = None;
                        }
                        Err(e) => {
                            scan.entries = Some(entries);
                            self.filer.tree_delete = Some(scan);
                            self.filer.op_error = Some(e.to_string());
                        }
                    }
                } else {
                    match plan(&op, &self.filer.op_input) {
                        Ok(req) => {
                            self.apply_filer_requests(vec![req], refresh_dir(&op));
                            self.filer.op = None;
                            self.filer.op_input.clear();
                            self.filer.op_error = None;
                        }
                        // 本地就说清楚的错，留在弹层上让人改，不打一个来回。
                        Err(message) => self.filer.op_error = Some(message),
                    }
                }
            }
        }
    }

    /// 把一次请求发给 `term-sftp`，随后重新列目录。
    ///
    /// 两条消息走**同一条队列**，所以 `list` 一定在写之后执行——不需要等
    /// `Done` 事件回来再发（那样还得记住「刚才那个 Done 是哪个操作的」）。
    fn apply_filer_requests(&mut self, reqs: Vec<OpRequest>, dir: String) {
        let Some(handle) = self.filer.handle.as_ref() else {
            self.filer.error = Some("文件面板还没连上，改动没有发出去".to_string());
            return;
        };
        // 全部走同一条会话的同一条请求通道，顺序即发出顺序；后台串行消费，
        // 所以「先文件后目录」不会在通道里被重排（见 `background.rs` 模块头）。
        for req in reqs {
            match req {
                OpRequest::Mkdir { path } => handle.mkdir(path),
                OpRequest::Rename { from, to } => handle.rename(from, to),
                OpRequest::Chmod { path, mode } => handle.chmod(path, mode),
                OpRequest::RemoveFile { path } => handle.remove_file(path),
                OpRequest::RemoveDir { path } => handle.remove_dir(path),
            }
        }
        handle.list(dir);
        self.filer.loading = true;
    }
}

/// 底栏三颗按钮的点击结果。先收集、后落地：绘制期间 `self.filer` 还借着。
#[derive(Default)]
pub(in crate::ui) struct FilerFooterClicks {
    pub copy_path: bool,
    pub sync_now: bool,
    pub cycle_sort: bool,
}

/// 底栏三颗按钮的可用态输入：**当前标签 + 面板实际数据源**，不是「只认 SFTP」。
/// 本地 shell 的 PTY 一样可写，所以 F7 照样亮；F8 要本地根与 SFTP 远端根同时在。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct FilerFooterTargets {
    pub terminal_writable: bool,
    pub path_nonempty: bool,
    pub local_root: bool,
    pub remote_root: bool,
    pub sync_idle: bool,
}

impl FilerFooterTargets {
    pub fn copy_enabled(&self) -> bool {
        self.terminal_writable && self.path_nonempty
    }
    pub fn sync_enabled(&self) -> bool {
        self.local_root && self.remote_root && self.sync_idle
    }
}

/// 原版语义：状态行只有 `N items  <size>`，排序文案不在这里（它属于路径栏的三点）。
/// 原图的字节数写 `491 Bytes`（不是 `491 B`），KB 以上沿用既有人类可读口径。
pub(in crate::ui) fn filer_footer_status(count: usize, total: u64, items_word: &str) -> String {
    let size = if total < 1024 {
        format!("{total} Bytes")
    } else {
        term_sftp::format_size(total)
    };
    format!("{count} {items_word}  {size}")
}

/// 三颗按钮的格距 / `»` 格宽 / 文字与按钮的最小留白。
const FOOT_BTN_W: f32 = 16.0;
const FOOT_BTN_PITCH: f32 = 18.0;
const FOOT_GAP: f32 = 8.0;
/// 原版给状态文字预留的最小宽度：短文案也按这个值占住，按钮据此提前折进 `»`。
const FOOT_TEXT_MIN_W: f32 = 120.0;
/// 原版底栏的最小宽度（面板内沿口径）：预留文字 + 一颗按钮 + `»`，再窄也不重叠。
pub(in crate::ui) const FOOT_MIN_W: f32 = 164.0;
/// 原版悬停态：图标背后一块圆角灰底（#444444，4pt 圆角），平时没有底色。
const FOOT_HOVER_BG: egui::Color32 = egui::Color32::from_rgb(0x44, 0x44, 0x44);
const FOOT_HOVER_ROUNDING: f32 = 4.0;
/// 底色宽 16、高底栏减 2pt，圆心与图标同心；纯几何，便于测试钉住。
fn footer_hover_rect(center: egui::Pos2, foot_h: f32) -> egui::Rect {
    egui::Rect::from_center_size(center, egui::vec2(FOOT_BTN_W, foot_h - 2.0))
}

/// 纯布局：返回 `(内联按钮序号, 是否画 », 状态文字的右边界)`。
/// 按钮从右往左按 pitch 排，文字只占剩余的左侧——两者坐标不交叠。
pub(in crate::ui) fn filer_footer_layout(foot_w: f32, text_w: f32) -> (Vec<usize>, bool, f32) {
    let text_w = text_w.max(FOOT_TEXT_MIN_W);
    for (n, over) in [(3usize, false), (2, true), (1, true), (0, true)] {
        let used = (n + over as usize) as f32 * FOOT_BTN_PITCH;
        let limit = (foot_w - used - FOOT_GAP).max(0.0);
        if limit >= text_w {
            return ((0..n).collect(), over, limit);
        }
    }
    (Vec::new(), true, (foot_w - FOOT_BTN_PITCH - FOOT_GAP).max(0.0))
}

/// 底栏三颗图标：全部走统一注册中心，不再各自手画折线。
///
/// `kind` 仍是调用点的序号（F7 / F8 / F9），这里只负责翻成 [`Icon`] 并落位；
/// 尺寸用统一的 `ICON_12`，描边宽度由 `icons` 按 24 网格自动缩放。
fn paint_footer_icon(p: &egui::Painter, r: egui::Rect, kind: usize, color: egui::Color32) {
    let icon = match kind {
        0 => Icon::FolderArrow,  // 文件夹 + 出箭头：Copy Directory Path To Terminal
        1 => Icon::MapPin,       // 定位钉：Sync Terminal Folder
        _ => Icon::MapPinTriple, // 大钉 + 左右两枚小钉：Automatically Sync（tool button 开关）
    };
    let boxed = egui::Rect::from_center_size(r.center(), egui::Vec2::splat(icons::ICON_12));
    icons::paint_on(p, boxed, icon, color);
}

/// 底栏 tooltip 的原版皮肤：#333333 实心矩形、无描边、小圆角、12pt 等宽字。
///
/// egui 默认 tooltip 走 `Frame::popup`（描边胶囊），与参考图不符；这里只给这三颗
/// 按钮换皮，**不改全局 style**——其它几十处 `on_hover_text` 仍走原样，免得整窗
/// 基线跟着漂。用 `Popup` 而非 `Tooltip` 是因为 0.35 的 `Tooltip` 不暴露 `.frame()`。
const FOOT_TIP_FILL: egui::Color32 = egui::Color32::from_rgb(0x33, 0x33, 0x33);
const FOOT_TIP_ROUNDING: f32 = 2.0;
/// 原版 tooltip 上下留白约 12pt、左右约 14pt（@2x 截图 78px 高 ÷2 得 39pt，
/// 12pt 字 + 两侧各 13pt）；`Popup` 的 frame 只管内边距，字高由字体决定。
fn footer_hover_tip(resp: &egui::Response, text: &str) {
    if !egui::Tooltip::should_show_tooltip(resp, true) {
        return;
    }
    let frame = egui::Frame::NONE
        .fill(FOOT_TIP_FILL)
        .corner_radius(egui::CornerRadius::same(FOOT_TIP_ROUNDING as u8))
        .inner_margin(egui::Margin::symmetric(14, 11));
    let font = crate::ui::type_scale::body();
    let colour = crate::theme::chrome(term_core::theme::CHROME_SCALE.text);
    egui::Popup::from_response(resp)
        .kind(egui::PopupKind::Tooltip)
        .frame(frame)
        .gap(4.0)
        .show(|ui| {
            ui.style_mut().interaction.selectable_labels = false;
            ui.add(egui::Label::new(egui::RichText::new(text).font(font.clone()).color(colour)));
        });
}

impl TerminalWindow {
    /// 画底栏：左侧 `N items  <size>`，右侧三颗图标；装不下时把多余的收进 `»`。
    ///
    /// hover 文案按原版还原成 `功能名 (F7/F8/F9)`，tooltip 皮肤见
    /// [`footer_hover_tip`]。**注意**：F7/F8/F9 尚未绑进 `shortcut_map`，键名是
    /// 按参考图 1:1 还原的视觉文本，按下去不会触发对应动作——这一落差已如实
    /// 记入审查报告，待 owner 裁定是否补绑快捷键或隐去键名。
    pub(in crate::ui) fn draw_filer_footer_actions(&self, ui: &mut egui::Ui, foot_rect: egui::Rect, status: &str, targets: FilerFooterTargets) -> FilerFooterClicks {
        let s = &term_core::theme::CHROME_SCALE;
        let text_col = crate::theme::chrome(s.text);
        let dim = text_col.gamma_multiply(0.62);
        let font = crate::ui::type_scale::micro();
        // 先量状态文字再定按钮数：文字独占左段，按钮从右缘按 pitch 排，坐标必不交叠。
        let text_w = ui.ctx().fonts_mut(|f| f.layout_no_wrap(status.to_string(), font.clone(), dim)).size().x;
        let (inline, overflow, _text_limit) = filer_footer_layout(foot_rect.width(), text_w);
        // 单串绘制：`N items` 与 size 是同一句，不可能互相覆盖。
        ui.painter().text(egui::pos2(foot_rect.left() + 2.0, foot_rect.center().y), egui::Align2::LEFT_CENTER, status, font, dim);
        // 每行是 (hover 文案, 可用, 灰掉原因)；F9 没接后台轮询，诚实留灰。
        // 文案按原版截图 1:1 还原为「功能名 (Fn)」，不再拼「— 不可用原因」。
        let rows = [
            (self.tr("Copy Directory Path To Terminal"), targets.copy_enabled(), (!targets.terminal_writable).then(|| self.tr("No session"))),
            // 本地 shell / 无 SFTP 会话下 Filer 跟本地目录，F8 灰掉是因为
            // 「没有远端可同步」，不是「SFTP 没连」——后者会误导成面板坏了。
            (self.tr("Sync Terminal Folder"), targets.sync_enabled(), if !targets.remote_root { Some(self.tr("No remote folder to sync")) } else if !targets.sync_idle { Some(self.tr("Not available")) } else { None }),
            (self.tr("Automatically Sync Terminal Folder"), false, Some(self.tr("Not wired (placeholder)"))),
        ];
        let hint = |i: usize| format!("{} ({})", rows[i].0, ["F7", "F8", "F9"][i]);
        let mut clicks = FilerFooterClicks::default();
        let fire = |i: usize, c: &mut FilerFooterClicks| { if i == 0 { c.copy_path = true; } else if i == 1 { c.sync_now = true; } };
        let slots = inline.len() + overflow as usize;
        for rank in 0..inline.len() {
            // 右对齐、但保持 ①文件夹箭头 ②定位钉 ③人形 的左→右次序；» 永远最右。
            let i = inline[rank];
            let cx = foot_rect.right() - (slots - rank) as f32 * FOOT_BTN_PITCH + FOOT_BTN_PITCH / 2.0;
            let r = egui::Rect::from_center_size(egui::pos2(cx, foot_rect.center().y), egui::Vec2::splat(FOOT_BTN_W));
            let resp = ui.interact(r, egui::Id::new(("filer_footer_btn", i)), egui::Sense::click());
            // 先铺灰底再画图标：三颗都适用，灰掉的第三颗悬停也一样出底。
            if resp.hovered() {
                ui.painter().rect_filled(footer_hover_rect(r.center(), foot_rect.height()), FOOT_HOVER_ROUNDING, FOOT_HOVER_BG);
            }
            // 可用的那颗用正文色（原图不是一片灰）；不可用的才压到 0.45。
            paint_footer_icon(ui.painter(), r, i, if rows[i].1 { text_col } else { dim.gamma_multiply(0.45) });
            footer_hover_tip(&resp, &hint(i));
            if rows[i].1 && resp.clicked() { fire(i, &mut clicks); }
        }
        if overflow {
            let r = egui::Rect::from_center_size(egui::pos2(foot_rect.right() - FOOT_BTN_PITCH / 2.0, foot_rect.center().y), egui::vec2(FOOT_BTN_W, foot_rect.height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                let btn = egui::Button::new("»").frame(false).min_size(egui::Vec2::ZERO);
                // 折进 » 的仍是同一批动作，外加排序入口（不占状态行）。
                crate::ui::menu_compat::menu_custom_button(ui, btn, |ui| {
                    for i in 0..rows.len() {
                        // 菜单里保留灰掉原因：hover 还是原版文案，但禁用态说清为何不能点。
                        let item = ui.add_enabled(rows[i].1, egui::Button::new(hint(i)));
                        let clicked = item.clicked();
                        if let Some(why) = &rows[i].2 { item.on_disabled_hover_text(*why); }
                        if clicked { fire(i, &mut clicks); ui.close(); }
                    }
                    if ui.button(self.tr("Sort by Name")).clicked() { clicks.cycle_sort = true; ui.close(); }
                }).response.on_hover_text(self.tr("More"));
            });
        }
        clicks
    }

    /// F7 落地：把当前 Filer 目录路径写进当前标签的 PTY。
    /// 没有活会话 / 只读查看时一个字节也不发，返回 `false`。
    pub(in crate::ui) fn copy_filer_path_to_terminal(&self, path: &str) -> bool {
        let Some(tab) = self.tabs.get(self.active_slot()) else {
            return false;
        };
        if path_to_terminal_blocker(path, tab.session.is_some(), tab.local_mode).is_some() {
            return false;
        }
        let bytes = paste_bytes_for(&path_to_terminal_text(path), tab.snapshot.bracketed_paste);
        tab.write(bytes.as_bytes())
    }
}

#[cfg(test)]
#[path = "filer_ops_tests.rs"]
mod tests;

/// 删整棵树的单测拆到单独文件：`filer_ops.rs` 的**代码行**已经贴着 500 的门禁，
/// 与其删注释 / 压缩断言，不如把这一块整体挪出来（与 `filer_sync_tests.rs` 同套路）。
#[cfg(test)]
#[path = "filer_ops_tree_tests.rs"]
mod tree_tests;
