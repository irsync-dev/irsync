//! `irsync_client::connect` refuses before it dials.

use irsync_cli::cli::{Args, FromArgs};
use irsync_client::connect;
use irsync_engine::config::paths::NoPlace;
use irsync_engine::fs::private::write;
use irsync_engine::options::SyncOptions;

/// No place for the client's state: refused before anything is
/// dialled or created.
#[tokio::test]
async fn no_state_place_is_refused_before_dialling() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("irsync.toml");
    let key = iroh::SecretKey::from_bytes(&[7; 32]).public();
    write(
        &config,
        format!(
            "state_dir = \"\"\n[defaults]\nidentity = {:?}\n\
             [servers.box]\nendpoint_id = \"{key}\"\naddress = [\"127.0.0.1:9\"]\n",
            dir.path().join("k")
        )
        .as_bytes(),
    )
    .unwrap();
    let args = Args::try_parse_from([
        "irsync".as_ref(),
        "--config".as_ref(),
        config.as_os_str(),
        "box:/x".as_ref(),
        "/tmp/x".as_ref(),
    ] as [&std::ffi::OsStr; 5])
    .unwrap();
    let opts = SyncOptions::from_args(&args);
    let err = connect("box", &opts, &|_| {}).await.err().expect("refused");
    assert!(err.downcast_ref::<NoPlace>().is_some(), "{err:#}");
}
