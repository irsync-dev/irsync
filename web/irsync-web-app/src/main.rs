//! The web admin's page in the browser: the screens of `irsync-web-ui`,
//! with their data from the web admin's JSON calls (`irsync-web-api`).

use std::rc::Rc;

use dioxus::prelude::*;
use irsync_web_api as api;
use irsync_web_ui::{
    AccessSet, AdminData, Answer, BrowseReply, Data, DeviceSet, Done, Failure, FolderAdd,
    FolderSet, IndexRunInfo, IndexingReply, InviteMade, InviteRequest, InvitesReply, Rename, Stage,
    ViewReply,
};
use serde::de::DeserializeOwned;
use std::future::Future;
use std::pin::Pin;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestCredentials, RequestInit, Response};

fn main() {
    dioxus::launch(Root);
}

#[component]
fn Root() -> Element {
    let data = use_hook(|| Data(Rc::new(Http)));
    rsx! {
        irsync_web_ui::Admin { data }
    }
}

/// The web admin's JSON calls, on the page's own origin.
struct Http;

impl AdminData for Http {
    fn state(&self) -> Answer<Stage> {
        Box::pin(async { Ok(get::<api::StateReply>(api::STATE).await?.state) })
    }

    fn setup(&self, code: String, password: String) -> Answer<Stage> {
        Box::pin(async move {
            let body = api::SetupRequest { code, password };
            Ok(post::<_, api::StateReply>(api::SETUP, &body).await?.state)
        })
    }

    fn login(&self, password: String) -> Answer<Stage> {
        Box::pin(async move {
            let body = api::LoginRequest { password };
            Ok(post::<_, api::StateReply>(api::LOGIN, &body).await?.state)
        })
    }

    fn logout(&self) -> Answer<Stage> {
        Box::pin(async { Ok(post::<_, api::StateReply>(api::LOGOUT, &()).await?.state) })
    }

    fn view(&self) -> Answer<ViewReply> {
        Box::pin(get(api::VIEW))
    }

    fn browse(&self, path: String) -> Answer<BrowseReply> {
        Box::pin(async move { post(api::BROWSE, &api::BrowseRequest { path }).await })
    }

    fn folder_add(&self, add: FolderAdd) -> Answer<Done> {
        Box::pin(async move { post(api::FOLDER_ADD, &add).await })
    }

    fn folder_set(&self, set: FolderSet) -> Answer<Done> {
        Box::pin(async move { post(api::FOLDER_SET, &set).await })
    }

    fn folder_rename(&self, rename: Rename) -> Answer<Done> {
        Box::pin(async move { post(api::FOLDER_RENAME, &rename).await })
    }

    fn folder_remove(&self, name: String) -> Answer<Done> {
        Box::pin(async move { post(api::FOLDER_REMOVE, &api::Named { name }).await })
    }

    fn folder_access(&self, set: AccessSet) -> Answer<Done> {
        Box::pin(async move { post(api::FOLDER_ACCESS, &set).await })
    }

    fn device_set(&self, set: DeviceSet) -> Answer<Done> {
        Box::pin(async move { post(api::DEVICE_SET, &set).await })
    }

    fn device_rename(&self, rename: Rename) -> Answer<Done> {
        Box::pin(async move { post(api::DEVICE_RENAME, &rename).await })
    }

    fn device_remove(&self, name: String) -> Answer<Done> {
        Box::pin(async move { post(api::DEVICE_REMOVE, &api::Named { name }).await })
    }

    fn invites(&self) -> Answer<InvitesReply> {
        Box::pin(get(api::INVITES))
    }

    fn invite_create(&self, req: InviteRequest) -> Answer<InviteMade> {
        Box::pin(async move { post(api::INVITE_CREATE, &req).await })
    }

    fn invite_cancel(&self, number: u64) -> Answer<Done> {
        Box::pin(async move { post(api::INVITE_CANCEL, &api::Numbered { number }).await })
    }

    fn indexing(&self) -> Answer<IndexingReply> {
        Box::pin(get(api::INDEXING))
    }

    fn index_start(&self, folder: String) -> Answer<IndexRunInfo> {
        Box::pin(async move { post(api::INDEX_START, &api::Named { name: folder }).await })
    }

    fn wait(&self, ms: u32) -> Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(async move {
            let promise = js_sys::Promise::new(&mut |resolve, _| {
                if let Some(w) = web_sys::window() {
                    let ms = i32::try_from(ms).unwrap_or(i32::MAX);
                    let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
                }
            });
            let _ = JsFuture::from(promise).await;
        })
    }

    fn now(&self) -> u64 {
        // Milliseconds since 1970, as a float.
        (js_sys::Date::now() / 1000.0) as u64
    }
}

async fn get<T: DeserializeOwned>(path: &str) -> Result<T, Failure> {
    call("GET", path, None).await
}

async fn post<B: serde::Serialize, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> Result<T, Failure> {
    let body = serde_json::to_string(body).map_err(|e| Failure::Said(e.to_string()))?;
    call("POST", path, Some(body)).await
}

fn js(e: JsValue) -> Failure {
    Failure::Said(e.as_string().unwrap_or_else(|| format!("{e:?}")))
}

/// One call. A 401 on a call that needs a session means it is gone; on
/// the setup and the login, it means a wrong code or password.
async fn call<T: DeserializeOwned>(
    method: &str,
    path: &str,
    body: Option<String>,
) -> Result<T, Failure> {
    let init = RequestInit::new();
    init.set_method(method);
    init.set_credentials(RequestCredentials::SameOrigin);
    if let Some(b) = &body {
        init.set_body(&JsValue::from_str(b));
    }
    let req = Request::new_with_str_and_init(path, &init).map_err(js)?;
    if body.is_some() {
        req.headers()
            .set("Content-Type", "application/json")
            .map_err(js)?;
    }
    let window = web_sys::window().ok_or_else(|| Failure::Said("no window".to_string()))?;
    let res: Response = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|_| Failure::Said("the web admin does not answer".to_string()))?
        .dyn_into()
        .map_err(js)?;
    let text = JsFuture::from(res.text().map_err(js)?)
        .await
        .map_err(js)?
        .as_string()
        .unwrap_or_default();
    if res.ok() {
        return serde_json::from_str(&text)
            .map_err(|e| Failure::Said(format!("the web admin's answer does not read: {e}")));
    }
    let needs_session = path != api::SETUP && path != api::LOGIN;
    if res.status() == 401 && needs_session {
        return Err(Failure::LoggedOut);
    }
    Err(Failure::Said(
        serde_json::from_str::<api::ErrorReply>(&text)
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("the web admin answered {}", res.status())),
    ))
}
