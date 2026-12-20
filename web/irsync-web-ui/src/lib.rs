//! The web admin's screens (ADR-0059): the first visit's setup, the login,
//! and what a logged-in browser sees.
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
pub use irsync_web_api::{ServerReply, Stage};

mod screens;

pub use screens::Admin;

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

/// Where the screens get their data, and send their changes.
pub trait AdminData {
    /// What to show: the setup, the login, or the server.
    fn state(&self) -> Answer<Stage>;
    /// The first visit: the one-time code and a new password. Logs in.
    fn setup(&self, code: String, password: String) -> Answer<Stage>;
    fn login(&self, password: String) -> Answer<Stage>;
    fn logout(&self) -> Answer<Stage>;
    /// The daemon this web admin manages.
    fn server(&self) -> Answer<ServerReply>;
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
