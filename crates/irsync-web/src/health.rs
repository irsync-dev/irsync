//! Whether the panel of a state directory answers, for `irsync health`.
//! The running panel notes in `panel.addr` where it listens and the
//! fingerprint of its certificate; the check asks it, at that address, what
//! the page asks first.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// How long the panel has to answer.
const LIMIT: Duration = Duration::from_secs(5);

/// What `panel.addr` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PanelAddr {
    /// The panel that wrote it.
    pub pid: u32,
    /// The socket it listens on.
    pub addr: SocketAddr,
    /// Its certificate's SHA-256 fingerprint; none over plain HTTP.
    pub fingerprint: Option<String>,
}

impl PanelAddr {
    fn to_text(&self) -> String {
        let mut out = format!("pid={}\naddr={}\n", self.pid, self.addr);
        if let Some(fp) = &self.fingerprint {
            out.push_str(&format!("fingerprint={fp}\n"));
        }
        out
    }

    fn parse(text: &str) -> Option<PanelAddr> {
        let get = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
                .map(str::trim)
        };
        Some(PanelAddr {
            pid: get("pid")?.parse().ok()?,
            addr: get("addr")?.parse().ok()?,
            fingerprint: get("fingerprint").map(str::to_string),
        })
    }
}

fn path(state: &Path) -> PathBuf {
    state.join("panel.addr")
}

fn read(state: &Path) -> Option<PanelAddr> {
    PanelAddr::parse(&std::fs::read_to_string(path(state)).ok()?)
}

/// Writes `panel.addr` in `state`, replacing it whole.
pub(crate) fn write(state: &Path, info: &PanelAddr) -> std::io::Result<()> {
    irsync_engine::fs::private::create_dir_all(state)?;
    let tmp = state.join("panel.addr.tmp");
    std::fs::write(&tmp, info.to_text())?;
    std::fs::rename(&tmp, path(state))
}

/// Removes `panel.addr`, if it is still that of the panel `pid`.
pub(crate) fn remove(state: &Path, pid: u32) {
    if read(state).is_some_and(|i| i.pid == pid) {
        let _ = std::fs::remove_file(path(state));
    }
}

/// Asks the panel running with state directory `state` for its state, as
/// the page does first. An error when it does not answer as it should.
pub async fn check(state: &Path) -> anyhow::Result<()> {
    let info =
        read(state).with_context(|| format!("it is not running: no {}", path(state).display()))?;
    match tokio::time::timeout(LIMIT, ask(&info)).await {
        Ok(r) => r.with_context(|| format!("no answer at {}", info.addr)),
        Err(_) => bail!("no answer at {} within {} s", info.addr, LIMIT.as_secs()),
    }
}

async fn ask(info: &PanelAddr) -> anyhow::Result<()> {
    let tcp = TcpStream::connect(reachable(info.addr)).await?;
    let status = match &info.fingerprint {
        Some(fp) => {
            let name = ServerName::from(info.addr.ip());
            let tls = connector(fp)?.connect(name, tcp).await?;
            status(tls).await?
        }
        None => status(tcp).await?,
    };
    if !status.starts_with("HTTP/1.1 200") {
        bail!("it said {status:?}");
    }
    Ok(())
}

/// Where to reach a socket bound to `addr` from this machine.
fn reachable(addr: SocketAddr) -> SocketAddr {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    SocketAddr::new(ip, addr.port())
}

/// Sends the request on `io`; the first line of the answer.
async fn status(mut io: impl AsyncRead + AsyncWrite + Unpin) -> anyhow::Result<String> {
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        irsync_web_api::STATE
    );
    io.write_all(request.as_bytes()).await?;
    io.flush().await?;
    // The first line fits in far less; a server that is not the panel
    // cannot make this read on.
    let mut head = Vec::new();
    let mut io = io.take(256);
    while !head.contains(&b'\n') {
        if io.read_buf(&mut head).await? == 0 {
            break;
        }
    }
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    Ok(String::from_utf8_lossy(line).trim_end().to_string())
}

fn connector(fingerprint: &str) -> anyhow::Result<TlsConnector> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: fingerprint.to_string(),
            provider,
        }))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

/// Accepts exactly the certificate the panel said it serves: it is often
/// self-signed, and its names need not include the loopback address.
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if crate::cert::fingerprint(end_entity) == self.fingerprint {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "another program answers there: not the panel's certificate".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(addr: &str, fingerprint: Option<&str>) -> PanelAddr {
        PanelAddr {
            pid: 42,
            addr: addr.parse().unwrap(),
            fingerprint: fingerprint.map(str::to_string),
        }
    }

    #[test]
    fn roundtrips_and_is_removed_only_by_its_own_panel() {
        let dir = tempfile::tempdir().unwrap();
        for i in [
            info("0.0.0.0:8733", Some("3A:9C")),
            info("[::1]:8733", None),
        ] {
            write(dir.path(), &i).unwrap();
            assert_eq!(read(dir.path()), Some(i));
        }
        remove(dir.path(), 7);
        assert!(read(dir.path()).is_some());
        remove(dir.path(), 42);
        assert_eq!(read(dir.path()), None);
    }

    #[test]
    fn an_unspecified_address_is_reached_on_loopback() {
        for (bound, want) in [
            ("0.0.0.0:1", "127.0.0.1:1"),
            ("[::]:1", "[::1]:1"),
            ("192.0.2.1:1", "192.0.2.1:1"),
        ] {
            let got = reachable(bound.parse().unwrap());
            assert_eq!(got, want.parse().unwrap(), "{bound}");
        }
    }

    /// Answers one connection with `answer`; returns its address.
    async fn answering(answer: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let mut buf = [0; 512];
            let _ = c.read(&mut buf).await;
            let _ = c.write_all(answer.as_bytes()).await;
        });
        addr
    }

    #[tokio::test]
    async fn only_a_200_is_healthy() {
        let dir = tempfile::tempdir().unwrap();
        let e = check(dir.path()).await.unwrap_err();
        assert!(format!("{e:#}").contains("not running"), "{e:#}");
        for (answer, ok) in [
            ("HTTP/1.1 200 OK\r\n\r\n", true),
            ("HTTP/1.1 500 Oops\r\n\r\n", false),
            ("", false),
        ] {
            let addr = answering(answer).await;
            write(dir.path(), &info(&addr, None)).unwrap();
            let r = check(dir.path()).await;
            assert_eq!(r.is_ok(), ok, "{answer:?}: {r:?}");
        }
    }
}
