//! The worker thread that owns the engine (LLR-0054).
//!
//! The SQLite connection of the engine must stay on one thread, and a scan
//! must never block the window: the UI sends [`Command`]s and receives
//! [`Event`]s. A file watcher requests a refresh when requirement or source
//! files change.

use req_engine::trace::{TraceGaps, ValidationIssue};
use req_engine::{Coverage, FulfilmentState, ReqEngine, Requirement};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// What the UI asks the worker to do.
#[derive(Debug)]
pub enum Command {
    /// Rescan the project and send a new [`Snapshot`].
    Refresh,
    /// Send the trace of one requirement.
    Trace(String),
}

/// What the worker sends back.
#[derive(Debug)]
pub enum Event {
    Snapshot(std::sync::Arc<Snapshot>),
    /// Requirement ID and the engine's trace text (as `req trace` prints it).
    Trace(String, String),
    Error(String),
}

/// The state of the project as the engine reports it after a scan.
#[derive(Debug)]
pub struct Snapshot {
    pub requirements: Vec<Requirement>,
    pub coverage: Coverage,
    pub gaps: TraceGaps,
    pub without_tests: Vec<String>,
    pub issues: Vec<ValidationIssue>,
    /// Fulfilment state per requirement (LLR-0058).
    pub fulfilment: BTreeMap<String, FulfilmentState>,
    /// Kind prefixes in the project's order (e.g. HLR, LLR, TST).
    pub kinds: Vec<String>,
}

/// Handle to the worker thread and its file watcher.
pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Worker {
    /// Start the worker for the project at `base`; `wake` is called after
    /// each event so the window repaints. A first refresh is queued.
    // REQ: LLR-0054
    pub fn spawn(base: &Path, wake: impl Fn() + Send + 'static) -> Worker {
        let (commands, inbox) = channel::<Command>();
        let (outbox, events) = channel::<Event>();
        let thread_base = base.to_path_buf();
        std::thread::spawn(move || run(&thread_base, &inbox, &outbox, &wake));
        let _watcher = watch(base, commands.clone());
        commands.send(Command::Refresh).ok();
        Worker {
            commands,
            events,
            _watcher,
        }
    }

    /// Queue a command; ignored if the worker has stopped.
    pub fn send(&self, command: Command) {
        self.commands.send(command).ok();
    }

    /// Events received since the last call.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// The worker loop: one engine, commands in order, repeated refreshes
/// coalesced.
// REQ: LLR-0054
fn run(base: &Path, inbox: &Receiver<Command>, outbox: &Sender<Event>, wake: &dyn Fn()) {
    let send = |event: Event| {
        let ok = outbox.send(event).is_ok();
        wake();
        ok
    };
    let engine = match ReqEngine::open_with_wait(base, 30) {
        Ok(engine) => engine,
        Err(e) => {
            send(Event::Error(format!("cannot open the project: {e}")));
            return;
        }
    };
    while let Ok(command) = inbox.recv() {
        let reply = match command {
            Command::Refresh => {
                // Let a burst of file events settle, then refresh once.
                std::thread::sleep(Duration::from_millis(200));
                let mut traces = Vec::new();
                for queued in inbox.try_iter() {
                    if let Command::Trace(id) = queued {
                        traces.push(id);
                    }
                }
                let mut replies = vec![match snapshot(&engine) {
                    Ok(s) => Event::Snapshot(std::sync::Arc::new(s)),
                    Err(e) => Event::Error(e.to_string()),
                }];
                replies.extend(traces.into_iter().map(|id| trace(&engine, id)));
                replies
            }
            Command::Trace(id) => vec![trace(&engine, id)],
        };
        for event in reply {
            if !send(event) {
                return;
            }
        }
    }
}

fn trace(engine: &ReqEngine, id: String) -> Event {
    match engine.trace_tree(&id) {
        Ok(text) => Event::Trace(id, text),
        Err(e) => Event::Error(e.to_string()),
    }
}

/// Scan, then collect what the views show — all from the engine.
// REQ: LLR-0054
fn snapshot(engine: &ReqEngine) -> req_engine::Result<Snapshot> {
    engine.scan(None, false)?;
    Ok(Snapshot {
        requirements: engine.list_requirements(None)?,
        coverage: engine.coverage()?,
        gaps: engine.gaps_full()?,
        without_tests: engine.requirements_without_tests()?,
        issues: engine.validate()?,
        fulfilment: engine.fulfilment()?,
        kinds: engine
            .kinds()
            .kinds()
            .iter()
            .map(|k| k.id_prefix().to_string())
            .collect(),
    })
}

/// Watch the project for changed requirement and source files; the
/// tool's own files (`.req/`, `.git/`, `target/`) are ignored, or every
/// scan would trigger the next one.
// REQ: LLR-0054
fn watch(base: &Path, commands: Sender<Command>) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher};
    let ignored = |p: &PathBuf| {
        p.components()
            .any(|c| matches!(c.as_os_str().to_str(), Some(".req" | ".git" | "target")))
    };
    let base_for_filter = base.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let relevant = event.paths.iter().any(|p| {
            let rel = p
                .strip_prefix(&base_for_filter)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| p.clone());
            !ignored(&rel)
        });
        if relevant {
            commands.send(Command::Refresh).ok();
        }
    })
    .ok()?;
    watcher.watch(base, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}
