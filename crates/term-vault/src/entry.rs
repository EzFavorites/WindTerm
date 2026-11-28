//! `term-vault` 的一条凭据：已知种类的强类型变体 + 未知条目的逐字保留。
//!
//! 放在独立模块里，是因为「未知条目不丢」这件事的全部逻辑都收在这里：
//! 反序列化兜底、序列化逐字写回、取 id / name / secret、清零。

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

/// 保险库里的一条凭据。
///
/// `kind` 只区分**用途**，不区分字段形状以外的语义：要不要把这条用在某个会话上，
/// 由调用方（会话配置里存 `entry_id`）决定，这里不建立反向引用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Password {
        id: String,
        name: String,
        secret: String,
    },
    PrivateKey {
        id: String,
        name: String,
        pem: String,
        passphrase: Option<String>,
    },
    ProxyCredential {
        id: String,
        name: String,
        username: String,
        secret: String,
    },
    /// 未来版本写进来的、本版本不认识的条目种类。
    ///
    /// 保留**整条原始 JSON**：解锁是只读动作，重新 `seal()` 时必须把不认识的
    /// 条目原样写回。若降成一个没有内容的单元变体，下一次编辑就静默抹掉它的
    /// 所有字段——用户没有任何备份，条目永久丢失。未知 `kind` 也不让整份
    /// 条目 JSON 判成非法，其余条目照常可读。
    Unknown(serde_json::Value),
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 先在 JSON 值这一层接住**所有**条目：已知种类转成强类型变体，其余
        // （未知 kind、字段缺失或形状变了）整条原样存进 `Unknown`。这样 seal
        // 写回时不丢字段，也不把未来版本的新凭据降级。
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Self::from_json_value(value))
    }
}

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // 每个变体都在这里写全，不靠 `unreachable!` 兜底：将来加新变体时
        // 编译器会直接报错，而不是等运行时撞上一个「理论上到不了」的分支。
        match self {
            // 未知条目逐字写回，不重新拼装（拼装会丢掉我们不懂的字段）。
            Entry::Unknown(value) => value.serialize(serializer),
            Entry::Password { id, name, secret } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", self.kind())?;
                map.serialize_entry("id", id)?;
                map.serialize_entry("name", name)?;
                map.serialize_entry("secret", secret)?;
                map.end()
            }
            Entry::PrivateKey {
                id,
                name,
                pem,
                passphrase,
            } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", self.kind())?;
                map.serialize_entry("id", id)?;
                map.serialize_entry("name", name)?;
                map.serialize_entry("pem", pem)?;
                if let Some(passphrase) = passphrase {
                    map.serialize_entry("passphrase", passphrase)?;
                }
                map.end()
            }
            Entry::ProxyCredential {
                id,
                name,
                username,
                secret,
            } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry("kind", self.kind())?;
                map.serialize_entry("id", id)?;
                map.serialize_entry("name", name)?;
                map.serialize_entry("username", username)?;
                map.serialize_entry("secret", secret)?;
                map.end()
            }
        }
    }
}

impl Entry {
    pub fn password(id: impl Into<String>, name: impl Into<String>, secret: impl Into<String>) -> Self {
        Entry::Password {
            id: id.into(),
            name: name.into(),
            secret: secret.into(),
        }
    }

    /// 把一条 JSON 条目归到已知变体；认不出来就整条留给 `Unknown`。
    fn from_json_value(value: serde_json::Value) -> Self {
        use serde_json::Value as V;
        let known = value.as_object().and_then(|obj| {
            let get = |key: &str| obj.get(key).and_then(V::as_str);
            match obj.get("kind").and_then(V::as_str)? {
                "password" => Some(Entry::Password {
                    id: get("id")?.to_string(),
                    name: get("name")?.to_string(),
                    secret: get("secret")?.to_string(),
                }),
                "private_key" => {
                    let passphrase = match obj.get("passphrase") {
                        None | Some(V::Null) => None,
                        Some(V::String(s)) => Some(s.clone()),
                        Some(_) => return None,
                    };
                    Some(Entry::PrivateKey {
                        id: get("id")?.to_string(),
                        name: get("name")?.to_string(),
                        pem: get("pem")?.to_string(),
                        passphrase,
                    })
                }
                "proxy_credential" => Some(Entry::ProxyCredential {
                    id: get("id")?.to_string(),
                    name: get("name")?.to_string(),
                    username: get("username")?.to_string(),
                    secret: get("secret")?.to_string(),
                }),
                _ => None,
            }
        });
        known.unwrap_or(Entry::Unknown(value))
    }

    /// 造一条未知种类的条目（测试 / 迁移工具用）。传进来的 JSON 会被原样保留。
    pub fn unknown(value: serde_json::Value) -> Self {
        Entry::Unknown(value)
    }

    pub fn id(&self) -> &str {
        match self {
            Entry::Password { id, .. } | Entry::PrivateKey { id, .. } | Entry::ProxyCredential { id, .. } => id,
            // 未知条目若能读出 id 就按 id 索引：多条未知条目不该在 insert / find
            // 时都挤成同一个空 id。
            Entry::Unknown(value) => value.get("id").and_then(|v| v.as_str()).unwrap_or(""),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Entry::Password { name, .. } | Entry::PrivateKey { name, .. } | Entry::ProxyCredential { name, .. } => name,
            Entry::Unknown(value) => value.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Entry::Password { .. } => "password",
            Entry::PrivateKey { .. } => "private_key",
            Entry::ProxyCredential { .. } => "proxy_credential",
            Entry::Unknown(_) => "unknown",
        }
    }

    /// 给「确实要拿它去认证」的调用方用的一条取密接口。
    pub fn secret(&self) -> Option<&str> {
        match self {
            Entry::Password { secret, .. } | Entry::ProxyCredential { secret, .. } => Some(secret),
            Entry::PrivateKey { .. } | Entry::Unknown(_) => None,
        }
    }

    /// 未知条目的原始 JSON 值；已知条目没有这一层。
    pub fn raw_json(&self) -> Option<&serde_json::Value> {
        match self {
            Entry::Unknown(value) => Some(value),
            _ => None,
        }
    }

    /// 内存里的明文就地清零。`lock()` 与 `Drop` 都走这里。
    pub(crate) fn wipe(&mut self) {
        match self {
            Entry::Password { id, name, secret } => {
                id.zeroize();
                name.zeroize();
                secret.zeroize();
            }
            Entry::PrivateKey {
                id,
                name,
                pem,
                passphrase,
            } => {
                id.zeroize();
                name.zeroize();
                pem.zeroize();
                if let Some(p) = passphrase {
                    p.zeroize();
                }
            }
            Entry::ProxyCredential {
                id,
                name,
                username,
                secret,
            } => {
                id.zeroize();
                name.zeroize();
                username.zeroize();
                secret.zeroize();
            }
            // Value 不实现 Zeroize；换成 Null 即释放它持有的字符串。
            Entry::Unknown(value) => *value = serde_json::Value::Null,
        }
    }
}
