//! The web admin's screens (ADR-0059): the first visit's setup, the login,
//! and the pages of a logged-in browser: folders, devices, connecting a
//! device, and indexing.
//!
//! The components never call the server themselves. They get their data
//! through [`AdminData`], which the page in the browser implements with
//! the web admin's JSON calls, and which a desktop or mobile app can later
//! implement with `irsync-client` directly, reusing these screens.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use dioxus::prelude::*;
pub use irsync_web_api::{
    Access, AccessSet, BrowseReply, Device, DeviceSet, Done, Folder, FolderAdd, FolderSet,
    IndexRunInfo, IndexingReply, InviteGrant, InviteInfo, InviteMade, InviteRequest, InvitesReply,
    Rename, Rights, Stage, ViewReply,
};

mod screens;
mod text;

pub use screens::{Admin, Section};

/// Why a call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The session is gone (it timed out, or the web admin restarted):
    /// the page goes back to the login.
    LoggedOut,
    /// Anything else, in words for the person at the page.
    Said(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::LoggedOut => f.write_str("you are logged out: log in again"),
            Failure::Said(s) => f.write_str(s),
        }
    }
}

/// An answer that comes later.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T, Failure>>>>;

/// Where the screens get their data, and send their changes. Each change
/// is one transaction on the daemon; its refusal is a [`Failure::Said`]
/// with the daemon's reason.
pub trait AdminData {
    /// What to show: the setup, the login, or the pages.
    fn state(&self) -> Answer<Stage>;
    /// The first visit: the one-time code and a new password. Logs in.
    fn setup(&self, code: String, password: String) -> Answer<Stage>;
    fn login(&self, password: String) -> Answer<Stage>;
    fn logout(&self) -> Answer<Stage>;
    /// The daemon's folders and devices.
    fn view(&self) -> Answer<ViewReply>;
    /// The folders inside `path`; an empty `path`, the roots to start at.
    fn browse(&self, path: String) -> Answer<BrowseReply>;
    fn folder_add(&self, add: FolderAdd) -> Answer<Done>;
    fn folder_set(&self, set: FolderSet) -> Answer<Done>;
    fn folder_rename(&self, rename: Rename) -> Answer<Done>;
    fn folder_remove(&self, name: String) -> Answer<Done>;
    /// What a device may do with a folder.
    fn folder_access(&self, set: AccessSet) -> Answer<Done>;
    /// A device's server-wide rights.
    fn device_set(&self, set: DeviceSet) -> Answer<Done>;
    fn device_rename(&self, rename: Rename) -> Answer<Done>;
    /// Removes a device, and the folder access given to it.
    fn device_remove(&self, name: String) -> Answer<Done>;
    /// The open invites.
    fn invites(&self) -> Answer<InvitesReply>;
    fn invite_create(&self, req: InviteRequest) -> Answer<InviteMade>;
    fn invite_cancel(&self, number: u64) -> Answer<Done>;
    /// The latest indexing run of each folder.
    fn indexing(&self) -> Answer<IndexingReply>;
    /// Starts indexing a folder; the run goes on after the answer.
    fn index_start(&self, folder: String) -> Answer<IndexRunInfo>;
    /// Resolves after `ms` milliseconds: how the indexing page waits
    /// between looks at a running run.
    fn wait(&self, ms: u32) -> Pin<Box<dyn Future<Output = ()>>>;
    /// The time now, in Unix seconds.
    fn now(&self) -> u64;
}

/// An [`AdminData`] for the screens to share.
#[derive(Clone)]
pub struct Data(pub Rc<dyn AdminData>);

impl PartialEq for Data {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The screens with `data`, as the root of a page or an app.
pub fn app(data: Data) -> Element {
    rsx! { Admin { data } }
}
