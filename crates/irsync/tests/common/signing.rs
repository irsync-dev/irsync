//! Minisign test keys and signatures, made while the tests run: two
//! Ed25519 key pairs, `a` and `b`, and two post-quantum (SLH-DSA) ones,
//! `p` and `q`, that each test process makes afresh. No key file is
//! checked in, so the tests need nothing from outside this crate.
//!
//! The trusted keys are `a` and `p`, as the release keys are one of each
//! kind (ADR-0076-minisign2-signatures); `b` and `q` are keys nobody trusts.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Test key pair `name` (`"a"`, `"b"`, `"p"` or `"q"`), made once per
/// test process.
fn key_pair(name: &str) -> &'static minisign::KeyPair {
    static KEYS: OnceLock<[minisign::KeyPair; 4]> = OnceLock::new();
    let [a, b, p, q] = KEYS.get_or_init(|| {
        let make = |alg| minisign::KeyPair::generate_unencrypted_keypair(alg).unwrap();
        let (ed, pq) = (
            minisign::KeyAlgorithm::Ed25519,
            minisign::KeyAlgorithm::SlhDsa,
        );
        [make(ed), make(ed), make(pq), make(pq)]
    });
    match name {
        "a" => a,
        "b" => b,
        "p" => p,
        "q" => q,
        _ => panic!("no test key {name:?}: use \"a\", \"b\", \"p\" or \"q\""),
    }
}

/// The post-quantum key that goes with Ed25519 key `name` when a file is
/// signed both ways: `p` with the trusted `a`, `q` with the untrusted `b`.
fn partner(name: &str) -> &'static str {
    match name {
        "a" => "p",
        "b" => "q",
        _ => panic!("no Ed25519 test key {name:?}: use \"a\" or \"b\""),
    }
}

/// The public key of test key pair `name`, as the base64 line
/// `--public-key` takes.
pub fn public_key(name: &str) -> String {
    key_pair(name).pk.to_base64()
}

/// Write the public key file the download should trust, test keys `a` and
/// `p`, into `dir` and return its path. `dir` should be the test's own
/// temporary folder, so the file goes with it.
pub fn keys_file(dir: &Path) -> PathBuf {
    let path = dir.join("trusted-keys.pub");
    let text = ["a", "p"]
        .map(|k| key_pair(k).pk.to_box().unwrap().to_string())
        .join("\n");
    std::fs::write(&path, text).unwrap();
    path
}

/// Sign `file` into `sig` with test key `key`, with the trusted comment
/// `comment`. The key decides the kind of signature.
pub fn sign(file: &Path, sig: &Path, key: &str, comment: &str) {
    let kp = key_pair(key);
    let data = std::fs::read(file).unwrap();
    let s = minisign::sign(Some(&kp.pk), &kp.sk, &data[..], Some(comment), None).unwrap();
    std::fs::write(sig, s.into_string()).unwrap();
}

/// Sign `file` both ways, as releases are: with Ed25519 key `key` (`"a"`
/// or `"b"`) into `FILE.minisig`, and with its post-quantum partner into
/// `FILE.minisig2`.
pub fn sign_both(file: &Path, key: &str, comment: &str) {
    let with = |suffix: &str| {
        let mut name = file.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    sign(file, &with(".minisig"), key, comment);
    sign(file, &with(".minisig2"), partner(key), comment);
}
