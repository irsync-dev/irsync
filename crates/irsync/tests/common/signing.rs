//! Minisign test keys and signatures, made while the tests run: two key
//! pairs, `a` and `b`, that each test process makes afresh. No key file
//! is checked in, so the tests need nothing from outside this crate.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Test key pair `name` (`"a"` or `"b"`), made once per test process.
fn key_pair(name: &str) -> &'static minisign::KeyPair {
    static KEYS: OnceLock<[minisign::KeyPair; 2]> = OnceLock::new();
    let [a, b] = KEYS.get_or_init(|| {
        // Ed25519, as the real release keys are.
        let alg = minisign::KeyAlgorithm::Ed25519;
        let make = || minisign::KeyPair::generate_unencrypted_keypair(alg).unwrap();
        [make(), make()]
    });
    match name {
        "a" => a,
        "b" => b,
        _ => panic!("no test key {name:?}: use \"a\" or \"b\""),
    }
}

/// The public key of test key pair `name`, as the base64 line
/// `--public-key` takes.
pub fn public_key(name: &str) -> String {
    key_pair(name).pk.to_base64()
}

/// Write the public key file the download should trust, test key `a`, into
/// `dir` and return its path. `dir` should be the test's own temporary
/// folder, so the file goes with it.
pub fn keys_file(dir: &Path) -> PathBuf {
    let path = dir.join("trusted-keys.pub");
    let text = key_pair("a").pk.to_box().unwrap().to_string();
    std::fs::write(&path, text).unwrap();
    path
}

/// Sign `file` into `sig` with test key `key` (`"a"` or `"b"`), with
/// the trusted comment `comment`.
pub fn sign(file: &Path, sig: &Path, key: &str, comment: &str) {
    let kp = key_pair(key);
    let data = std::fs::read(file).unwrap();
    let s = minisign::sign(Some(&kp.pk), &kp.sk, &data[..], Some(comment), None).unwrap();
    std::fs::write(sig, s.into_string()).unwrap();
}
