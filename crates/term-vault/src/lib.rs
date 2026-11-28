//! `term-vault` — 凭据保险库。
//!
//! 解决什么问题：会话里的密码、私钥口令、代理口令现在**要么不存，要么明文进
//! JSON**。这一层把「主密码 + AEAD」做成一个可单测的纯字节变换：
//!
//! ```text
//! 主密码 ──Argon2id(salt, m, t, p)──▶ 32B 密钥 ──XChaCha20-Poly1305──▶ 密文
//!                    ▲                        ▲
//!                    └── 参数在 header 里 ────┴── header 进 AAD（改一个字节就解不开）
//! ```
//!
//! 三条边界（这一层刻意不做别的）：
//! 1. **不管文件在哪、不管 IO**：`seal()` 返回 `Vec<u8>`，写盘由调用方决定；
//! 2. **不管 UI**：没有「输入密码」的循环，也没有重试次数；
//! 3. **没有运行时**：同步、无线程、无 tokio。依赖表里只有加密库。
//!
//! 设计要点：文件形状、AAD 绑 header、默认 KDF 参数；两处**刻意不同**：
//! - header 里不存 `created` 时间戳：时间戳不是安全属性（可伪造），却会让
//!   单测依赖时钟。要审计「什么时候建的」用文件 mtime。
//! - 提供 `change_password()`：换主密码要换盐重新派生，这是最容易写错的一步，
//!   不该让每个调用方自己拼。

mod entry;
mod error;
mod format;
mod kdf;

#[cfg(test)]
mod tests;

pub use entry::Entry;
pub use error::{VaultError, MIN_PASSWORD_LEN};
pub use format::{AeadParams, Header, FORMAT_VERSION, MAGIC, NONCE_LEN};
pub use kdf::{KdfParams, KEY_LEN, SALT_LEN};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{Key, KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use zeroize::Zeroizing;

use format::{base64_encode, envelope, split};

/// 一个已创建或已解锁的保险库。
///
/// **解锁态**（`key.is_some()`）下条目在内存里是明文——这是必然的，能做的是
/// `lock()` / `Drop` 时清零。**锁定态**下条目为空，任何写入都返回 `Locked`。
pub struct Vault {
    header: Header,
    entries: Vec<Entry>,
    key: Option<Zeroizing<[u8; KEY_LEN]>>,
}

impl Vault {
    /// 用生产参数新建一个空保险库。
    pub fn create(password: &str) -> Result<Self, VaultError> {
        Self::create_with(password, KdfParams::production(), None)
    }

    pub fn create_with(
        password: &str,
        kdf: KdfParams,
        hint: Option<String>,
    ) -> Result<Self, VaultError> {
        check_password(password)?;
        let key = kdf.derive(password)?;
        Ok(Self {
            header: Header::new(kdf, hint),
            entries: Vec::new(),
            key: Some(key),
        })
    }

    /// 不解密、只看提示：UI 在要求输入主密码时可以先显示它。
    pub fn peek_hint(bytes: &[u8]) -> Result<Option<String>, VaultError> {
        let (header, _, _) = split(bytes)?;
        Ok(header.hint)
    }

    /// 用主密码打开。密码错与文件被改过在这里是**同一个错误**（AEAD 的性质）。
    pub fn unlock(bytes: &[u8], password: &str) -> Result<Self, VaultError> {
        let (mut header, aad, ciphertext) = split(bytes)?;
        if header.aead.alg != format::ALG {
            return Err(VaultError::Unsupported(format!("AEAD {}", header.aead.alg)));
        }
        let key = header.kdf.derive(password)?;
        let nonce = header.aead.nonce_bytes()?;
        let plain = decrypt(&key, &nonce, ciphertext, &aad)?;
        let entries: Vec<Entry> = serde_json::from_slice(&plain)
            .map_err(|_| VaultError::Corrupt("条目不是合法 JSON"))?;
        // 未知种类的条目原样留在 `entries` 里：unlock 不写盘、不改条目，
        // 之后 seal 会把它们逐条写回，不会因为「本版本不认识」就永久删除。
        // 解出来的 header 已经是「历史的」：seal 时会把 nonce 换成新的。
        header.aead = AeadParams {
            alg: header.aead.alg,
            nonce: header.aead.nonce,
        };
        Ok(Self {
            header,
            entries,
            key: Some(key),
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn hint(&self) -> Option<&str> {
        self.header.hint.as_deref()
    }

    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn find(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id() == id)
    }

    /// 新增；同 id 已存在时报错（不做静默覆盖——那会让「改了密码没生效」变得难查）。
    pub fn insert(&mut self, entry: Entry) -> Result<(), VaultError> {
        self.ensure_unlocked()?;
        if self.find(entry.id()).is_some() {
            return Err(VaultError::DuplicateEntry(entry.id().to_string()));
        }
        self.entries.push(entry);
        Ok(())
    }

    /// 存在则替换、不存在则新增。给「保存这份表单」这种幂等写用。
    pub fn upsert(&mut self, entry: Entry) -> Result<(), VaultError> {
        self.ensure_unlocked()?;
        match self.entries.iter_mut().find(|e| e.id() == entry.id()) {
            Some(slot) => {
                slot.wipe();
                *slot = entry;
            }
            None => self.entries.push(entry),
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), VaultError> {
        self.ensure_unlocked()?;
        let at = self
            .entries
            .iter()
            .position(|e| e.id() == id)
            .ok_or_else(|| VaultError::EntryNotFound(id.to_string()))?;
        let mut removed = self.entries.remove(at);
        removed.wipe();
        Ok(())
    }

    /// 换主密码：换盐 → 重新派生 → 换 header 里的 KDF 参数。
    ///
    /// **调用方必须紧接着 `seal()` 落盘**：内存里的密钥已经换成新的，
    /// 磁盘上还是旧密码加密的旧文件。
    pub fn change_password(&mut self, new_password: &str) -> Result<(), VaultError> {
        self.ensure_unlocked()?;
        check_password(new_password)?;
        let kdf = self.header.kdf.resalted();
        let key = kdf.derive(new_password)?;
        self.header.kdf = kdf;
        self.key = Some(key);
        Ok(())
    }

    /// 原子版改密码：**在临时副本上**完成换盐、派生、封印，返回（新库, 文件字节）。
    ///
    /// 调用方的纪律：先把 `bytes` 落盘成功，再用 `next` 换掉自己手上的那个库。
    /// 那样写盘失败时内存里还是旧 key + 旧 header，不会出现「内存用新密码、磁盘
    /// 只认旧密码」的分叉（下一次解锁必然失败，用户会被关在门外）。
    /// `change_password()` 保留给「不落盘」的调用方（例如单测）用。
    pub fn prepare_password_change(
        &self,
        new_password: &str,
    ) -> Result<(Self, Vec<u8>), VaultError> {
        self.ensure_unlocked()?;
        check_password(new_password)?;
        let mut next = Self {
            header: self.header.clone(),
            entries: self.entries.clone(),
            key: self.key.clone(),
        };
        next.change_password(new_password)?;
        let bytes = next.seal()?;
        Ok((next, bytes))
    }

    /// 加密成文件字节。每次调用都会换新 nonce，所以同样的条目两次结果不同。
    pub fn seal(&mut self) -> Result<Vec<u8>, VaultError> {
        let key = self.key.as_ref().ok_or(VaultError::Locked)?;
        let payload = Zeroizing::new(
            serde_json::to_vec(&self.entries)
                .map_err(|e| VaultError::Crypto(format!("序列化失败：{e}")))?,
        );
        let mut nonce = [0u8; NONCE_LEN];
        rand::thread_rng().fill_bytes(&mut nonce);
        // nonce 先写进 header——header 参与 AAD，顺序不能反。
        self.header.aead.nonce = base64_encode(&nonce);
        let header_json = serde_json::to_vec(&self.header)
            .map_err(|e| VaultError::Crypto(format!("header 序列化失败：{e}")))?;
        let aad = envelope(&header_json);
        let ctx = XChaCha20Poly1305::new(Key::from_slice(&key[..]));
        let ciphertext = ctx
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &payload,
                    aad: &aad,
                },
            )
            .map_err(|_| VaultError::Crypto("加密失败".into()))?;
        let mut out = aad;
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// 锁定：条目就地清零并释放，密钥丢弃。锁定后可以再 `unlock`。
    pub fn lock(&mut self) {
        for entry in &mut self.entries {
            entry.wipe();
        }
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.key = None;
    }

    fn ensure_unlocked(&self) -> Result<(), VaultError> {
        if self.key.is_some() {
            Ok(())
        } else {
            Err(VaultError::Locked)
        }
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.lock();
    }
}

fn check_password(password: &str) -> Result<(), VaultError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(VaultError::WeakPassword);
    }
    Ok(())
}

fn decrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let ctx = XChaCha20Poly1305::new(Key::from_slice(key));
    let plain = ctx
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        // 这里不区分「密码错」与「密文被改」：AEAD 也区分不了。
        .map_err(|_| VaultError::BadPassword)?;
    Ok(Zeroizing::new(plain))
}
