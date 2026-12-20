use std::future::{ready, Future};
use std::rc::Rc;
use std::task::{Context, Waker};

use dioxus::dioxus_core::NoOpMutations;
use irsync_web_api::ServerReply;

use super::*;
use crate::{AdminData, Answer};

struct Fake {
    stage: Stage,
    server: Result<ServerReply, Failure>,
}

impl AdminData for Fake {
    fn state(&self) -> Answer<Stage> {
        Box::pin(ready(Ok(self.stage)))
    }
    fn setup(&self, _: String, _: String) -> Answer<Stage> {
        Box::pin(ready(Ok(Stage::In)))
    }
    fn login(&self, _: String) -> Answer<Stage> {
        Box::pin(ready(Ok(Stage::In)))
    }
    fn logout(&self) -> Answer<Stage> {
        Box::pin(ready(Ok(Stage::Login)))
    }
    fn server(&self) -> Answer<ServerReply> {
        Box::pin(ready(self.server.clone()))
    }
}

fn exports(names: &[&str]) -> Result<ServerReply, Failure> {
    Ok(ServerReply {
        daemon_id: "abc123".to_string(),
        exports: names.iter().map(|n| n.to_string()).collect(),
    })
}

/// The page as HTML once every answer has come.
fn render(fake: Fake) -> String {
    let data = Data(Rc::new(fake));
    let mut dom = VirtualDom::new_with_props(Admin, AdminProps { data });
    dom.rebuild_in_place();
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..20 {
        let ready = {
            let mut work = std::pin::pin!(dom.wait_for_work());
            work.as_mut().poll(&mut cx).is_ready()
        };
        if !ready {
            break;
        }
        dom.render_immediate(&mut NoOpMutations);
    }
    dioxus::ssr::render(&dom)
}

#[test]
fn the_first_visit_asks_for_the_code_and_a_new_password_twice() {
    let html = render(Fake {
        stage: Stage::Setup,
        server: exports(&[]),
    });
    assert!(html.contains("Finish setting up"), "{html}");
    assert!(html.contains(r#"for="code""#), "{html}");
    assert!(html.contains(r#"autocomplete="one-time-code""#), "{html}");
    assert_eq!(
        html.matches(r#"autocomplete="new-password""#).count(),
        2,
        "{html}"
    );
    assert!(html.contains("At least 12 characters."), "{html}");
}

#[test]
fn the_login_asks_for_the_password_only() {
    let html = render(Fake {
        stage: Stage::Login,
        server: exports(&[]),
    });
    assert!(html.contains("Log in"), "{html}");
    assert_eq!(html.matches("<input").count(), 1, "{html}");
    assert!(
        html.contains(r#"autocomplete="current-password""#),
        "{html}"
    );
}

#[test]
fn logged_in_it_shows_the_server_and_its_folders() {
    let html = render(Fake {
        stage: Stage::In,
        server: exports(&["photos", "music"]),
    });
    assert!(html.contains("abc123"), "{html}");
    assert!(html.contains("<li>photos</li>"), "{html}");
    assert!(html.contains("<li>music</li>"), "{html}");
    assert!(html.contains("Log out"), "{html}");
}

#[test]
fn a_server_with_no_folders_says_so() {
    let html = render(Fake {
        stage: Stage::In,
        server: exports(&[]),
    });
    assert!(html.contains("None yet."), "{html}");
}

#[test]
fn a_lost_session_goes_back_to_the_login() {
    let html = render(Fake {
        stage: Stage::In,
        server: Err(Failure::LoggedOut),
    });
    assert!(
        html.contains(r#"autocomplete="current-password""#),
        "{html}"
    );
}

#[test]
fn a_refusal_is_announced() {
    let html = render(Fake {
        stage: Stage::In,
        server: Err(Failure::Said("the daemon is not running".to_string())),
    });
    assert!(html.contains(r#"role="alert""#), "{html}");
    assert!(html.contains("The daemon is not running"), "{html}");
}
