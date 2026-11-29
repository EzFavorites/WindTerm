//! 本地时区换算：内核与夹具里的 epoch 都是 UTC，屏幕要显示用户本地时间。
//!
//! `stamp_text` / `format_utc` 继续吃 UTC epoch、继续是纯函数——金样本与
//! 视觉基线依赖它们的 UTC 口径。换算只发生在调用它们**之前**：取一次本地
//! 偏移 → 加进 epoch → 交给原来的格式函数。这样「UTC 格式」与「本地时区」
//! 各在一层，既不为验证改金样本，也不让每台机器上的单测跟着它的 `TZ` 漂移。

/// 当前本地时区相对 UTC 的偏移（秒；东半球为正）。
///
/// 每帧只取一次：边栏的行循环里逐行问 `Local::now()` 会让同一帧的时间戳
/// 落在夏令时切换的两侧，也是白白重复系统调用。
///
/// 单测里固定返回 0：旧边栏 / 状态栏单测用的 1970 年小 epoch 是 UTC 金样本，
/// 跟着机器时区走就会红；本地换算本身由 [`utc_epoch_to_local`] 的注入式
/// 单测守住，不依赖这台机器恰好在哪个时区。
pub(in crate::ui) fn local_utc_offset_secs() -> i32 {
    #[cfg(test)]
    {
        0
    }
    #[cfg(not(test))]
    {
        use chrono::Offset as _;
        chrono::Local::now().offset().fix().local_minus_utc()
    }
}

/// UTC epoch → 本地 epoch：纯函数，偏移由调用方注入（便于单测）。
pub(in crate::ui) fn utc_epoch_to_local(utc: u64, offset_secs: i32) -> u64 {
    (utc as i64 + offset_secs as i64) as u64
}

/// 取当前偏移并换算一次。调用点每帧 / 每次只走这一条。
pub(in crate::ui) fn local_epoch(utc: u64) -> u64 {
    utc_epoch_to_local(utc, local_utc_offset_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injected_offset_shifts_the_utc_epoch() {
        // 东八区：同一 UTC 时刻在边栏 / 状态栏上应当晚 8 小时。
        assert_eq!(utc_epoch_to_local(3_723, 8 * 3600), 3_723 + 8 * 3600);
        // 西五区：往前拨 5 小时。
        assert_eq!(
            utc_epoch_to_local(1_605_293_880, -5 * 3600),
            1_605_293_880 - 5 * 3600
        );
        // 零偏移恒等：UTC 机器上一个像素都不变。
        assert_eq!(utc_epoch_to_local(3_723, 0), 3_723);
    }

    #[test]
    fn runtime_entry_keeps_the_utc_golden_samples() {
        // 单测里偏移固定 0（见 local_utc_offset_secs），旧金样本逐字不变；
        // 真运行时这一条读的是 chrono 的本地偏移。
        assert_eq!(local_epoch(3_723), 3_723);
        assert_eq!(local_epoch(1_605_293_880), 1_605_293_880);
    }
}
