//! What a pair with an invite does to the config (ADR-0059): adds the
//! client under the name it proposed, with `-2`, `-3` and so on when that
//! name is taken, and gives it the invite's grants. Never a right. A key
//! the file knows already keeps its name, and a grant it holds read-write
//! is not lowered to read-only.

use super::{grants, typed, ClientSpec, ManageError};
use crate::manage::clients;
use iroh::EndpointId;
use irsync_engine::config::names::short_host_name;
use irsync_proto::config as pb;
use irsync_proto::v1::InviteGrant;
use std::path::Path;

/// The name a pairing client gets when it proposes none that can be used.
pub const DEFAULT_NAME: &str = "device";

/// Adds `id` to `msg` with `invite`'s grants. `proposed` is the name the
/// client sent. Returns the client's name. Fails, changing nothing that
/// matters (the caller saves only on success), when an export of the
/// invite is gone.
pub fn pair_client(
    msg: &mut pb::Config,
    path: &Path,
    id: EndpointId,
    proposed: &str,
    invite: &[InviteGrant],
) -> Result<String, ManageError> {
    let config = typed(msg, path)?;
    for g in invite {
        if !config.exports.exports.contains_key(&g.export) {
            return Err(ManageError::BadValue(format!(
                "this invite grants export {:?}, which is gone; ask for a new invite",
                g.export
            )));
        }
    }
    let known = config
        .clients
        .entries
        .iter()
        .find(|(_, c)| c.client_id == id)
        .map(|(name, _)| name.clone());
    let name = match known {
        Some(name) => name,
        None => {
            let base = short_host_name(proposed).unwrap_or_else(|| DEFAULT_NAME.to_string());
            let taken =
                |n: &str| config.clients.get(n).is_some() || config.servers.get(n).is_some();
            let name = std::iter::once(base.clone())
                .chain((2..).map(|i| format!("{base}-{i}")))
                .find(|n| !taken(n))
                .expect("a free name");
            clients::client_add(msg, &name, id)?;
            name
        }
    };
    let spec = ClientSpec::Name(name.clone());
    for g in invite {
        let holds_rw = msg
            .exports
            .iter()
            .find(|e| e.name == g.export)
            .is_some_and(|e| e.rw.iter().any(|w| w.value == name));
        if g.ro && holds_rw {
            continue;
        }
        let resolve = |s: &str| (s == name).then_some(id);
        grants::grant_add(msg, &g.export, &spec, g.ro, &resolve)?;
    }
    typed(msg, path)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> EndpointId {
        iroh::SecretKey::from_bytes(&[n; 32]).public()
    }

    fn grant(export: &str, ro: bool) -> InviteGrant {
        InviteGrant {
            export: export.into(),
            ro,
        }
    }

    #[test]
    fn a_known_key_keeps_its_name_and_its_rw_grant() {
        let path = Path::new("/srv/irsync.toml");
        let text = format!(
            "[clients.laptop]\nclient_id = \"{}\"\n[exports.photos]\npath = \"/srv/p\"\nrw = [\"laptop\"]\n[exports.music]\npath = \"/srv/m\"\n",
            id(1)
        );
        let mut msg = irsync_engine::config::reader::read(&text, path).unwrap();
        let name = pair_client(
            &mut msg,
            path,
            id(1),
            "other",
            &[grant("photos", true), grant("music", true)],
        )
        .unwrap();
        assert_eq!(name, "laptop");
        let photos = msg.exports.iter().find(|e| e.name == "photos").unwrap();
        assert!(photos.rw.iter().any(|e| e.value == "laptop"));
        assert!(photos.ro.is_empty());
        let music = msg.exports.iter().find(|e| e.name == "music").unwrap();
        assert!(music.ro.iter().any(|e| e.value == "laptop"));
    }

    #[test]
    fn a_bad_proposed_name_becomes_device_and_a_gone_export_refuses() {
        let path = Path::new("/srv/irsync.toml");
        let mut msg =
            irsync_engine::config::reader::read("[exports.p]\npath = \"/srv/p\"\n", path).unwrap();
        let name = pair_client(&mut msg, path, id(2), "all", &[grant("p", false)]).unwrap();
        assert_eq!(name, DEFAULT_NAME);
        let name = pair_client(&mut msg, path, id(3), "", &[grant("p", false)]).unwrap();
        assert_eq!(name, "device-2");
        assert!(pair_client(&mut msg, path, id(4), "x", &[grant("gone", false)]).is_err());
    }
}
