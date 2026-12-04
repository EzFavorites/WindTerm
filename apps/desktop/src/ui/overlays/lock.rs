//! 锁屏遮罩（E-LOCK）。
//!
//! 视觉对齐参考图：整窗暗底，只有一行蓝色 `Screen Locked` 和一个带小眼睛的密码
//! 输入框；Enter 提交，输错才在框下出一行红字。没有 emoji、说明段和按钮组——
//! 那些东西把「屏已锁」这件事淹没了。
//!
//! 语义仍复用 `term-vault` 的主密码：解锁时对 `vault.ztv` 做一次 `Vault::unlock`，
//! 成功才把内存里的保险库重新挂上。没建过库时输入任意非空口令即创建，Esc 是
//! **无库时**唯一的逃生口（有库时没有可见 Cancel，避免给人「点一下就不用密码」
//! 的错觉；本帧仍会先消费后台脚本的非键盘往返队列，见 `pre_update_gate.rs`）。

use crate::ui::*;
use term_app::lock::LockAction;
use term_runtime::persist;
use term_vault::{Vault, VaultError};

/// 参考图锁屏标题的蓝，取自金图而非主题色——这是暗底上唯一的强调色。
const TITLE_BLUE: egui::Color32 = egui::Color32::from_rgb(0x4C, 0xA6, 0xFF);

impl TerminalWindow {
    /// 画在所有面板之上的全屏遮罩。`locked` 为真时其余 UI 都不画（见 `mod.rs`）。
    pub(in crate::ui) fn draw_lock(&mut self, ctx: &egui::Context) {
        if !self.view.lock.locked {
            return;
        }
        let has_vault = persist::has_vault();
        let lang = self.lang();
        let title = t(lang, "Screen Locked");
        let hint = t(lang, "Password");
        // P2-7：锁屏上那行红字要说清**为什么**打不开（坏文件 / 不支持的格式 /
        // 密码不对），而不是一律「密码错误」。失败路径把 VaultError 文案写进
        // vault_form.error，这里优先显示它；没有诊断时才回落到通用文案。
        let error_text = if self.view.lock.error {
            self.vault_form
                .error
                .clone()
                .unwrap_or_else(|| t(lang, "Wrong master password").to_string())
        } else {
            String::new()
        };
        let mut submit = false;
        let mut cancel = false;

        // 锁屏覆盖层只拿得到 `Context`（帧首前置阶段），这里按 `CentralPanel`
        // 的内部做法临时造一层根 `Ui`。
        let mut root = crate::ui::root_ui::root_ui(ctx, "lock_screen");
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(&mut root, |ui| {
                let size = ui.available_size();
                let field_width = (size.x * 0.32).clamp(240.0, 580.0);
                // 标题 + 输入框是**一组**：整组在窗口正中，而不是标题吊在上三分之一、
                // 输入框甩到下面。先算这一组的高度，顶部留白一次给足。
                let title_h = 24.0;
                let gap = 28.0;
                let field_h = 24.0;
                let error_h = if error_text.is_empty() { 0.0 } else { 40.0 };
                let group_h = title_h + gap + field_h + error_h;
                ui.add_space((size.y - group_h) * 0.5);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(title).color(TITLE_BLUE).size(18.0));
                    ui.add_space(gap);
                    // 显式水平居中：`vertical_centered` 里的嵌套 horizontal 在 egui
                    // 下仍按整宽排布，会把输入框顶到最左。填掉两侧留白才钉得住。
                    let field_w = field_width - 26.0;
                    let group_w = field_w + 6.0 + 20.0; // 输入框 + 间隔 + 眼睛
                    ui.horizontal(|ui| {
                        ui.add_space((size.x - group_w) * 0.5);
                        let field = egui::TextEdit::singleline(&mut self.lock_password)
                            .password(!self.show_lock_password)
                            .hint_text(hint)
                            .desired_width(field_w);
                        let resp = ui.add(field);
                        eye(ui, &mut self.show_lock_password);
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submit = true;
                        }
                        // 第一次进入锁屏、以及输错清空之后，把光标交回密码框。
                        if self.lock_password.is_empty() && !resp.has_focus() {
                            resp.request_focus();
                        }
                    });
                    if !error_text.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(egui::Color32::LIGHT_RED, &error_text);
                    }
                });
                // 无库时给一条不占界面的退路；有库时 Esc 不解锁。
                if !has_vault && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
            });

        if cancel {
            self.lock_password.clear();
            self.show_lock_password = false;
            self.dispatch_action(Action::Lock(LockAction::Cancel));
            return;
        }
        if submit {
            let outcome = self.verify_lock_password(has_vault);
            self.lock_password.clear();
            self.show_lock_password = false;
            match outcome {
                Ok(()) => self.dispatch_action(Action::Lock(LockAction::Unlock)),
                Err(e) => {
                    // 诊断要活到下一帧：reducer 只置一个 bool，文案由这里带过去。
                    self.vault_form.error = Some(e.to_string());
                    self.dispatch_action(Action::Lock(LockAction::Failed));
                }
            }
        }
    }

    /// 校验主密码：有库就解密一次，没库就创建一个空库。
    ///
    /// **解锁是只读的**：不 seal、不 save_vault。旧实现每次解锁都重写整份
    /// 文件，而 seal 只序列化本版本认识的条目——一条未来版本 / 手改写进来的
    /// 未知 kind 条目就此被永久删除，且没有备份。只有「新建空库」才写盘：
    /// 不写的话下次进来还是「没有库」，用户会以为没建成。
    ///
    /// 错误原样返回给调用方上屏：坏文件要给「请从备份恢复」这类可操作诊断，
    /// 不能跟「密码错误」混成一句话。
    fn verify_lock_password(&mut self, has_vault: bool) -> Result<(), VaultError> {
        let password = self.lock_password.clone();
        if password.is_empty() {
            return Err(VaultError::WeakPassword);
        }
        if has_vault {
            let bytes = persist::load_vault()
                .ok_or(VaultError::Corrupt("无法读取保险库文件"))?;
            let vault = Vault::unlock(&bytes, &password)?;
            self.vault = Some(vault);
        } else {
            let mut vault = Vault::create(&password)?;
            // 新建空库必须落盘；写盘失败只记一条提示，别把人困在锁屏里。
            match vault.seal() {
                Ok(bytes) if !persist::save_vault(&bytes) => {
                    self.log_note = Some("保险库已创建，但写盘失败；本次运行仍可用".to_string());
                }
                Err(e) => {
                    self.log_note = Some(format!("保险库已创建，但重新封印失败：{e}"));
                }
                _ => {}
            }
            self.vault = Some(vault);
        }
        self.vault_form.error = None;
        // 与主 Authentication 页解锁路径一致：历史纳入主密码模型。
        self.load_history_from_vault();
        Ok(())
    }
}

/// 密码框右侧的小眼睛：闭眼时画一道斜杠。用 egui 的 shape 画，不依赖 emoji 字体。
fn eye(ui: &mut egui::Ui, shown: &mut bool) {
    let resp = ui.add(
        egui::Button::new("")
            .frame(false)
            .min_size(egui::Vec2::splat(20.0)),
    );
    let color = ui.visuals().text_color();
    let center = resp.rect.center();
    let stroke = egui::Stroke::new(1.2, color);
    ui.painter().add(egui::Shape::Ellipse(
        egui::epaint::EllipseShape::stroke(center, egui::Vec2::new(7.5, 4.5), stroke),
    ));
    ui.painter()
        .add(egui::Shape::circle_filled(center, 2.8, color));
    if !*shown {
        ui.painter().add(egui::Shape::line_segment(
            [
                resp.rect.min + egui::Vec2::new(2.0, resp.rect.height() - 3.0),
                resp.rect.max - egui::Vec2::new(2.0, resp.rect.height() - 3.0),
            ],
            stroke,
        ));
    }
    if resp.clicked() {
        *shown = !*shown;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::lifecycle_test_support::{window_with, with_temp_profile};
    use term_vault::{Entry, KdfParams};

    const PW: &str = "correct-horse-battery-staple";

    fn lock_window(ctx: &egui::Context) -> TerminalWindow {
        window_with(
            std::sync::Arc::new(term_session::SessionPool::new()),
            ctx,
            vec![],
        )
    }

    /// P2-7：坏 vault 在锁屏上要给「从备份恢复」这类可操作诊断，
    /// 不能再跟「密码错误」混成同一句红字。
    #[test]
    fn a_corrupt_vault_reports_recovery_instead_of_a_bad_password() {
        with_temp_profile(|| {
            let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
            v.insert(Entry::password("a", "一", "s")).unwrap();
            let mut broken = v.seal().unwrap();
            broken[0] = b'X'; // magic 不匹配 → VaultError::Corrupt
            assert!(persist::save_vault(&broken));

            let mut win = lock_window(&egui::Context::default());
            win.lock_password = PW.to_string();
            let err = win.verify_lock_password(true).expect_err("坏文件必须报错");
            assert!(matches!(err, VaultError::Corrupt(_)), "实际错误: {err:?}");
            assert!(err.to_string().contains("请从备份恢复"), "文案: {err}");
        });
    }

    #[test]
    fn a_wrong_password_is_reported_as_a_decryption_failure() {
        with_temp_profile(|| {
            let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
            assert!(persist::save_vault(&v.seal().unwrap()));

            let mut win = lock_window(&egui::Context::default());
            win.lock_password = "this is the wrong password".to_string();
            let err = win.verify_lock_password(true).expect_err("错密码必须报错");
            assert_eq!(err, VaultError::BadPassword);
            // AEAD 分不清密码错与文件被改，文案必须同时覆盖两种可能。
            assert!(err.to_string().contains("主密码不对"));
            assert!(err.to_string().contains("文件被改动过"));
        });
    }

    /// P1-2：锁屏解锁同样是只读的，未知条目不能被重写盘抹掉。
    #[test]
    fn unlocking_from_the_lock_screen_never_rewrites_the_file() {
        with_temp_profile(|| {
            let raw = r#"{"kind":"future_kind","id":"future","token":"keep-me"}"#;
            let expected: serde_json::Value = serde_json::from_str(raw).unwrap();
            let mut v = Vault::create_with(PW, KdfParams::fast_for_tests(), None).unwrap();
            v.insert(Entry::unknown(expected.clone())).unwrap();
            let bytes = v.seal().unwrap();
            assert!(persist::save_vault(&bytes));

            let mut win = lock_window(&egui::Context::default());
            win.lock_password = PW.to_string();
            assert!(win.verify_lock_password(true).is_ok());
            assert_eq!(persist::load_vault(), Some(bytes), "解锁不得重写文件");
            assert_eq!(
                win.vault.as_ref().unwrap().find("future").unwrap().raw_json(),
                Some(&expected)
            );
        });
    }

    /// 锁屏的密码校验必须走 Vault 自身，不能自己比一段明文。
    /// 这里用真 `Vault::create` / `unlock` 验一次往返语义。
    #[test]
    fn a_created_vault_unlocks_with_the_same_password_only() {
        let mut v = Vault::create("correct horse").unwrap();
        let bytes = v.seal().unwrap();
        assert!(Vault::unlock(&bytes, "correct horse").is_ok());
        assert!(Vault::unlock(&bytes, "wrong").is_err());
    }

    /// 视觉回归的纯数据断言：标题用金图的原词，别再塞回 emoji / 前缀图标。
    #[test]
    fn the_lock_title_uses_the_original_wording() {
        use term_app::i18n::{t, Lang};
        let title = t(Lang::En, "Screen Locked");
        assert_eq!(title, "Screen Locked");
        assert!(title.chars().all(|c| c.is_ascii_alphabetic() || c == ' '));
    }
}
