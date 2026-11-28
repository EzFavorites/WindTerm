//! 传输层：一行一个 JSON 的 stdio 管道。
//!
//! 承接点只有一个函数 [`serve_stdio`]，它做的事只有三件：读一行、交给
//! [`crate::jsonrpc::dispatch`]、该回就回一行并 flush。**协议规则一条都不在
//! 这里**——这样「为什么这个输入得到这个答案」永远只需要读 `jsonrpc.rs`。
//!
//! # 本模块的范围：只做 stdio
//!
//! - **不开 TCP / WebSocket**。stdio 已经能证明「外部进程用同一套能力面办事」
//!   这个 S-c 的验收口径。前台 TCP loopback 控制端点（默认 47653 /
//!   `WINDTERM_CONTROL_PORT`）及其 0600 key 文件 + HMAC 挑战准入、锁屏门
//!   由应用层实现（ADR-0030）；本模块只负责管道本身，不重复那层。
//! - **不做 token / 不做锁屏拒绝**。判定在前台应用层；`ErrorKind::Locked` 的分类
//!   （`-32003`）在本模块仍然占位，线上形状不变。
//! - **不并发**。一条管道 = 一条串行的事实流。并发要靠多进程，不靠线程池。
//!
//! # 健壮性口径
//!
//! - 非法行回一个 `id: null` 的 ParseError，**不中断**：stdio 上写坏一行
//!   不该把整条管道打死（那会让「脚本里少个逗号」变成「桥接挂了」）。
//! - 读到 EOF 正常返回 `Ok(())`：EOF 是客户端关掉了管道，不是错误。
//! - 只有**写**失败才返回 `Err`：那时候对端已经听不见了，再循环下去毫无意义。

use std::io::{self, BufRead, Read, Write};
use std::sync::{mpsc, Arc};
use std::thread;

use term_core::contract::Surface;

use crate::jsonrpc::dispatch;

/// 单行上限。JSON-RPC 的一条请求不该有 1 MiB——真到了，不是脚本把整个文件
/// 塞进 `write` 的参数，就是对面在拿「永不换行的字节流」撑内存。
///
/// 有上限之后超长行的处理方式是**丢弃到行尾 + 回一个 ParseError**，而不是
/// 断开管道：stdio 那一侧的调用方可能是编辑器插件，断一次就再也不重连了。
const MAX_LINE_BYTES: u64 = 1024 * 1024;

/// 丢掉当前行剩下的字节（只消费、不累积），用于超长行之后的重新对齐。
fn skip_to_newline<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        match buf.iter().position(|&b| b == b'\n') {
            Some(at) => {
                reader.consume(at + 1);
                return Ok(());
            }
            None => {
                let len = buf.len();
                reader.consume(len);
            }
        }
    }
}

/// 在 stdio 上服务一个 [`Surface`]，直到 `reader` 返回 EOF。
///
/// `reader` / `writer` 是泛型：生产用 `stdin().lock()` / `stdout()`，
/// 测试用 `Cursor` 与 `Vec<u8>`，端到端测试用子进程的管道——同一份代码，
/// 三种挂法，不必为测试在生产路径上留 if。
///
/// 回包严格是**一行一个 JSON**（`\n` 结尾，写完立即 flush）：不加分隔符、
/// 不整形、不缩进。客户端可以放心用 `readline()`。
pub fn serve_stdio<R: BufRead, W: Write>(
    surface: &dyn Surface,
    mut reader: R,
    writer: &mut W,
) -> io::Result<()> {
    let mut line = String::new();
    loop {
        match read_capped_line(&mut reader, &mut line)? {
            LineRead::Eof => return Ok(()),
            LineRead::TooLong => {
                // 空串一定解析失败 → ParseError（`id: null`），管道继续服务下一条。
                if let Some(reply) = dispatch(surface, "") {
                    write_reply(writer, &reply)?;
                }
            }
            LineRead::Line => {
                // 行尾归一：`\n` 与 `\r\n` 都剥掉，管道里不该留 CR。
                let text = line.trim_end_matches('\n').trim_end_matches('\r');
                if let Some(reply) = dispatch(surface, text) {
                    write_reply(writer, &reply)?;
                }
                // `None` = 通知 / 全是通知的批量：一个字节都不回（协议规定）。
            }
        }
    }
}

/// 带硬上限地读一行，结果分三档。读行逻辑被 [`serve_stdio`] 与
/// [`serve_stdio_cancellable`] 共用：两家对「一行」的定义必须一字不差，
/// 否则「同一份协议两条路径」就成了空话。
enum LineRead {
    Eof,
    /// 没吃到换行又顶到上限：调用方负责丢行尾 + 回 ParseError。
    TooLong,
    Line,
}

fn read_capped_line<R: BufRead>(reader: &mut R, line: &mut String) -> io::Result<LineRead> {
    line.clear();
    // `take` 让 `read_line` 最多只吃到 `MAX_LINE_BYTES`，剩下的字节留在
    // reader 里（由 `skip_to_newline` 丢掉）——对面一直不发换行最多占 1 MiB。
    let read = {
        let mut limited = (&mut *reader).take(MAX_LINE_BYTES);
        limited.read_line(line)?
    };
    if read == 0 {
        return Ok(LineRead::Eof);
    }
    if !line.ends_with('\n') && read as u64 == MAX_LINE_BYTES {
        skip_to_newline(reader)?;
        return Ok(LineRead::TooLong);
    }
    Ok(LineRead::Line)
}

/// 严格一行一个 JSON：`\n` 结尾，写完立即 flush，绝不写任何日志 / 分隔符。
fn write_reply<W: Write>(writer: &mut W, reply: &str) -> io::Result<()> {
    writer.write_all(reply.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// 对端断开时宿主想做的事（翻取消令牌、释放阻塞的 wait/read）。
///
/// `term-bridge` 的运行时依赖表钉死只有 `term-core` + `serde_json`，不能依赖
/// `term-script` 的具体 `CancelToken`；于是这里只暴露一个「断连了」的钩子，
/// 由宿主把「翻我的令牌」这一步注进来。回调必须幂等（EOF 与写失败都会触发）。
pub type DisconnectHook = Arc<dyn Fn() + Send + Sync>;

/// 读线程交给派发线程的一格。超长行走专门分支：回 parse_error 后继续下一条
/// （与 [`serve_stdio`] 同口径，不因为对面写坏一行就把整条管道打死）。
enum RequestLine {
    Line(String),
    TooLong,
}

/// 任意退出路径都翻一次断连钩子。
///
/// 放在 drop 上，而不是在几个 `return` 处手工调用：新增提前返回的路径也自动
/// 满足「断连即取消」，不会因为漏写一个分支重新长出 30 秒的超时黑洞。
struct CancelOnDrop(DisconnectHook);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// 读线程：只负责读行，看到 EOF / IO 错误就退出（退出时 [`CancelOnDrop`] 翻钩子）。
///
/// 与派发分线程是「断连即取消」的结构前提：如果读行和 `dispatch` 同线程，
/// 一条 `wait` 把它卡住之后就再也看不见对端 EOF，取消令牌永远等不到信号。
fn pump_lines<R: BufRead>(mut reader: R, tx: mpsc::Sender<RequestLine>) -> io::Result<()> {
    let mut line = String::new();
    loop {
        match read_capped_line(&mut reader, &mut line)? {
            LineRead::Eof => return Ok(()),
            LineRead::TooLong => {
                if tx.send(RequestLine::TooLong).is_err() {
                    return Ok(());
                }
            }
            LineRead::Line => {
                // 读线程立刻回到 `read_line`，让 EOF 能被独立观察到；派发不在这里做。
                if tx.send(RequestLine::Line(std::mem::take(&mut line))).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// 派发线程（本函数调用线程）：串行地取行 → `dispatch` → 回包，一行一个 JSON。
fn dispatch_lines<W: Write>(
    surface: &dyn Surface,
    rx: mpsc::Receiver<RequestLine>,
    writer: &mut W,
) -> io::Result<()> {
    for request in rx {
        match request {
            RequestLine::TooLong => {
                if let Some(reply) = dispatch(surface, "") {
                    write_reply(writer, &reply)?;
                }
            }
            RequestLine::Line(text) => {
                let text = text.trim_end_matches('\n').trim_end_matches('\r');
                if let Some(reply) = dispatch(surface, text) {
                    write_reply(writer, &reply)?;
                }
            }
        }
    }
    Ok(())
}

/// 可取消版的 [`serve_stdio`]：读行与派发分线程，EOF / IO 错误立即回调
/// `on_disconnect`，让宿主翻令牌、唤醒正卡在 `wait` / `read` 里的派发线程。
///
/// 协议与 [`serve_stdio`] 完全相同（同一份 [`dispatch`]、同样的 id 回显 /
/// 通知不回包 / 错误三元组）；stdout 仍然只有纯 JSON 流，一个日志字节都不写。
/// 读线程一发现 EOF 就翻钩子并丢掉通道；派发线程被取消后走完剩余队列自然结束，
/// 再 `join` 读线程收尾——不会滞留在 30 秒的 `timeout_ms` 上。
pub fn serve_stdio_cancellable<R, W, F>(
    surface: &dyn Surface,
    reader: R,
    writer: &mut W,
    on_disconnect: F,
) -> io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
    F: Fn() + Send + Sync + 'static,
{
    let hook: DisconnectHook = Arc::new(on_disconnect);
    let (tx, rx) = mpsc::channel::<RequestLine>();

    let reader_hook = Arc::clone(&hook);
    let reader_thread = thread::spawn(move || {
        // EOF / IO 错误 / 派发线程提前结束导致通道关闭，都会走到这里翻钩子。
        let _on_exit = CancelOnDrop(reader_hook);
        pump_lines(reader, tx)
    });

    // 派发留在本线程：surface 与 writer 都是借用，不必要求 'static。
    // 任何退出路径（写失败 / 读线程断连 / 正常 EOF）都翻钩子，不让阻塞原语掉队。
    let _on_exit = CancelOnDrop(hook);
    let result = dispatch_lines(surface, rx, writer);
    let _ = reader_thread.join();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SurfaceError;
    use serde_json::{json, Value};
    use std::io::{BufReader, Cursor};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    struct Echo;

    impl Surface for Echo {
        fn call(&self, method: &str, _params: &Value) -> Result<Value, SurfaceError> {
            match method {
                "session_list" => Ok(json!({"sessions": []})),
                "boom" => Err(SurfaceError::internal("后端起不来了")),
                other => Err(SurfaceError::method_not_found(format!("未知方法 {other}"))),
            }
        }
    }

    fn serve(input: &str) -> String {
        let mut out = Vec::new();
        let mut reader = Cursor::new(input.as_bytes().to_vec());
        serve_stdio(&Echo, &mut reader, &mut out).expect("stdio 服务不该失败");
        String::from_utf8(out).expect("回包是 UTF-8")
    }

    #[test]
    fn each_request_gets_exactly_one_line() {
        let out = serve(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session_list\"}\n\
             {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"session_list\"}\n",
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "一条请求一行回包，实际：{out}");
        for (index, line) in lines.iter().enumerate() {
            let value: Value = serde_json::from_str(line).expect("每行都是合法 JSON");
            assert_eq!(value["id"], index + 1);
            assert_eq!(value["result"], json!({"sessions": []}));
        }
        assert!(out.ends_with('\n'), "最后一行也要换行结尾");
    }

    #[test]
    fn a_bad_line_does_not_kill_the_pipe() {
        // 中间夹一行写坏的：前后两条正常请求仍然要回包。
        let out = serve(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session_list\"}\n\
             {oops\n\
             {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"session_list\"}\n",
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "坏行也要回一条 ParseError，实际：{out}");
        let bad: Value = serde_json::from_str(lines[1]).expect("合法 JSON");
        assert_eq!(bad["error"]["kind"], "parse_error");
        assert!(bad["id"].is_null());
        let last: Value = serde_json::from_str(lines[2]).expect("合法 JSON");
        assert_eq!(last["id"], 2);
        assert!(last.get("result").is_some(), "坏行之后管道仍能用");
    }

    /// 超长行（无换行）必须被截断丢弃，而不是无界吃内存；且管道要能继续服务。
    ///
    /// 这是 stdio 侧的对端可控路径：写一个永不换行的字节流就能把
    /// `read_line` 撑到 OOM。上限生效后，最多占 `MAX_LINE_BYTES`，
    /// 回一条 ParseError，后面的正常请求照常处理。
    #[test]
    fn an_oversized_line_is_dropped_and_the_pipe_keeps_serving() {
        let mut input: Vec<u8> = vec![b'x'; MAX_LINE_BYTES as usize + 64];
        input.push(b'\n');
        input.extend_from_slice(
            b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"session_list\"}\n",
        );

        let mut out = Vec::new();
        serve_stdio(&Echo, Cursor::new(input), &mut out).expect("管道应正常收场");
        let text = String::from_utf8(out).expect("回包是 UTF-8");
        let lines: Vec<&str> = text.lines().collect();

        assert_eq!(lines.len(), 2, "超长行一条错误 + 后续一条正常，实际：{text}");
        let bad: Value = serde_json::from_str(lines[0]).expect("合法 JSON");
        assert_eq!(bad["error"]["kind"], "parse_error");
        assert!(bad["id"].is_null(), "超长行的 id 无法解析，只能是 null");
        let last: Value = serde_json::from_str(lines[1]).expect("合法 JSON");
        assert_eq!(last["id"], 9, "超长行之后的请求必须照常处理");
    }

    #[test]
    fn crlf_and_blank_lines_are_handled_without_panicking() {
        // CRLF 来自 Windows 侧管道；空行是脚本拼接时最常见的噪声。
        // 两者都不能让服务崩掉，空行按 ParseError 如实回报。
        let out = serve("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session_list\"}\r\n\r\n");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "实际：{out}");
        let first: Value = serde_json::from_str(lines[0]).expect("合法 JSON");
        assert_eq!(first["id"], 1, "CRLF 必须被剥掉，否则 JSON 末尾多一个 CR");
        let second: Value = serde_json::from_str(lines[1]).expect("合法 JSON");
        assert_eq!(second["error"]["kind"], "parse_error");
    }

    #[test]
    fn notifications_produce_no_output_at_all() {
        let out = serve("{\"jsonrpc\":\"2.0\",\"method\":\"session_list\"}\n");
        assert_eq!(out, "", "通知不回包，一个字节都不该出现：{out}");
    }

    #[test]
    fn eof_ends_the_loop_cleanly() {
        let mut out = Vec::new();
        let mut reader = Cursor::new(Vec::new());
        serve_stdio(&Echo, &mut reader, &mut out).expect("空输入 = 立刻 EOF");
        assert!(out.is_empty());
    }

    #[test]
    fn an_error_reply_carries_the_kind_over_the_wire() {
        let out = serve("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"boom\"}\n");
        let value: Value = serde_json::from_str(out.lines().next().expect("有回包")).expect("合法 JSON");
        assert_eq!(value["error"]["code"], -32603);
        assert_eq!(value["error"]["kind"], "internal");
        assert_eq!(value["error"]["message"], "后端起不来了");
    }

    #[test]
    fn a_failing_writer_surfaces_as_an_error_instead_of_looping() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "对端已关"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut reader = Cursor::new(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"session_list\"}\n".to_vec(),
        );
        let err = serve_stdio(&Echo, &mut reader, &mut Broken).expect_err("写失败要上报");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    // ── 断连即取消：EOF 必须唤醒正在阻塞的派发 ────────────────────────────

    /// 先吐一条请求行，然后**阻塞**直到测试放行 EOF。这样能保证派发线程真的
    /// 已经卡在 `wait` 里，取消的是「正在阻塞」的等待，而不是抢跑的假阳性。
    struct GatedReader {
        first: Vec<u8>,
        offset: usize,
        eof_gate: mpsc::Receiver<()>,
    }

    impl Read for GatedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.offset < self.first.len() {
                let n = (self.first.len() - self.offset).min(buf.len());
                buf[..n].copy_from_slice(&self.first[self.offset..self.offset + n]);
                self.offset += n;
                return Ok(n);
            }
            // 第二段读一直挂着，放行后返回 0 = EOF。
            match self.eof_gate.recv() {
                Ok(()) | Err(_) => Ok(0),
            }
        }
    }

    /// 一个 `wait` 会阻塞到「断连钩子」翻旗的假后端。
    struct BlockingWaitSurface {
        entered: mpsc::Sender<()>,
        release: Arc<AtomicBool>,
        observed: Arc<AtomicBool>,
    }

    impl Surface for BlockingWaitSurface {
        fn call(&self, method: &str, _params: &Value) -> Result<Value, SurfaceError> {
            if method != "wait" {
                return Err(SurfaceError::method_not_found(format!("未知方法 {method}")));
            }
            let _ = self.entered.send(());
            let start = Instant::now();
            while !self.release.load(Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(5) {
                    // 安全阀：没被取消也不要把测试套件挂死。
                    return Err(SurfaceError::internal("wait 没等到断连取消"));
                }
                thread::sleep(Duration::from_millis(2));
            }
            self.observed.store(true, Ordering::SeqCst);
            Ok(json!({ "text_upto": "done" }))
        }
    }

    #[test]
    fn eof_unblocks_a_pending_dispatch_long_before_its_timeout() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (eof_tx, eof_rx) = mpsc::channel();
        let release = Arc::new(AtomicBool::new(false));
        let observed = Arc::new(AtomicBool::new(false));
        let surface = BlockingWaitSurface {
            entered: entered_tx,
            release: Arc::clone(&release),
            observed: Arc::clone(&observed),
        };
        let request = b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"wait\",\"params\":{}}\n".to_vec();
        let reader = BufReader::new(GatedReader {
            first: request,
            offset: 0,
            eof_gate: eof_rx,
        });
        let on_disconnect = {
            let flag = Arc::clone(&release);
            move || flag.store(true, Ordering::SeqCst)
        };

        let worker = thread::spawn(move || {
            let mut out = Vec::new();
            serve_stdio_cancellable(&surface, reader, &mut out, on_disconnect)
                .expect("EOF 收场不该返回 IO 错误");
            out
        });

        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("派发线程必须已进入 wait");
        // 再等一会儿，确保它彻底卡住后才放行 EOF。
        thread::sleep(Duration::from_millis(30));
        let started = Instant::now();
        eof_tx.send(()).expect("放行 reader EOF");
        let out = worker.join().expect("EOF 后桥接必须收场");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "断连取消必须远早于 30s 的 wait 上限：{:?}",
            started.elapsed()
        );
        assert!(observed.load(Ordering::SeqCst), "wait 必须看见断连取消");

        // stdout 仍是纯 JSON 流：一行、id 回显、没有日志字节。
        let text = String::from_utf8(out).expect("回包是 UTF-8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "stdout 只能有一行 JSON：{text}");
        let value: Value = serde_json::from_str(lines[0]).expect("合法 JSON");
        assert_eq!(value["id"], 7, "id 必须回显");
        assert_eq!(value["result"]["text_upto"], "done");
    }
}
