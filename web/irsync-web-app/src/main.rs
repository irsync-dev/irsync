//! The web admin's page in the browser: the screens of `irsync-web-ui`,
//! with their data from the web admin's JSON calls (`irsync-web-api`).

use std::rc::Rc;

use dioxus::prelude::*;
use irsync_web_api as api;
use irsync_web_ui::{AdminData, Answer, Data, Failure, ServerReply, Stage};
use serde::de::DeserializeOwned;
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
        document::Stylesheet { href: asset!("/assets/app.css") }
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

    fn server(&self) -> Answer<ServerReply> {
        Box::pin(get::<ServerReply>(api::SERVER))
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
