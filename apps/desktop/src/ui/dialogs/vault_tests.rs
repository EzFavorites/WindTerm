use super::*;
use crate::ui::lifecycle_test_support::{window_with, with_temp_profile};
use term_core::onekey::{ki_vault_id, ChallengeHint, OneKey};
use term_vault::KdfParams;

const PW: &str = "onekey-test-password";
const ANSWER: &str = "plain-text-kbi-answer-9f51d4bc";

fn window_with_unlocked_vault(ctx: &egui::Context) -> TerminalWindow {
    let mut win = window_with(
        std::sync::Arc::new(term_session::SessionPool::new()),
        ctx,
        vec![],
    );
    win.vault = Some(
        Vault::create_with(PW, KdfParams::fast_for_tests(), None).expect("造保险库"),
    );
    win
}

/// P0 的落盘端判据：`save_onekeys()` 里那句无条件 `save_prefs` 曾把明文
/// `response` 随整份 OneKey 写进 `prefs.json`。现在走完整个保存流程后，
/// 盘上只有公开提示，答案只在 vault 的 `onekey:<name>:ki` 条目里。
#[test]
fn saving_onekeys_never_writes_answer_text_to_prefs() {
    with_temp_profile(|| {
        let ctx = egui::Context::default();
        let mut win = window_with_unlocked_vault(&ctx);
        win.onekeys = vec![OneKey {
            name: "prod".to_string(),
            username: "ops".to_string(),
            keyboard_interactive: vec![ChallengeHint {
                challenge: "OTP:".to_string(),
            }],
            ..OneKey::default()
        }];
        // 编辑页交进来的答案草稿：保存后必须只出现在保险库里。
        win.onekeys_ki_draft = Some(("prod".to_string(), vec![ANSWER.to_string()]));

        win.save_onekeys();

        let dir = std::env::var("WINDTERM_PROFILE_DIR").expect("临时 profile 目录");
        let text = std::fs::read_to_string(
            std::path::Path::new(&dir).join(term_profile::prefs::PREFS_FILE),
        )
        .expect("prefs.json 必须真的落盘");
        assert!(text.contains("OTP:"), "公开提示仍要落盘: {text}");
        assert!(!text.contains(ANSWER), "prefs.json 不许有 KBI 明文: {text}");
        assert!(!text.contains("response"), "response 字段已删除: {text}");

        let vault = win.vault.as_ref().expect("保险库仍解锁");
        let entry = vault.find(&ki_vault_id("prod")).expect("应答必须进 vault");
        assert_eq!(
            onekey::decode_ki_answers(entry.secret().expect("条目有 secret")),
            vec![ANSWER.to_string()]
        );
    });
}

/// 展示端判据：编辑页从 vault 读答案；锁着 / 没条目时只能拿到空表，
/// 不存在「旧明文回落」这条路。
#[test]
fn ki_answers_are_read_only_from_the_vault() {
    let ctx = egui::Context::default();
    let mut win = window_with_unlocked_vault(&ctx);
    let answers = vec!["token".to_string(), "yes".to_string()];
    win.vault.as_mut().unwrap().upsert(Entry::password(
        &ki_vault_id("prod"),
        "prod",
        &onekey::encode_ki_answers(&answers),
    )).expect("写保险库");

    assert_eq!(win.onekey_ki_answers("prod"), answers);
    assert!(win.onekey_ki_answers("other").is_empty());
    win.lock_vault();
    assert!(win.onekey_ki_answers("prod").is_empty(), "锁着不许读到答案");
}

/// P1-2：Authentication 页的解锁是只读的；真改了条目才落盘，且未知条目逐字保留。
#[test]
fn unlocking_never_rewrites_the_vault_file() {
    with_temp_profile(|| {
        let raw = r#"{"kind":"future_kind","id":"future","name":"未来凭据","token":"keep-me"}"#;
        let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut vault = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
        vault.insert(Entry::unknown(expected.clone())).unwrap();
        let bytes = vault.seal().unwrap();
        assert!(persist::save_vault(&bytes));

        let ctx = egui::Context::default();
        let mut win = window_with(
            std::sync::Arc::new(term_session::SessionPool::new()),
            &ctx,
            vec![],
        );
        win.vault_form.password = PW.to_string();
        win.submit_vault_form(false); // false = 解锁，不是新建
        assert_eq!(win.vault_form.error, None);
        assert_eq!(persist::load_vault(), Some(bytes.clone()), "解锁不得重写文件");

        // 真改了条目才落盘；未知条目不能被顺手抹掉。
        win.remember_password("prod", "new-password").unwrap();
        let changed = persist::load_vault().expect("编辑后必须落盘");
        assert_ne!(changed, bytes);
        let back = Vault::unlock(&changed, PW).unwrap();
        assert_eq!(back.find("future").unwrap().raw_json(), Some(&expected));
        assert_eq!(back.find("prod").unwrap().secret(), Some("new-password"));
    });
}
