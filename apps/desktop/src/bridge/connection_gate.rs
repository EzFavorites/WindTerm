//! accept 面的并发连接闸门（从 `control.rs` 按内聚边界拆出）。
//! 生产路径与测试均经 `control` 再导出访问，公开接口与行为不变。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// ---- 并发闸门（accept 面的 DoS 上限） ----

/// accept 面的并发连接闸门：一个原子计数 + 上限。
///
/// 这里刻意不用有界线程池：`serve_connection` 在认证后还会再 spawn 一个工作
/// 线程做读行/派发分离（ADR §4「断连即取消」），把它塞进池里需要重排整条
/// 取消链，成本远高于收益。计数 + 短认证超时 + 超限立即关连接已经把攻击面
/// （未认证连接占线程/内存）钉死：permit 覆盖连接从 accept 到结束的整个
/// 生命周期，包括认证阶段和认证后的工作线程，提前失败也会在 Drop 时归还。
#[derive(Debug)]
pub(crate) struct ConnectionGate {
    active: AtomicUsize,
    max: usize,
}

impl ConnectionGate {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            active: AtomicUsize::new(0),
            max,
        }
    }

    /// 拿到一格名额；已满则立刻返回 `None`，调用方应直接关连接、不 spawn。
    pub(crate) fn try_acquire(self: &Arc<Self>) -> Option<ConnectionPermit> {
        let mut current = self.active.load(Ordering::Relaxed);
        loop {
            if current >= self.max {
                return None;
            }
            match self.active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(ConnectionPermit {
                        gate: Arc::clone(self),
                    })
                }
                Err(seen) => current = seen,
            }
        }
    }

    /// 当前在册连接数（每个 permit 一条连接）。测试用它钉住「被拒连接不占 worker」。
    pub(crate) fn active(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }
}

/// 一格连接名额。连接线程（含 `serve_connection` 内部的工作线程）结束时归还。
pub(crate) struct ConnectionPermit {
    gate: Arc<ConnectionGate>,
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        // fetch_sub 不会下溢：permit 只由 try_acquire 成功路径构造，且只 drop 一次。
        self.gate.active.fetch_sub(1, Ordering::AcqRel);
    }
}
