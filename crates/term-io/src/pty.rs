//! A real pseudo-terminal.
//!
//! A conventional terminal runs its shell and its `ssh`/`telnet`/`nc`/`cu` clients
//! inside a QPtyDevice; this does the same job with `portable-pty`. A reader
//! thread drains the master into a **bounded** channel so the UI thread never
//! blocks on a busy shell and a flood of output cannot grow the heap without
//! limit: when the queue is full the reader stops reading, letting PTY kernel
//! backpressure apply to the child process. The master's writer is kept for
//! typed input.

use crate::error::SpawnError;
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use term_core::session::{Protocol, SessionConfig, SpawnPlan};
use term_core::term_type::from_term;
/// Bytes to pull out of the channel per frame, so a `find /` cannot stall paint.
const FRAME_BUDGET: usize = 256 * 1024;

/// 读线程一次 `read` 的上限；有界队列按块数计量，一块最多这么多字节。
const READ_CHUNK: usize = 16 * 1024;

/// 下行队列最多缓存多少块（最多 `DOWNSTREAM_CHUNKS * READ_CHUNK` = 1 MiB）。
///
/// 用 `sync_channel` 而不是无界 `mpsc`：队列满时读线程**阻塞在 send 上**，
/// 不再从 PTY master 读；master 的内核缓冲随后填满，子进程的 `write` 也跟着
/// 阻塞。背压因此落回内核，而不是无限堆到进程堆里。Supervisor 的 `drain()`
/// 仍是非阻塞的 `try_recv`，不会在持锁时等待 UI。
pub const DOWNSTREAM_CHUNKS: usize = 64;

/// A running session: the pty, the child, and the pipe from the reader thread.
pub struct PtySession {
    pub config: SessionConfig,
    master: Box<dyn MasterPty + Send>,
    writer: Option<Box<dyn Write + Send>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    receiver: Receiver<Vec<u8>>,
    /// 还没被 `drain()` 取走的块数（含读线程正阻塞在 send 上的那一块）。
    /// 只用于诊断 / 断言水位，实际背压由 `sync_channel` 的容量保证。
    queued: Arc<AtomicUsize>,
    /// Set once the reader thread sees end-of-file.
    pub eof: bool,
    pub exit_status: Option<String>,
    pub started: Instant,
    pub ended_at: Option<Instant>,
    /// `session.connectionTimeout`, in seconds; 0 = wait forever. Only enforced
    /// for remote sessions, after which the connect is aborted.
    connection_timeout: u32,
}

/// 状态文本 → 退出码。`" exited"` 是 0，`" exited with code N"` 是 N，
/// 其余（`" stopped"`、连接超时）没有退出码。
///
/// 生成与解析放在同一个文件里：状态文本是给人看的（状态栏那一行），
/// 退出码是给调用方判成败的数字——两处措辞必须一起改。
pub fn exit_code_of(status: &str) -> Option<i32> {
    let text = status.trim();
    if text == "exited" {
        return Some(0);
    }
    text.split("code ").nth(1)?.trim().parse().ok()
}

impl PtySession {
    /// Open a pty and start the program the session's plan describes.
    pub fn spawn(config: SessionConfig, cols: usize, rows: usize) -> Result<Self, SpawnError> {
        let plan = config.spawn_plan()?;
        Self::spawn_with(config, cols, rows, plan)
    }

    /// Same as `spawn`, but with an explicit plan. This is used for a direct
    /// one-shot command run: `/bin/sh -c <command>` needs no SessionConfig entry.
    pub fn spawn_with(
        config: SessionConfig,
        cols: usize,
        rows: usize,
        plan: SpawnPlan,
    ) -> Result<Self, SpawnError> {
        let (sender, receiver): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) =
            sync_channel(DOWNSTREAM_CHUNKS);
        let queued = Arc::new(AtomicUsize::new(0));

        let pty_system = portable_pty::native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows as u16,
                cols: cols as u16,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| SpawnError::Pty(e.to_string()))?;

        let mut cmd = match &plan {
            SpawnPlan::LocalShell => CommandBuilder::new_default_prog(),
            // 显式 shell 路径：整串作为一个程序名交给 OS（含空格的 Windows
            // 路径也不在这里拆）；本地 shell 仍然跑在这条 PTY 上。
            SpawnPlan::ShellProgram(path) => CommandBuilder::new(path),
            SpawnPlan::External(argv) => {
                if argv.is_empty() {
                    return Err(SpawnError::Program("没有可执行的程序（argv 为空）".to_string()));
                }
                let mut cmd = CommandBuilder::new(&argv[0]);
                cmd.args(&argv[1..]);
                cmd
            }
        };
        cmd.env("TERM", config.term.as_str());
        // COLORTERM 按会话终端类型的色深门控：0 / 4 / 8 色不设（父进程若设了
        // 要显式摘掉，否则会漏给子进程），256 色及以上设 truecolor。
        if from_term(&config.term).max_colours() >= 256 {
            cmd.env("COLORTERM", "truecolor");
        } else {
            cmd.env_remove("COLORTERM");
        }
        if let Ok(lang) = std::env::var("LANG") {
            cmd.env("LANG", lang);
        } else {
            cmd.env("LANG", "en_US.UTF-8");
        }
        // 本地 Shell 的启动工作目录。空串沿用当前目录（仍留作占位）。
        if config.protocol == Protocol::Shell && !config.working_dir.trim().is_empty() {
            cmd.cwd(config.working_dir.trim());
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| SpawnError::Program(format!("{}: {e}", describe(&plan))))?;
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| SpawnError::Pty(e.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| SpawnError::Pty(e.to_string()))
            .ok();

        let thread_queued = Arc::clone(&queued);
        std::thread::spawn(move || pump(reader, sender, thread_queued));

        Ok(Self {
            connection_timeout: config.connection_timeout,
            config,
            master: pair.master,
            writer,
            child,
            receiver,
            queued,
            eof: false,
            exit_status: None,
            started: Instant::now(),
            ended_at: None,
        })
    }

    /// Everything the shell has written since the last call, capped per frame.
    pub fn drain(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while out.len() < FRAME_BUDGET {
            match self.receiver.try_recv() {
                Ok(chunk) => {
                    self.queued.fetch_sub(1, Ordering::SeqCst);
                    out.extend_from_slice(&chunk);
                }
                Err(_) => {
                    self.eof = true;
                    break;
                }
            }
        }
        out
    }

    /// 下行队列当前水位（还没被 `drain()` 取走的块数）。
    ///
    /// 读线程在 send 前登记，所以这个数最多是 `DOWNSTREAM_CHUNKS + 1`：
    /// 多出来的那一块正卡在满队列的 send 上——也就是背压生效的位置。
    pub fn queued_chunks(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    pub fn send(&mut self, bytes: &[u8]) {
        let Some(writer) = self.writer.as_mut() else {
            return;
        };
        if writer.write_all(bytes).is_ok() {
            let _ = writer.flush();
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.resize_px(cols, rows, term_core::pixel::CellPixels::UNKNOWN);
    }

    /// 带 cell 像素的 resize：像素同时写进 `ws_xpixel` / `ws_ypixel`。
    ///
    /// 不知道像素时仍然要写一次（行列必须生效），像素位填 0 —— 那是
    /// `TIOCSWINSZ` 的「未提供」约定，与「写成 1×1」是两回事。
    pub fn resize_px(&mut self, cols: usize, rows: usize, cell: term_core::pixel::CellPixels) {
        let (pw, ph) = if cell.is_known() {
            // 文本区像素 = 列数 × 单格宽。**不是**窗口像素：PTY 这一层只知道
            // 文本区，边框与标题栏不在它的语义里。
            (
                (cols as u32 * cell.width as u32).min(u16::MAX as u32) as u16,
                (rows as u32 * cell.height as u32).min(u16::MAX as u32) as u16,
            )
        } else {
            (0, 0)
        };
        let _ = self.master.resize(PtySize {
            rows: rows as u16,
            cols: cols as u16,
            pixel_width: pw,
            pixel_height: ph,
        });
    }

    /// Poll the child; records the exit status the first time it is gone.
    pub fn poll(&mut self) -> Option<String> {
        if self.exit_status.is_some() {
            return self.exit_status.clone();
        }
        // `session.connectionTimeout`: give a remote session this long to connect
        // before aborting it, the way a conventional connect dialog does.
        if self.connection_timeout > 0
            && self.config.protocol != term_core::session::Protocol::Shell
            && self.started.elapsed() >= Duration::from_secs(self.connection_timeout as u64)
        {
            self.exit_status = Some(" connection timed out".to_string());
            self.ended_at = Some(Instant::now());
            let _ = self.child.kill();
            return self.exit_status.clone();
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                let text = match status.exit_code() {
                    0 => " exited".to_string(),
                    code => format!(" exited with code {code}"),
                };
                self.exit_status = Some(text);
                self.ended_at = Some(Instant::now());
                self.exit_status.clone()
            }
            Ok(None) => None,
            Err(_) => {
                self.exit_status = Some(" stopped".to_string());
                self.ended_at = Some(Instant::now());
                self.exit_status.clone()
            }
        }
    }

    pub fn finished(&self) -> bool {
        self.exit_status.is_some()
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        // A terminal window that closes takes its shell with it, as in the
        // original: closing the tab sends SIGHUP through the master.
        let _ = self.child.kill();
    }
}

/// Reader thread body: copy the master until it reports end-of-file.
///
/// `send` 在队列满时阻塞：本线程随即停止读 master，PTY 内核缓冲填满后子进程
/// 写阻塞，形成真正的端到端背压。会话被丢弃时接收端消失，阻塞的 send 会
/// 立刻返回 Err，线程不会挂死。
fn pump(mut reader: Box<dyn Read + Send>, sender: SyncSender<Vec<u8>>, queued: Arc<AtomicUsize>) {
    let mut buf = [0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let chunk = buf[..n].to_vec();
                // 在 send 前登记：满队列时这块正阻塞在 send 上，也要计入水位。
                queued.fetch_add(1, Ordering::SeqCst);
                if sender.send(chunk).is_err() {
                    queued.fetch_sub(1, Ordering::SeqCst);
                    break;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn describe(plan: &SpawnPlan) -> String {
    match plan {
        SpawnPlan::LocalShell => "$SHELL".to_string(),
        SpawnPlan::ShellProgram(path) => path.clone(),
        SpawnPlan::External(argv) => argv.first().cloned().unwrap_or_default(),
    }
}

/// How long to keep a finished session's screen on screen before dropping it.
pub const DEAD_SESSION_GRACE: Duration = Duration::from_secs(30);
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_command_becomes_an_explicit_program_plan() {
        let mut cfg = SessionConfig::new(Protocol::Shell);
        cfg.shell_command = "/bin/sh".to_string();
        assert!(
            matches!(cfg.spawn_plan().expect("Shell 计划总能构造"), SpawnPlan::ShellProgram(p) if p == "/bin/sh")
        );
        // 两侧空白按「没填路径」的同一口径裁掉，但内核仍是显式路径。
        cfg.shell_command = "  /bin/zsh  ".to_string();
        assert!(
            matches!(cfg.spawn_plan().expect("Shell 计划总能构造"), SpawnPlan::ShellProgram(p) if p == "/bin/zsh")
        );
    }

    #[test]
    fn a_blank_shell_command_keeps_the_system_shell_plan() {
        let mut cfg = SessionConfig::new(Protocol::Shell);
        assert!(matches!(cfg.spawn_plan().expect("Shell 计划总能构造"), SpawnPlan::LocalShell));
        cfg.shell_command = "   ".to_string();
        assert!(matches!(cfg.spawn_plan().expect("Shell 计划总能构造"), SpawnPlan::LocalShell));
    }

    #[cfg(unix)]
    #[test]
    fn an_explicit_shell_program_starts_that_program_not_the_login_shell() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::SystemTime;

        // 探针脚本比 `$0` 更硬：只有真的按 shell_command 里的路径 exec，才会
        // 打出这个一次性标记和脚本自身的 `$0`；落到登录 shell 上则什么都没有。
        let marker = "WINDTERM_EXPLICIT_SHELL_PROGRAM_7F3A";
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("系统时钟不早于 epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "windterm-shell-program-{}-{nanos}.sh",
            std::process::id()
        ));
        std::fs::write(
            &path,
            format!("#!/bin/sh\nprintf '%s:%s\\n' {marker} \"$0\"\n"),
        )
        .expect("探针脚本写盘");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("探针脚本可执行");

        let mut cfg = SessionConfig::new(Protocol::Shell);
        cfg.shell_command = path.to_string_lossy().to_string();
        let mut session = PtySession::spawn(cfg, 80, 24).expect("显式 shell 计划能起 PTY");
        let mut text = String::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            text.push_str(&String::from_utf8_lossy(&session.drain()));
            if text.contains(marker) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        session.kill();
        let _ = std::fs::remove_file(&path);

        assert!(text.contains(marker), "没有跑显式脚本，实际输出：{text:?}");
        assert!(
            text.contains(&path.to_string_lossy().to_string()),
            "$0 不是 shell_command 里的路径：{text:?}"
        );
    }

    #[test]
    fn a_default_shell_session_still_spawns_after_the_plan_change() {
        let mut session = PtySession::spawn(SessionConfig::new(Protocol::Shell), 80, 24)
            .expect("无 shell_command 的会话照旧能起");
        assert!(session.poll().is_none(), "刚起来的本地 shell 不该立刻退出");
        session.kill();
    }

    #[test]
    fn a_clean_exit_has_no_code_in_the_text() {
        assert_eq!(exit_code_of(" exited"), Some(0));
        assert_eq!(exit_code_of("exited "), Some(0));
    }

    #[test]
    fn a_failing_exit_carries_its_number() {
        assert_eq!(exit_code_of(" exited with code 2"), Some(2));
        assert_eq!(exit_code_of(" exited with code 130"), Some(130));
    }

    #[test]
    fn stopping_or_timing_out_has_no_exit_code() {
        assert_eq!(exit_code_of(" stopped"), None);
        assert_eq!(exit_code_of(" connection timed out"), None);
        assert_eq!(exit_code_of(""), None);
    }
}
