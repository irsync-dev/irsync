//! Connect a device: make a one-time code that gives a new device the
//! folders picked, and see or cancel the codes still open.

use dioxus::prelude::*;
use irsync_web_api::{Access, InviteGrant, InviteInfo, InviteMade, InviteRequest, ViewReply};

use super::{access_words, AccessSelect, Ctx, Problem};
use crate::{text, Failure, Stage};

/// How long a code may work: the choices, in seconds.
const LIFETIMES: [(u32, &str); 3] = [(3600, "1 hour"), (86_400, "1 day"), (604_800, "7 days")];

#[component]
pub(super) fn Connect(view: ViewReply) -> Element {
    let ctx = use_context::<Ctx>();
    let data = ctx.data.clone();
    let mut stage = ctx.stage;
    let mut invites = use_resource(move || {
        let data = data.clone();
        async move {
            let r = data.0.invites().await;
            if r == Err(Failure::LoggedOut) {
                stage.set(Some(Stage::Login));
            }
            r
        }
    });
    let picks = use_signal(|| vec![None::<Access>; view.folders.len()]);
    let mut lifetime = use_signal(|| LIFETIMES[0].0);
    let mut made = use_signal(|| None::<InviteMade>);
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);
    let folders: Vec<String> = view.folders.iter().map(|f| f.name.clone()).collect();
    let names = folders.clone();
    let c = ctx.clone();
    let create = move |e: FormEvent| {
        e.prevent_default();
        let grants: Vec<InviteGrant> = names
            .iter()
            .zip(picks().iter())
            .filter_map(|(f, a)| {
                a.map(|access| InviteGrant {
                    folder: f.clone(),
                    access,
                })
            })
            .collect();
        if grants.is_empty() {
            let mut problem = problem;
            problem.set(Some(
                "pick at least one folder for the new device".to_string(),
            ));
            return;
        }
        let req = InviteRequest {
            grants,
            lifetime_secs: lifetime(),
        };
        c.act(c.data.0.invite_create(req), busy, problem, move |m| {
            made.set(Some(m));
            invites.restart();
        });
    };
    let now = ctx.data.0.now();
    rsx! {
        h1 { class: "text-heading mb-2", "Connect a device" }
        p { class: "mb-6 max-w-prose",
            "Make a one-time code here, then enter it on the new device. The code gives that device the folders you pick, and nothing else."
        }
        if let Some(m) = made() {
            CodeShown { made: m, now, ondone: move |_| made.set(None) }
        }
        if folders.is_empty() {
            p { class: "text-muted mb-6", "Share a folder first, on Folders: a code gives a device folders to use." }
        } else {
            section { class: "bg-base-200 rounded-box p-5 mb-6", aria_labelledby: "make-code",
                h2 { id: "make-code", class: "font-display font-semibold text-heading mb-4", "Make a code" }
                form { onsubmit: create,
                    h3 { class: "font-condensed font-semibold text-label mb-2", "Folders for the new device" }
                    ul { class: "mb-4",
                        for (i, f) in folders.iter().enumerate() {
                            li { key: "{f}", class: "flex flex-wrap items-center gap-x-4 gap-y-1 py-2 border-b border-base-300",
                                span { class: "grow break-all", "{f}" }
                                AccessSelect {
                                    id: "invite-{i}",
                                    label: "Access to {f}",
                                    value: picks().get(i).copied().flatten(),
                                    disabled: busy(),
                                    onchange: move |a| {
                                        let mut picks = picks;
                                        picks.with_mut(|v| {
                                            if let Some(p) = v.get_mut(i) {
                                                *p = a;
                                            }
                                        });
                                    },
                                }
                            }
                        }
                    }
                    div { class: "mb-4",
                        label { class: "block font-condensed font-semibold text-label mb-1", r#for: "lifetime", "The code works for" }
                        select {
                            id: "lifetime",
                            class: "select h-11",
                            onchange: move |e: FormEvent| lifetime.set(e.value().parse().unwrap_or(LIFETIMES[0].0)),
                            for (secs, words) in LIFETIMES {
                                option { value: "{secs}", selected: secs == lifetime(), "{words}" }
                            }
                        }
                    }
                    button { class: "btn btn-primary h-11", r#type: "submit", disabled: busy(), "Make the code" }
                }
                if let Some(p) = problem() {
                    Problem { text: p }
                }
            }
        }
        section { aria_labelledby: "open-codes",
            h2 { id: "open-codes", class: "font-display font-semibold text-heading mb-2", "Open codes" }
            match &*invites.read() {
                None => rsx! { p { class: "text-muted", "Asking the daemon…" } },
                Some(Err(f)) => rsx! { Problem { text: f.to_string() } },
                Some(Ok(r)) if r.invites.is_empty() => rsx! { p { class: "text-muted", "None: every code made has been used, cancelled, or has run out." } },
                Some(Ok(r)) => rsx! {
                    ul {
                        for i in r.invites.iter() {
                            InviteRow { key: "{i.number}", invite: i.clone(), now, invites }
                        }
                    }
                },
            }
        }
    }
}

/// What a code gives, in words: "photos (read and write), music (read only)".
fn grants_words(i: &InviteInfo) -> String {
    i.grants
        .iter()
        .map(|g| {
            format!(
                "{} ({})",
                g.folder,
                access_words(Some(g.access)).to_lowercase()
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The new code, shown this once, with the command for the new device.
#[component]
fn CodeShown(made: InviteMade, now: u64, ondone: EventHandler<()>) -> Element {
    let until = text::when(made.invite.expires_at, now);
    rsx! {
        section { class: "border-2 border-primary rounded-box p-5 mb-6", role: "status", aria_labelledby: "new-code",
            h2 { id: "new-code", class: "font-display font-semibold text-heading mb-2", "The code for the new device" }
            p { class: "mb-2", "On the new device, run:" }
            pre { class: "bg-neutral text-neutral-content rounded-box p-3 pl-4 mb-4 whitespace-pre-wrap break-all font-mono select-all",
                span { class: "opacity-70 select-none", "$ " }
                "irsync pair --code {made.code}"
            }
            p { class: "mb-4",
                "The code gives {grants_words(&made.invite)}. It works once, and runs out {until}. This page shows it only now: the server keeps no copy of it."
            }
            button { class: "btn btn-outline h-11", r#type: "button", onclick: move |_| ondone.call(()), "Done" }
        }
    }
}

#[component]
fn InviteRow(
    invite: InviteInfo,
    now: u64,
    invites: Resource<Result<irsync_web_api::InvitesReply, Failure>>,
) -> Element {
    let ctx = use_context::<Ctx>();
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);
    let number = invite.number;
    let mut invites = invites;
    let cancel = move |_| {
        ctx.act(ctx.data.0.invite_cancel(number), busy, problem, move |_| {
            invites.restart()
        });
    };
    let made = text::when(invite.created_at, now);
    let until = text::when(invite.expires_at, now);
    rsx! {
        li { class: "py-3 border-b border-base-300",
            div { class: "flex flex-wrap items-center gap-x-4 gap-y-2",
                div { class: "grow",
                    p { "Code {invite.number}: {grants_words(&invite)}" }
                    p { class: "text-small text-muted", "Made {made} by {invite.created_by}; runs out {until}." }
                }
                button { class: "btn btn-outline h-11", r#type: "button", disabled: busy(), onclick: cancel, "Cancel code {invite.number}" }
            }
            if let Some(p) = problem() {
                Problem { text: p }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::access_value;
    use super::*;

    #[test]
    fn a_code_says_what_it_gives() {
        let i = InviteInfo {
            number: 3,
            grants: vec![
                InviteGrant {
                    folder: "photos".to_string(),
                    access: Access::Rw,
                },
                InviteGrant {
                    folder: "music".to_string(),
                    access: Access::Ro,
                },
            ],
            created_by: "web-admin".to_string(),
            created_at: 0,
            expires_at: 3600,
        };
        assert_eq!(
            grants_words(&i),
            "photos (read and write), music (read only)"
        );
        assert_eq!(access_value(Some(Access::Ro)), "ro");
    }
}
