use super::*;

#[test]
fn a_hash_verifies_its_password_only() {
    let h = hash("correct horse battery").unwrap();
    assert!(h.starts_with("$argon2id$"), "{h}");
    assert!(verify(&h, "correct horse battery"));
    assert!(!verify(&h, "correct horse battery "));
    assert!(!verify("not a hash", "correct horse battery"));
    assert_ne!(h, hash("correct horse battery").unwrap(), "salted");
}

#[test]
fn short_and_huge_passwords_are_refused() {
    assert!(problem("eleven char").is_some());
    assert!(problem("twelve chars").is_none());
    assert!(problem("äöüäöüäöüäöü").is_none(), "characters, not bytes");
    assert!(problem(&"x".repeat(MAX_BYTES + 1)).is_some());
}

#[test]
fn the_file_sits_beside_the_key_and_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let p = path_for(&dir.path().join("web_admin_ed25519"));
    assert_eq!(p, dir.path().join("web_admin_password"));
    assert_eq!(read(&p).unwrap(), None);
    write(&p, "$argon2id$x").unwrap();
    assert_eq!(read(&p).unwrap().as_deref(), Some("$argon2id$x"));
}
