//! Devices: the clients the server knows, each with its server-wide
//! rights, the folders it may use, its name, and removing it.

use dioxus::prelude::*;
use irsync_web_api::{Access, Device, DeviceSet, Folder, Rename, Rights, ViewReply};

use super::{access_words, AccessSelect, Confirm, Ctx, Field, Problem};

#[component]
pub(super) fn Devices(view: ViewReply) -> Element {
    rsx! {
        h1 { class: "text-heading mb-2", "Devices" }
        p { class: "mb-6 max-w-prose",
            "The devices this server knows. To add one, make a code on Connect a device."
        }
        if view.devices.is_empty() {
            p { class: "text-muted mb-6", "No device is known yet." }
        }
        for d in view.devices.iter() {
            DeviceCard { key: "{d.name}", device: d.clone(), folders: view.folders.clone(), allow_all_paths: view.allow_all_paths }
        }
    }
}

/// The folders `name` may use by a grant of its own, with how.
fn folders_of(name: &str, folders: &[Folder]) -> Vec<(String, Access)> {
    folders
        .iter()
        .filter_map(|f| {
            if f.rw.iter().any(|w| w == name) {
                Some((f.name.clone(), Access::Rw))
            } else if f.ro.iter().any(|w| w == name) {
                Some((f.name.clone(), Access::Ro))
            } else {
                None
            }
        })
        .collect()
}

#[component]
fn DeviceCard(device: Device, folders: Vec<Folder>, allow_all_paths: bool) -> Element {
    let ctx = use_context::<Ctx>();
    let name = device.name.clone();
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut admin = use_signal(|| device.rights.admin);
    let mut all_exports = use_signal(|| device.rights.all_exports);
    let mut all_paths = use_signal(|| device.rights.all_paths);
    let new_name = use_signal(|| device.name.clone());
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);
    let (c, n) = (ctx.clone(), name.clone());
    let save = move |e: FormEvent| {
        e.prevent_default();
        let set = DeviceSet {
            name: n.clone(),
            rights: Rights {
                admin: admin(),
                all_exports: all_exports(),
                all_paths: all_paths(),
            },
        };
        c.act(c.data.0.device_set(set), busy, problem, |_| {});
    };
    let (c, n) = (ctx.clone(), name.clone());
    let rename = move |e: FormEvent| {
        e.prevent_default();
        let r = Rename {
            old: n.clone(),
            new: new_name(),
        };
        c.act(c.data.0.device_rename(r), busy, problem, |_| {});
    };
    let (c, n) = (ctx.clone(), name.clone());
    let remove = move |_| c.act(c.data.0.device_remove(n.clone()), busy, problem, |_| {});
    let own = folders_of(&name, &folders);
    rsx! {
        section { class: "bg-base-200 rounded-box p-5 mb-6", aria_labelledby: "device-{slug}",
            h2 { id: "device-{slug}", class: "font-display font-semibold text-heading",
                "{device.name}"
                if device.this_web_admin {
                    span { class: "badge badge-outline ml-2 align-middle font-condensed", "This web admin" }
                }
            }
            p { class: "font-mono text-small break-all mb-4", "{device.id}" }
            h3 { class: "font-condensed font-semibold text-label mb-2", "Folders it may use" }
            if own.is_empty() && device.rights.all_exports.is_none() {
                p { class: "text-muted mb-4", "None yet: give it access on Folders, or every folder below." }
            } else {
                ul { class: "list-disc pl-6 mb-4",
                    for (f, a) in own {
                        li { key: "{f}", "{f}: {access_words(Some(a))}" }
                    }
                    if let Some(a) = device.rights.all_exports {
                        li { "Every folder: {access_words(Some(a))}" }
                    }
                }
            }
            form { class: "mb-4", onsubmit: save,
                h3 { class: "font-condensed font-semibold text-label mb-2", "Rights on this server" }
                RightRow { id: "all-{slug}", label: "Every folder", hint: "Use every shared folder, also those shared later.", value: all_exports(), disabled: busy(), onchange: move |a| all_exports.set(a) }
                if allow_all_paths || device.rights.all_paths.is_some() {
                    RightRow { id: "paths-{slug}", label: "Any path", hint: "Use any folder on the server, shared or not.", value: all_paths(), disabled: busy(), onchange: move |a| all_paths.set(a) }
                }
                if device.this_web_admin {
                    div { class: "py-2 border-b border-base-300 mb-2",
                        span { class: "font-semibold", "Admin" }
                        p { class: "text-small text-muted", "Read and write: this page manages the server with it, so it keeps it." }
                    }
                } else {
                    RightRow { id: "admin-{slug}", label: "Admin", hint: "Read only: see this server's settings. Read and write: also change them, as this page does.", value: admin(), disabled: busy(), onchange: move |a| admin.set(a) }
                }
                button { class: "btn btn-primary h-11", r#type: "submit", disabled: busy(), "Save rights" }
            }
            form { class: "mb-4 flex flex-wrap items-end gap-2", onsubmit: rename,
                div { class: "grow",
                    Field { id: "dname-{slug}", label: "Name", kind: "text", autocomplete: "off", value: new_name }
                }
                button { class: "btn btn-outline h-11 mb-4", r#type: "submit", disabled: busy(), "Rename" }
            }
            if !device.this_web_admin {
                Confirm {
                    button: "Remove",
                    question: "Remove {device.name}? It can no longer reach this server, and its access to folders goes with it. To connect it again, make a new code.",
                    yes: "Remove {device.name}",
                    busy,
                    onyes: remove,
                }
            }
            if let Some(p) = problem() {
                Problem { text: p }
            }
        }
    }
}

/// One right, with what it means.
#[component]
fn RightRow(
    #[props(into)] id: String,
    #[props(into)] label: String,
    #[props(into)] hint: String,
    value: Option<Access>,
    disabled: bool,
    onchange: EventHandler<Option<Access>>,
) -> Element {
    rsx! {
        div { class: "flex flex-col sm:flex-row sm:items-center gap-x-4 gap-y-1 py-2 border-b border-base-300 mb-2",
            div { class: "grow min-w-0",
                span { class: "font-semibold", "{label}" }
                p { class: "text-small text-muted", "{hint}" }
            }
            AccessSelect { id, label: label.clone(), value, disabled, onchange }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_lists_the_folders_named_for_it() {
        let f = |name: &str, rw: &[&str], ro: &[&str]| Folder {
            name: name.to_string(),
            path: format!("/{name}"),
            read_only: false,
            index_at_start: false,
            rw: rw.iter().map(|s| s.to_string()).collect(),
            ro: ro.iter().map(|s| s.to_string()).collect(),
        };
        let folders = [
            f("photos", &["laptop"], &[]),
            f("music", &[], &["laptop"]),
            f("docs", &["phone"], &[]),
        ];
        assert_eq!(
            folders_of("laptop", &folders),
            vec![
                ("photos".to_string(), Access::Rw),
                ("music".to_string(), Access::Ro)
            ]
        );
    }
}
