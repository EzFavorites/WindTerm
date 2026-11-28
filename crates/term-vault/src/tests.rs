use super::*;

const PW: &str = "correct horse battery staple";

fn sealed_vault() -> Vec<u8> {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), Some("猫的名字".into())).unwrap();
    v.insert(Entry::password("s1", "生产库", "hunter2")).unwrap();
    v.seal().unwrap()
}

#[test]
fn entries_survive_a_seal_unlock_roundtrip() {
    let bytes = sealed_vault();
    let v = Vault::unlock(&bytes, PW).unwrap();
    assert!(v.is_unlocked());
    let e = v.find("s1").expect("条目丢了");
    assert_eq!(e.name(), "生产库");
    assert_eq!(e.secret(), Some("hunter2"));
    assert_eq!(e.kind(), "password");
    assert_eq!(v.hint(), Some("猫的名字"));
}

#[test]
fn every_kind_of_entry_roundtrips() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("p", "密码", "hunter2")).unwrap();
    v.insert(Entry::PrivateKey {
        id: "k".into(),
        name: "私钥".into(),
        pem: "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n".into(),
        passphrase: Some("kp".into()),
    })
    .unwrap();
    v.insert(Entry::ProxyCredential {
        id: "x".into(),
        name: "代理".into(),
        username: "u".into(),
        secret: "p".into(),
    })
    .unwrap();
    let bytes = v.seal().unwrap();
    let back = Vault::unlock(&bytes, PW).unwrap();
    assert_eq!(back.entries(), v.entries());
    assert_eq!(back.entries()[1].kind(), "private_key");
    assert_eq!(back.entries()[1].secret(), None, "私钥不走 secret()");
}

#[test]
fn a_wrong_password_is_indistinguishable_from_a_modified_file() {
    let bytes = sealed_vault();
    assert_eq!(Vault::unlock(&bytes, "wrong password 123").err(), Some(VaultError::BadPassword));

    let mut tampered = bytes.clone();
    let at = tampered.len() - 1;
    tampered[at] ^= 0x01;
    assert_eq!(Vault::unlock(&tampered, PW).err(), Some(VaultError::BadPassword));
}

/// 这一条是格式设计的全部意义：把 KDF 内存开销改小 → AAD 变 → 解不开。
#[test]
fn lowering_the_kdf_cost_in_the_header_breaks_the_vault() {
    let bytes = sealed_vault();
    let (mut header, _, _) = split(&bytes).unwrap();
    header.kdf.m = 16_384; // 想离线爆破的人会往小改（但不能低于钳制下界）
    let forged_header = serde_json::to_vec(&header).unwrap();
    let (_, _, ciphertext) = split(&bytes).unwrap();
    let mut forged = envelope(&forged_header);
    forged.extend_from_slice(ciphertext);

    assert_eq!(Vault::unlock(&forged, PW).err(), Some(VaultError::BadPassword));
}

#[test]
fn a_short_master_password_is_refused_at_creation() {
    assert_eq!(
        Vault::create_with("short", KdfParams::fast_for_tests(), None).err(),
        Some(VaultError::WeakPassword)
    );
    // 长度按字符数算，不按字节：UTF-8 里一个汉字 3 字节，按字节数会在 4 个字
    // 的时候就「合格」，那是假的。12 个汉字必须正好过线。
    let twelve_cjk = "十二个汉字正好十二个字符";
    assert_eq!(twelve_cjk.chars().count(), 12);
    assert!(twelve_cjk.len() > 12, "字节数远大于 12，正好验证按字符算");
    assert!(Vault::create_with(twelve_cjk, KdfParams::fast_for_tests(), None).is_ok());
}

#[test]
fn duplicate_ids_are_refused_and_upsert_replaces() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("a", "一", "s")).unwrap();
    assert_eq!(
        v.insert(Entry::password("a", "二", "s")).err(),
        Some(VaultError::DuplicateEntry("a".into()))
    );
    v.upsert(Entry::password("a", "二", "s2")).unwrap();
    assert_eq!(v.entries().len(), 1);
    assert_eq!(v.find("a").unwrap().name(), "二");
    assert_eq!(v.find("a").unwrap().secret(), Some("s2"));
}

#[test]
fn removing_an_unknown_entry_says_so() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    assert_eq!(
        v.remove("nope").err(),
        Some(VaultError::EntryNotFound("nope".into()))
    );
}

#[test]
fn a_locked_vault_refuses_writes_and_sealing() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("a", "一", "s")).unwrap();
    v.lock();
    assert!(!v.is_unlocked());
    assert!(v.entries().is_empty(), "锁定时条目必须清空");
    assert_eq!(v.insert(Entry::password("b", "二", "s")).err(), Some(VaultError::Locked));
    assert_eq!(v.seal().err(), Some(VaultError::Locked));
    assert_eq!(v.change_password(PW).err(), Some(VaultError::Locked));
}

#[test]
fn sealing_twice_never_reuses_a_nonce() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("a", "一", "s")).unwrap();
    let first = v.seal().unwrap();
    let n1 = v.header().aead.nonce.clone();
    let second = v.seal().unwrap();
    let n2 = v.header().aead.nonce.clone();
    assert_ne!(n1, n2, "每次 seal 必须换 nonce");
    assert_ne!(first, second, "密文不能重复");
    // 两份文件都能解，且内容一致。
    assert_eq!(
        Vault::unlock(&first, PW).unwrap().entries(),
        Vault::unlock(&second, PW).unwrap().entries()
    );
}

#[test]
fn changing_the_password_retires_the_old_one() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("a", "一", "s")).unwrap();
    let old_salt = v.header().kdf.salt.clone();
    v.change_password("a whole new master password").unwrap();
    assert_ne!(v.header().kdf.salt, old_salt, "换密码必须换盐");
    let bytes = v.seal().unwrap();

    assert_eq!(
        Vault::unlock(&bytes, PW).err(),
        Some(VaultError::BadPassword)
    );
    let back = Vault::unlock(&bytes, "a whole new master password").unwrap();
    assert_eq!(back.find("a").unwrap().secret(), Some("s"));
}

#[test]
fn the_hint_can_be_read_without_the_password() {
    let bytes = sealed_vault();
    assert_eq!(Vault::peek_hint(&bytes).unwrap(), Some("猫的名字".to_string()));
}

/// 改密码的「先落盘再换 key」两阶段：写盘失败时原库完全没被动过。
#[test]
fn preparing_a_password_change_leaves_the_original_untouched() {
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("a", "一", "s")).unwrap();
    let old_salt = v.header().kdf.salt.clone();
    let (next, bytes) = v.prepare_password_change("a whole new master password").unwrap();
    // 原库仍认旧密码，且 header / key 都没变。
    assert_eq!(v.header().kdf.salt, old_salt);
    assert_eq!(v.find("a").unwrap().secret(), Some("s"));
    let old_bytes = v.seal().unwrap();
    assert!(Vault::unlock(&old_bytes, PW).is_ok());
    assert!(Vault::unlock(&old_bytes, "a whole new master password").is_err());
    // 新库与新字节认新密码。
    assert_eq!(next.find("a").unwrap().secret(), Some("s"));
    assert!(Vault::unlock(&bytes, "a whole new master password").is_ok());
    assert!(Vault::unlock(&bytes, PW).is_err());
}

/// 未来版本写进来的未知条目不能把整份条目 JSON 判成损坏。
#[test]
fn an_unknown_entry_kind_does_not_corrupt_the_whole_vault() {
    let entries: Vec<Entry> = serde_json::from_str(
        r#"[{"kind":"password","id":"a","name":"一","secret":"s"},
            {"kind":"future_kind","id":"b","name":"二"},
            {"kind":"proxy_credential","id":"c","name":"三","username":"u","secret":"p"}]"#,
    )
    .expect("未知种类应被识别为 Unknown，而不是整份 JSON 报错");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].secret(), Some("s"));
    assert!(matches!(entries[1], Entry::Unknown(_)));
    assert_eq!(entries[1].id(), "b");
    assert_eq!(entries[1].raw_json(), Some(&serde_json::json!({
        "kind": "future_kind", "id": "b", "name": "二"
    })));
    assert_eq!(entries[2].id(), "c");
    // 未知条目不再被跳过：整条 JSON 留在内存里，等待 seal 原样写回。
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    for e in entries {
        v.insert(e).unwrap();
    }
    assert_eq!(v.entries().len(), 3, "未知条目不能再被静默丢弃");
}

/// P1-2：unlock 是只读动作，未知条目不丢；一次必要的 seal 后仍逐字存在。
#[test]
fn unknown_entries_survive_unlock_and_a_necessary_seal() {
    let raw = r#"{"kind":"future_kind","id":"future","name":"未来凭据","token":"do-not-lose","extra":{"n":[1,true,null]}}"#;
    let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
    let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
    v.insert(Entry::password("known", "已知", "s")).unwrap();
    v.insert(Entry::unknown(expected.clone())).unwrap();
    let first_seal = v.seal().unwrap();

    // 只解锁、不写盘：未知条目连同原始 JSON 值一起留在内存里。
    let unlocked = Vault::unlock(&first_seal, PW).unwrap();
    assert_eq!(unlocked.entries().len(), 2);
    assert_eq!(unlocked.find("future").unwrap().raw_json(), Some(&expected));
    assert_eq!(unlocked.find("known").unwrap().secret(), Some("s"));

    // 真有条目变更时才 seal：未知条目不能被降成 {"kind":"unknown"}。
    let mut edited = Vault::unlock(&first_seal, PW).unwrap();
    edited.upsert(Entry::password("known", "已知", "s2")).unwrap();
    let second_seal = edited.seal().unwrap();
    let back = Vault::unlock(&second_seal, PW).unwrap();
    assert_eq!(back.find("known").unwrap().secret(), Some("s2"));
    assert_eq!(back.find("future").unwrap().raw_json(), Some(&expected));

    let serialized = serde_json::to_string(&back.find("future").unwrap()).unwrap();
    let value: serde_json::Value = serde_json::from_str(&serialized).unwrap();
    assert_eq!(value, expected);
    assert!(serialized.contains("do-not-lose"), "原始字段必须逐字写回: {serialized}");
}

#[test]
fn an_unknown_aead_is_refused_by_name() {
    let bytes = sealed_vault();
    let (mut header, _, _) = split(&bytes).unwrap();
    header.aead.alg = "aes-256-gcm".into();
    let (_, _, ciphertext) = split(&bytes).unwrap();
    let mut forged = envelope(&serde_json::to_vec(&header).unwrap());
    forged.extend_from_slice(ciphertext);
    assert!(matches!(Vault::unlock(&forged, PW), Err(VaultError::Unsupported(_))));
}
