use std::future::{pending, ready, Future};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Waker};

use dioxus::dioxus_core::NoOpMutations;
use irsync_web_api::{
    Access, AccessSet, BrowseReply, Device, DeviceSet, Done, Folder, FolderAdd, FolderSet,
    IndexRunInfo, IndexingReply, InviteGrant, InviteInfo, InviteMade, InviteRequest, InvitesReply,
    Rename, Rights, ViewReply,
};

use super::*;
use crate::{AdminData, Answer};

struct Fake {
    stage: Stage,
    view: Result<ViewReply, Failure>,
    invites: Vec<InviteInfo>,
    runs: Vec<IndexRunInfo>,
}

fn done() -> Answer<Done> {
    Box::pin(ready(Ok(Done { said: Vec::new() })))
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
    fn view(&self) -> Answer<ViewReply> {
        Box::pin(ready(self.view.clone()))
    }
    fn browse(&self, path: String) -> Answer<BrowseReply> {
        Box::pin(ready(Ok(BrowseReply {
            roots: vec!["/srv".to_string()],
            path,
            names: Vec::new(),
            more: false,
        })))
    }
    fn folder_add(&self, _: FolderAdd) -> Answer<Done> {
        done()
    }
    fn folder_set(&self, _: FolderSet) -> Answer<Done> {
        done()
    }
    fn folder_rename(&self, _: Rename) -> Answer<Done> {
        done()
    }
    fn folder_remove(&self, _: String) -> Answer<Done> {
        done()
    }
    fn folder_access(&self, _: AccessSet) -> Answer<Done> {
        done()
    }
    fn device_set(&self, _: DeviceSet) -> Answer<Done> {
        done()
    }
    fn device_rename(&self, _: Rename) -> Answer<Done> {
        done()
    }
    fn device_remove(&self, _: String) -> Answer<Done> {
        done()
    }
    fn invites(&self) -> Answer<InvitesReply> {
        Box::pin(ready(Ok(InvitesReply {
            invites: self.invites.clone(),
        })))
    }
    fn invite_create(&self, _: InviteRequest) -> Answer<InviteMade> {
        Box::pin(ready(Err(Failure::Said("not in this test".to_string()))))
    }
    fn invite_cancel(&self, _: u64) -> Answer<Done> {
        done()
    }
    fn indexing(&self) -> Answer<IndexingReply> {
        Box::pin(ready(Ok(IndexingReply {
            runs: self.runs.clone(),
        })))
    }
    fn index_start(&self, _: String) -> Answer<IndexRunInfo> {
        Box::pin(ready(Err(Failure::Said("not in this test".to_string()))))
    }
    fn wait(&self, _: u32) -> Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(pending())
    }
    fn now(&self) -> u64 {
        10_000
    }
}

fn folder(name: &str, rw: &[&str], ro: &[&str]) -> Folder {
    Folder {
        name: name.to_string(),
        path: format!("/srv/{name}"),
        read_only: false,
        index_at_start: false,
        rw: rw.iter().map(|s| s.to_string()).collect(),
        ro: ro.iter().map(|s| s.to_string()).collect(),
    }
}

fn device(name: &str, this_web_admin: bool) -> Device {
    Device {
        name: name.to_string(),
        id: format!("{name}-id"),
        rights: Rights {
            admin: this_web_admin.then_some(Access::Rw),
            ..Rights::default()
        },
        this_web_admin,
    }
}

fn server(folders: Vec<Folder>, devices: Vec<Device>) -> Result<ViewReply, Failure> {
    Ok(ViewReply {
        daemon_id: "abc123".to_string(),
        allow_all_paths: false,
        folders,
        devices,
    })
}

fn fake(stage: Stage, view: Result<ViewReply, Failure>) -> Fake {
    Fake {
        stage,
        view,
        invites: Vec::new(),
        runs: Vec::new(),
    }
}

/// Runs `dom` until every answer has come, and renders it.
fn settle(mut dom: VirtualDom) -> String {
    dom.rebuild_in_place();
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..30 {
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

/// The whole page, as the web admin's state says.
fn render(fake: Fake) -> String {
    let data = Data(Rc::new(fake));
    settle(VirtualDom::new_with_props(Admin, AdminProps { data }))
}

#[component]
fn At(data: Data, section: Section) -> Element {
    use_context_provider(|| data.clone());
    let stage = use_signal(|| Some(Stage::In));
    rsx! { Shell { stage, start: section } }
}

/// A logged-in page opened at `section`.
fn render_at(fake: Fake, section: Section) -> String {
    let data = Data(Rc::new(fake));
    settle(VirtualDom::new_with_props(At, AtProps { data, section }))
}

#[test]
fn the_first_visit_asks_for_the_code_and_a_new_password_twice() {
    let html = render(fake(Stage::Setup, server(vec![], vec![])));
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
    let html = render(fake(Stage::Login, server(vec![], vec![])));
    assert!(html.contains("Log in"), "{html}");
    assert_eq!(html.matches("<input").count(), 1, "{html}");
    assert!(
        html.contains(r#"autocomplete="current-password""#),
        "{html}"
    );
}

#[test]
fn logged_in_it_opens_on_the_folders_with_who_may_use_each() {
    let f = folder("photos", &["laptop"], &["4f2a"]);
    let html = render(fake(
        Stage::In,
        server(
            vec![f],
            vec![device("web-admin", true), device("laptop", false)],
        ),
    ));
    assert!(html.contains("Shared folders"), "{html}");
    assert!(html.contains(r#"aria-current="page""#), "{html}");
    assert!(html.contains("/srv/photos"), "{html}");
    assert!(html.contains("abc123"), "{html}");
    assert!(html.contains("Access of laptop to photos"), "{html}");
    // An entry that names no device keeps a row of its own.
    assert!(html.contains("Access of 4f2a to photos"), "{html}");
    assert!(html.contains("Stop sharing"), "{html}");
    assert!(html.contains("Share a folder"), "{html}");
    assert!(html.contains("Log out"), "{html}");
    // On a phone the tab says only "Connect", so the tabs fit on one line.
    assert!(
        html.contains(r#"Connect<span class="hidden sm:inline"> a device</span>"#),
        "{html}"
    );
}

#[test]
fn a_server_with_no_folders_says_so() {
    let html = render(fake(Stage::In, server(vec![], vec![])));
    assert!(html.contains("No folder is shared yet."), "{html}");
}

#[test]
fn a_lost_session_goes_back_to_the_login() {
    let html = render(fake(Stage::In, Err(Failure::LoggedOut)));
    assert!(
        html.contains(r#"autocomplete="current-password""#),
        "{html}"
    );
    assert!(!html.contains("Log out"), "{html}");
}

#[test]
fn a_refusal_is_announced() {
    let html = render(fake(
        Stage::In,
        Err(Failure::Said("the daemon is not running".to_string())),
    ));
    assert!(html.contains(r#"role="alert""#), "{html}");
    assert!(html.contains("The daemon is not running"), "{html}");
}

#[test]
fn the_web_admin_cannot_remove_itself_from_the_devices() {
    let html = render_at(
        fake(
            Stage::In,
            server(
                vec![folder("photos", &["laptop"], &[])],
                vec![device("web-admin", true), device("laptop", false)],
            ),
        ),
        Section::Devices,
    );
    assert!(html.contains("This web admin"), "{html}");
    assert!(html.contains("laptop-id"), "{html}");
    assert!(html.contains("photos: Read and write"), "{html}");
    // Only the laptop may be removed.
    assert_eq!(html.matches(">Remove<").count(), 1, "{html}");
    // No allow_all_paths: no right to any path is offered.
    assert!(!html.contains("Any path"), "{html}");
    // Its own admin right is no choice.
    assert!(html.contains("so it keeps it"), "{html}");
    assert_eq!(html.matches(r#"id="admin-"#).count(), 1, "{html}");
}

#[test]
fn open_codes_are_listed_with_what_they_give() {
    let mut f = fake(Stage::In, server(vec![folder("photos", &[], &[])], vec![]));
    f.invites = vec![InviteInfo {
        number: 3,
        grants: vec![InviteGrant {
            folder: "photos".to_string(),
            access: Access::Ro,
        }],
        created_by: "web-admin".to_string(),
        created_at: 9_700,
        expires_at: 13_600,
    }];
    let html = render_at(f, Section::Connect);
    assert!(html.contains("Make the code"), "{html}");
    assert!(html.contains("Code 3: photos (read only)"), "{html}");
    assert!(html.contains("runs out in 1 hour"), "{html}");
    assert!(html.contains("Cancel code 3"), "{html}");
}

#[test]
fn a_code_needs_a_folder_to_give() {
    let html = render_at(fake(Stage::In, server(vec![], vec![])), Section::Connect);
    assert!(html.contains("Share a folder first"), "{html}");
    assert!(!html.contains("Make the code"), "{html}");
}

#[test]
fn a_running_index_shows_its_progress_and_cannot_start_twice() {
    let mut f = fake(
        Stage::In,
        server(
            vec![folder("photos", &[], &[]), folder("music", &[], &[])],
            vec![],
        ),
    );
    f.runs = vec![IndexRunInfo {
        folder: "photos".to_string(),
        path: "/srv/photos".to_string(),
        started_by: "web-admin".to_string(),
        started_at: 9_700,
        ended_at: 0,
        examined: 1200,
        hashed: 1000,
        bytes: 2_300_000_000,
        failed: 0,
        incomplete: false,
        error: String::new(),
    }];
    let html = render_at(f, Section::Indexing);
    assert!(
        html.contains("1,200 files looked at, 1,000 hashed (2.3 GB) so far"),
        "{html}"
    );
    assert!(html.contains("Indexing…"), "{html}");
    assert!(html.contains("Index music now"), "{html}");
    assert!(
        html.contains("Not indexed since the daemon started."),
        "{html}"
    );
}
