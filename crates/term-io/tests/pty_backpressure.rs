//! PTY 下行背压的进程内集成测试。
//!
//! 用一条 `/bin/sh -c 'seq 1 N'` 造高速输出，故意**先不 drain**，等有界队列
//! 灌满、读线程阻塞在 send 上；断言水位不再增长（背压已传到 PTY / 子进程），
//! 然后恢复消费，逐行校验字节完整且顺序不变。

#![cfg(unix)]

use std::thread;
use std::time::{Duration, Instant};

use term_core::session::{Protocol, SessionConfig, SpawnPlan};
use term_io::pty::{PtySession, DOWNSTREAM_CHUNKS};

/// 所有等待的硬上界：拿不到就 fail-fast，不让测试挂死。
const BUDGET: Duration = Duration::from_secs(30);

#[test]
fn downstream_queue_is_bounded_and_delivery_resumes_in_order() {
    const LINES: usize = 300_000;
    let plan = SpawnPlan::External(vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        format!("seq 1 {LINES}"),
    ]);
    let mut session = PtySession::spawn_with(SessionConfig::new(Protocol::Shell), 80, 24, plan)
        .expect("本地 seq 会话能起 PTY");

    // 慢消费：完全不 drain，等读线程把队列灌满并卡在 send 上。
    let deadline = Instant::now() + BUDGET;
    while session.queued_chunks() < DOWNSTREAM_CHUNKS && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        session.queued_chunks() >= DOWNSTREAM_CHUNKS,
        "队列没灌满，无法验证背压；当前水位 {}",
        session.queued_chunks()
    );

    // 继续放着不消费：水位不能无限长，最多是「满队列 + 正阻塞的一块」。
    let high = session.queued_chunks();
    thread::sleep(Duration::from_millis(300));
    assert!(
        session.queued_chunks() <= high + 1,
        "慢消费期间水位还在涨：{high} → {}",
        session.queued_chunks()
    );
    assert!(
        session.queued_chunks() <= DOWNSTREAM_CHUNKS + 1,
        "下行队列超出上界：{} > {}",
        session.queued_chunks(),
        DOWNSTREAM_CHUNKS + 1
    );

    // 恢复消费，收到最后一行；PTY 的 ONLCR 会把 \n 变成 \r\n，用 lines() 抹平。
    let mut text = String::new();
    let deadline = Instant::now() + BUDGET;
    while text.lines().count() < LINES && Instant::now() < deadline {
        let chunk = session.drain();
        if chunk.is_empty() {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        assert!(
            chunk.len() <= 256 * 1024 + 16 * 1024,
            "单帧不该超过 FRAME_BUDGET 加一块：{}",
            chunk.len()
        );
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(
        Instant::now() < deadline,
        "恢复消费后超时，只收到 {} 行",
        text.lines().count()
    );

    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), LINES, "背压不能丢输出行");
    // PTY 的 ONLCR 把 \n 变成 \r\n（有时帧边界附近会多留一个 \r），
    // 校验的是数字序列本身，行尾回车不算内容。
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(
            line.trim_end_matches('\r'),
            (i + 1).to_string(),
            "第 {i} 行错乱/丢失"
        );
    }

    // 队列最终排空，读线程随子进程退出收摊。
    let deadline = Instant::now() + BUDGET;
    while session.queued_chunks() > 0 && Instant::now() < deadline {
        let _ = session.drain();
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(session.queued_chunks(), 0, "消费恢复后队列应排空");
    session.kill();
}
