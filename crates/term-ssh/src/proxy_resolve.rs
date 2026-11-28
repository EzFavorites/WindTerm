//! 连接链的第一段解析：DNS 必须阻塞在有界的工作线程上，不能钉住 async worker。

use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::error::SshError;

/// `connect_timeout = 0` 的语义是「不设超时」。但 `tokio::time::timeout(0, …)`
/// 是**立刻超时**——不统一映射的话，用户在表单里填 0 会在第一跳就失败。
/// 所有阶段（TCP / 代理协商 / KEX / 开通道）都经这里换算成一个长兜底，
/// 认证阶段另有自己的 120 秒下限（见 `handshake`）。
pub(crate) const NO_TIMEOUT_FALLBACK: Duration = Duration::from_secs(120);

/// 每段共用的超时换算：0 映射成兜底值，其余原样返回。
pub(crate) fn stage_timeout(timeout: Duration) -> Duration {
    if timeout.is_zero() {
        NO_TIMEOUT_FALLBACK
    } else {
        timeout
    }
}

/// 主机 + 端口 → 一个具体地址。DNS 失败与「连上了但被拒」是两类错误。
pub(crate) fn resolve_host(host: &str, port: u16) -> Result<SocketAddr, SshError> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| SshError::Resolve(format!("{host}:{port} —— {e}")))?
        .next()
        .ok_or_else(|| SshError::Resolve(format!("{host} 没有解析出任何地址")))
}

/// 在途 DNS 任务的全局上限。
///
/// `tokio::time::timeout` 只能让**等待**提前结束，撤销不了已经交给 blocking
/// 池的 `getaddrinfo`：超时后那条线程仍会卡到 libc 自己返回。把名额随任务一起
/// 移动，就能让「还在跑的解析」始终占着名额——既限制了在途数量，也不会因为
/// 超时把名额错放出去、让下一条解析挤进已经饱和的池子。
const MAX_IN_FLIGHT_DNS: usize = 8;
static DNS_SLOTS: Semaphore = Semaphore::const_new(MAX_IN_FLIGHT_DNS);

/// 带预算的解析：`getaddrinfo` 是阻塞调用，直接放在 async 线程里会把整条
/// 连接链钉住（DNS 卡住时连 `connect_timeout` 都没机会生效）。搬进
/// `spawn_blocking` 再套一层超时，时间到就返回 `Resolve`。
pub(crate) async fn resolve_host_async(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<SocketAddr, SshError> {
    resolve_with_slots(host, port, timeout, &DNS_SLOTS, |h, p| resolve_host(&h, p)).await
}

/// 名额 + 任务 + 超时三者放在一起，测试可以传自己的 `Semaphore` 与可控的
/// 阻塞闭包，不必占用全局名额或真的去卡 DNS。
async fn resolve_with_slots<F>(
    host: &str,
    port: u16,
    timeout: Duration,
    slots: &'static Semaphore,
    resolve: F,
) -> Result<SocketAddr, SshError>
where
    F: FnOnce(String, u16) -> Result<SocketAddr, SshError> + Send + 'static,
{
    let owned = host.to_string();
    // 先拿名额再 spawn：名额跟着任务走，`await_resolve` 超时只是丢掉
    // `JoinHandle`，任务还在跑、名额仍被占——这才是准确的「在途」记账。
    let permit = match tokio::time::timeout(timeout, slots.acquire()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(e)) => {
            return Err(SshError::Resolve(format!(
                "{host}:{port} —— DNS 名额获取失败：{e}"
            )));
        }
        Err(_) => {
            return Err(SshError::Resolve(format!(
                "{host}:{port} —— {timeout:?} 内拿不到 DNS 名额（在途解析已达上限）"
            )));
        }
    };
    let task = tokio::task::spawn_blocking(move || {
        let _in_flight = permit;
        resolve(owned, port)
    });
    await_resolve(host, port, timeout, task).await
}

/// 等解析任务但预算有界。单独抽出来是为了让「超时」分支能在单测里用一条
/// 保证不返回的 future 钉住——直接拿 `Duration::ZERO` 去赌本机 DNS 没跑完
/// 是会 flaky 的（回环解析有时真的能抢在计时器之前完成）。
///
/// **超时不会取消任务**：`JoinHandle` 被丢弃，blocking 线程仍跑到
/// `getaddrinfo` 自己返回；它持有的名额也到那一刻才释放（见上）。
async fn await_resolve(
    host: &str,
    port: u16,
    timeout: Duration,
    task: tokio::task::JoinHandle<Result<SocketAddr, SshError>>,
) -> Result<SocketAddr, SshError> {
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => Err(SshError::Resolve(format!(
            "{host}:{port} —— DNS 工作线程退出：{e}"
        ))),
        Err(_) => Err(SshError::Resolve(format!(
            "{host}:{port} —— {timeout:?} 内没有解析出地址"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_stage_timeout_never_means_an_immediate_timeout() {
        assert_eq!(stage_timeout(Duration::ZERO), NO_TIMEOUT_FALLBACK);
        assert_eq!(stage_timeout(Duration::from_secs(5)), Duration::from_secs(5));
    }

    /// 用一条确定不返回的 future 钉住超时分支：DNS 卡住时必须在预算内
    /// 得到 Resolve 错误，而不是把整条连接链永久挂住。
    #[tokio::test]
    async fn dns_resolution_is_bounded_by_the_stage_timeout() {
        let stuck = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok("127.0.0.1:22".parse().unwrap())
        });
        let expired = await_resolve("example.com", 22, Duration::from_millis(30), stuck)
            .await
            .expect_err("预算一到必须返回，不能跟着解析一起卡住");
        assert!(matches!(expired, SshError::Resolve(_)), "{expired:?}");
        assert!(expired.to_string().contains("没有解析出地址"), "{expired}");

        let ok = resolve_host_async("127.0.0.1", 22, Duration::from_secs(2))
            .await
            .expect("本机回环应当解析成功");
        assert_eq!(ok.ip().to_string(), "127.0.0.1");
    }

    /// 名额耗尽时不能跟着一起卡死：等名额本身也有预算，到点报 Resolve。
    #[tokio::test]
    async fn waiting_for_a_dns_slot_is_bounded() {
        static EXHAUSTED: Semaphore = Semaphore::const_new(0);
        let expired = resolve_with_slots("h", 22, Duration::from_millis(20), &EXHAUSTED, |h, p| {
            resolve_host(&h, p)
        })
        .await
        .expect_err("没有名额时必须在预算内返回");
        assert!(matches!(expired, SshError::Resolve(_)), "{expired:?}");
        assert!(expired.to_string().contains("DNS 名额"), "{expired}");
    }

    /// 记账判据：超时丢掉 `JoinHandle` 不等于任务结束。blocking 闭包还在
    /// 等放行时，它的名额必须仍然被占；只有闭包真的返回了名额才释放。
    #[tokio::test]
    async fn a_timed_out_dns_task_keeps_its_slot_until_it_finishes() {
        static ONE_SLOT: Semaphore = Semaphore::const_new(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let expired = resolve_with_slots(
            "h",
            22,
            Duration::from_millis(20),
            &ONE_SLOT,
            move |_, _| {
                let _ = release_rx.recv();
                Ok("127.0.0.1:22".parse().unwrap())
            },
        )
        .await
        .expect_err("任务故意不返回，必须超时");
        assert!(matches!(expired, SshError::Resolve(_)), "{expired:?}");
        assert!(
            ONE_SLOT.try_acquire().is_err(),
            "任务还在跑，名额不能被超时提前放掉"
        );

        let _ = release_tx.send(());
        // 任务收摊后名额才回到池里；给一点调度时间，不做固定 sleep 赌运气。
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if ONE_SLOT.try_acquire().is_ok() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "阻塞任务结束后应当释放名额"
            );
            tokio::task::yield_now().await;
        }
    }
}
