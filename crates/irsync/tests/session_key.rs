//! What a session key depends on: the flags that change what a sync does,
//! not the ones that only change how it is shown.

use irsync_cli::cli::{Args, FromArgs};
use irsync_engine::location::Location;
use irsync_engine::options::SyncOptions;
use irsync_engine::session::SessionKey;

#[test]
fn session_key_depends_on_semantic_flags_only() {
    let args = |extra: &[&str]| {
        let mut v = vec!["irsync", "-a"];
        v.extend_from_slice(extra);
        v.extend_from_slice(&["src/", "h:m/"]);
        SyncOptions::from_args(&Args::try_parse_from(v).unwrap())
    };
    let id = iroh::SecretKey::from_bytes(&[3; 32]).public();
    let src = Location::parse("/nonexistent/src/").unwrap();
    let dst = Location::parse("h:m/").unwrap();
    let k = |o: &SyncOptions| SessionKey::new(id, &src, &dst, o);
    let base = k(&args(&[]));
    assert_eq!(base, k(&args(&["-v", "--progress"])));
    assert_ne!(base, k(&args(&["-c"])));
    assert_ne!(base, k(&args(&["--delete"])));
    assert_ne!(base, k(&args(&["-n"])));
    assert_ne!(base, k(&args(&["--exclude", "*.o"])));
    let other = Location::parse("h:m/sub").unwrap();
    assert_ne!(base, SessionKey::new(id, &src, &other, &args(&[])));
}
