//! The web admin's certificate: self-signed, made by `irsync setup
//! --web-admin=yes` with the web admin's other files. The browser warns
//! once; the fingerprint the web admin prints lets the user check what the
//! warning is about. A user may point `[web_admin] cert` and `cert_key`
//! at a certificate of their own.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};

/// The first line of a certificate irsync made, before the PEM: it says
/// until when it is good, so irsync can renew it in time. A certificate
/// without it is the user's, and is never touched.
pub const MARKER: &str = "# irsync self-signed certificate, valid until ";

/// How long a new certificate is good for. Apple's systems refuse a
/// server certificate valid for more than 825 days, even a self-signed one.
pub const VALID: Duration = Duration::from_secs(820 * 86_400);

/// A certificate irsync made is made again this long before it expires.
pub const RENEW_BEFORE: Duration = Duration::from_secs(30 * 86_400);

/// The names the certificate is for: this machine's name, the same with
/// `.local` (mDNS), and the loopback names.
pub fn names() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(host) = irsync_engine::platform::host_name() {
        let host = host.trim().trim_end_matches('.').to_string();
        if !host.is_empty() && host != "localhost" {
            if !host.contains('.') {
                out.push(format!("{host}.local"));
            }
            out.push(host);
        }
    }
    out.extend(["localhost", "127.0.0.1", "::1"].map(String::from));
    out
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Makes a self-signed certificate for [`names`] and writes it to `cert`
/// and its private key to `key`, both readable only by this account.
/// Returns its fingerprint.
pub fn make(cert: &Path, key: &Path) -> anyhow::Result<String> {
    let mut params = rcgen::CertificateParams::new(names()).context("certificate names")?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "irsync web admin");
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    let until = now + time::Duration::seconds(VALID.as_secs() as i64);
    params.not_after = until;
    let pair = rcgen::KeyPair::generate().context("making the certificate's key")?;
    let made = params
        .self_signed(&pair)
        .context("making the certificate")?;
    for path in [cert, key] {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            irsync_engine::fs::private::create_dir_all(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
        }
    }
    irsync_engine::fs::private::write(key, pair.serialize_pem())
        .with_context(|| format!("writing {}", key.display()))?;
    let text = format!("{MARKER}{}\n{}", until.unix_timestamp(), made.pem());
    irsync_engine::fs::private::write(cert, text)
        .with_context(|| format!("writing {}", cert.display()))?;
    Ok(fingerprint(made.der()))
}

/// Whether the certificate whose text is `text` is one irsync made that
/// expires within [`RENEW_BEFORE`] of `now` (seconds since 1970).
pub fn due(text: &str, now: u64) -> bool {
    let Some(until) = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix(MARKER))
        .and_then(|s| s.trim().parse::<u64>().ok())
    else {
        return false;
    };
    now + RENEW_BEFORE.as_secs() >= until
}

/// Makes the certificate at `cert` again when irsync made it and it is
/// [`due`]. Returns whether it did.
pub fn renew_if_due(cert: &Path, key: &Path) -> anyhow::Result<bool> {
    let text = match std::fs::read_to_string(cert) {
        Ok(t) => t,
        Err(_) => return Ok(false),
    };
    if !due(&text, unix_now()) {
        return Ok(false);
    }
    make(cert, key)?;
    Ok(true)
}

/// The SHA-256 fingerprint of a certificate, as browsers show it:
/// `AB:CD:...`.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// The fingerprint of the first certificate in the PEM file `cert`.
pub fn fingerprint_of(cert: &Path) -> anyhow::Result<String> {
    let first = CertificateDer::pem_file_iter(cert)
        .with_context(|| format!("reading {}", cert.display()))?
        .next()
        .with_context(|| format!("{}: no certificate in it", cert.display()))?
        .with_context(|| format!("reading {}", cert.display()))?;
    Ok(fingerprint(&first))
}

/// A server ready for TLS, and the fingerprint of its certificate.
pub struct Loaded {
    pub config: Arc<rustls::ServerConfig>,
    pub fingerprint: String,
}

/// The TLS server for the certificate chain in `cert` and its key in
/// `key`, both PEM.
pub fn load(cert: &Path, key: &Path) -> anyhow::Result<Loaded> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .with_context(|| format!("reading {}", cert.display()))?
        .collect::<Result<_, _>>()
        .with_context(|| format!("reading {}", cert.display()))?;
    let Some(first) = chain.first() else {
        bail!("{}: no certificate in it", cert.display());
    };
    let fingerprint = fingerprint(first);
    let key =
        PrivateKeyDer::from_pem_file(key).with_context(|| format!("reading {}", key.display()))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("TLS versions")?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .with_context(|| format!("{} and its key", cert.display()))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Loaded {
        config: Arc::new(config),
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_made_certificate_loads_and_names_its_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let (c, k) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
        let fp = make(&c, &k).unwrap();
        assert_eq!(fp.len(), 32 * 3 - 1);
        let loaded = load(&c, &k).unwrap();
        assert_eq!(loaded.fingerprint, fp);
        assert_eq!(fingerprint_of(&c).unwrap(), fp);
        let text = std::fs::read_to_string(&c).unwrap();
        assert!(text.starts_with(MARKER), "{text}");
        assert!(!due(&text, unix_now()));
        assert!(due(&text, unix_now() + VALID.as_secs()));
        assert!(!renew_if_due(&c, &k).unwrap());
    }

    #[test]
    fn a_certificate_without_the_marker_is_never_due() {
        assert!(!due("-----BEGIN CERTIFICATE-----\n", u64::MAX / 2));
        assert!(due(&format!("{MARKER}100\n"), 100));
    }

    #[test]
    fn the_names_include_loopback() {
        let n = names();
        for want in ["localhost", "127.0.0.1", "::1"] {
            assert!(n.iter().any(|x| x == want), "{n:?}");
        }
    }
}
