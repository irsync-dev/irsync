//! The screens themselves. The look follows docs/DESIGN.md: daisyUI on the
//! site's tokens, text of 4.5:1 contrast and more, targets of at least
//! 44px (`h-11`, `min-h-11`), and labels on every field. Everything is
//! reached with the keyboard: only buttons, links and form fields act.

use dioxus::prelude::*;
use irsync_web_api::{password_problem, Stage, ViewReply};

use crate::{Answer, Data, Failure};

mod connect;
mod devices;
mod folders;
mod indexing;

/// The pages of a logged-in browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Folders,
    Devices,
    Connect,
    Indexing,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::Folders,
        Section::Devices,
        Section::Connect,
        Section::Indexing,
    ];

    fn title(self) -> &'static str {
        match self {
            Section::Folders => "Folders",
            Section::Devices => "Devices",
            Section::Connect => "Connect a device",
            Section::Indexing => "Indexing",
        }
    }

    /// The title split in two: the second part is left out on a phone,
    /// so the four tabs fit on one line there (#1055).
    fn tab(self) -> (&'static str, &'static str) {
        match self {
            Section::Connect => ("Connect", " a device"),
            s => (s.title(), ""),
        }
    }
}

/// What the logged-in pages share: the data, the stage (a lost session
/// goes back to the login), and the daemon's folders and devices, read
/// again after each change.
#[derive(Clone)]
struct Ctx {
    data: Data,
    stage: Signal<Option<Stage>>,
    view: Resource<Result<ViewReply, Failure>>,
}

impl Ctx {
    /// Sends one change. While it runs, `busy` is set; a refusal lands in
    /// `problem`; on success `then` gets the answer and the folders and
    /// devices are read again.
    fn act<T: 'static>(
        &self,
        answer: Answer<T>,
        mut busy: Signal<bool>,
        mut problem: Signal<Option<String>>,
        then: impl FnOnce(T) + 'static,
    ) {
        if busy() {
            return;
        }
        busy.set(true);
        problem.set(None);
        let (mut stage, mut view) = (self.stage, self.view);
        spawn(async move {
            let answer = answer.await;
            if matches!(answer, Err(Failure::LoggedOut)) {
                stage.set(Some(Stage::Login));
                return;
            }
            // Before the view is read again, which may remove this form.
            busy.set(false);
            match answer {
                Ok(t) => {
                    then(t);
                    view.restart();
                }
                Err(f) => problem.set(Some(f.to_string())),
            }
        });
    }
}

/// Words for an access: what the selects and lists show.
fn access_words(a: Option<irsync_web_api::Access>) -> &'static str {
    match a {
        None => "No access",
        Some(irsync_web_api::Access::Ro) => "Read only",
        Some(irsync_web_api::Access::Rw) => "Read and write",
    }
}

fn access_value(a: Option<irsync_web_api::Access>) -> &'static str {
    match a {
        None => "none",
        Some(irsync_web_api::Access::Ro) => "ro",
        Some(irsync_web_api::Access::Rw) => "rw",
    }
}

fn access_of(v: &str) -> Option<irsync_web_api::Access> {
    match v {
        "ro" => Some(irsync_web_api::Access::Ro),
        "rw" => Some(irsync_web_api::Access::Rw),
        _ => None,
    }
}

/// A select of no access, read only, and read and write.
#[component]
fn AccessSelect(
    #[props(into)] id: String,
    #[props(into)] label: String,
    value: Option<irsync_web_api::Access>,
    disabled: bool,
    onchange: EventHandler<Option<irsync_web_api::Access>>,
) -> Element {
    rsx! {
        label { class: "sr-only", r#for: "{id}", "{label}" }
        select {
            id: "{id}",
            class: "select h-11 w-full sm:w-auto",
            disabled,
            onchange: move |e: FormEvent| onchange.call(access_of(&e.value())),
            for a in [None, Some(irsync_web_api::Access::Ro), Some(irsync_web_api::Access::Rw)] {
                option { value: access_value(a), selected: a == value, {access_words(a)} }
            }
        }
    }
}

/// The whole page: the setup, the login, or the server, as the web admin
/// says.
#[component]
pub fn Admin(data: Data) -> Element {
    use_context_provider(|| data.clone());
    let mut stage = use_signal(|| None::<Stage>);
    let mut problem = use_signal(|| None::<String>);
    let for_logout = data.clone();
    let logout = move |_| {
        let data = for_logout.clone();
        spawn(async move {
            match data.0.logout().await {
                Ok(s) => {
                    problem.set(None);
                    stage.set(Some(s));
                }
                Err(f) => problem.set(Some(f.to_string())),
            }
        });
    };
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
            header { class: if stage() == Some(Stage::In) { "w-full max-w-3xl mb-8 flex items-baseline gap-2" } else { "w-full max-w-md mb-8 flex items-baseline gap-2" },
                span { class: "font-display font-semibold text-heading", "irsync" }
                span { class: "font-condensed text-label text-muted", "web admin" }
                if stage() == Some(Stage::In) {
                    button { class: "btn btn-outline h-11 ml-auto self-center", r#type: "button", onclick: logout, "Log out" }
                }
            }
            main { class: if stage() == Some(Stage::In) { "w-full max-w-3xl" } else { "w-full max-w-md" },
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
                    Some(Stage::In) => rsx! {
                        if let Some(p) = problem() {
                            Problem { text: p }
                        }
                        Shell { stage, start: Section::Folders }
                    },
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
    #[props(into)] id: String,
    #[props(into)] label: String,
    kind: &'static str,
    autocomplete: &'static str,
    value: Signal<String>,
    #[props(into)] hint: Option<String>,
    #[props(default = true)] required: bool,
) -> Element {
    let hint_id = format!("{id}-hint");
    rsx! {
        div { class: "mb-4",
            label { class: "block font-condensed font-semibold text-label mb-1", r#for: "{id}", "{label}" }
            input {
                id: "{id}",
                class: "input w-full h-11",
                r#type: kind,
                autocomplete,
                spellcheck: "false",
                required,
                aria_describedby: if hint.is_some() { hint_id.clone() },
                value: "{value}",
                oninput: move |e| value.set(e.value()),
            }
            if let Some(h) = &hint {
                p { id: "{hint_id}", class: "text-small text-muted mt-1", "{h}" }
            }
        }
    }
}

/// A labelled checkbox, the whole line its target.
#[component]
fn Check(
    #[props(into)] id: String,
    #[props(into)] label: String,
    #[props(into)] hint: Option<String>,
    value: Signal<bool>,
) -> Element {
    let hint_id = format!("{id}-hint");
    rsx! {
        div { class: "mb-3",
            label { class: "flex items-center gap-3 min-h-11 cursor-pointer", r#for: "{id}",
                input {
                    id: "{id}",
                    class: "checkbox",
                    r#type: "checkbox",
                    checked: value(),
                    aria_describedby: if hint.is_some() { hint_id.clone() },
                    onchange: move |e: FormEvent| value.set(e.checked()),
                }
                span { "{label}" }
            }
            if let Some(h) = &hint {
                p { id: "{hint_id}", class: "text-small text-muted ml-9", "{h}" }
            }
        }
    }
}

/// A step that cannot be undone: the button asks first, in words that
/// say what happens.
#[component]
fn Confirm(
    #[props(into)] button: String,
    #[props(into)] question: String,
    #[props(into)] yes: String,
    busy: Signal<bool>,
    onyes: EventHandler<()>,
) -> Element {
    let mut asking = use_signal(|| false);
    rsx! {
        if asking() {
            div { class: "border border-base-300 rounded-box p-4 mt-2", role: "group", aria_label: "{button}",
                p { class: "mb-3", "{question}" }
                div { class: "flex flex-wrap gap-2",
                    button {
                        class: "btn btn-error h-11",
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| {
                            asking.set(false);
                            onyes.call(());
                        },
                        "{yes}"
                    }
                    button { class: "btn btn-outline h-11", r#type: "button", onclick: move |_| asking.set(false), "Keep it" }
                }
            }
        } else {
            button { class: "btn btn-outline h-11", r#type: "button", disabled: busy(), onclick: move |_| asking.set(true), "{button}" }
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

/// Logged in: the sections, the server's id, and the section shown.
#[component]
pub(crate) fn Shell(stage: Signal<Option<Stage>>, start: Section) -> Element {
    let data = use_context::<Data>();
    let mut section = use_signal(|| start);
    let for_view = data.clone();
    let view = use_resource(move || {
        let data = for_view.clone();
        async move {
            let r = data.0.view().await;
            if r == Err(Failure::LoggedOut) {
                stage.set(Some(Stage::Login));
            }
            r
        }
    });
    use_context_provider(|| Ctx {
        data: data.clone(),
        stage,
        view,
    });
    rsx! {
        nav { class: "flex flex-wrap items-end gap-x-1 border-b border-base-300 mb-6", aria_label: "Sections",
            for s in Section::ALL {
                button {
                    key: "{s.title()}",
                    r#type: "button",
                    class: if section() == s {
                        "h-11 px-2 sm:px-3 font-condensed font-semibold text-label border-b-2 border-primary -mb-px"
                    } else {
                        "h-11 px-2 sm:px-3 font-condensed font-semibold text-label text-muted border-b-2 border-transparent -mb-px hover:underline"
                    },
                    aria_current: if section() == s { "page" },
                    onclick: move |_| section.set(s),
                    "{s.tab().0}"
                    span { class: "hidden sm:inline", "{s.tab().1}" }
                }
            }
        }
        match &*view.read() {
            None => rsx! { p { class: "text-muted", "Asking the daemon…" } },
            Some(Err(f)) => rsx! { Problem { text: f.to_string() } },
            Some(Ok(v)) => rsx! {
                match section() {
                    Section::Folders => rsx! { folders::Folders { view: v.clone() } },
                    Section::Devices => rsx! { devices::Devices { view: v.clone() } },
                    Section::Connect => rsx! { connect::Connect { view: v.clone() } },
                    Section::Indexing => rsx! { indexing::Indexing { view: v.clone() } },
                }
                p { class: "mt-10 text-small text-muted",
                    "Server id "
                    span { class: "font-mono break-all", "{v.daemon_id}" }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests;
