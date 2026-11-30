//! 下载 / 上传，以及断点续传。
//!
//! 分两半：
//!
//! - **纯函数**：续传偏移、远端路径 → 文件名、本地/远端目标拼装、进度格式化、
//!   上报节流。单测不需要连任何服务端。
//! - **干活的那一半**：在一条已经握好手的 `SftpSession` 上读写文件，进度通过
//!   回调交出去。它不知道事件通道的存在——怎么节流、要不要唤醒 UI 是
//!   `background` 的事。
//!
//! 续传的判据有两条：**已有前缀不能比完整文件长**，而且**前缀内容必须逐字节
//! 一致**。只比长度是不够的——同一长度的半截文件可能来自另一个版本 / 另一台
//! 机器，接着写只会拼出一个看起来完整、内容却是垃圾的文件。校验失败时明确
//! 报错并让用户删除重传；绝不静默覆盖，也不让 `--resume` 变成一句假话。
//! 默认（不带 `--resume`）才是覆盖。
//!
//! **上传与下载一律先写同目录临时文件，再 `rename` 覆盖目标**：取消 / 断网 /
//! kill 时目标文件一个字节都不会被碰（本地临时分片由 [`StagedLocal`] 的 `Drop`
//! 清掉，远端临时分片由 [`StagedRemote`] 在收尾路径删掉）。直接在目标上
//! `File::create` / `CREATE|TRUNCATE|WRITE` 再写，哪怕最后一步才失败，也会留下
//! 一个「大小对、内容是半截」的静默损坏文件——那正是这一层要根除的事。
//!
//! 远端覆盖有个协议坑：OpenSSH 的 `sftp-server` 默认拒绝 `rename` 到一个已存在
//! 的目标，而 `russh-sftp` 3.0.1 的 `rename` 也不发 `SSH2_FXF_OVERWRITE`。所以
//! 覆盖发布走「原目标 → 同目录备份名 → 临时分片 rename 成目标 → 删备份」；任一步
//! 失败 / 取消都把备份改回去，原文件逐字不动（见 [`publish_remote`]）。

use std::fmt;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::File as RemoteFile;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, ReadBuf};

use crate::cancel::CancelToken;
use crate::entry::format_size;
use crate::preserve;

/// 每块读写的字节数。64 KiB 是「一个 SFTP 包装得下、进度又不至于变成摆设」
/// 的折中：再大要被 `max_write_packet_len` 切开，再小则往返次数白涨。
const CHUNK: usize = 64 * 1024;

/// 进度上报节流：涨了 1 MB **或**过了 200 ms 就报一次，先到先报。
const PROGRESS_BYTES: u64 = 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// 一次传输的失败方式。
///
/// **不把所有失败都摊成 `String`**：调用方必须分得清「用户取消」与「传坏了」——
/// 两者对目标文件的处置正好相反（见 [`crate::cancel::disposition`]），而处置
/// 已经在 `download` / `upload` 里执行过了；这个类型负责把「是哪种停下」带回
/// 上报层，让它能发 `Cancelled` 而不是笼统一句 `Failed`。
#[derive(Debug)]
pub enum TransferError {
    /// 用户按了取消。`pre_existing` 是传输开始前目标是否已存在，供上报层
    /// 说清目标是「原样保留」还是「本来就没有」；临时分片一律已删除。
    Cancelled { pre_existing: bool },
    /// 真的失败了（网络、权限、磁盘）。临时分片删掉，目标文件原样不动。
    Failed(String),
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled { pre_existing } => {
                f.write_str("传输已取消")?;
                if *pre_existing {
                    f.write_str("（目标原已存在，原样保留；临时分片已删除）")
                } else {
                    f.write_str("（目标原本不存在，未完成的分片已删除）")
                }
            }
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for TransferError {}

/// 让 `map_err(|e| format!(...))?` 这类既有写法继续可用：字符串错误就是
/// `Failed`。反过来不提供——`TransferError` 到 `String` 要显式 `.to_string()`，
/// 免得「取消」在某处被悄悄拍平成一条错误消息。
impl From<String> for TransferError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// 传输方向。续传时「哪一边是已有前缀」由它决定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// 远端 → 本地：本地文件是已有前缀，远端大小是完整大小。
    Download,
    /// 本地 → 远端：远端文件是已有前缀，本地大小是完整大小。
    Upload,
}

impl Direction {
    /// 中文动词，给错误消息与 CLI 用。
    pub fn verb(self) -> &'static str {
        match self {
            Direction::Download => "下载",
            Direction::Upload => "上传",
        }
    }
}

/// 已有前缀比完整文件还长——续传无从谈起。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResumeError {
    pub direction: Direction,
    /// 已有那一段的字节数（下载看本地，上传看远端）。
    pub existing: u64,
    /// 完整文件的字节数（下载看远端，上传看本地）。
    pub total: u64,
}

impl fmt::Display for ResumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (existing_side, total_side, hint) = match self.direction {
            Direction::Download => ("本地", "远端", "本地文件"),
            Direction::Upload => ("远端", "本地", "远端文件"),
        };
        write!(
            f,
            "{existing_side}已有 {} 字节，比{total_side}文件（{} 字节）还大，没法续传；\
             确认后删掉{hint}再试（不加 --resume 会从头覆盖）",
            self.existing,
            self.total,
        )
    }
}

impl std::error::Error for ResumeError {}

/// 从哪个偏移开始传。
///
/// - 不带 `--resume`：一律 `0`，走覆盖语义（下载截断本地、上传截断远端）。
/// - 带 `--resume`：`existing <= total` 时从 `existing` 接着写；
///   `existing > total` 明确失败（`ResumeError`）。
///
/// `existing == total` 落在「从末尾接着写」上：循环立刻读到 EOF，结果是
/// 「已经传完了」——这是事实，不是错误。
pub fn resume_offset(
    direction: Direction,
    existing: u64,
    total: u64,
    resume: bool,
) -> Result<u64, ResumeError> {
    if !resume {
        return Ok(0);
    }
    if existing > total {
        return Err(ResumeError {
            direction,
            existing,
            total,
        });
    }
    Ok(existing)
}

/// 把同步 `Read` 包成 `AsyncRead`，让本地分片与远端 SFTP 文件走同一条
/// 异步比对循环。term-sftp 没开 tokio 的 `fs` feature，本地文件本来就在
/// 页缓存里，同步读不会真的把 runtime 钉住。
struct SyncAsAsync<R>(R);

impl<R: Read + Unpin> AsyncRead for SyncAsAsync<R> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let mut tmp = [0u8; 8 * 1024];
        let want = tmp.len().min(buf.remaining());
        let this = self.get_mut();
        loop {
            match this.0.read(&mut tmp[..want]) {
                Ok(0) => return std::task::Poll::Ready(Ok(())),
                Ok(n) => {
                    buf.put_slice(&tmp[..n]);
                    return std::task::Poll::Ready(Ok(()));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return std::task::Poll::Ready(Err(e)),
            }
        }
    }
}

/// 读到 `buf` 满或 EOF。一次 `read` 返回得少是常态，不能直接拿它和另一条
/// 流的单次返回值比——那会把「两边分片不同」误判成内容不一致。
async fn read_up_to<R: AsyncRead + Unpin>(reader: &mut R, buf: &mut [u8]) -> Result<usize, String> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]).await {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(filled)
}

/// 逐块比对两条流的前 `len` 字节。`Ok(None)` = 完全一致；`Ok(Some(at))` 是
/// 第一个不同的字节偏移；`Err` = 读失败，或文件比声明的 `len` 短。
async fn first_prefix_mismatch<A, B>(
    partial: &mut A,
    source: &mut B,
    len: u64,
) -> Result<Option<u64>, String>
where
    A: AsyncRead + Unpin,
    B: AsyncRead + Unpin,
{
    let mut left = vec![0u8; CHUNK];
    let mut right = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < len {
        let want = (CHUNK as u64).min(len - done) as usize;
        let a = read_up_to(partial, &mut left[..want]).await?;
        let b = read_up_to(source, &mut right[..want]).await?;
        if a != want || b != want {
            return Err(format!(
                "前缀只读到 {} / {} 字节，比声明的 {len} 字节短（文件在传输期间被改过）",
                a.min(b),
                want
            ));
        }
        if let Some(i) = (0..want).find(|&i| left[i] != right[i]) {
            return Ok(Some(done + i as u64));
        }
        done += want as u64;
    }
    Ok(None)
}

/// 内容对不上时的用户可见文案。把判据写进错误里：用户得知道「长度一样也
/// 不够」，否则他会以为程序只是在挑剔文件大小，然后继续用坏分片重试。
fn prefix_mismatch_message(direction: Direction, offset: u64, detail: String) -> String {
    let (existing, full) = match direction {
        Direction::Download => ("本地", "远端"),
        Direction::Upload => ("远端", "本地"),
    };
    format!(
        "续传校验失败：{existing}已有的 {offset} 字节前缀与{full}文件内容不一致（{detail}）；\
         只比长度就接着写会拼出坏文件。确认后删掉{existing}文件重传，\
         或不加 --resume 从头覆盖"
    )
}

/// 远端路径的最后一截，作为本地文件名：`"/var/log/syslog"` → `"syslog"`。
///
/// 末尾斜杠先去掉（`/var/log/` 也是 `log`）；`/`、`.`、`..`、空串这类没有文件名的
/// 情况给 `None`——拼出 `..` 当文件名会写到意料之外的目录里。
pub fn local_name_for(remote: &str) -> Option<String> {
    let trimmed = remote.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() && name != "." && name != ".." => Some(name.to_string()),
        _ => None,
    }
}

/// 本地路径的最后一截（同时认 `/` 与 `\`，用户从别处粘来的路径两种都可能有）。
///
/// 结尾带分隔符（`/tmp/`）是「这是个目录」的意思，不是一个文件的名字，给 `None`。
pub fn local_base_name(local: &str) -> Option<String> {
    if local.is_empty() || local.ends_with(['/', '\\']) {
        return None;
    }
    match local.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() && name != "." && name != ".." => Some(name.to_string()),
        _ => None,
    }
}

/// 下载的落地路径：`local` 是已存在的目录时，把远端文件名接上去。
///
/// 目录判定由调用方做（`Path::is_dir()`），这里只管拼——这样这条规则可以单测，
/// 不用造目录。远端路径推不出文件名时返回 `None`，让调用方明确报错，
/// 而不是写到一个叫 `..` 的文件里。
pub fn local_destination(local: &str, remote: &str, local_is_dir: bool) -> Option<String> {
    if !local_is_dir {
        return Some(local.to_string());
    }
    let name = local_name_for(remote)?;
    Some(join_local(local, &name))
}

/// 上传的目标路径：`remote` 以 `/` 结尾（用户表达「这是目录」）时，把本地文件名
/// 接上去。远端目录是否存在由连上之后的 `metadata` 判定，这里不猜。
pub fn remote_destination(remote: &str, local: &str) -> Option<String> {
    if !remote.ends_with('/') {
        return Some(remote.to_string());
    }
    let name = local_base_name(local)?;
    Some(format!("{remote}{name}"))
}

/// 本地路径拼接：只补一个分隔符，`/tmp` 与 `/tmp/` 都得到 `/tmp/x.txt`。
fn join_local(dir: &str, name: &str) -> String {
    if dir.ends_with('/') || dir.ends_with('\\') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// 百分比。`total == 0`（服务端没报大小）返回 `None`：这时百分比没有意义，
/// 显示 0% 会让人以为卡住了，显示 100% 更糟。
pub fn percent(transferred: u64, total: u64) -> Option<u8> {
    if total == 0 {
        return None;
    }
    Some((transferred.min(total) * 100 / total) as u8)
}

/// 一行进度：`" 45%  4.5 MB / 10.0 MB"`；大小未知时只有已传字节。
pub fn format_progress(transferred: u64, total: u64) -> String {
    match percent(transferred, total) {
        Some(p) => format!(
            "{p:>3}%  {} / {}",
            format_size(transferred),
            format_size(total)
        ),
        None => format!("     {}", format_size(transferred)),
    }
}

/// 进度上报的节流器。
///
/// 时间由调用方给（`now`），这样「200 ms 报一次」能单测——否则只能靠 sleep
/// 去赌调度，测试既慢又飘。
pub struct Throttle {
    last_at: Instant,
    last_bytes: u64,
}

impl Throttle {
    pub fn new(at: Instant) -> Self {
        Self {
            last_at: at,
            last_bytes: 0,
        }
    }

    /// 该不该报？该报就把基准挪到这一次（不报则保持原基准，攒着）。
    pub fn should_report(&mut self, transferred: u64, now: Instant) -> bool {
        let enough_bytes = transferred.saturating_sub(self.last_bytes) >= PROGRESS_BYTES;
        let enough_time = now.duration_since(self.last_at) >= PROGRESS_INTERVAL;
        if enough_bytes || enough_time {
            self.last_bytes = transferred;
            self.last_at = now;
            true
        } else {
            false
        }
    }
}

/// 临时文件的**名字**（不含目录）。本地与远端共用一套命名：隐藏文件、带 pid +
/// 时间戳 + 单调序号，避免同目录两条传输（或两个进程）撞到同一个临时文件。
fn staging_suffix(name: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".{name}.{}.{nanos}.{seq}.tmp", std::process::id())
}

/// 与目标同目录的临时文件路径。`rename` 只有同一目录内才是原子的（跨卷会退化
/// 成复制 + 删，中途失败两头不落），所以绝不能用 `std::env::temp_dir()`。
fn staging_path(target: &Path) -> PathBuf {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    parent.join(staging_suffix(&name))
}

/// 远端临时文件路径：与目标**同目录**（`rename` 才原子），只用最后一截文件名拼，
/// 不解析 `.` / `..` 之类的路径诡计。纯函数，便于单测钉住「同目录 + 唯一名」。
fn remote_staging_path(remote: &str) -> Option<String> {
    // 结尾斜杠表示「这是个目录」，不是文件名；调用方应先用 `remote_destination`
    // 拼出具体文件。在这里猜一个名字会把临时文件写到目标目录之外。
    if remote.ends_with('/') {
        return None;
    }
    let trimmed = remote.trim_end_matches('/');
    let (parent, name) = match trimmed.rfind('/') {
        Some(i) => (&trimmed[..=i], &trimmed[i + 1..]),
        None => ("", trimmed),
    };
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(format!("{parent}{}", staging_suffix(name)))
}

/// 让目录项本身也落盘。`rename` 只保证改了目录里的名字；不 sync 目录，断电后
/// 可能留下「旧名字还在 / 新名字丢了」的状态。Windows 上目录句柄不一定能打开，
/// 所以这里只记诊断：内容已经正确落盘，不该因为平台差异把传输判成失败。
fn sync_parent_dir(target: &Path) {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match std::fs::File::open(parent) {
        Ok(dir) => {
            if let Err(err) = dir.sync_all() {
                eprintln!("· 同步目录 {} 失败：{err}", parent.display());
            }
        }
        Err(err) => eprintln!("· 打开目录 {} 以同步失败：{err}", parent.display()),
    }
}

/// 一个「尚未生效」的本地目标：所有字节先写进临时文件，只有 [`Self::commit`]
/// 会 `rename` 到目标。取消 / 失败 / panic 走 `Drop`，临时分片删掉，目标文件
/// 从被打开到被覆盖之间一个字节都不碰。
struct StagedLocal {
    temp: PathBuf,
    file: Option<std::fs::File>,
    committed: bool,
}

impl StagedLocal {
    // 落地阶段的所有失败都是「这一次传输失败了」，用已有的 `TransferError::Failed`
    // 带可诊断文案；句柄丢失是内部状态错误，同样走 Failed，但文案说清是哪一步。
    // 不要退回 `String` 边界：调用方靠 `TransferError` 把取消与失败分开。
    fn create(target: &Path) -> Result<Self, TransferError> {
        let temp = staging_path(target);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| {
                TransferError::Failed(format!("建临时文件 {} 失败：{e}", temp.display()))
            })?;
        Ok(Self {
            temp,
            file: Some(file),
            committed: false,
        })
    }

    /// 把目标文件的前 `len` 字节原样搬进临时文件，续传才有可接的前缀。
    /// 长度不够时明确报错——旧实现会 `set_len` 补零，制造静默的数据错位。
    fn copy_prefix(&mut self, target: &Path, len: u64) -> Result<(), TransferError> {
        if len == 0 {
            return Ok(());
        }
        let source = std::fs::File::open(target).map_err(|e| {
            TransferError::Failed(format!("打开续传前缀 {} 失败：{e}", target.display()))
        })?;
        let actual = source
            .metadata()
            .map_err(|e| {
                TransferError::Failed(format!("读续传前缀长度 {} 失败：{e}", target.display()))
            })?
            .len();
        if actual < len {
            return Err(TransferError::Failed(format!(
                "续传偏移 {len} 超过本地文件 {} 的实际长度 {actual}：拒绝补零造成数据错位",
                target.display()
            )));
        }
        let temp = &self.temp;
        let file = self.file.as_mut().ok_or_else(|| {
            TransferError::Failed("临时文件已关闭，无法写入续传前缀".to_string())
        })?;
        let mut prefix = source.take(len);
        let copied = std::io::copy(&mut prefix, file).map_err(|e| {
            TransferError::Failed(format!("复制续传前缀到 {} 失败：{e}", temp.display()))
        })?;
        if copied != len {
            return Err(TransferError::Failed(format!(
                "续传前缀只读到 {copied} / {len} 字节，拒绝接错位的内容"
            )));
        }
        Ok(())
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), TransferError> {
        let temp = &self.temp;
        let file = self.file.as_mut().ok_or_else(|| {
            TransferError::Failed("临时文件已关闭，无法写入".to_string())
        })?;
        file.write_all(bytes).map_err(|e| {
            TransferError::Failed(format!("写临时文件 {} 失败：{e}", temp.display()))
        })
    }

    /// 整份内容就绪后才让目标生效：sync 临时文件 → rename 覆盖 → sync 目录。
    fn commit(&mut self, target: &Path) -> Result<(), TransferError> {
        let file = self.file.take().ok_or_else(|| {
            TransferError::Failed("临时文件已关闭，无法提交".to_string())
        })?;
        file.sync_all().map_err(|e| {
            TransferError::Failed(format!("同步临时文件 {} 失败：{e}", self.temp.display()))
        })?;
        drop(file); // Windows 上句柄占着时 rename 会失败
        replace_file(&self.temp, target).map_err(|e| {
            TransferError::Failed(format!(
                "把临时文件 {} 覆盖到 {} 失败：{e}",
                self.temp.display(),
                target.display()
            ))
        })?;
        self.committed = true;
        sync_parent_dir(target);
        Ok(())
    }
}

/// 同目录替换：Windows 标准库的 rename 已带 MOVEFILE_REPLACE_EXISTING，普通
/// 目标能直接覆盖；兜底处理「替换被 ACL / 占用拒绝」——先复制旧目标（原件
/// 不动），删掉后再 rename，失败则把原件放回去，绝不留下半截目标。
fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(first) if target.is_file() => {
            let backup = tmp.with_extension("bak");
            std::fs::copy(target, &backup).map_err(|_| first)?;
            let retried = std::fs::remove_file(target).and_then(|()| std::fs::rename(tmp, target));
            if retried.is_ok() {
                let _ = std::fs::remove_file(&backup);
            } else if std::fs::rename(&backup, target).is_err() {
                eprintln!("· 无法恢复 {}，副本在 {}", target.display(), backup.display());
            }
            retried
        }
        Err(err) => Err(err),
    }
}

impl Drop for StagedLocal {
    fn drop(&mut self) {
        // 先放手再删：Windows 上文件被自己占着是删不掉的。
        self.file = None;
        if !self.committed {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// 把已经写好的远端临时分片发布到目标。
///
/// 真 `sftp-server` 坑：普通 `SSH_FXP_RENAME` 在目标已存在时回 `Failure`，
/// `russh-sftp` 3.0.1 又没有 `rename@openssh.com` / `SSH2_FXF_OVERWRITE` 的入口。
/// 所以覆盖走三段式：
///
/// 1. 原目标 `rename` 到**同目录唯一备份名**（只改名，内容 / mode / mtime 都不动）；
/// 2. 临时分片 `rename` 到空出来的目标；
/// 3. 成功后删备份；任何一步失败或取消都把备份 `rename` 回目标。
///
/// 目标本来不存在时直接 `rename`，省掉两次往返。取消只在发布前和「原目标已挪开、
/// 新文件尚未落位」这个窗口内生效——那时回滚备份就能让原文件逐字不动；一旦新
/// 文件已经落位，传输就算完成，再点取消不该把正确的结果拆掉。
async fn publish_remote(
    sftp: &SftpSession,
    staging: &str,
    target: &str,
    cancel: &CancelToken,
) -> Result<(), TransferError> {
    // 再问一次而不是只信 `upload` 开头那次：上传大文件期间目标可能被别人建出来。
    let occupied = sftp
        .try_exists(target)
        .await
        .map_err(|e| TransferError::Failed(format!("检查远端目标 {target} 是否存在失败：{e}")))?;

    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled {
            pre_existing: occupied,
        });
    }

    if !occupied {
        return sftp.rename(staging, target).await.map_err(|e| {
            TransferError::Failed(format!(
                "把远端临时文件 {staging} 覆盖到 {target} 失败：{e}"
            ))
        });
    }

    // 备份名与目标同目录且唯一：rename 才是原子的，也不会踩到别的传输。
    let backup = remote_staging_path(target).ok_or_else(|| {
        TransferError::Failed(format!("远端目标 {target} 推不出备份文件名"))
    })?;
    sftp.rename(target, &backup).await.map_err(|e| {
        TransferError::Failed(format!("备份远端原文件 {target} 到 {backup} 失败：{e}"))
    })?;

    // 原目标已经挪开、新目标还没落位：这时取消必须回滚，否则目标会短暂消失。
    if cancel.is_cancelled() {
        return match sftp.rename(&backup, target).await {
            Ok(()) => Err(TransferError::Cancelled {
                pre_existing: true, // 原目标刚刚还在，才会走到备份这一步
            }),
            Err(rollback) => Err(TransferError::Failed(format!(
                "上传已取消，但从备份 {backup} 回滚原文件 {target} 失败：{rollback}\
                 （原文件仍在 {backup}，请手工恢复）"
            ))),
        };
    }

    if let Err(err) = sftp.rename(staging, target).await {
        // 回滚成功 = 原目标逐字回到原位；回滚失败时原文件还在备份名上，错误里
        // 必须点明位置，让用户能手工救回——这时绝不能报一个干巴巴的 rename 失败。
        return match sftp.rename(&backup, target).await {
            Ok(()) => Err(TransferError::Failed(format!(
                "把远端临时文件 {staging} 覆盖到 {target} 失败：{err}（原文件已回滚）"
            ))),
            Err(rollback) => Err(TransferError::Failed(format!(
                "把远端临时文件 {staging} 覆盖到 {target} 失败：{err}；\
                 从备份 {backup} 回滚也失败：{rollback}\
                 （原文件仍在 {backup}，请手工恢复）"
            ))),
        };
    }

    // 发布成功：备份已经用不上。删除失败只是留了个隐藏垃圾，目标内容是对的，
    // 不该让一次成功传输因为收尾清理被拒而报错。
    let _ = sftp.remove_file(&backup).await;
    Ok(())
}

/// 上传方向的「尚未生效」远端目标：所有字节先写进**同目录**的远端临时文件，
/// 只有 [`Self::commit`] 会 `rename` 覆盖目标。取消 / 失败 / 写坏了都走
/// [`Self::abandon`]：关句柄、删临时名，目标文件从开始到 rename 之前一个字节
/// 都不碰。与下载方向的 `StagedLocal` 是同一条纪律，只是远端句柄不能同步 Drop，
/// 所以收尾必须是显式的 `async` 方法。
struct StagedRemote<'a> {
    sftp: &'a SftpSession,
    temp: String,
    file: Option<RemoteFile>,
}

impl<'a> StagedRemote<'a> {
    /// 建远端临时文件。`EXCLUDE` 保证不会踩到别人留同名文件的诡计；`TRUNCATE`
    /// 让临时名即便因故已存在也从 0 开始（真撞名的概率由 `staging_suffix` 消灭）。
    async fn create(sftp: &'a SftpSession, temp: &str) -> Result<Self, TransferError> {
        let file = sftp
            .open_with_flags_and_attributes(
                temp,
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::TRUNCATE | OpenFlags::WRITE,
                FileAttributes::empty(),
            )
            .await
            .map_err(|e| TransferError::Failed(format!("创建远端临时文件 {temp} 失败：{e}")))?;
        Ok(Self {
            sftp,
            temp: temp.to_string(),
            file: Some(file),
        })
    }

    /// 把远端目标的前 `len` 字节原样搬进临时文件：续传接的是「目标已有的前缀」，
    /// 但整份结果只由临时文件持有，目标在 commit 前不被打开写。
    async fn copy_prefix(&mut self, target: &str, len: u64) -> Result<(), TransferError> {
        if len == 0 {
            return Ok(());
        }
        let mut partial = self
            .sftp
            .open(target)
            .await
            .map_err(|e| TransferError::Failed(format!("打开续传前缀 {target} 失败：{e}")))?;
        let file = self.file.as_mut().ok_or_else(|| {
            TransferError::Failed("远端临时文件已关闭，无法写入续传前缀".to_string())
        })?;
        let mut done = 0u64;
        let mut buf = [0u8; CHUNK];
        while done < len {
            let want = (CHUNK as u64).min(len - done) as usize;
            let n = read_up_to(&mut partial, &mut buf[..want]).await?;
            if n != want {
                return Err(TransferError::Failed(format!(
                    "续传前缀只读到 {n} / {want} 字节（目标在传输期间被改过），拒绝接错位的内容"
                )));
            }
            file.write_all(&buf[..n]).await.map_err(|e| {
                TransferError::Failed(format!("复制续传前缀到 {} 失败：{e}", self.temp))
            })?;
            done += n as u64;
        }
        Ok(())
    }

    async fn write_all(&mut self, bytes: &[u8]) -> Result<(), TransferError> {
        let file = self.file.as_mut().ok_or_else(|| {
            TransferError::Failed("远端临时文件已关闭，无法写入".to_string())
        })?;
        file.write_all(bytes).await.map_err(|e| {
            TransferError::Failed(format!("写远端临时文件 {} 失败：{e}", self.temp))
        })
    }

    /// 整份内容就绪后才让目标生效：flush → fsync（尽力而为）→ close → setstat
    /// → [`publish_remote`]。前四步都在临时名上，最后一步才是唯一一次动目标的
    /// 操作（且带备份回滚）。
    async fn commit(
        mut self,
        target: &str,
        mode: Option<u32>,
        mtime: Option<u32>,
        cancel: &CancelToken,
    ) -> Result<(), TransferError> {
        let result = self.commit_inner(target, mode, mtime, cancel).await;
        if result.is_err() {
            // commit 失败 = 这次上传失败：临时分片删掉，目标还是原样。
            self.abandon().await;
        }
        result
    }

    async fn commit_inner(
        &mut self,
        target: &str,
        mode: Option<u32>,
        mtime: Option<u32>,
        cancel: &CancelToken,
    ) -> Result<(), TransferError> {
        let mut file = self.file.take().ok_or_else(|| {
            TransferError::Failed("远端临时文件已关闭，无法提交".to_string())
        })?;
        // flush 等在途写被确认；fsync 让内容真落盘，但不少服务端不支持
        // `fsync@openssh.com`（russh-sftp 在这种情况下直接报成功），所以尽力而为。
        file.flush().await.map_err(|e| {
            TransferError::Failed(format!("冲刷远端临时文件 {} 失败：{e}", self.temp))
        })?;
        let _ = file.sync_all().await;
        file.close().await.map_err(|e| {
            TransferError::Failed(format!("关闭远端临时文件 {} 失败：{e}", self.temp))
        })?;

        // 权限与 mtime 在发布 **之前**写到临时文件：目标在覆盖路径要保住原来的
        // mode（常见 0600），新建路径才写默认 mode；写回失败是锦上添花，不回滚。
        preserve::write_remote_attrs(self.sftp, &self.temp, mode, mtime).await;
        publish_remote(self.sftp, &self.temp, target, cancel).await
    }

    /// 取消 / 失败的收尾：句柄先关（flush 在途写），临时名删掉，目标不碰。
    async fn abandon(mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.close().await;
        }
        let _ = self.sftp.remove_file(&self.temp).await;
    }
}

/// 下载一个远端文件到本地。返回最终大小（字节）。
///
/// `progress` 被调用的次数由 [`Throttle`] 控制；开头一定先报一次（续传时是
/// 「从哪儿接上」），结尾再报一次（收尾的 100%）。
///
/// `cancel`：每个分片之前问一次（最坏延迟一个 `CHUNK`）。置位时不当作失败：
/// 临时分片删掉，目标文件（无论传输前是否存在）一个字节都不动，返回
/// [`TransferError::Cancelled`]，由上报层发出 `Cancelled` 而不是 `Failed`。
///
/// `preserve`：传完之后要不要把源文件的 mtime 写到目标上。
///
/// - 下载：源是**远端**，`meta`（开头 `metadata(remote)` 的结果）里就有它的 mtime，
///   传完 `set_times` 写回本地；
/// - 上传：源是**本地**，`meta`（开头 `fs::metadata(local)` 的结果）里就有它的 mtime，
///   传完 `set_metadata` 写到远端。
///
/// 服务端没报 mtime（`None`）就什么都不做：写 `0` 等于把时间设成 1970，
/// 比不设更糟。写回失败（只读挂载、远端拒绝 `setstat`）也不让整个传输失败——
/// 文件已经传好了，时间戳是锦上添花。
pub async fn download(
    sftp: &SftpSession,
    remote: &str,
    local: &str,
    resume: bool,
    preserve: bool,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, TransferError> {
    let meta = sftp
        .metadata(remote)
        .await
        .map_err(|e| format!("读不到远端文件信息：{e}"))?;
    if meta.is_dir() {
        return Err(format!("远端路径是个目录：{remote}（get 只传单个文件）").into());
    }
    let total = meta.size.unwrap_or(0);

    let local_path = Path::new(local);
    // `preexisted` 与 `existing` 是两件事：大小为 0 的空文件也算「用户原有的」，
    // 取消时不能删（`cancel::disposition` 的第三行）。
    let (preexisted, existing) = match std::fs::metadata(local_path) {
        Ok(m) if m.is_dir() => {
            return Err(format!("本地路径是个目录：{local}（请给出文件名）").into());
        }
        Ok(m) => (true, m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, 0),
        Err(e) => return Err(format!("读不到本地文件 {local}：{e}").into()),
    };

    let offset = resume_offset(Direction::Download, existing, total, resume)
        .map_err(|e| e.to_string())?;

    // 排队期间用户就可能已经点了取消：那会儿一个字节都还没写，也就没什么可删。
    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled {
            pre_existing: preexisted,
        });
    }

    // 长度相同也不代表是同一个文件的同一段前缀。先比对已有前缀的内容，
    // 不一致就明确失败，绝不把两段不同来源的字节拼成一个「成功」的文件。
    if resume && offset > 0 {
        let mut partial = SyncAsAsync(
            std::fs::File::open(local_path)
                .map_err(|e| format!("打开本地分片校验失败：{e}"))?,
        );
        let mut source = sftp
            .open(remote)
            .await
            .map_err(|e| format!("打开远端文件校验失败：{e}"))?;
        match first_prefix_mismatch(&mut partial, &mut source, offset).await {
            Ok(None) => {}
            Ok(Some(at)) => {
                return Err(prefix_mismatch_message(
                    Direction::Download,
                    offset,
                    format!("第 {at} 字节起不同"),
                )
                .into());
            }
            Err(e) => {
                return Err(prefix_mismatch_message(Direction::Download, offset, e).into());
            }
        }
    }

    // 所有字节先落到同目录临时文件：`commit` 之前绝不打开目标写入。
    let mut staged = StagedLocal::create(local_path)?;
    staged.copy_prefix(local_path, offset)?;
    let mut src = sftp
        .open(remote)
        .await
        .map_err(|e| format!("打开远端文件失败：{e}"))?;
    if offset > 0 {
        src.seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| format!("定位远端文件失败：{e}"))?;
    }

    let mut buf = vec![0u8; CHUNK];
    let mut transferred = offset;
    let mut throttle = Throttle::new(Instant::now());
    progress(transferred, total);
    loop {
        if cancel.is_cancelled() {
            // `staged` 的 Drop 删临时分片；目标文件一个字节都没被碰过。
            return Err(TransferError::Cancelled {
                pre_existing: preexisted,
            });
        }
        let n = src
            .read(&mut buf)
            .await
            .map_err(|e| format!("读远端文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        staged.write_all(&buf[..n])?;
        transferred += n as u64;
        if throttle.should_report(transferred, Instant::now()) {
            progress(transferred, total);
        }
    }
    // 只有整份写完才让目标生效；sync 临时文件 + rename + sync 目录都在 commit 里。
    staged.commit(local_path)?;
    progress(transferred, total);

    if preserve {
        // mtime 在开头那次 `metadata(remote)` 里已经拿到了，直接写回本地；
        // 传完再查一遍既多一个往返，又可能读到「传输期间被改过」的新值。
        preserve::write_local_mtime(local, meta.mtime);
    }
    Ok(transferred)
}

/// 上传一个本地文件到远端。返回最终大小（字节）。
///
/// `cancel`：取消 / 失败时远端临时分片删掉，目标文件（无论传输前是否存在）
/// 一个字节都不动——**覆盖也走同目录临时名 + rename**，不再直接
/// `CREATE|TRUNCATE|WRITE` 目标。原先「覆盖时截断目标、取消就留下半截」的
/// 静默损坏由此消失。关闭 / 删除原目标的处置语义不变：只有发布成功才换掉原文件；
/// 真 `sftp-server` 拒绝覆盖式 rename 时见 [`publish_remote`] 的备份回滚路径。
///
/// `preserve`：传完之后要不要把源文件的 mtime 写到目标上。
///
/// - 下载：源是**远端**，`meta`（开头 `metadata(remote)` 的结果）里就有它的 mtime，
///   传完 `set_times` 写回本地；
/// - 上传：源是**本地**，`meta`（开头 `fs::metadata(local)` 的结果）里就有它的 mtime，
///   传完 `set_metadata` 写到远端（实际写在临时文件上，rename 一起带过去）。
///
/// 服务端没报 mtime（`None`）就什么都不做：写 `0` 等于把时间设成 1970，
/// 比不设更糟。写回失败（只读挂载、远端拒绝 `setstat`）也不让整个传输失败——
/// 文件已经传好了，时间戳是锦上添花。
pub async fn upload(
    sftp: &SftpSession,
    local: &str,
    remote: &str,
    resume: bool,
    preserve: bool,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, TransferError> {
    let local_path = Path::new(local);
    let meta =
        std::fs::metadata(local_path).map_err(|e| format!("读不到本地文件 {local}：{e}"))?;
    if meta.is_dir() {
        return Err(format!("本地路径是个目录：{local}（put 只传单个文件）").into());
    }
    let total = meta.len();

    // 远端不存在是正常情况（`existing = 0`）；存在就得知道它多大、是不是目录、
    // 以及原来的 mode——rename 会把临时文件顶到目标位置，覆盖路径必须把原 mode
    // 写回临时文件，否则对端那个 `0600` 会被默认 `0644` 放宽（数据事故）。
    let (preexisted, existing, existing_mode) = if sftp
        .try_exists(remote)
        .await
        .map_err(|e| format!("问不到远端文件信息：{e}"))?
    {
        let m = sftp
            .metadata(remote)
            .await
            .map_err(|e| format!("问不到远端文件信息：{e}"))?;
        if m.is_dir() {
            return Err(format!("远端路径是个目录：{remote}（请给出目标文件名）").into());
        }
        (true, m.size.unwrap_or(0), m.permissions)
    } else {
        (false, 0, None)
    };

    let offset =
        resume_offset(Direction::Upload, existing, total, resume).map_err(|e| e.to_string())?;

    // 时间戳在 staging 之前就算好：staging 之后任何 `?` 失败都要走 abandon，
    // 不能因为「读不到本地文件时间」把已经建好的远端临时分片漏在那里。
    let mtime = if preserve {
        preserve::to_epoch_secs(
            meta.modified().map_err(|e| format!("读不到本地文件时间：{e}"))?,
        )
    } else {
        None
    };

    // 排队期间就点了取消：远端一个字节都还没动过，连临时文件都不用建。
    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled {
            pre_existing: preexisted,
        });
    }

    // 与下载对称：远端大小对得上也要比内容。否则拿一个同长度的旧版本文件
    // 续传，就会把新内容的尾巴接到旧前缀上，得到一个谁都没要过的文件。
    if resume && offset > 0 {
        let mut partial = sftp
            .open(remote)
            .await
            .map_err(|e| format!("打开远端分片校验失败：{e}"))?;
        let mut source = SyncAsAsync(
            std::fs::File::open(local_path)
                .map_err(|e| format!("打开本地文件校验失败：{e}"))?,
        );
        match first_prefix_mismatch(&mut partial, &mut source, offset).await {
            Ok(None) => {}
            Ok(Some(at)) => {
                return Err(prefix_mismatch_message(
                    Direction::Upload,
                    offset,
                    format!("第 {at} 字节起不同"),
                )
                .into());
            }
            Err(e) => return Err(prefix_mismatch_message(Direction::Upload, offset, e).into()),
        }
    }

    // 新建才落默认权限；覆盖保住原来的 mode（包括类型位）。判据是「传输前
    // 是否存在」，不是「传了多少」。
    let mode = if preexisted {
        existing_mode
    } else {
        Some(term_core::config::DEFAULT_FILE_MODE | term_core::config::S_IFREG)
    };
    let temp = remote_staging_path(remote).ok_or_else(|| {
        TransferError::Failed(format!("远端路径推不出临时文件名：{remote}"))
    })?;
    let mut staged = StagedRemote::create(sftp, &temp).await?;

    let mut src =
        std::fs::File::open(local_path).map_err(|e| format!("打开本地文件失败：{e}"))?;
    if offset > 0 {
        src.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("定位本地文件失败：{e}"))?;
    }

    let outcome: Result<u64, TransferError> = async {
        // 续传：先把目标已有的前缀搬进临时文件。整份内容只在临时名上拼出来，
        // 目标在 commit 之前依旧逐字不动。
        if offset > 0 {
            staged.copy_prefix(remote, offset).await?;
        }
        let mut buf = vec![0u8; CHUNK];
        let mut transferred = offset;
        let mut throttle = Throttle::new(Instant::now());
        progress(transferred, total);
        loop {
            if cancel.is_cancelled() {
                return Err(TransferError::Cancelled {
                    pre_existing: preexisted,
                });
            }
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("读本地文件失败：{e}"))?;
            if n == 0 {
                break;
            }
            staged.write_all(&buf[..n]).await?;
            transferred += n as u64;
            if throttle.should_report(transferred, Instant::now()) {
                progress(transferred, total);
            }
        }
        Ok(transferred)
    }
    .await;
    let transferred = match outcome {
        Ok(bytes) => bytes,
        Err(err) => {
            // 取消 / 读失败 / 写失败：删临时名，目标一字节未动。
            staged.abandon().await;
            return Err(err);
        }
    };

    // 唯一一次动目标的操作：flush + 尽力 sync + close + setstat 都在临时文件上，
    // 全部就绪才发布（覆盖走备份 + rename + 回滚）。commit 失败会自己删掉临时名
    // 并把原目标回滚，目标原样不动。
    staged.commit(remote, mode, mtime, cancel).await?;
    progress(transferred, total);
    Ok(transferred)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn staging_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zterm-staging-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tmp_files(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|ext| ext == "tmp"))
            .collect()
    }

    /// 取消 / 失败：未 commit 的 staged 离开作用域时临时分片必须消失，
    /// 而目标文件（哪怕传输前已经存在）**逐字不动**。
    #[test]
    fn dropping_an_uncommitted_stage_keeps_the_existing_target_byte_for_byte() {
        let dir = staging_dir("cancel");
        let target = dir.join("data.bin");
        std::fs::write(&target, b"ORIGINAL").unwrap();
        {
            let mut staged = StagedLocal::create(&target).unwrap();
            assert_eq!(
                tmp_files(&dir).len(),
                1,
                "临时文件必须和目标同目录（rename 才能原子覆盖）"
            );
            staged.write_all(b"HALF").unwrap();
            // 不调用 commit：这就是取消 / 断网 / 失败时的收尾路径。
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"ORIGINAL");
        assert!(tmp_files(&dir).is_empty(), "临时分片必须删干净");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 正常完成：sync + rename 之后目标内容正确，且不残留 `.tmp`。
    #[test]
    fn committing_a_stage_replaces_the_target_and_leaves_no_tmp() {
        let dir = staging_dir("commit");
        let target = dir.join("data.bin");
        std::fs::write(&target, b"ORIGINAL").unwrap();
        {
            let mut staged = StagedLocal::create(&target).unwrap();
            staged.write_all(b"COMPLETE").unwrap();
            staged.commit(&target).unwrap();
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"COMPLETE");
        assert!(tmp_files(&dir).is_empty(), "rename 之后不该残留 .tmp");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 续传前缀只搬进临时文件；commit 之前目标依旧逐字不动。
    #[test]
    fn a_resume_prefix_is_copied_into_the_stage_not_appended_in_place() {
        let dir = staging_dir("prefix");
        let target = dir.join("data.bin");
        std::fs::write(&target, b"abcdef").unwrap();
        {
            let mut staged = StagedLocal::create(&target).unwrap();
            staged.copy_prefix(&target, 3).unwrap();
            staged.write_all(b"XYZ").unwrap();
            assert_eq!(
                std::fs::read(&target).unwrap(),
                b"abcdef",
                "commit 前目标不许被改"
            );
            staged.commit(&target).unwrap();
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"abcXYZ");
        assert!(tmp_files(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 前缀比声明的偏移短：明确失败、不补零，目标不变、临时分片清掉。
    #[test]
    fn a_prefix_shorter_than_the_offset_fails_without_touching_the_target() {
        let dir = staging_dir("short-prefix");
        let target = dir.join("data.bin");
        std::fs::write(&target, b"abc").unwrap();
        {
            let mut staged = StagedLocal::create(&target).unwrap();
            let err = staged.copy_prefix(&target, 5).unwrap_err();
            assert!(err.to_string().contains("实际长度"), "{err}");
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
        assert!(tmp_files(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 取消与失败的**说法**必须不同：UI 靠这句话决定画红条还是画灰字。
    #[test]
    fn cancel_and_failure_read_differently() {
        let cancel_new = TransferError::Cancelled {
            pre_existing: false,
        }
        .to_string();
        let cancel_old = TransferError::Cancelled { pre_existing: true }.to_string();
        let failed = TransferError::Failed("连不上".to_string()).to_string();

        assert!(cancel_new.contains("已删除"), "新目标取消后分片应已删除：{cancel_new}");
        assert!(cancel_old.contains("保留"), "既有目标取消后应保留：{cancel_old}");
        assert_eq!(failed, "连不上", "失败原样透出原因");
        assert_ne!(cancel_new, failed);
    }

    #[test]
    fn download_resume_starts_where_the_local_partial_ends() {
        // 本地比远端小：接着写。
        assert_eq!(
            resume_offset(Direction::Download, 3 * MB, 10 * MB, true),
            Ok(3 * MB)
        );
        // 一样大：已经传完了，从末尾接着读（立刻 EOF）。
        assert_eq!(
            resume_offset(Direction::Download, 10 * MB, 10 * MB, true),
            Ok(10 * MB)
        );
        // 本地更大：对不上，明确失败。
        assert_eq!(
            resume_offset(Direction::Download, 11 * MB, 10 * MB, true),
            Err(ResumeError {
                direction: Direction::Download,
                existing: 11 * MB,
                total: 10 * MB,
            })
        );
    }

    #[test]
    fn download_without_resume_always_overwrites_even_if_local_is_bigger() {
        assert_eq!(
            resume_offset(Direction::Download, 11 * MB, 10 * MB, false),
            Ok(0)
        );
        assert_eq!(resume_offset(Direction::Download, 0, 0, false), Ok(0));
    }

    #[test]
    fn upload_resume_is_the_mirror_image() {
        assert_eq!(
            resume_offset(Direction::Upload, 3 * MB, 10 * MB, true),
            Ok(3 * MB)
        );
        assert_eq!(
            resume_offset(Direction::Upload, 10 * MB, 10 * MB, true),
            Ok(10 * MB)
        );
        assert_eq!(
            resume_offset(Direction::Upload, 11 * MB, 10 * MB, true),
            Err(ResumeError {
                direction: Direction::Upload,
                existing: 11 * MB,
                total: 10 * MB,
            })
        );
        assert_eq!(
            resume_offset(Direction::Upload, 11 * MB, 10 * MB, false),
            Ok(0)
        );
    }

    #[test]
    fn mismatch_messages_say_which_side_is_ahead() {
        let down = ResumeError {
            direction: Direction::Download,
            existing: 2 * MB,
            total: MB,
        }
        .to_string();
        assert!(down.contains("本地"), "{down}");
        assert!(down.contains("远端文件"), "{down}");

        let up = ResumeError {
            direction: Direction::Upload,
            existing: 2 * MB,
            total: MB,
        }
        .to_string();
        assert!(up.contains("远端"), "{up}");
        assert!(up.contains("本地文件"), "{up}");
    }

    #[test]
    fn remote_paths_give_their_last_component() {
        assert_eq!(local_name_for("/var/log/syslog").as_deref(), Some("syslog"));
        assert_eq!(local_name_for("/var/log/").as_deref(), Some("log"));
        assert_eq!(local_name_for("report.tar.gz").as_deref(), Some("report.tar.gz"));
        // 没有文件名的情况：拼出来会写到意料之外的地方。
        assert_eq!(local_name_for("/"), None);
        assert_eq!(local_name_for(""), None);
        assert_eq!(local_name_for("/a/.."), None);
        assert_eq!(local_name_for("/a/."), None);
    }

    #[test]
    fn local_base_name_understands_both_separators() {
        assert_eq!(local_base_name("/tmp/a.txt").as_deref(), Some("a.txt"));
        assert_eq!(local_base_name("C:\\work\\a.txt").as_deref(), Some("a.txt"));
        assert_eq!(local_base_name("/tmp/"), None);
    }

    #[test]
    fn downloading_into_a_directory_takes_the_remote_file_name() {
        assert_eq!(
            local_destination("/tmp/", "/var/log/syslog", true).as_deref(),
            Some("/tmp/syslog")
        );
        // 目录名不带结尾斜杠也拼得对。
        assert_eq!(
            local_destination("/tmp", "/var/log/syslog", true).as_deref(),
            Some("/tmp/syslog")
        );
        // 不是目录就原样使用（显式给了文件名就别改）。
        assert_eq!(
            local_destination("/tmp/other.log", "/var/log/syslog", false).as_deref(),
            Some("/tmp/other.log")
        );
        // 远端推不出文件名：明确失败，不猜。
        assert_eq!(local_destination("/tmp/", "/", true), None);
    }

    #[test]
    fn uploading_to_a_trailing_slash_target_keeps_the_local_name() {
        assert_eq!(
            remote_destination("/srv/", "/tmp/a.txt").as_deref(),
            Some("/srv/a.txt")
        );
        assert_eq!(
            remote_destination("/srv/", "C:\\work\\a.txt").as_deref(),
            Some("/srv/a.txt")
        );
        // 不带结尾斜杠 = 已经给了目标文件名。
        assert_eq!(
            remote_destination("/srv/b.txt", "/tmp/a.txt").as_deref(),
            Some("/srv/b.txt")
        );
        assert_eq!(remote_destination("/srv/", "/tmp/"), None);
    }

    #[test]
    fn remote_staging_names_stay_in_the_target_directory_and_never_collide() {
        let tmp = remote_staging_path("/srv/data/a.txt").expect("有文件名");
        assert!(tmp.starts_with("/srv/data/.a.txt."), "必须同目录、隐藏：{tmp}");
        assert!(tmp.ends_with(".tmp"), "{tmp}");

        let bare = remote_staging_path("a.txt").expect("相对路径也要能暂存");
        assert!(bare.starts_with(".a.txt."), "相对路径的临时名不能带父目录：{bare}");

        // 连着两次必须拿到不同名字：同一目录两条上传不能共用一个临时分片。
        let again = remote_staging_path("/srv/data/a.txt").expect("有文件名");
        assert_ne!(tmp, again, "临时名必须唯一");

        // 没有可安全临时化的文件名时拒绝，而不是把临时文件写到目标目录的父级。
        assert_eq!(remote_staging_path(""), None);
        assert_eq!(remote_staging_path("/"), None);
        assert_eq!(remote_staging_path("/srv/"), None);
        assert_eq!(remote_staging_path("/srv/.."), None);
        assert_eq!(remote_staging_path("/srv/."), None);
    }

    #[test]
    fn percent_rounds_down_and_gives_up_on_unknown_totals() {
        assert_eq!(percent(0, 10), Some(0));
        assert_eq!(percent(5, 10), Some(50));
        assert_eq!(percent(10, 10), Some(100));
        // 远端长得比报的还快：夹到 100，不显示 120%。
        assert_eq!(percent(12, 10), Some(100));
        // total 未知：百分比没有意义。
        assert_eq!(percent(0, 0), None);
        assert_eq!(percent(4096, 0), None);
    }

    #[test]
    fn progress_lines_align_the_percentage_column() {
        assert_eq!(format_progress(5 * MB, 10 * MB), " 50%  5.0 MB / 10.0 MB");
        assert_eq!(format_progress(10 * MB, 10 * MB), "100%  10.0 MB / 10.0 MB");
        assert_eq!(format_progress(512, 1024), " 50%  512 B / 1.0 KB");
        assert_eq!(format_progress(4096, 0), "     4.0 KB");
    }

    #[test]
    fn throttle_reports_on_bytes_or_time_whichever_comes_first() {
        let t0 = Instant::now();
        let mut th = Throttle::new(t0);

        // 不到 1 MB、不到 200 ms：忍住。
        assert!(!th.should_report(64 * 1024, t0 + Duration::from_millis(50)));
        // 时间到了：报，并把基准挪过来。
        assert!(th.should_report(128 * 1024, t0 + Duration::from_millis(200)));
        // 刚报过，什么都没变：不重复报。
        assert!(!th.should_report(128 * 1024, t0 + Duration::from_millis(210)));
        // 字节够 1 MB：立刻报，不用等时间。
        assert!(th.should_report(128 * 1024 + MB, t0 + Duration::from_millis(220)));
        // 报过之后基准是新值：再涨 1 MB 才报。
        assert!(!th.should_report(128 * 1024 + MB, t0 + Duration::from_millis(230)));
        assert!(th.should_report(128 * 1024 + 2 * MB, t0 + Duration::from_millis(240)));
    }

    /// 长度相等但内容不同：旧实现会直接续传，新实现必须指出第一个不同的字节。
    #[tokio::test]
    async fn resume_checks_prefix_content_not_just_its_length() {
        let partial = &b"hello"[..];
        let source = &b"hellX"[..];
        assert_eq!(
            first_prefix_mismatch(&mut &partial[..], &mut &source[..], 5).await,
            Ok(Some(4)),
            "同样的 5 字节前缀，内容不同也要拒绝"
        );
        assert_eq!(
            first_prefix_mismatch(&mut &b"hello"[..], &mut &b"hello world"[..], 5).await,
            Ok(None),
            "前缀一致、源文件更长才是正常续传"
        );
        // 跨 CHUNK 边界也要逐块比，不能只看第一块。
        let long = vec![b'x'; CHUNK + 32];
        let mut changed = long.clone();
        changed[CHUNK + 7] = b'y';
        assert_eq!(
            first_prefix_mismatch(&mut &long[..], &mut &changed[..], (CHUNK + 32) as u64).await,
            Ok(Some((CHUNK + 7) as u64))
        );
    }

    #[tokio::test]
    async fn a_prefix_shorter_than_its_declared_length_is_an_error() {
        let err = first_prefix_mismatch(&mut &b"ab"[..], &mut &b"abcde"[..], 4)
            .await
            .expect_err("文件被改短了不该被当成一致");
        assert!(err.contains("比声明的"), "{err}");
    }

    #[test]
    fn prefix_mismatch_error_names_both_sides_and_the_length_only_trap() {
        let down = prefix_mismatch_message(Direction::Download, 10, "第 3 字节起不同".into());
        assert!(down.contains("本地") && down.contains("远端"), "{down}");
        assert!(down.contains("只比长度"), "得把判据写进用户可见语义：{down}");
        assert!(down.contains("--resume"), "{down}");

        let up = prefix_mismatch_message(Direction::Upload, 10, "第 3 字节起不同".into());
        assert!(up.contains("远端") && up.contains("本地"), "{up}");
        assert!(up.contains("只比长度"), "{up}");
    }
}
