//! 嵌入式脚本片段的完整性校验（ADR-0031）。
//!
//! 触发器与快捷命令把 Rhai 源码**直接存进 prefs.json / quickbar.config**，连同
//! 精确字节的 SHA-256。源码就是唯一事实源，没有「登记一个外部文件再按路径引用」
//! 这回事；路径能被改、文件能被替换，嵌入的字节与摘要同存同改才挡得住篡改。
//! 每次无人值守运行前都重算摘要并比对，失败关闭，错误文案点名是谁。

use std::fmt;

use sha2::{Digest, Sha256};
use term_core::automation::SCRIPT_FRAGMENT_MAX_BYTES;

/// 精确字节的 SHA-256 十六进制串。
pub fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// 片段校验失败，带具体原因。这是 `apps/desktop` 内部的错误类型，不跨 crate 边界。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FragmentFault {
    /// 片段超过大小上限。
    TooLarge { label: String, len: usize },
    /// 源码为空。
    Empty { label: String },
    /// 摘要形状不对（不是 64 位十六进制）。
    BadDigest { label: String },
    /// 摘要不符：配置里的源码被改过。
    DigestMismatch {
        label: String,
        expected: String,
        actual: String,
    },
    /// Rhai 语法检查失败。
    Syntax { label: String, message: String },
}

impl fmt::Display for FragmentFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { label, len } => write!(
                f,
                "{label} 的脚本片段超过 {} 字节上限（当前 {len}）",
                SCRIPT_FRAGMENT_MAX_BYTES
            ),
            Self::Empty { label } => write!(f, "{label} 的脚本片段源码为空"),
            Self::BadDigest { label } => write!(f, "{label} 的脚本片段摘要格式无效"),
            Self::DigestMismatch {
                label,
                expected,
                actual,
            } => write!(
                f,
                "{label} 的脚本片段已被修改（存留摘要 {expected}，当前 {actual}）；拒绝自动运行"
            ),
            Self::Syntax { label, message } => {
                write!(f, "{label} 的脚本片段语法错误：{message}")
            }
        }
    }
}

impl std::error::Error for FragmentFault {}

/// 作者保存前的健康检查：大小 + Rhai 语法，通过后返回源码的 SHA-256。
///
/// `label` 是规则名 / 快捷命令标签，只用于错误文案，帮助定位是哪一条坏了。
pub fn prepare_fragment(label: &str, source: &str) -> Result<String, FragmentFault> {
    check_shape(label, source)?;
    term_script::check_syntax(source).map_err(|e| FragmentFault::Syntax {
        label: label.to_owned(),
        message: e.to_string(),
    })?;
    Ok(sha256_hex(source.as_bytes()))
}

/// 每次无人值守运行前的自校验：形状 + 摘要比对 + Rhai 语法。
///
/// 先比摘要再查语法：篡改（摘要不符）比单纯的语法坏更能说明「这份片段不该跑」，
/// 文案也应优先点名被改过。`trusted = true` 只在整个函数返回 `Ok` 之后才允许设置。
pub fn verify_fragment(
    label: &str,
    source: &str,
    expected: &str,
) -> Result<(), FragmentFault> {
    check_shape(label, source)?;
    if expected.len() != term_core::automation::SHA256_HEX_LEN
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(FragmentFault::BadDigest {
            label: label.to_owned(),
        });
    }
    let actual = sha256_hex(source.as_bytes());
    if actual != expected {
        return Err(FragmentFault::DigestMismatch {
            label: label.to_owned(),
            expected: expected.to_owned(),
            actual,
        });
    }
    term_script::check_syntax(source).map_err(|e| FragmentFault::Syntax {
        label: label.to_owned(),
        message: e.to_string(),
    })
}

/// 启动装载时的 quickbar.config 片段校验（IO 在 ui/ 之外，保持 ui/ 无 IO）。
///
/// 坏片段不静默丢弃用户写的源码——清掉摘要让它彻底不可运行，并把原因交给
/// 状态栏；点击那条命令会得到一次显式失败，而不是「什么都没发生」。
pub fn quickbar_load_checked(note: &mut Option<String>) -> term_profile::quickbar::QuickBarConfig {
    let mut config = term_profile::quickbar::load();
    for group in &mut config.groups {
        for cmd in &mut group.commands {
            if cmd.script_source.is_empty() {
                continue;
            }
            if let Err(fault) = verify_fragment(&cmd.label, &cmd.script_source, &cmd.script_sha256) {
                if note.is_none() {
                    *note = Some(format!("快捷命令 {} 装载期片段校验失败：{fault}", cmd.label));
                }
                cmd.script_sha256.clear();
            }
        }
    }
    config
}

fn check_shape(label: &str, source: &str) -> Result<(), FragmentFault> {
    if source.trim().is_empty() {
        return Err(FragmentFault::Empty {
            label: label.to_owned(),
        });
    }
    if source.len() > SCRIPT_FRAGMENT_MAX_BYTES {
        return Err(FragmentFault::TooLarge {
            label: label.to_owned(),
            len: source.len(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_a_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_fragment_round_trips_through_prepare_and_verify() {
        let source = "write(\"hi\");";
        let digest = prepare_fragment("rule", source).expect("有效片段应固化摘要");
        assert!(verify_fragment("rule", source, &digest).is_ok());
    }

    #[test]
    fn a_modified_fragment_is_rejected_and_names_its_owner() {
        let digest = prepare_fragment("my rule", "write(\"hi\");").unwrap();
        let err = verify_fragment("my rule", "write(\"bye\");", &digest).unwrap_err();
        match err {
            FragmentFault::DigestMismatch { label, .. } => assert_eq!(label, "my rule"),
            other => panic!("应报摘要不符：{other}"),
        }
    }

    #[test]
    fn oversized_empty_and_broken_fragments_fail_closed() {
        let big = "x".repeat(SCRIPT_FRAGMENT_MAX_BYTES + 1);
        assert!(matches!(
            prepare_fragment("q", &big),
            Err(FragmentFault::TooLarge { .. })
        ));
        assert!(matches!(
            prepare_fragment("q", "  "),
            Err(FragmentFault::Empty { .. })
        ));
        assert!(matches!(
            prepare_fragment("q", "let = ;"),
            Err(FragmentFault::Syntax { .. })
        ));
        assert!(matches!(
            verify_fragment("q", "1", "nope"),
            Err(FragmentFault::BadDigest { .. })
        ));
    }
}
