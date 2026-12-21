//! The calls of the logged-in page: each reads from, or changes, the
//! daemon through its admin service, with the web admin's own key. A
//! change is one transaction. The daemon's refusal of a change comes back
//! as 409 with its reason, which the page shows next to the form that
//! made it; a daemon that cannot be reached, as 502.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use irsync_client::admin::{Nacked, RemoteOutcome, RemoteRequest};
use irsync_proto::v1::{
    change::Op, Change, ClientRemove, ClientRename, ClientSet, CreateInvite, ExportAdd,
    ExportRemove, ExportRename, ExportSet, GrantAdd, GrantRemove, IndexRun, Invite, InviteGrant,
    View,
};
use irsync_web_api as api;

use super::{error, App};
use crate::daemon;

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route(api::VIEW, get(view))
        .route(api::BROWSE, post(browse))
        .route(api::FOLDER_ADD, post(folder_add))
        .route(api::FOLDER_SET, post(folder_set))
        .route(api::FOLDER_RENAME, post(folder_rename))
        .route(api::FOLDER_REMOVE, post(folder_remove))
        .route(api::FOLDER_ACCESS, post(folder_access))
        .route(api::DEVICE_SET, post(device_set))
        .route(api::DEVICE_RENAME, post(device_rename))
        .route(api::DEVICE_REMOVE, post(device_remove))
        .route(api::INVITES, get(invites))
        .route(api::INVITE_CREATE, post(invite_create))
        .route(api::INVITE_CANCEL, post(invite_cancel))
        .route(api::INDEXING, get(indexing))
        .route(api::INDEX_START, post(index_start))
}

/// Asks the daemon `req`, for a browser that is logged in.
async fn ask(
    app: &App,
    headers: &HeaderMap,
    req: RemoteRequest,
) -> Result<RemoteOutcome, Response> {
    if !app.logged_in(headers) {
        return Err(error(StatusCode::UNAUTHORIZED, "log in first"));
    }
    daemon::ask(&app.config, &app.settings, req)
        .await
        .map_err(|e| match e.downcast_ref::<Nacked>() {
            Some(n) => error(StatusCode::CONFLICT, &n.reason),
            None => error(StatusCode::BAD_GATEWAY, &format!("{e:#}")),
        })
}

fn other() -> Response {
    error(
        StatusCode::BAD_GATEWAY,
        "the daemon answered something else",
    )
}

/// `ops` as one transaction.
async fn change(app: &App, headers: &HeaderMap, ops: Vec<Op>) -> Response {
    let changes = ops.into_iter().map(|op| Change { op: Some(op) }).collect();
    match ask(app, headers, RemoteRequest::Change(changes)).await {
        Ok(RemoteOutcome::Applied(said)) => Json(api::Done { said }).into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

/// An id as `irsync id` prints it; empty when it is not one.
fn id_text(bytes: &[u8]) -> String {
    <[u8; 32]>::try_from(bytes)
        .ok()
        .and_then(|b| iroh::EndpointId::from_bytes(&b).ok())
        .map(|id| id.to_string())
        .unwrap_or_default()
}

fn access(s: &str) -> Option<api::Access> {
    match s {
        "rw" => Some(api::Access::Rw),
        "ro" => Some(api::Access::Ro),
        _ => None,
    }
}

fn access_text(a: Option<api::Access>) -> &'static str {
    match a {
        Some(api::Access::Rw) => "rw",
        Some(api::Access::Ro) => "ro",
        None => "none",
    }
}

/// The web admin's own id, as `irsync id` prints it.
fn own_id(app: &App) -> Option<String> {
    irsync_engine::identity::read_public(&app.settings.web_admin.identity, "")
        .ok()
        .map(|p| p.id.to_string())
}

fn view_reply(v: View, own: Option<&str>) -> api::ViewReply {
    api::ViewReply {
        daemon_id: id_text(&v.daemon_id),
        allow_all_paths: v.allow_all_paths,
        folders: v
            .exports
            .into_iter()
            .map(|e| api::Folder {
                name: e.name,
                path: e.path,
                read_only: e.read_only,
                index_at_start: e.index_at_start,
                rw: e.rw,
                ro: e.ro,
            })
            .collect(),
        devices: v
            .clients
            .into_iter()
            .map(|c| {
                let id = id_text(&c.id);
                let right = |k: &str| c.rights.get(k).and_then(|s| access(s));
                api::Device {
                    this_web_admin: own == Some(id.as_str()),
                    rights: api::Rights {
                        admin: right("admin"),
                        all_exports: right("all_exports"),
                        all_paths: right("all_paths"),
                    },
                    name: c.name,
                    id,
                }
            })
            .collect(),
    }
}

async fn read_view(app: &App, headers: &HeaderMap) -> Result<api::ViewReply, Response> {
    match ask(app, headers, RemoteRequest::View).await? {
        RemoteOutcome::View(v) => Ok(view_reply(v, own_id(app).as_deref())),
        _ => Err(other()),
    }
}

/// The folders and devices.
async fn view(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match read_view(&app, &headers).await {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

/// The folder picker: the folders inside a path, or the roots.
async fn browse(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::BrowseRequest>,
) -> Response {
    match ask(&app, &headers, RemoteRequest::Folders(b.path)).await {
        Ok(RemoteOutcome::Folders(f)) => Json(api::BrowseReply {
            roots: f.roots,
            path: f.path,
            names: f.names,
            more: f.more,
        })
        .into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

async fn folder_add(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::FolderAdd>,
) -> Response {
    let path = b.path.trim();
    if path.is_empty() {
        return error(StatusCode::BAD_REQUEST, "choose a folder");
    }
    let name = b.name.trim();
    let target = if name.is_empty() {
        path.to_string()
    } else {
        format!("{name}:{path}")
    };
    let op = Op::ExportAdd(ExportAdd {
        target,
        read_only: b.read_only,
        index_at_start: b.index_at_start,
    });
    change(&app, &headers, vec![op]).await
}

async fn folder_set(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::FolderSet>,
) -> Response {
    let op = Op::ExportSet(ExportSet {
        name: b.name,
        settings: vec![
            format!("read_only={}", b.read_only),
            format!("index_at_start={}", b.index_at_start),
        ],
    });
    change(&app, &headers, vec![op]).await
}

async fn folder_rename(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Rename>,
) -> Response {
    let op = Op::ExportRename(ExportRename {
        old: b.old,
        new: b.new.trim().to_string(),
    });
    change(&app, &headers, vec![op]).await
}

async fn folder_remove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Named>,
) -> Response {
    let op = Op::ExportRemove(ExportRemove { name: b.name });
    change(&app, &headers, vec![op]).await
}

async fn folder_access(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::AccessSet>,
) -> Response {
    let op = match b.access {
        Some(a) => Op::GrantAdd(GrantAdd {
            export: b.folder,
            who: b.device,
            ro: a == api::Access::Ro,
        }),
        None => Op::GrantRemove(GrantRemove {
            export: b.folder,
            who: b.device,
        }),
    };
    change(&app, &headers, vec![op]).await
}

/// Whether device `name` is the web admin itself, from a fresh view.
async fn is_this_web_admin(app: &App, headers: &HeaderMap, name: &str) -> Result<bool, Response> {
    let v = read_view(app, headers).await?;
    Ok(v.devices.iter().any(|d| d.name == name && d.this_web_admin))
}

async fn device_set(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::DeviceSet>,
) -> Response {
    if b.rights.admin != Some(api::Access::Rw) {
        match is_this_web_admin(&app, &headers, &b.name).await {
            Ok(true) => {
                return error(
                    StatusCode::CONFLICT,
                    "this is the web admin itself: without the admin right rw, this page could \
                     no longer change anything",
                )
            }
            Ok(false) => {}
            Err(r) => return r,
        }
    }
    let r = b.rights;
    let op = Op::ClientSet(ClientSet {
        name: b.name,
        settings: vec![
            format!("admin={}", access_text(r.admin)),
            format!("all_exports={}", access_text(r.all_exports)),
            format!("all_paths={}", access_text(r.all_paths)),
        ],
    });
    change(&app, &headers, vec![op]).await
}

async fn device_rename(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Rename>,
) -> Response {
    let op = Op::ClientRename(ClientRename {
        old: b.old,
        new: b.new.trim().to_string(),
    });
    change(&app, &headers, vec![op]).await
}

/// Removes a device, and with it the folder access given to it by name.
async fn device_remove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Named>,
) -> Response {
    match is_this_web_admin(&app, &headers, &b.name).await {
        Ok(true) => {
            return error(
                StatusCode::CONFLICT,
                "this is the web admin itself: removing it would lock this page out",
            )
        }
        Ok(false) => {}
        Err(r) => return r,
    }
    let op = Op::ClientRemove(ClientRemove {
        name: b.name,
        force: true,
    });
    change(&app, &headers, vec![op]).await
}

fn invite_info(i: Invite) -> api::InviteInfo {
    api::InviteInfo {
        number: i.number,
        grants: i
            .grants
            .into_iter()
            .map(|g| api::InviteGrant {
                folder: g.export,
                access: if g.ro {
                    api::Access::Ro
                } else {
                    api::Access::Rw
                },
            })
            .collect(),
        created_by: i.created_by,
        created_at: i.created_at,
        expires_at: i.expires_at,
    }
}

async fn invites(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match ask(&app, &headers, RemoteRequest::Invites).await {
        Ok(RemoteOutcome::Invites(list)) => Json(api::InvitesReply {
            invites: list.into_iter().map(invite_info).collect(),
        })
        .into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

async fn invite_create(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::InviteRequest>,
) -> Response {
    if b.grants.is_empty() {
        return error(StatusCode::BAD_REQUEST, "choose at least one folder");
    }
    let req = CreateInvite {
        grants: b
            .grants
            .into_iter()
            .map(|g| InviteGrant {
                export: g.folder,
                ro: g.access == api::Access::Ro,
            })
            .collect(),
        lifetime_secs: b.lifetime_secs,
    };
    match ask(&app, &headers, RemoteRequest::CreateInvite(req)).await {
        Ok(RemoteOutcome::InviteCreated(c)) => match c.invite {
            Some(i) => Json(api::InviteMade {
                code: c.code,
                invite: invite_info(i),
            })
            .into_response(),
            None => other(),
        },
        Ok(_) => other(),
        Err(r) => r,
    }
}

async fn invite_cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Numbered>,
) -> Response {
    match ask(&app, &headers, RemoteRequest::CancelInvite(b.number)).await {
        Ok(RemoteOutcome::InviteCancelled) => Json(api::Done { said: Vec::new() }).into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

fn run_info(r: IndexRun) -> api::IndexRunInfo {
    api::IndexRunInfo {
        folder: r.export,
        path: r.path,
        started_by: r.started_by,
        started_at: r.started_at,
        ended_at: r.ended_at,
        examined: r.examined,
        hashed: r.hashed,
        bytes: r.bytes,
        failed: r.failed,
        incomplete: r.incomplete,
        error: r.error,
    }
}

async fn indexing(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    match ask(&app, &headers, RemoteRequest::Indexing).await {
        Ok(RemoteOutcome::Indexing(runs)) => Json(api::IndexingReply {
            runs: runs.into_iter().map(run_info).collect(),
        })
        .into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

async fn index_start(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(b): Json<api::Named>,
) -> Response {
    match ask(&app, &headers, RemoteRequest::BeginIndex(b.name)).await {
        Ok(RemoteOutcome::IndexStarted(r)) => Json(run_info(r)).into_response(),
        Ok(_) => other(),
        Err(r) => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use irsync_proto::v1::{ClientView, ExportView};

    #[test]
    fn a_view_names_the_web_admin_and_reads_rights() {
        let key = iroh::SecretKey::from_bytes(&[7; 32]).public();
        let v = View {
            daemon_id: key.as_bytes().to_vec(),
            allow_all_paths: false,
            exports: vec![ExportView {
                name: "photos".to_string(),
                path: "/srv/photos".to_string(),
                read_only: true,
                rw: vec!["laptop".to_string()],
                ..ExportView::default()
            }],
            clients: vec![ClientView {
                name: "web-admin".to_string(),
                id: key.as_bytes().to_vec(),
                rights: [("admin".to_string(), "rw".to_string())].into(),
            }],
        };
        let own = key.to_string();
        let r = view_reply(v, Some(&own));
        assert_eq!(r.daemon_id, own);
        assert_eq!(r.folders[0].rw, ["laptop"]);
        assert!(r.folders[0].read_only);
        let d = &r.devices[0];
        assert!(d.this_web_admin);
        assert_eq!(d.rights.admin, Some(api::Access::Rw));
        assert_eq!(d.rights.all_exports, None);
    }

    #[test]
    fn none_takes_a_right_away() {
        assert_eq!(access_text(None), "none");
        assert_eq!(access_text(Some(api::Access::Ro)), "ro");
        assert_eq!(access("rw"), Some(api::Access::Rw));
        assert_eq!(access("other"), None);
    }
}
