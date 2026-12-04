//! U7 的宿主侧：调色板什么时候该发给内核、什么时候不该假装发过。
//!
//! 内核侧（「设了就生效」）在 `crates/term-screen/tests/queries.rs`，整条链
//! （「命令真的到了内核」）在 `crates/term-session/tests/palette_wiring.rs`。
//! 这里只钉**宿主那一步**的判断：`sent_palette` 这一格什么时候能被写。
//!
//! 为什么这层也值得测：写错的形态是「发失败也标记为已送」——那条会话此后
//! 再也收不到主题，而界面一切正常。屏幕不会报错，`vim` 只是按错的色渲染。

use std::sync::Arc;

use term_core::session::SessionConfig;
use term_core::theme::Palette;
use term_session::SessionPool;

use super::setup::tab_from;

fn empty_tab() -> crate::ui::tab::Tab {
    let pool = Arc::new(SessionPool::new());
    let ctx = egui::Context::default();
    let config = SessionConfig::new(term_core::session::Protocol::Shell);
    tab_from(&pool, config, None, egui::Id::new("palette-sync"), &ctx)
}

#[test]
fn a_disconnected_tab_never_claims_it_sent_the_palette() {
    let mut tab = empty_tab();
    assert!(tab.sent_palette.is_none(), "新标签出厂就是「还没送过」");

    tab.sync_palette(&Palette::builtin("default"));

    assert!(
        tab.sent_palette.is_none(),
        "没有会话时不许标记为已送：标了之后重连也不会补发，那条会话永远拿不到主题"
    );
}

#[test]
fn a_failed_send_is_not_recorded_as_sent() {
    let mut tab = empty_tab();
    // 伪造一个不在池里的会话 id：`set_palette` 会返回 `false`。
    tab.session = Some(9_999_999);
    let p = Palette::builtin("default");
    tab.sync_palette(&p);

    assert!(
        tab.sent_palette.is_none(),
        "发送失败不许记成已送：下一帧要能再试，否则主题永久丢失"
    );
}

#[test]
fn losing_the_session_clears_the_record_so_the_next_one_gets_it() {
    let mut tab = empty_tab();
    // 假设上一轮已经送成功过（会话活着时的形态）。
    tab.sent_palette = Some(Palette::builtin("default"));
    tab.session = None;

    tab.sync_palette(&Palette::builtin("default"));

    assert!(
        tab.sent_palette.is_none(),
        "断线时必须清掉记录：重连出来的是一条**新**会话，它还没收到过任何主题"
    );
}
