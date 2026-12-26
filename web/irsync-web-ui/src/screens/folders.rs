//! Folders: share one (with a picker of the server's folders), and for
//! each, its settings, its name, who may use it, and stopping to share it.

use dioxus::prelude::*;
use irsync_web_api::{Access, AccessSet, Device, Folder, FolderAdd, FolderSet, Rename, ViewReply};

use super::{AccessSelect, Check, Confirm, Ctx, Field, Problem};

#[component]
pub(super) fn Folders(view: ViewReply) -> Element {
    rsx! {
        h1 { class: "text-heading mb-2", "Shared folders" }
        p { class: "mb-6 max-w-prose",
            "A shared folder is one that devices may sync with. Each device needs access to it: give it here, or to every folder at once on Devices."
        }
        if view.folders.is_empty() {
            p { class: "text-muted mb-6", "No folder is shared yet." }
        }
        for f in view.folders.iter() {
            FolderCard { key: "{f.name}", folder: f.clone(), devices: view.devices.clone() }
        }
        AddFolder {}
    }
}

/// The folder entries that grants name: each device by its name, then
/// any entry naming no device (an id or a key the file does not name).
/// The web admin needs no folder, and is left out unless it has one.
fn who_rows(folder: &Folder, devices: &[Device]) -> Vec<(String, Option<Access>, bool)> {
    let access = |who: &str| {
        if folder.rw.iter().any(|w| w == who) {
            Some(Access::Rw)
        } else if folder.ro.iter().any(|w| w == who) {
            Some(Access::Ro)
        } else {
            None
        }
    };
    let mut rows: Vec<(String, Option<Access>, bool)> = devices
        .iter()
        .filter(|d| !d.this_web_admin || access(&d.name).is_some())
        .map(|d| {
            (
                d.name.clone(),
                access(&d.name),
                d.rights.all_exports.is_some(),
            )
        })
        .collect();
    for w in folder.rw.iter().chain(folder.ro.iter()) {
        if !rows.iter().any(|(n, _, _)| n == w) {
            rows.push((w.clone(), access(w), false));
        }
    }
    rows
}

#[component]
fn FolderCard(folder: Folder, devices: Vec<Device>) -> Element {
    let ctx = use_context::<Ctx>();
    let name = folder.name.clone();
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let read_only = use_signal(|| folder.read_only);
    let index_at_start = use_signal(|| folder.index_at_start);
    let new_name = use_signal(|| folder.name.clone());
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);

    let (c, n) = (ctx.clone(), name.clone());
    let save = move |e: FormEvent| {
        e.prevent_default();
        let set = FolderSet {
            name: n.clone(),
            read_only: read_only(),
            index_at_start: index_at_start(),
        };
        c.act(c.data.0.folder_set(set), busy, problem, |_| {});
    };
    let (c, n) = (ctx.clone(), name.clone());
    let rename = move |e: FormEvent| {
        e.prevent_default();
        let r = Rename {
            old: n.clone(),
            new: new_name(),
        };
        c.act(c.data.0.folder_rename(r), busy, problem, |_| {});
    };
    let (c, n) = (ctx.clone(), name.clone());
    let remove = move |_| c.act(c.data.0.folder_remove(n.clone()), busy, problem, |_| {});
    let rows = who_rows(&folder, &devices);
    rsx! {
        section { class: "bg-base-200 rounded-box p-5 mb-6", aria_labelledby: "folder-{slug}",
            h2 { id: "folder-{slug}", class: "font-display font-semibold text-heading", "{folder.name}" }
            p { class: "font-mono text-small break-all mb-4", "{folder.path}" }
            form { class: "mb-4", onsubmit: save,
                Check { id: "ro-{slug}", label: "Read-only", value: read_only, hint: "Devices can copy from it, but not change it." }
                Check { id: "ias-{slug}", label: "Index when the daemon starts", value: index_at_start, hint: "Hashes the files already in it into its index, so files irsync did not place are reused." }
                button { class: "btn btn-primary h-11", r#type: "submit", disabled: busy(), "Save settings" }
            }
            form { class: "mb-4 flex flex-wrap items-end gap-2", onsubmit: rename,
                div { class: "grow",
                    Field { id: "name-{slug}", label: "Name", kind: "text", autocomplete: "off", value: new_name, hint: "Devices name it by this, as in myserver:{folder.name}." }
                }
                button { class: "btn btn-outline h-11 mb-4", r#type: "submit", disabled: busy(), "Rename" }
            }
            h3 { class: "font-condensed font-semibold text-label mb-2", "Who may use it" }
            if rows.is_empty() {
                p { class: "text-muted mb-4", "No device is known yet: connect one first." }
            } else {
                ul { class: "mb-4",
                    for (who, access, all) in rows {
                        WhoRow { key: "{who}", folder: name.clone(), slug: slug.clone(), who, access, all, busy, problem }
                    }
                }
            }
            Confirm {
                button: "Stop sharing",
                question: "Stop sharing {folder.name}? Devices lose access to it. The files stay where they are.",
                yes: "Stop sharing {folder.name}",
                busy,
                onyes: remove,
            }
            if let Some(p) = problem() {
                Problem { text: p }
            }
        }
    }
}

/// One device's access to a folder, changed as soon as it is picked.
#[component]
fn WhoRow(
    folder: String,
    slug: String,
    who: String,
    access: Option<Access>,
    all: bool,
    busy: Signal<bool>,
    problem: Signal<Option<String>>,
) -> Element {
    let ctx = use_context::<Ctx>();
    let id = format!(
        "who-{slug}-{}",
        who.chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
    );
    let (f, w) = (folder.clone(), who.clone());
    let pick = move |a: Option<Access>| {
        let set = AccessSet {
            folder: f.clone(),
            device: w.clone(),
            access: a,
        };
        ctx.act(ctx.data.0.folder_access(set), busy, problem, |_| {});
    };
    rsx! {
        li { class: "flex flex-wrap items-center gap-x-4 gap-y-1 py-2 border-b border-base-300",
            span { class: "grow break-all", "{who}"
                if all {
                    span { class: "block text-small text-muted", "Also has every folder, through its rights on Devices." }
                }
            }
            AccessSelect { id, label: "Access of {who} to {folder}", value: access, disabled: busy(), onchange: pick }
        }
    }
}

/// Share a folder: its path (typed, or picked), a name, its settings.
#[component]
fn AddFolder() -> Element {
    let ctx = use_context::<Ctx>();
    let mut path = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut read_only = use_signal(|| false);
    let mut index_at_start = use_signal(|| false);
    let mut picking = use_signal(|| false);
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);
    let add = move |e: FormEvent| {
        e.prevent_default();
        let a = FolderAdd {
            path: path(),
            name: name(),
            read_only: read_only(),
            index_at_start: index_at_start(),
        };
        ctx.act(ctx.data.0.folder_add(a), busy, problem, move |_| {
            path.set(String::new());
            name.set(String::new());
            read_only.set(false);
            index_at_start.set(false);
            picking.set(false);
        });
    };
    rsx! {
        section { class: "border border-base-300 rounded-box p-5 mb-6", aria_labelledby: "add-folder",
            h2 { id: "add-folder", class: "font-display font-semibold text-heading mb-4", "Share a folder" }
            form { onsubmit: add,
                Field { id: "add-path", label: "Folder on the server", kind: "text", autocomplete: "off", value: path, hint: "A full path, such as /srv/photos or ~/Photos." }
                if picking() {
                    Picker { path, picking }
                } else {
                    button { class: "btn btn-outline h-11 mb-4", r#type: "button", onclick: move |_| picking.set(true), "Pick a folder…" }
                }
                Field { id: "add-name", label: "Name (optional)", kind: "text", autocomplete: "off", value: name, hint: "Devices name it by this. Left empty, it is named after the folder.", required: false }
                Check { id: "add-ro", label: "Read-only", value: read_only, hint: "Devices can copy from it, but not change it." }
                Check { id: "add-ias", label: "Index when the daemon starts", value: index_at_start }
                button { class: "btn btn-primary h-11", r#type: "submit", disabled: busy(), "Share the folder" }
            }
            if let Some(p) = problem() {
                Problem { text: p }
            }
        }
    }
}

/// The server's folders, from the browse roots down: picking one fills
/// in the path.
#[component]
fn Picker(path: Signal<String>, picking: Signal<bool>) -> Element {
    let ctx = use_context::<Ctx>();
    let mut at = use_signal(String::new);
    let data = ctx.data.clone();
    let listing = use_resource(move || {
        let data = data.clone();
        let p = at();
        async move { data.0.browse(p).await }
    });
    rsx! {
        div { class: "bg-base-200 rounded-box p-4 mb-4", role: "group", aria_label: "Pick a folder",
            match &*listing.read() {
                None => rsx! { p { class: "text-muted", "Looking…" } },
                Some(Err(f)) => rsx! { Problem { text: f.to_string() } },
                Some(Ok(b)) => {
                    let here = b.path.clone();
                    let entries: Vec<(String, String)> = if here.is_empty() {
                        b.roots.iter().map(|r| (r.clone(), r.clone())).collect()
                    } else {
                        b.names
                            .iter()
                            .map(|n| (n.clone(), format!("{}/{n}", here.trim_end_matches('/'))))
                            .collect()
                    };
                    let up = parent(&here, &b.roots);
                    rsx! {
                        p { class: "font-mono text-small break-all mb-2",
                            if here.is_empty() { "Where to start" } else { "{here}" }
                        }
                        div { class: "flex flex-wrap gap-2 mb-2",
                            if !here.is_empty() {
                                button { class: "btn btn-primary h-11", r#type: "button",
                                    onclick: {
                                        let here = here.clone();
                                        move |_| {
                                            path.set(here.clone());
                                            picking.set(false);
                                        }
                                    },
                                    "Use this folder"
                                }
                                button { class: "btn btn-outline h-11", r#type: "button",
                                    onclick: move |_| at.set(up.clone()),
                                    "Up"
                                }
                            }
                            button { class: "btn btn-outline h-11", r#type: "button", onclick: move |_| picking.set(false), "Close" }
                        }
                        if entries.is_empty() && here.is_empty() {
                            p { class: "text-muted",
                                "No folder to start from. If the server runs in a container, mount a folder from the host into it, such as /data/photos, and start the container again."
                            }
                        } else if entries.is_empty() {
                            p { class: "text-muted", "No folders inside." }
                        }
                        ul {
                            for (label, full) in entries {
                                li { key: "{full}",
                                    button {
                                        class: "w-full text-left min-h-11 px-2 hover:underline break-all",
                                        r#type: "button",
                                        onclick: move |_| at.set(full.clone()),
                                        "{label}/"
                                    }
                                }
                            }
                        }
                        if b.more {
                            p { class: "text-small text-muted mt-2", "It holds more folders than these. Type the path to reach one not shown." }
                        }
                    }
                }
            }
        }
    }
}

/// Where "Up" goes from `here`: its parent, or the roots from a root.
fn parent(here: &str, roots: &[String]) -> String {
    if roots
        .iter()
        .any(|r| r.trim_end_matches('/') == here.trim_end_matches('/'))
    {
        return String::new();
    }
    match here.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) => "/".to_string(),
        Some((p, _)) => p.to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use irsync_web_api::Rights;

    fn device(name: &str, all: bool) -> Device {
        Device {
            name: name.to_string(),
            id: "x".to_string(),
            rights: Rights {
                all_exports: all.then_some(Access::Ro),
                ..Rights::default()
            },
            this_web_admin: false,
        }
    }

    #[test]
    fn each_device_has_a_row_and_unknown_entries_follow() {
        let f = Folder {
            name: "photos".to_string(),
            path: "/p".to_string(),
            read_only: false,
            index_at_start: false,
            rw: vec!["laptop".to_string()],
            ro: vec!["4f2a…".to_string()],
        };
        let mut me = device("web-admin", false);
        me.this_web_admin = true;
        let rows = who_rows(&f, &[device("laptop", false), device("phone", true), me]);
        assert_eq!(
            rows,
            vec![
                ("laptop".to_string(), Some(Access::Rw), false),
                ("phone".to_string(), None, true),
                ("4f2a…".to_string(), Some(Access::Ro), false),
            ]
        );
    }

    #[test]
    fn up_goes_to_the_parent_and_from_a_root_to_the_roots() {
        let roots = vec!["/home/me".to_string(), "/srv".to_string()];
        assert_eq!(parent("/home/me/Photos", &roots), "/home/me");
        assert_eq!(parent("/home/me", &roots), "");
        assert_eq!(parent("/srv/", &roots), "");
        assert_eq!(parent("/top", &[]), "/");
    }
}
