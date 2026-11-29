//! `quickbar.config` 的颜色解析，从 `quickbar.rs` 拆出以满足 500 行上限。

/// CSS 颜色名 → `#RRGGBB`。只收一小撮常见名（含 WindTerm 样例里出现的
/// deeppink / rosybrown / coral），认不出的回落出厂蓝——颜色是装饰，读兼容终端
/// 文件时丢了色也不该让命令表读不出来。
pub(super) fn named_to_hex(name: &str) -> String {
    const DEFAULT: &str = "#1E90FF";
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let hex = match lower.as_str() {
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "red" => 0xFF0000,
        "lime" | "green" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "aqua" | "cyan" => 0x00FFFF,
        "fuchsia" | "magenta" => 0xFF00FF,
        "silver" => 0xC0C0C0,
        "gray" | "grey" => 0x808080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "purple" => 0x800080,
        "orange" => 0xFFA500,
        "deeppink" => 0xFF1493,
        "rosybrown" => 0xBC8F8F,
        "coral" => 0xFF7F50,
        "dodgerblue" => 0x1E90FF,
        _ => {
            if let Some(rest) = lower.strip_prefix('#') {
                if u32::from_str_radix(rest, 16).is_ok() {
                    return trimmed.to_owned();
                }
                return DEFAULT.to_owned();
            }
            if let Ok(v) = u32::from_str_radix(lower.as_str(), 16) {
                return format!("#{v:06X}");
            }
            return DEFAULT.to_owned();
        }
    };
    format!("#{hex:06X}")
}
