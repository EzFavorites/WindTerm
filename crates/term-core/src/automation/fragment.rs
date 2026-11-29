//! 嵌入式脚本片段的**形状**校验（纯数据，零 IO、零新依赖）。
//!
//! 这里只回答「源码非空、不超上限、摘要长得像 SHA-256」；真正的摘要重算与
//! Rhai 语法检查在宿主层（`apps/desktop` 的 `script_integrity`）做。

use super::rule::{RuleFault, SHA256_HEX_LEN, SCRIPT_FRAGMENT_MAX_BYTES};

pub(super) fn validate_fragment(source: &str, sha256: &str) -> Result<(), RuleFault> {
    if source.trim().is_empty() {
        return Err(RuleFault("脚本片段源码不能为空".to_string()));
    }
    if source.len() > SCRIPT_FRAGMENT_MAX_BYTES {
        return Err(RuleFault(format!(
            "脚本片段超过 {} 字节上限（当前 {}）",
            SCRIPT_FRAGMENT_MAX_BYTES,
            source.len()
        )));
    }
    if sha256.len() != SHA256_HEX_LEN || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RuleFault(format!(
            "脚本片段的 sha256 必须是 {SHA256_HEX_LEN} 位十六进制串"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_well_shaped_fragment_passes() {
        assert!(validate_fragment(
            "write(\"hi\");",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        )
        .is_ok());
    }

    #[test]
    fn empty_oversized_and_malformed_digests_are_rejected() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(validate_fragment("", digest).is_err());
        assert!(validate_fragment("1", "nope").is_err());
        assert!(validate_fragment(&"x".repeat(SCRIPT_FRAGMENT_MAX_BYTES + 1), digest).is_err());
    }
}
