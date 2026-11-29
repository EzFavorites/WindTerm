//! Sysmon 面板的采样宿主（OS 资源留在 `ui/` 之外）。
//!
//! 面板只读 [`Reading`] 这份纯值。真正的采样由一条后台线程每 2 秒跑一次系统
//! 命令，经 `term_session::sysmon_parse` 的纯函数解析后写进全局快照；界面侧
//! [`reading`] 只做一次短锁，不持有 `Child` / channel / 进程句柄。
//!
//! 为什么不开控制面的 `open_exec`：这一路监控的是**宿主进程所在的这台机器**，
//! 与任何一条 SSH 会话无关。借用户的会话通道采样会把 `top` 输出灌进别人的
//! scrollback（见 `term-session/src/sysmon.rs` 模块头）。这里在宿主进程另起
//! 短命命令，输出只进模型，也不碰 PTY。
//!
//! 远端那一路由 `sysmon_remote` 负责：它走 `term_ssh::exec_capture` 的第二条
//! 非交互 exec 通道，字节进内存快照、不进用户 PTY / scrollback，最后复用本文件的
//! `Reading` 与 term-session 的纯解析器。两路互不覆盖，界面按开关选一路读。
//!
//! 三列的显示开关也放这里（原子位掩码）：它是进程级监控器的列配置，不是某个
//! 窗口的投影态。界面切换只是一次 `fetch_xor`，没有第二份可失同步的状态。

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use term_session::sysmon::{fmt_bytes, fmt_pct};

/// 界面消费的纯读数。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// `HH:MM`（UTC，与状态栏 / margin 时间戳同一口径）——只给读数条用。
    pub hhmm: String,
    /// 整机平均 CPU 占用（0..=100，多核是平均不是合计）。
    pub cpu_pct: f32,
    /// 已用物理内存（KiB）。
    pub mem_used_kb: u64,
    /// 物理内存总量（KiB）。
    pub mem_total_kb: u64,
    /// 开机至今秒数（0 = 还没采到）。
    pub uptime_secs: u64,
    /// 网卡累计接收 / 发送字节（跳过 loopback）。
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    /// 采样时刻的本地墙钟 `YYYY/MM/DD HH:MM:SS`（悬浮表 Time 行）。
    pub time_text: String,
    /// 1 / 5 / 15 分钟平均负载（悬浮表 Load average 行）。
    pub load: [f32; 3],
    /// CPU 的 user / system / idle 分片（0..=100），与 `cpu_pct` 同一帧。
    pub cpu_user_pct: f32,
    pub cpu_system_pct: f32,
    pub cpu_idle_pct: f32,
}

/// 悬浮表格单元格的色档。纯语义值，绘制层才把它映射成具体 Color32。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HoverTone {
    Plain,
    User,
    System,
    Used,
}

/// 悬浮表的一行：左标题 + 若干 `(文本, 色档)` 单元格。
pub type HoverRow = (&'static str, Vec<(String, HoverTone)>);

/// UTC 秒 → 本地完整墙钟。换算与状态栏 HH:MM 同一层（本地时区），但这里
/// 要到秒，所以自己走 chrono 的 Local；纯函数便于单测，不读墙钟。
pub(crate) fn stamp_from_epoch(utc: u64) -> String {
    chrono::DateTime::from_timestamp(utc as i64, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

/// 本次采样的本地墙钟。只在采样点取一次，读数条仍用 UTC 的 `hhmm()`。
fn local_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    stamp_from_epoch(secs)
}

/// CPU 分片：解析器给出真实 user/system/idle 就复用；解析不到时按
/// `cpu_pct = user + system`、`idle = 100 − cpu_pct` 的口径拆成
/// `[cpu_pct, 0, 100 − cpu_pct]`——把已知占用全部归到 user，system 留 0
/// 而不是编一个数出来，并在注释里钉死这个降级口径。
pub(crate) fn cpu_split(text: &str, cpu_pct: f32) -> [f32; 3] {
    term_session::sysmon_parse::parse_cpu_split(text).unwrap_or_else(|| {
        let busy = cpu_pct.clamp(0.0, 100.0);
        [busy, 0.0, (100.0 - busy).clamp(0.0, 100.0)]
    })
}

/// 原版悬浮表的纯文本模型：8 行 = 5 个标题 + 三个分栏各带一行数值。
/// 单元格文本与颜色档都在这里定型，UI 只负责排格和配色。
pub fn hover_rows(r: &Reading) -> Vec<HoverRow> {
    let cell = |s: String, tone: HoverTone| (s, tone);
    let plain = |s: String| cell(s, HoverTone::Plain);
    let load = r
        .load
        .iter()
        .map(|v| format!("{v:.2}"))
        .collect::<Vec<_>>()
        .join(", ");
    let cpu = [r.cpu_user_pct, r.cpu_system_pct, r.cpu_idle_pct].map(fmt_pct);
    let gib = 1024.0 * 1024.0;
    let (total, used) = (r.mem_total_kb as f64 / gib, r.mem_used_kb as f64 / gib);
    let used_pct = if r.mem_total_kb == 0 {
        "—".to_string()
    } else {
        format!("{}%", (used / total * 100.0).round() as u32)
    };
    let net = |bytes: u64| {
        plain(format!(
            "{} ({:.0}G)",
            fmt_bytes(bytes),
            bytes as f64 / 1_000_000_000.0
        ))
    };
    vec![
        ("Time", vec![plain(r.time_text.clone())]),
        ("Load average", vec![plain(load)]),
        (
            "Cpu",
            ["User", "System", "Idle"]
                .iter()
                .map(|s| plain((*s).to_string()))
                .collect(),
        ),
        (
            "",
            vec![
                cell(cpu[0].clone(), HoverTone::User),
                cell(cpu[1].clone(), HoverTone::System),
                cell(cpu[2].clone(), HoverTone::Used),
            ],
        ),
        (
            "Memory",
            ["Total", "Unused", "Used"]
                .iter()
                .map(|s| plain((*s).to_string()))
                .collect(),
        ),
        (
            "",
            vec![
                plain(format!("{total:.2} GiB")),
                plain(format!("{:.2} GiB", total - used)),
                cell(format!("{used:.2} GiB ({used_pct})"), HoverTone::Used),
            ],
        ),
        (
            "Network",
            ["In packages", "Out packages"]
                .iter()
                .map(|s| plain((*s).to_string()))
                .collect(),
        ),
        ("", vec![net(r.net_rx_bytes), net(r.net_tx_bytes)]),
    ]
}

/// 表格全文（单测断言与浮层同源：都从 [`hover_rows`] 取文本）。
pub fn hover_table_text(r: &Reading) -> String {
    hover_rows(r)
        .iter()
        .map(|(label, cells)| {
            format!(
                "{label} {}",
                cells.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join(" ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 采样间隔。兼容终端读数条是「越几秒跳一次」而不是逐帧刷新，2 秒既跟得上
/// 肉眼又不会让 `top` 常驻。
const SAMPLE_EVERY: Duration = Duration::from_secs(2);

static SNAPSHOT: OnceLock<Mutex<Reading>> = OnceLock::new();
static STARTED: AtomicU8 = AtomicU8::new(0);

/// T / C / M 三列显示位。bit0 = T(time)，bit1 = C(system)，bit2 = M(mem)。
static COLUMNS: AtomicU8 = AtomicU8::new(0b111);

pub const COL_TIME: u8 = 0b001;
pub const COL_SYSTEM: u8 = 0b010;
pub const COL_MEM: u8 = 0b100;

/// 这一列当前开不开。
pub fn column_visible(bit: u8) -> bool {
    COLUMNS.load(Ordering::Relaxed) & bit != 0
}

/// 点 T / C / M 头上的方块：翻转对应列的显示。
pub fn toggle_column(bit: u8) {
    COLUMNS.fetch_xor(bit, Ordering::Relaxed);
}

/// 宿主在每帧 `update()` 里调一次；线程只起一次，重复调用是 no-op。
pub fn ensure_started() {
    if STARTED.swap(1, Ordering::Relaxed) != 0 {
        return;
    }
    let _ = SNAPSHOT.set(Mutex::new(Reading::default()));
    let _ = std::thread::Builder::new()
        .name("sysmon-sample".to_string())
        .spawn(|| loop {
            std::thread::sleep(SAMPLE_EVERY);
            let sample = sample_once();
            if let Some(cell) = SNAPSHOT.get() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = sample;
                }
            }
        });
}

/// 取当前快照。线程还没起 / 采样失败时返回全 0，界面画 `—` 而不是假数。
pub fn reading() -> Reading {
    SNAPSHOT
        .get()
        .and_then(|cell| cell.lock().ok().map(|guard| guard.clone()))
        .unwrap_or_default()
}

/// UTC `HH:MM`，与 `status_bar::format_utc` / `margin::stamp_text` 同源。
fn hhmm() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() % 86_400)
        .unwrap_or(0);
    format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

#[cfg(target_os = "macos")]
fn sample_once() -> Reading {
    use std::process::Command;

    // `top -l2`：第一帧的 CPU 是开机累计平均，第二帧才是瞬时值。
    let top = Command::new("top")
        .args(["-l", "2", "-n", "0"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    let cpu = term_session::sysmon_parse::parse_top_darwin_cpu(&top);
    let load = term_session::sysmon::parse_top_darwin(&top).load;
    let split = cpu_split(&top, cpu);
    let (used, total) = Command::new("vm_stat")
        .output()
        .ok()
        .map(|out| {
            term_session::sysmon_parse::parse_vm_stat(&String::from_utf8_lossy(&out.stdout))
        })
        .unwrap_or((0, 0));
    let uptime_secs = Command::new("sysctl")
        .args(["-n", "kern.boottime"])
        .output()
        .ok()
        .and_then(|out| term_session::sysmon_parse::parse_boottime_darwin(&String::from_utf8_lossy(&out.stdout)))
        .and_then(|boot| SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|now| now.as_secs().saturating_sub(boot)))
        .unwrap_or(0);
    let (net_rx_bytes, net_tx_bytes) = Command::new("netstat")
        .args(["-ibn"])
        .output()
        .ok()
        .and_then(|out| term_session::sysmon_parse::parse_net_darwin(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or((0, 0));
    Reading {
        hhmm: hhmm(),
        cpu_pct: cpu,
        mem_used_kb: used,
        mem_total_kb: total,
        uptime_secs,
        net_rx_bytes,
        net_tx_bytes,
        time_text: local_stamp(),
        load,
        cpu_user_pct: split[0],
        cpu_system_pct: split[1],
        cpu_idle_pct: split[2],
    }
}

#[cfg(not(target_os = "macos"))]
fn sample_once() -> Reading {
    use std::process::Command;

    let text = Command::new("top")
        .args(["-bn1"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    let sample = term_session::sysmon_parse::parse_top(&text);
    let text = Command::new("free")
        .arg("-k")
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    let (used, total) = term_session::sysmon_parse::parse_free(&text);
    let uptime_secs = Command::new("cat")
        .arg("/proc/uptime")
        .output()
        .ok()
        .and_then(|out| term_session::sysmon_parse::parse_uptime_linux(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or(0);
    let (net_rx_bytes, net_tx_bytes) = Command::new("cat")
        .arg("/proc/net/dev")
        .output()
        .ok()
        .and_then(|out| term_session::sysmon_parse::parse_net_linux(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or((0, 0));
    let split = cpu_split(&text, sample.cpu_pct);
    Reading {
        hhmm: hhmm(),
        cpu_pct: sample.cpu_pct,
        mem_used_kb: used,
        mem_total_kb: total,
        uptime_secs,
        net_rx_bytes,
        net_tx_bytes,
        time_text: local_stamp(),
        load: sample.load,
        cpu_user_pct: split[0],
        cpu_system_pct: split[1],
        cpu_idle_pct: split[2],
    }
}

// macOS 瞬时 CPU 的解析在 term-session 的纯解析层
// （`parse_top_darwin_cpu`）：本地 top 与远端 exec 两路共用一份，
// 这里不再留第二套 `split(',')`。

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_start_all_on_and_toggle_independently() {
        // 每个测试进程一开始都是出厂态；注意别的测试若也翻转过，这里只看相对值。
        let before = COLUMNS.load(Ordering::Relaxed);
        toggle_column(COL_TIME);
        assert_ne!(COLUMNS.load(Ordering::Relaxed) & COL_TIME, before & COL_TIME);
        assert_eq!(COLUMNS.load(Ordering::Relaxed) & COL_SYSTEM, before & COL_SYSTEM);
        toggle_column(COL_TIME);
        assert_eq!(COLUMNS.load(Ordering::Relaxed), before);
    }

    #[test]
    fn the_shared_darwin_cpu_parser_is_used_by_the_host_path() {
        // 本地与远端共用 term-session 那一处解析；这里只钉住「拿得到值」。
        // 边界用例（最后一帧 / 缺 idle）在纯解析层的单测里。
        let text = "CPU usage: 6.25% user, 12.50% sys, 81.25% idle\n";
        assert!((term_session::sysmon_parse::parse_top_darwin_cpu(text) - 18.75).abs() < 0.01);
        assert_eq!(cpu_split(text, 18.75), [6.25, 12.5, 81.25]);
        assert_eq!(
            cpu_split("", 37.5),
            [37.5, 0.0, 62.5],
            "没有分片时按 cpu_pct / 100-cpu_pct 降级，不编造 system"
        );
    }
}
