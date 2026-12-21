//! `irsync web-admin` (ADR-0059): the first visit with its one-time code,
//! the password, the session cookie, the slow-down after failures, the
//! call through to the daemon, and the certificate `irsync setup` makes.
//! A daemon and a web admin on loopback; the browser is a few lines of
//! HTTP/1.1 below.
#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use common::bin::irsync_command;

/// A home with an offline daemon config and `extra` appended; kills
/// what it started when dropped.
struct Home {
    dir: tempfile::TempDir,
    children: Vec<Child>,
}

impl Home {
    fn new(extra: &str) -> Home {
        let h = Home {
            dir: tempfile::tempdir().unwrap(),
            children: Vec::new(),
        };
        let cfg = h.path().join(".config/irsync");
        std::fs::create_dir_all(&cfg).unwrap();
        irsync_engine::fs::private::write(
            cfg.join("irsync.toml"),
            format!(
                "[daemon]\nrelay = \"disabled\"\nportmap = false\n\
                 listen = [\"127.0.0.1:0\"]\ndht = false\ndns = false\nmdns = false\n{extra}"
            ),
        )
        .unwrap();
        h
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn config_dir(&self) -> PathBuf {
        self.path().join(".config/irsync")
    }

    fn state(&self) -> PathBuf {
        self.path().join(".local/state/irsync")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = irsync_command(self.path());
        cmd.args(args)
            .env_remove("RUST_LOG")
            .env("IRSYNC_TEST_SERVICE_BIN_DIR", self.path().join("no-tools"))
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let o = self.run(args);
        let (out, err) = (text(&o.stdout), text(&o.stderr));
        assert!(o.status.success(), "irsync {args:?}: {err}");
        (out, err)
    }

    /// Starts `irsync web-admin --listen 127.0.0.1:0` and reads its
    /// stderr until it says where it serves.
    fn web_admin(&mut self) -> WebAdmin {
        let mut child = self
            .cmd(&["web-admin", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let err = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        let mut lines = Vec::new();
        let url = loop {
            let line = rx
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| panic!("the web admin said nothing more: {lines:?}"));
            lines.push(line.clone());
            if let Some(url) = line.strip_prefix("irsync web-admin: serving ") {
                break url.to_string();
            }
        };
        let pid = child.id();
        self.children.push(child);
        let port = url
            .trim_end_matches('/')
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let pick = |p: &str| {
            lines
                .iter()
                .find_map(|l| l.trim().strip_prefix(p).map(|v| v.trim().to_string()))
        };
        WebAdmin {
            pid,
            url,
            port,
            code: pick("one-time code:"),
            fingerprint: pick("certificate:").map(|v| v.trim_start_matches("SHA-256 ").to_string()),
        }
    }

    fn stop(&mut self, w: &WebAdmin) {
        Command::new("kill")
            .arg(w.pid.to_string())
            .status()
            .unwrap();
        if let Some(i) = self.children.iter().position(|c| c.id() == w.pid) {
            let mut c = self.children.remove(i);
            c.wait().unwrap();
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(i) = irsync_daemon::daemon_lock::probe(&self.state()) {
            if i.pid != 0 {
                let _ = Command::new("kill")
                    .args(["-9", &i.pid.to_string()])
                    .status();
            }
        }
    }
}

struct WebAdmin {
    pid: u32,
    url: String,
    port: u16,
    code: Option<String>,
    fingerprint: Option<String>,
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// One answer.
#[derive(Debug)]
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    /// The session cookie it sets: `name=value` alone.
    fn cookie(&self) -> String {
        let c = self.header("set-cookie").expect("a cookie");
        c.split(';').next().unwrap().to_string()
    }
}

/// How to reach the web admin: plain on loopback, or TLS checked against
/// the fingerprint it printed.
#[derive(Clone)]
enum Via {
    Plain(u16),
    Tls(u16, String),
}

/// A request: `body` is sent as JSON unless `content_type` says other.
fn send(
    via: &Via,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<&str>,
    content_type: &str,
) -> Answer {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(c) = cookie {
        req.push_str(&format!("Cookie: {c}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!(
            "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
            b.len()
        ));
    } else if method == "POST" {
        req.push_str(&format!(
            "Content-Type: {content_type}\r\nContent-Length: 0\r\n"
        ));
    }
    req.push_str("\r\n");
    req.push_str(body.unwrap_or(""));
    let mut raw = Vec::new();
    match via {
        Via::Plain(port) => {
            let mut s = TcpStream::connect(("127.0.0.1", *port)).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            s.read_to_end(&mut raw).unwrap();
        }
        Via::Tls(port, fp) => {
            let mut s = tls(*port, fp);
            s.write_all(req.as_bytes()).unwrap();
            // The server may end without close_notify; what came is enough.
            let _ = s.read_to_end(&mut raw);
        }
    }
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").expect("an answer");
    let mut head = head.lines();
    let status = head
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = head
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Answer {
        status,
        headers,
        body: body.to_string(),
    }
}

fn get(via: &Via, path: &str, cookie: Option<&str>) -> Answer {
    send(via, "GET", path, cookie, None, "application/json")
}

fn post(via: &Via, path: &str, cookie: Option<&str>, body: serde_json::Value) -> Answer {
    send(
        via,
        "POST",
        path,
        cookie,
        Some(&body.to_string()),
        "application/json",
    )
}

/// Accepts exactly the certificate whose SHA-256 fingerprint is `fp`, as
/// a user who checked the fingerprint against the log would.
#[derive(Debug)]
struct Pinned(String, Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if irsync_web::cert::fingerprint(end_entity) == self.0 {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not the printed certificate".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.1.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.1.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

fn tls(port: u16, fp: &str) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(fp.to_string(), provider)))
        .with_no_client_auth();
    let conn =
        rustls::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap()).unwrap();
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    rustls::StreamOwned::new(conn, tcp)
}

/// A home with a running daemon that exports `photos`, set up with the
/// web admin role.
fn set_up(extra: &str) -> (Home, String) {
    let h = Home::new(extra);
    let photos = h.path().join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    h.ok(&["export", "add", &format!("photos:{}", photos.display())]);
    let (out, err) = h.ok(&[
        "setup",
        "--client=no",
        "--daemon=yes",
        "--web-admin=yes",
        "--no-service",
    ]);
    assert!(err.contains("`irsync web-admin` runs it"), "{err}");
    let daemon = out
        .lines()
        .find_map(|l| l.strip_prefix("daemon "))
        .expect("a daemon line")
        .to_string();
    (h, daemon)
}

const PASSWORD: &str = "a long enough password";

#[test]
fn the_first_visit_sets_a_password_and_the_page_reaches_the_daemon() {
    let (mut h, daemon) = set_up("[web_admin]\ntls = false\n");
    let w = h.web_admin();
    assert!(w.url.starts_with("http://127.0.0.1:"), "{}", w.url);
    let code = w.code.clone().expect("a one-time code");
    assert_eq!(code.len(), 9, "{code}");
    let lines = irsync_web::read_setup_file(&h.state()).expect("the setup file");
    assert_eq!(lines.code, code);
    let via = Via::Plain(w.port);

    let a = get(&via, "/api/state", None);
    assert_eq!((a.status, a.json()["state"].as_str()), (200, Some("setup")));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    assert_eq!(a.header("x-frame-options"), Some("DENY"));
    let page = get(&via, "/", None);
    assert_eq!(page.status, 200);
    assert!(page.body.contains(r#"<div id="main">"#), "{}", page.body);
    assert!(
        page.header("content-security-policy")
            .is_some_and(|c| c.contains("script-src 'self' 'wasm-unsafe-eval'")),
        "{page:?}"
    );
    // The page loads its script, the script its WebAssembly: each is
    // served with its type, and may be kept, since its name changes with
    // its content.
    let script = asset_named(&page.body, ".js");
    let js = get(&via, &script, None);
    assert_eq!(js.status, 200, "{script}");
    assert_eq!(
        js.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert!(js
        .header("cache-control")
        .is_some_and(|c| c.contains("immutable")));
    let wasm = get(&via, &asset_named(&js.body, ".wasm"), None);
    assert_eq!(wasm.status, 200);
    assert_eq!(wasm.header("content-type"), Some("application/wasm"));
    assert_eq!(get(&via, "/assets/nothing.js", None).status, 404);

    // A change must come as JSON: a form from another site cannot.
    let form = send(
        &via,
        "POST",
        "/api/setup",
        None,
        Some("code=x&password=y"),
        "application/x-www-form-urlencoded",
    );
    assert_eq!(form.status, 415, "{}", form.body);

    // A wrong code, and the slow-down after it.
    let bad = json("WRONG-CODE", PASSWORD);
    assert_eq!(post(&via, "/api/setup", None, bad).status, 401);
    let again = post(&via, "/api/setup", None, json(&code, PASSWORD));
    assert_eq!(again.status, 429, "{}", again.body);
    assert_eq!(again.header("retry-after"), Some("1"));
    std::thread::sleep(Duration::from_millis(1100));

    // A short password is refused, and the code still works after it.
    let short = post(&via, "/api/setup", None, json(&code, "too short"));
    assert_eq!(short.status, 400, "{}", short.body);
    assert!(short.body.contains("12 characters"), "{}", short.body);

    let done = post(
        &via,
        "/api/setup",
        None,
        json(&code.to_lowercase(), PASSWORD),
    );
    assert_eq!(done.status, 200, "{}", done.body);
    let set = done.header("set-cookie").unwrap().to_string();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Strict"),
        "{set}"
    );
    assert!(!set.contains("Secure"), "plain HTTP on loopback: {set}");
    let cookie = done.cookie();
    let hash = h.config_dir().join("web_admin_password");
    let stored = std::fs::read_to_string(&hash).unwrap();
    assert!(stored.starts_with("$argon2id$"), "{stored}");
    assert!(!stored.contains(PASSWORD));
    assert_eq!(irsync_web::read_setup_file(&h.state()), None);
    let toml = std::fs::read_to_string(h.config_dir().join("irsync.toml")).unwrap();
    assert!(!toml.contains("argon2"), "{toml}");

    // The code is spent.
    let twice = post(&via, "/api/setup", None, json(&code, PASSWORD));
    assert_eq!(twice.status, 409, "{}", twice.body);

    let a = get(&via, "/api/state", Some(&cookie));
    assert_eq!(a.json()["state"], "in");
    assert_eq!(get(&via, "/api/state", None).json()["state"], "login");

    // Through the admin service, with the web admin's own key.
    let s = get(&via, "/api/server", Some(&cookie));
    assert_eq!(s.status, 200, "{}", s.body);
    assert_eq!(s.json()["daemon_id"], daemon);
    assert_eq!(s.json()["exports"], serde_json::json!(["photos"]));
    assert_eq!(get(&via, "/api/server", None).status, 401);

    // Out, and in again.
    let out = post(&via, "/api/logout", Some(&cookie), serde_json::json!({}));
    assert_eq!(out.status, 200);
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(get(&via, "/api/server", Some(&cookie)).status, 401);
    let wrong = post(
        &via,
        "/api/login",
        None,
        serde_json::json!({ "password": "not it at all" }),
    );
    assert_eq!(wrong.status, 401, "{}", wrong.body);
    std::thread::sleep(Duration::from_millis(1100));
    let back = post(
        &via,
        "/api/login",
        None,
        serde_json::json!({ "password": PASSWORD }),
    );
    assert_eq!(back.status, 200, "{}", back.body);

    // A restart keeps the password and prints no code.
    h.stop(&w);
    let w = h.web_admin();
    assert_eq!(w.code, None);
    let via = Via::Plain(w.port);
    assert_eq!(get(&via, "/api/state", None).json()["state"], "login");
    let back = post(
        &via,
        "/api/login",
        None,
        serde_json::json!({ "password": PASSWORD }),
    );
    assert_eq!(back.status, 200, "{}", back.body);

    // A forgotten password: the next start prints a new code.
    let (_, err) = h.ok(&["setup", "--reset-web-password"]);
    assert!(err.contains("removed the web admin's password"), "{err}");
    assert!(err.contains("next start"), "{err}");
    assert!(!hash.exists());
    h.stop(&w);
    let w = h.web_admin();
    assert!(w.code.is_some());
}

/// The first `/assets/...` path ending in `ext` that `text` names.
fn asset_named(text: &str, ext: &str) -> String {
    text.split("/./assets/")
        .skip(1)
        .map(|p| p.split(['"', '\'']).next().unwrap())
        .find(|n| n.ends_with(ext))
        .map(|n| format!("/assets/{n}"))
        .unwrap_or_else(|| panic!("no {ext} named in {text}"))
}

fn json(code: &str, password: &str) -> serde_json::Value {
    serde_json::json!({ "code": code, "password": password })
}

#[test]
fn https_serves_the_certificate_setup_made_and_marks_the_cookie_secure() {
    let (mut h, _) = set_up("");
    let cert = h.config_dir().join("web_admin_cert.pem");
    assert!(cert.exists() && h.config_dir().join("web_admin_cert_key.pem").exists());
    let w = h.web_admin();
    assert!(w.url.starts_with("https://127.0.0.1:"), "{}", w.url);
    let fp = w.fingerprint.clone().expect("a fingerprint");
    assert_eq!(fp, irsync_web::cert::fingerprint_of(&cert).unwrap());
    let via = Via::Tls(w.port, fp);
    assert_eq!(get(&via, "/api/state", None).json()["state"], "setup");
    let code = w.code.clone().unwrap();
    let done = post(&via, "/api/setup", None, json(&code, PASSWORD));
    assert_eq!(done.status, 200, "{}", done.body);
    assert!(done.header("set-cookie").unwrap().contains("; Secure"));

    // Taken away: the key, the password and the certificate go.
    h.stop(&w);
    let (_, err) = h.ok(&["setup", "--web-admin=no"]);
    assert!(err.contains("removed the web admin's certificate"), "{err}");
    for f in [
        "web_admin_ed25519",
        "web_admin_password",
        "web_admin_cert.pem",
        "web_admin_cert_key.pem",
    ] {
        assert!(!h.config_dir().join(f).exists(), "{f}: {err}");
    }
}

#[test]
fn plain_http_is_refused_off_loopback_and_a_missing_key_is_named() {
    let h = Home::new("[web_admin]\ntls = false\n");
    let o = h.run(&["web-admin", "--listen", "0.0.0.0:0"]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("only on a loopback address"),
        "{}",
        text(&o.stderr)
    );
    let o = h.run(&["web-admin", "--listen", "127.0.0.1:0"]);
    assert!(!o.status.success());
    let err = text(&o.stderr);
    assert!(err.contains("irsync setup --web-admin=yes"), "{err}");
}
