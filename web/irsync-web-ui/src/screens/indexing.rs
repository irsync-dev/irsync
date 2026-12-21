//! Indexing: start a run for a folder, and see how the latest run of
//! each stands. While one runs, the page looks again every two seconds.

use dioxus::prelude::*;
use irsync_web_api::{IndexRunInfo, ViewReply};

use super::{Ctx, Problem};
use crate::{text, Failure, Stage};

/// How often the page looks at a running run, in milliseconds.
const LOOK_EVERY: u32 = 2000;

#[component]
pub(super) fn Indexing(view: ViewReply) -> Element {
    let ctx = use_context::<Ctx>();
    let data = ctx.data.clone();
    let mut stage = ctx.stage;
    let mut runs = use_resource(move || {
        let data = data.clone();
        async move {
            let r = data.0.indexing().await;
            if r == Err(Failure::LoggedOut) {
                stage.set(Some(Stage::Login));
            }
            r
        }
    });
    let data = ctx.data.clone();
    use_future(move || {
        let data = data.clone();
        async move {
            loop {
                data.0.wait(LOOK_EVERY).await;
                let going = matches!(
                    &*runs.peek(),
                    Some(Ok(r)) if r.runs.iter().any(|x| x.ended_at == 0)
                );
                if going {
                    runs.restart();
                }
            }
        }
    });
    let now = ctx.data.0.now();
    rsx! {
        h1 { class: "text-heading mb-2", "Indexing" }
        p { class: "mb-6 max-w-prose",
            "Indexing hashes the files already in a folder into its index, so files irsync did not place are reused. A folder set to index when the daemon starts does this on its own."
        }
        if view.folders.is_empty() {
            p { class: "text-muted", "No folder is shared yet." }
        }
        match &*runs.read() {
            Some(Err(f)) => rsx! { Problem { text: f.to_string() } },
            r => {
                let list: Vec<IndexRunInfo> = match r {
                    Some(Ok(r)) => r.runs.clone(),
                    _ => Vec::new(),
                };
                rsx! {
                    ul {
                        for f in view.folders.iter() {
                            FolderRow {
                                key: "{f.name}",
                                folder: f.name.clone(),
                                run: list.iter().find(|r| r.path == f.path).or_else(|| list.iter().find(|r| r.folder == f.name)).cloned(),
                                now,
                                runs,
                            }
                        }
                    }
                }
            }
        }
    }
}

/// How a run stands, in words.
fn run_words(r: &IndexRunInfo, now: u64) -> String {
    let counts = format!(
        "{} files looked at, {} hashed ({})",
        text::count(r.examined),
        text::count(r.hashed),
        text::bytes(r.bytes)
    );
    if r.ended_at == 0 {
        return format!(
            "Running, started {}: {counts} so far.",
            text::when(r.started_at, now)
        );
    }
    let mut s = format!("Done {}: {counts}", text::when(r.ended_at, now));
    if r.failed > 0 {
        s.push_str(&format!(", {} could not be read", text::count(r.failed)));
    }
    s.push('.');
    if r.incomplete {
        s.push_str(" Some folders could not be listed.");
    }
    if !r.error.is_empty() {
        s = format!("Failed {}: {}", text::when(r.ended_at, now), r.error);
    }
    s
}

#[component]
fn FolderRow(
    folder: String,
    run: Option<IndexRunInfo>,
    now: u64,
    runs: Resource<Result<irsync_web_api::IndexingReply, Failure>>,
) -> Element {
    let ctx = use_context::<Ctx>();
    let busy = use_signal(|| false);
    let problem = use_signal(|| None::<String>);
    let running = run.as_ref().is_some_and(|r| r.ended_at == 0);
    let f = folder.clone();
    let mut runs = runs;
    let start = move |_| {
        ctx.act(
            ctx.data.0.index_start(f.clone()),
            busy,
            problem,
            move |_| runs.restart(),
        );
    };
    rsx! {
        li { class: "py-3 border-b border-base-300",
            div { class: "flex flex-wrap items-center gap-x-4 gap-y-2",
                div { class: "grow",
                    p { class: "font-semibold break-all", "{folder}" }
                    p { class: "text-small", role: "status",
                        match &run {
                            Some(r) => run_words(r, now),
                            None => "Not indexed since the daemon started.".to_string(),
                        }
                    }
                }
                button {
                    class: "btn btn-outline h-11",
                    r#type: "button",
                    disabled: busy() || running,
                    onclick: start,
                    if running { "Indexing…" } else { "Index {folder} now" }
                }
            }
            if let Some(p) = problem() {
                Problem { text: p }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(ended_at: u64) -> IndexRunInfo {
        IndexRunInfo {
            folder: "photos".to_string(),
            path: "/p".to_string(),
            started_by: String::new(),
            started_at: 1000,
            ended_at,
            examined: 1200,
            hashed: 1000,
            bytes: 2_300_000_000,
            failed: 0,
            incomplete: false,
            error: String::new(),
        }
    }

    #[test]
    fn a_run_says_how_it_stands() {
        assert_eq!(
            run_words(&run(0), 1300),
            "Running, started 5 minutes ago: 1,200 files looked at, 1,000 hashed (2.3 GB) so far."
        );
        let mut r = run(1300);
        r.failed = 2;
        r.incomplete = true;
        assert_eq!(
            run_words(&r, 1300),
            "Done just now: 1,200 files looked at, 1,000 hashed (2.3 GB), 2 could not be read. Some folders could not be listed."
        );
        r.error = "the folder is gone".to_string();
        assert_eq!(run_words(&r, 1300), "Failed just now: the folder is gone");
    }
}
