//! The screens themselves. The look follows docs/DESIGN.md: daisyUI on the
//! site's tokens, text of 4.5:1 contrast and more, targets of at least
//! 44px (`h-11`), and labels on every field.

use dioxus::prelude::*;
use irsync_web_api::{password_problem, Stage};

use crate::{Data, Failure};

/// The whole page: the setup, the login, or the server, as the web admin
/// says.
#[component]
pub fn Admin(data: Data) -> Element {
    use_context_provider(|| data.clone());
    let mut stage = use_signal(|| None::<Stage>);
    let mut problem = use_signal(|| None::<String>);
    use_future(move || {
        let data = data.clone();
        async move {
            match data.0.state().await {
                Ok(s) => stage.set(Some(s)),
                Err(f) => problem.set(Some(f.to_string())),
            }
        }
    });
    rsx! {
        div { class: "min-h-screen flex flex-col items-center px-4 py-10",
            header { class: "w-full max-w-md mb-8 flex items-baseline gap-2",
                span { class: "font-display font-semibold text-heading", "irsync" }
                span { class: "font-condensed text-label text-muted", "web admin" }
            }
            main { class: "w-full max-w-md",
                match stage() {
                    None => rsx! {
                        if let Some(p) = problem() {
                            Problem { text: p }
                        } else {
                            p { class: "text-muted", "Loading…" }
                        }
                    },
                    Some(Stage::Setup) => rsx! { Setup { stage } },
                    Some(Stage::Login) => rsx! { Login { stage } },
                    Some(Stage::In) => rsx! { Server { stage } },
                }
            }
        }
    }
}

/// A refusal, read out by screen readers when it appears. The server
/// words it as irsync's messages are, in lowercase; here it starts a
/// sentence.
#[component]
fn Problem(text: String) -> Element {
    let mut chars = text.chars();
    let text: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    rsx! {
        div { class: "alert alert-error mt-4", role: "alert", "{text}" }
    }
}

/// A labelled field.
#[component]
fn Field(
    id: &'static str,
    label: &'static str,
    kind: &'static str,
    autocomplete: &'static str,
    value: Signal<String>,
    hint: Option<&'static str>,
) -> Element {
    let hint_id = format!("{id}-hint");
    rsx! {
        div { class: "mb-4",
            label { class: "block font-condensed font-semibold text-label mb-1", r#for: id, "{label}" }
            input {
                id,
                class: "input w-full h-11",
                r#type: kind,
                autocomplete,
                spellcheck: "false",
                required: true,
                aria_describedby: if hint.is_some() { hint_id.clone() },
                value: "{value}",
                oninput: move |e| value.set(e.value()),
            }
            if let Some(h) = hint {
                p { id: "{hint_id}", class: "text-small text-muted mt-1", "{h}" }
            }
        }
    }
}

/// The first visit: the code from the log, and the new password.
#[component]
fn Setup(stage: Signal<Option<Stage>>) -> Element {
    let data = use_context::<Data>();
    let code = use_signal(String::new);
    let password = use_signal(String::new);
    let again = use_signal(String::new);
    let mut problem = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let submit = move |e: FormEvent| {
        e.prevent_default();
        if busy() {
            return;
        }
        if let Some(p) = password_problem(&password()) {
            problem.set(Some(p));
            return;
        }
        if password() != again() {
            problem.set(Some("the two passwords differ".to_string()));
            return;
        }
        let data = data.clone();
        busy.set(true);
        spawn(async move {
            match data.0.setup(code(), password()).await {
                Ok(s) => stage.set(Some(s)),
                Err(f) => problem.set(Some(f.to_string())),
            }
            busy.set(false);
        });
    };
    rsx! {
        h1 { class: "text-heading mb-2", "Finish setting up" }
        p { class: "mb-6",
            "Enter the one-time code that the web admin printed when it started. Then choose the password for this page."
        }
        form { onsubmit: submit,
            Field { id: "code", label: "One-time code", kind: "text", autocomplete: "one-time-code", value: code, hint: "Eight letters and digits, such as 4F7K-92QD." }
            Field { id: "password", label: "New password", kind: "password", autocomplete: "new-password", value: password, hint: "At least 12 characters." }
            Field { id: "again", label: "The password again", kind: "password", autocomplete: "new-password", value: again }
            button { class: "btn btn-primary h-11 w-full", r#type: "submit", disabled: busy(), "Set the password" }
        }
        if let Some(p) = problem() {
            Problem { text: p }
        }
    }
}

#[component]
fn Login(stage: Signal<Option<Stage>>) -> Element {
    let data = use_context::<Data>();
    let password = use_signal(String::new);
    let mut problem = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let submit = move |e: FormEvent| {
        e.prevent_default();
        if busy() {
            return;
        }
        let data = data.clone();
        busy.set(true);
        spawn(async move {
            match data.0.login(password()).await {
                Ok(s) => stage.set(Some(s)),
                Err(f) => problem.set(Some(f.to_string())),
            }
            busy.set(false);
        });
    };
    rsx! {
        h1 { class: "text-heading mb-6", "Log in" }
        form { onsubmit: submit,
            Field { id: "password", label: "Password", kind: "password", autocomplete: "current-password", value: password }
            button { class: "btn btn-primary h-11 w-full", r#type: "submit", disabled: busy(), "Log in" }
        }
        if let Some(p) = problem() {
            Problem { text: p }
        }
    }
}

/// Logged in: the daemon's id and its folders.
#[component]
fn Server(stage: Signal<Option<Stage>>) -> Element {
    let data = use_context::<Data>();
    let for_server = data.clone();
    let server = use_resource(move || {
        let data = for_server.clone();
        async move {
            let r = data.0.server().await;
            if r == Err(Failure::LoggedOut) {
                stage.set(Some(Stage::Login));
            }
            r
        }
    });
    let mut problem = use_signal(|| None::<String>);
    let logout = move |_| {
        let data = data.clone();
        spawn(async move {
            match data.0.logout().await {
                Ok(s) => stage.set(Some(s)),
                Err(f) => problem.set(Some(f.to_string())),
            }
        });
    };
    rsx! {
        h1 { class: "text-heading mb-6", "This server" }
        match &*server.read() {
            None => rsx! { p { class: "text-muted", "Asking the daemon…" } },
            Some(Err(f)) => rsx! { Problem { text: f.to_string() } },
            Some(Ok(s)) => rsx! {
                dl {
                    dt { class: "font-condensed font-semibold text-label", "Server id" }
                    dd { class: "font-mono text-small break-all mb-4", "{s.daemon_id}" }
                    dt { class: "font-condensed font-semibold text-label", "Shared folders" }
                    dd { class: "mb-4",
                        if s.exports.is_empty() {
                            p { class: "text-muted", "None yet." }
                        } else {
                            ul { class: "list-disc pl-6",
                                for name in s.exports.iter() {
                                    li { key: "{name}", "{name}" }
                                }
                            }
                        }
                    }
                }
                p { class: "mb-6 text-small text-muted",
                    "Sharing folders and connecting devices from this page comes in a later version. Until then, "
                    code { "irsync remote" }
                    " does it from a computer with admin rights."
                }
            },
        }
        button { class: "btn h-11", r#type: "button", onclick: logout, "Log out" }
        if let Some(p) = problem() {
            Problem { text: p }
        }
    }
}

#[cfg(test)]
mod tests;
