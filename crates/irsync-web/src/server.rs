//! The web admin's server: HTTPS (or plain HTTP on loopback), the
//! one-time setup code, the password login and the sessions, and the
//! calls the page makes, and the page itself (`page`).

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use irsync_client::admin::{RemoteOutcome, RemoteRequest};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::config::settings::Settings;
use irsync_web_api as api;
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;

use crate::backoff::Backoff;
use crate::code::SetupCode;
use crate::sessions::{self, Sessions};
use crate::setup_file::{self, SetupLines};
use crate::{cert, daemon, page, password};

/// How `irsync web-admin` was started.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// `--config`.
    pub config: Option<PathBuf>,
    /// `--listen`: instead of `[web_admin] listen`.
    pub listen: Option<SocketAddr>,
}

/// How long a browser has to finish the TLS handshake, and to send a
/// request's headers.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// The largest request body: a password and a code.
const MAX_BODY: usize = 16 * 1024;

struct App {
    config: PathBuf,
    settings: Settings,
    /// Over HTTPS: the cookie is `Secure`.
    secure: bool,
    password_path: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The one-time code, while no password is set.
    code: Option<SetupCode>,
    /// The password's hash, once set.
    hash: Option<String>,
    sessions: Sessions,
    backoff: Backoff,
}

impl App {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `headers` carry a live session.
    fn logged_in(&self, headers: &HeaderMap) -> bool {
        let Some(token) = token(headers) else {
            return false;
        };
        self.inner().sessions.touch(&token, Instant::now())
    }

    /// Opens a session for `peer`: the response that sets its cookie.
    fn open_session(&self, peer: IpAddr) -> Response {
        let mut inner = self.inner();
        inner.backoff.succeeded(peer);
        match inner.sessions.open(Instant::now()) {
            Ok(token) => (
                [(
                    header::SET_COOKIE,
                    sessions::set_cookie(&token, self.secure),
                )],
                Json(api::StateReply {
                    state: api::Stage::In,
                }),
            )
                .into_response(),
            Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        }
    }

    /// The refusal for `peer` while it must wait after failures.
    fn waiting(&self, peer: IpAddr) -> Option<Response> {
        let wait = self.inner().backoff.wait(peer, Instant::now())?;
        let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        Some(
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, secs.to_string())],
                Json(api::ErrorReply {
                    error: format!("too many tries: wait {secs} s"),
                }),
            )
                .into_response(),
        )
    }

    fn failed(&self, peer: IpAddr) {
        self.inner().backoff.failed(peer, Instant::now());
    }
}

/// The address a request came from.
#[derive(Clone, Copy)]
struct Peer(IpAddr);

fn token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|v| sessions::token_in(v).map(str::to_string))
}

fn error(status: StatusCode, msg: &str) -> Response {
    (
        status,
        Json(api::ErrorReply {
            error: msg.to_string(),
        }),
    )
        .into_response()
}

/// The page's address for a server bound to `local`.
fn page_url(local: SocketAddr, tls: bool) -> String {
    let scheme = if tls { "https" } else { "http" };
    let host = if local.ip().is_unspecified() {
        irsync_engine::platform::host_name()
            .ok()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".into())
    } else {
        match local.ip() {
            IpAddr::V6(ip) => format!("[{ip}]"),
            ip => ip.to_string(),
        }
    };
    format!("{scheme}://{host}:{}/", local.port())
}

/// Runs the web admin until it is told to stop.
pub async fn run(opts: Options) -> anyhow::Result<()> {
    let paths = Paths::resolve(opts.config.as_deref());
    let settings = Config::load(&paths)?.settings;
    let w = &settings.web_admin;
    let listen = opts.listen.unwrap_or(w.listen);
    if !w.tls && !listen.ip().is_loopback() {
        bail!(
            "plain HTTP (tls = false in [web_admin]) only on a loopback address, \
             such as 127.0.0.1:{}; {listen} is not one",
            listen.port()
        );
    }
    if w.identity.symlink_metadata().is_err() {
        bail!(
            "no web admin key at {}: `irsync setup --web-admin=yes` sets the web admin up",
            w.identity.display()
        );
    }
    let tls = if w.tls {
        if w.cert.symlink_metadata().is_err() {
            bail!(
                "no certificate at {}: `irsync setup --web-admin=yes` makes one",
                w.cert.display()
            );
        }
        if cert::renew_if_due(&w.cert, &w.cert_key)? {
            tracing::warn!(cert = %w.cert.display(), "renewed the self-signed certificate");
        }
        Some(cert::load(&w.cert, &w.cert_key)?)
    } else {
        None
    };
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("listening on {listen}"))?;
    let local = listener.local_addr()?;
    let url = page_url(local, tls.is_some());
    let password_path = password::path_for(&w.identity);
    let hash = password::read(&password_path)?;
    let state = settings.state_dir.clone();
    let code = if hash.is_none() {
        let code = SetupCode::new()?;
        let lines = SetupLines {
            url: url.clone(),
            code: code.shown(),
            fingerprint: tls.as_ref().map(|t| t.fingerprint.clone()),
        };
        for l in lines.lines() {
            eprintln!("{l}");
        }
        if let Err(e) = setup_file::write(&state, &lines) {
            tracing::warn!("writing {}: {e}", setup_file::path(&state).display());
        }
        Some(code)
    } else {
        setup_file::remove(&state);
        None
    };
    eprintln!("irsync web-admin: serving {url}");
    let secure = tls.is_some();
    let app = Arc::new(App {
        config: paths.config.clone(),
        settings,
        secure,
        password_path,
        inner: Mutex::new(Inner {
            code,
            hash,
            ..Inner::default()
        }),
    });
    let router = router(app);
    let acceptor = tls.map(|t| TlsAcceptor::from(t.config));
    let stop = irsync_engine::platform::stop_signal();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            r = listener.accept() => match r {
                Ok((tcp, peer)) => {
                    tokio::spawn(serve(tcp, peer, acceptor.clone(), router.clone()));
                }
                Err(e) => {
                    tracing::warn!("accepting a connection: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
        }
    }
    setup_file::remove(&state);
    Ok(())
}

/// Serves one connection from `peer`.
async fn serve(tcp: TcpStream, peer: SocketAddr, tls: Option<TlsAcceptor>, router: Router) {
    let router = router.layer(Extension(Peer(peer.ip().to_canonical())));
    let svc = TowerToHyperService::new(router);
    let http = {
        let mut b = hyper::server::conn::http1::Builder::new();
        b.timer(TokioTimer::new()).header_read_timeout(HANDSHAKE);
        b
    };
    let result = match tls {
        Some(acceptor) => match tokio::time::timeout(HANDSHAKE, acceptor.accept(tcp)).await {
            Ok(Ok(stream)) => http.serve_connection(TokioIo::new(stream), svc).await,
            Ok(Err(e)) => {
                tracing::debug!(%peer, "TLS handshake: {e}");
                return;
            }
            Err(_) => return,
        },
        None => http.serve_connection(TokioIo::new(tcp), svc).await,
    };
    if let Err(e) = result {
        tracing::debug!(%peer, "connection: {e}");
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(page::index))
        .route("/assets/{name}", get(page::asset))
        .route(api::STATE, get(state))
        .route(api::SETUP, post(setup))
        .route(api::LOGIN, post(login))
        .route(api::LOGOUT, post(logout))
        .route(api::SERVER, get(server))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(guard))
        .with_state(app)
}

/// For every request: a change (POST) must say it sends JSON, which a
/// page on another site cannot make a browser send without asking first;
/// and every answer keeps itself out of caches and frames.
async fn guard(req: Request, next: Next) -> Response {
    if req.method() == Method::POST {
        let json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next().map(str::trim) == Some("application/json"));
        if !json {
            return error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "send JSON (Content-Type: application/json)",
            );
        }
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    for (k, v) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // The page is WebAssembly, which needs 'wasm-unsafe-eval' to be
        // compiled; it allows no other script than the page's own files.
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; frame-ancestors 'none'",
        ),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    res
}

/// What the page should show: the setup (no password yet), the login,
/// or the admin pages.
async fn state(State(app): State<Arc<App>>, headers: HeaderMap) -> Json<api::StateReply> {
    let state = if app.inner().hash.is_none() {
        api::Stage::Setup
    } else if app.logged_in(&headers) {
        api::Stage::In
    } else {
        api::Stage::Login
    };
    Json(api::StateReply { state })
}

/// The first visit: the one-time code and a new password. Logs in.
async fn setup(
    State(app): State<Arc<App>>,
    Extension(Peer(peer)): Extension<Peer>,
    Json(body): Json<api::SetupRequest>,
) -> Response {
    if app.inner().hash.is_some() {
        return error(StatusCode::CONFLICT, "a password is set already: log in");
    }
    if let Some(r) = app.waiting(peer) {
        return r;
    }
    let right = app
        .inner()
        .code
        .as_ref()
        .is_some_and(|c| c.matches(&body.code));
    if !right {
        app.failed(peer);
        tracing::warn!(%peer, "web admin: wrong setup code");
        return error(StatusCode::UNAUTHORIZED, "wrong code");
    }
    if let Some(p) = password::problem(&body.password) {
        return error(StatusCode::BAD_REQUEST, &p);
    }
    let pw = body.password;
    let hash = match tokio::task::spawn_blocking(move || password::hash(&pw)).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    {
        let mut inner = app.inner();
        // Another browser may have finished the setup meanwhile.
        if inner.hash.is_some() {
            return error(StatusCode::CONFLICT, "a password is set already: log in");
        }
        if let Err(e) = password::write(&app.password_path, &hash) {
            return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"));
        }
        inner.hash = Some(hash);
        inner.code = None;
    }
    setup_file::remove(&app.settings.state_dir);
    tracing::warn!(%peer, "web admin: password set");
    app.open_session(peer)
}

async fn login(
    State(app): State<Arc<App>>,
    Extension(Peer(peer)): Extension<Peer>,
    Json(body): Json<api::LoginRequest>,
) -> Response {
    let Some(hash) = app.inner().hash.clone() else {
        return error(
            StatusCode::CONFLICT,
            "no password yet: finish the setup first",
        );
    };
    if let Some(r) = app.waiting(peer) {
        return r;
    }
    let pw = body.password;
    let right = tokio::task::spawn_blocking(move || password::verify(&hash, &pw))
        .await
        .unwrap_or(false);
    if !right {
        app.failed(peer);
        tracing::warn!(%peer, "web admin: wrong password");
        return error(StatusCode::UNAUTHORIZED, "wrong password");
    }
    tracing::info!(%peer, "web admin: logged in");
    app.open_session(peer)
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(t) = token(&headers) {
        app.inner().sessions.close(&t);
    }
    (
        [(header::SET_COOKIE, sessions::clear_cookie(app.secure))],
        Json(api::StateReply {
            state: api::Stage::Login,
        }),
    )
        .into_response()
}

/// The daemon this web admin manages: its id and its exports. Proves the
/// web admin's key works; the pages build on the same calls.
async fn server(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !app.logged_in(&headers) {
        return error(StatusCode::UNAUTHORIZED, "log in first");
    }
    match daemon::ask(&app.config, &app.settings, RemoteRequest::View).await {
        Ok(RemoteOutcome::View(v)) => {
            let id = <[u8; 32]>::try_from(v.daemon_id.as_slice())
                .ok()
                .and_then(|b| iroh::EndpointId::from_bytes(&b).ok())
                .map(|id| id.to_string())
                .unwrap_or_default();
            let exports = v.exports.into_iter().map(|e| e.name).collect();
            Json(api::ServerReply {
                daemon_id: id,
                exports,
            })
            .into_response()
        }
        Ok(_) => error(
            StatusCode::BAD_GATEWAY,
            "the daemon answered something else",
        ),
        Err(e) => error(StatusCode::BAD_GATEWAY, &format!("{e:#}")),
    }
}
