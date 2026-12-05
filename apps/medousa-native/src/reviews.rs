//! Retained Forge review reader. Sealed evidence is never substituted with the
//! working checkout. Every mutation is explicit, revision-bound and not replayed.
use crate::menus::{self, Menu};
use medousa_sdk::{MedousaClient, operations as ops};
use rndr_core::*;
use rndr_ui::controls::HostIntent;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
#[path = "reviews_motion.rs"]
mod flip;
#[path = "reviews_hosted.rs"]
mod hosted;
#[path = "reviews_seen.rs"]
mod seen;
#[path = "reviews_tabs.rs"]
mod tabs;
#[cfg(test)]
#[path = "reviews_tests.rs"]
pub(crate) mod tests;
#[path = "reviews_view.rs"]
mod view;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Revision {
    work: String,
    attempt: String,
    evidence: String,
    digest: String,
    baseline: String,
    head: String,
}
fn string(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}
fn revision(v: &Value) -> Option<Revision> {
    let r = Revision {
        work: string(v, "work_id"),
        attempt: string(v, "attempt_id"),
        evidence: string(v, "evidence_id"),
        digest: string(v, "evidence_digest"),
        baseline: string(v, "baseline_oid"),
        head: string(v, "sealed_head_oid"),
    };
    [
        &r.work,
        &r.attempt,
        &r.evidence,
        &r.digest,
        &r.baseline,
        &r.head,
    ]
    .iter()
    .all(|s| !s.is_empty())
    .then_some(r)
}
fn allowed(v: &Value, action: &str) -> bool {
    v["allowed_actions"][action]["allowed"] == true
}
fn approvable(v: &Value) -> bool {
    revision(v).is_some()
        && allowed(v, "review")
        && v["changed_files"].as_array().is_some_and(|a| !a.is_empty())
        && v["truncated"] != true
        && v["base_advanced"] != true
        && v["synthesis"]["blocks_approval"] != true
        && v["synthesis"]["verification"]["success"] != false
        && !v["synthesis"]["issues"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["blocks_approval"] == true))
        && !v["policy"]["violations"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
}
#[derive(Clone, Debug)]
enum Kind {
    Queue,
    Review {
        work: String,
        attempt: Option<String>,
    },
    File {
        revision: Revision,
        path: String,
    },
    Mutate {
        revision: Revision,
        mutation: Mutation,
    },
    /// Which review provider and account pull requests come from.
    HostedSetup,
    HostedRead {
        query: medousa_types::ReviewProviderQuery,
    },
    HostedWrite {
        write: hosted::Write,
        mutation: medousa_types::ReviewProviderMutation,
    },
}
impl Kind {
    fn hosted(&self) -> bool {
        matches!(
            self,
            Kind::HostedSetup | Kind::HostedRead { .. } | Kind::HostedWrite { .. }
        )
    }
}
#[derive(Clone, Debug)]
enum Mutation {
    Approve {
        strategy: String,
        rationale: String,
    },
    Request(String),
    Apply(String),
    Comment {
        path: String,
        side: String,
        line: u64,
        body: String,
        anchor: String,
    },
    Resolve(String),
    /// Put one file back to its baseline in the reviewed branch.
    Restore {
        path: String,
        oid: String,
    },
}
#[derive(Clone, Debug)]
pub struct Command {
    serial: u64,
    kind: Kind,
}
pub struct Update {
    command: Command,
    result: Result<Value, String>,
}
#[derive(Clone)]
enum Action {
    Refresh,
    Open(String),
    Candidate(String),
    File(String),
    ToggleFile(String),
    Context(String),
    ExpandAll,
    CollapseAll,
    Summary,
    Changes,
    About,
    OpenInCode(String),
    Restore(String),
    Symbols(String),
    Filter(u8),
    FilterMenu,
    StrategyMenu,
    HostedOpen(String),
    HostedMore,
    HostedLookup(String),
    HostedFolderMenu,
    HostedFolder(hosted::Folder),
    HostedLens(hosted::Lens),
    HostedFile(String),
    HostedAsk(hosted::Write),
    HostedSend,
    HostedCancel,
    HostedMenu,
    HostedLink(String),
    HostedAccounts,
    Fold(String),
    /// Mark a file of the open review viewed, or not.
    Viewed(String),
    /// Keys: move the file cursor, open it, mark it, change review or tab.
    Step(i32),
    OpenCursor,
    ViewedCursor,
    NextReview(i32),
    Tab(u8),
    /// Review tabs: show one, close one, or open a review in a new one.
    ShowTab(usize),
    CloseTab(usize),
    OpenNew(Next),
    /// Show a review next to the one in front, or stop.
    OpenBeside(Next),
    ShowBeside(usize),
    Alone,
    /// Start a chat about the review in front, or one of its files.
    Ask(Option<String>),
    /// a: ask about the file under the cursor in Changes, or the review.
    AskHere,
    /// Something in the pane beside: it comes to the front, then acts.
    Beside(Box<Action>),
    Approve,
    Request,
    Apply,
    Comment,
    Resolve(String),
    Side,
    Strategy,
    Confirm,
    Cancel,
}
#[derive(Clone, Default)]
struct Draft {
    body: String,
    line: String,
    old: bool,
}
#[derive(Default)]
struct State {
    queue_panel: Option<Entity>,
    queue_tools: Option<Entity>,
    /// The row of open reviews, above the one on screen.
    strip: Option<Entity>,
    detail: Option<Entity>,
    form: Option<Entity>,
    search: Option<Entity>,
    body: Option<Entity>,
    line: Option<Entity>,
    items: Vec<Value>,
    query: String,
    work: Option<String>,
    review: Value,
    file: Option<(String, Value)>,
    expanded: HashSet<String>,
    /// Files whose changed-symbol list is open.
    symbols: HashSet<String>,
    /// (work, path) to show in Code once this review's state is stored.
    open_code: Option<(String, String)>,
    context: HashSet<String>,
    context_cache: HashMap<String, Option<Value>>,
    file_cache: HashMap<String, Value>,
    file_errors: HashSet<String>,
    loading_path: Option<String>,
    diff_positions: HashMap<String, (rndr_ui::collections::VariableAnchor, f32)>,
    drafts: HashMap<(String, String), Draft>,
    draft: Draft,
    actions: HashMap<u64, Action>,
    commands: Vec<Command>,
    serial: u64,
    queue_pending: Option<u64>,
    read_pending: Option<u64>,
    file_pending: Option<u64>,
    mutation_pending: Option<u64>,
    confirmation: Option<Mutation>,
    uncertain: bool,
    loaded: bool,
    redraw: bool,
    message: String,
    viewport: (bool, u32),
    changes: bool,
    about: bool,
    filter: u8,
    strategy: bool, // false: preserve branch; true: fast-forward only
    /// Menu buttons as last drawn, for their menus to open under.
    filter_button: Option<Entity>,
    strategy_button: Option<Entity>,
    /// The review on screen was opened by finishing the one before it.
    advanced: bool,
    hosted: hosted::Hosted,
    /// Queue groups whose folded state differs from their default.
    toggled: HashSet<String>,
    /// What you last read of each review, kept on this device.
    seen: seen::Seen,
    /// The file the keyboard is on, in the open review.
    cursor: Option<String>,
    /// A file header to scroll into view once it is laid out.
    reveal: Option<Entity>,
    /// The cursor moved by key: show its header when next drawn.
    follow: bool,
    /// Reviews held open; the one at `active` is on screen.
    tabs: Vec<tabs::Tab>,
    active: usize,
    /// The tab shown beside the one in front, on a wide window.
    beside: Option<usize>,
    /// Two reviews are drawn side by side right now.
    split: bool,
    /// Queue rows drawn under Up next, which also appear in their group.
    shelf: &'static str,
    /// The second pane: its column, review and answer card, and its fields.
    right: Option<Entity>,
    beside_detail: Option<Entity>,
    beside_form: Option<Entity>,
    beside_body: Option<Entity>,
    beside_line: Option<Entity>,
}
/// One review in the queue, from either source.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Next {
    Forge(String),
    Hosted(String),
}
/// What is waiting on you, in the order Up next shows it: anything that
/// needs attention first, then the most recently moved.
fn up_next(s: &State) -> Vec<(Next, String, bool)> {
    let query = s.query.to_lowercase();
    let mut out: Vec<(Next, String, bool)> = s
        .items
        .iter()
        .filter(|i| {
            matches!(
                i["human_phase"].as_str(),
                Some("review" | "needs_attention")
            ) && format!("{} {}", string(i, "title"), string(i, "id"))
                .to_lowercase()
                .contains(&query)
        })
        .map(|i| {
            (
                Next::Forge(string(i, "id")),
                string(i, "updated_at"),
                i["human_phase"] == "needs_attention",
            )
        })
        .collect();
    if s.hosted.repository.is_none() && s.hosted.folder == hosted::Folder::ReviewRequested {
        out.extend(
            s.hosted
                .rows
                .iter()
                .filter(|r| r.state == "open" && hosted::matches(r, &query))
                .map(|r| {
                    (
                        Next::Hosted(hosted::key(&r.reference)),
                        r.updated_at.clone(),
                        false,
                    )
                }),
        );
    }
    out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));
    out
}
/// After an answer that settles a review, the next one waiting opens.
fn advance(s: &mut State, from: Next) {
    let list = up_next(s);
    let at = list.iter().position(|(n, ..)| *n == from);
    let next = list
        .iter()
        .skip(at.map_or(0, |i| i + 1))
        .chain(list.iter())
        .map(|(n, ..)| n.clone())
        .find(|n| *n != from);
    let Some(next) = next else {
        return;
    };
    match next {
        Next::Forge(work) => open_review(s, work),
        Next::Hosted(key) => {
            if let Some(review) = s
                .hosted
                .rows
                .iter()
                .find(|r| hosted::key(&r.reference) == key)
                .cloned()
            {
                hosted::open(s, review);
            }
        }
    }
    s.advanced = true;
}
/// The newest revision of the open Forge review is what you have now read.
/// An older candidate opened on purpose is not.
fn record_forge(s: &mut State) {
    let Some(work) = s.work.clone() else {
        return;
    };
    let latest = s.review["candidates"]
        .as_array()
        .and_then(|c| c.iter().max_by_key(|c| c["attempt_seq"].as_u64()))
        .map(|c| c["attempt_id"].clone());
    if latest.is_some_and(|a| a != s.review["attempt_id"]) {
        return;
    }
    let revision = string(&s.review, "evidence_id");
    if revision.is_empty() {
        return;
    }
    let updated_at = s
        .items
        .iter()
        .find(|i| string(i, "id") == work)
        .map(|i| string(i, "updated_at"))
        .unwrap_or_default();
    let files = forge_shapes(&s.review);
    s.seen
        .record(&seen::forge(&work), &revision, &updated_at, files);
}
/// Each changed file of a Forge review, with its shape.
fn forge_shapes(review: &Value) -> Vec<(String, String)> {
    review["changed_files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| {
            (
                string(f, "path"),
                seen::shape(
                    &string(f, "status"),
                    f["lines_added"].as_u64().unwrap_or(0),
                    f["lines_removed"].as_u64().unwrap_or(0),
                ),
            )
        })
        .collect()
}
/// The open review, whichever source: its key, revision and files, each with
/// its shape. None until its files are read.
/// A review's key, its revision, and each file's path and shape.
type OpenFiles = (String, String, Vec<(String, String)>);
fn open_files(s: &State) -> Option<OpenFiles> {
    if let Some(r) = &s.hosted.open {
        let files = s.hosted.files.as_ref()?;
        return Some((
            hosted::key(&r.reference),
            r.head_revision.clone(),
            hosted::shapes(files),
        ));
    }
    let work = s.work.as_ref()?;
    if s.review.is_null() {
        return None;
    }
    Some((
        seen::forge(work),
        string(&s.review, "evidence_id"),
        forge_shapes(&s.review),
    ))
}
/// How many of the open review's files you have viewed, of all.
fn viewed_count(s: &State) -> (usize, usize) {
    open_files(s).map_or((0, 0), |(key, _, files)| {
        let viewed = files
            .iter()
            .filter(|(p, shape)| s.seen.is_viewed(&key, p, shape))
            .count();
        (viewed, files.len())
    })
}
fn file_open(s: &State, path: &str) -> bool {
    if s.hosted.open.is_some() {
        s.hosted.expanded.contains(path)
    } else {
        s.expanded.contains(path)
    }
}
/// Opens or closes a file's diff, whichever source.
fn toggle_diff(s: &mut State, path: &str) {
    if s.hosted.open.is_some() {
        hosted::toggle_file(s, path.to_owned());
    } else if known_file(s, path) && s.read_pending.is_none() && !s.expanded.remove(path) {
        s.expanded.insert(path.to_owned());
        s.file_errors.remove(path);
        select_file(s, path);
        load_next_file(s);
    }
}
/// Marking a file viewed folds it away; unmarking leaves it as it is.
fn mark_viewed(s: &mut State, path: &str) -> bool {
    let Some((key, _, files)) = open_files(s) else {
        return false;
    };
    let Some(shape) = files.iter().find(|(p, _)| p == path).map(|f| f.1.clone()) else {
        return false;
    };
    let viewed = s.seen.toggle_viewed(&key, path, &shape);
    if viewed && file_open(s, path) {
        toggle_diff(s, path);
    }
    s.cursor = Some(path.to_owned());
    viewed
}
fn show_changes(s: &mut State) {
    if s.hosted.open.is_some() {
        hosted::lens(s, hosted::Lens::Changes);
    } else {
        s.changes = true;
    }
}
/// j and k: the next or previous file, in Changes.
fn step(s: &mut State, delta: i32) {
    let Some((_, _, files)) = open_files(s) else {
        return;
    };
    if files.is_empty() {
        return;
    }
    show_changes(s);
    let at = s
        .cursor
        .as_ref()
        .and_then(|c| files.iter().position(|(p, _)| p == c));
    let i = match at {
        None if delta < 0 => files.len() - 1,
        None => 0,
        Some(i) => (i as i64 + delta as i64).clamp(0, files.len() as i64 - 1) as usize,
    };
    s.cursor = Some(files[i].0.clone());
    s.follow = true;
}
/// v: mark the file under the cursor, then move to the next you haven't viewed.
fn viewed_cursor(s: &mut State) {
    let Some(path) = s.cursor.clone() else {
        step(s, 1);
        return;
    };
    show_changes(s);
    if !mark_viewed(s, &path) {
        return;
    }
    let Some((key, _, files)) = open_files(s) else {
        return;
    };
    let at = files.iter().position(|(p, _)| *p == path).unwrap_or(0);
    if let Some((next, _)) = files
        .iter()
        .skip(at + 1)
        .chain(files.iter().take(at))
        .find(|(p, shape)| !s.seen.is_viewed(&key, p, shape))
    {
        s.cursor = Some(next.clone());
    }
    s.follow = true;
}
/// [ and ]: the review before or after this one in Up next.
fn step_review(s: &mut State, delta: i32) {
    let list = up_next(s);
    if list.is_empty() {
        return;
    }
    let current = match (&s.hosted.open, &s.work) {
        (Some(r), _) => Some(Next::Hosted(hosted::key(&r.reference))),
        (None, Some(work)) => Some(Next::Forge(work.clone())),
        _ => None,
    };
    let at = current.and_then(|c| list.iter().position(|(n, ..)| *n == c));
    let n = list.len() as i64;
    let i = match at {
        None if delta < 0 => n - 1,
        None => 0,
        Some(i) => (i as i64 + delta as i64).rem_euclid(n),
    } as usize;
    go(s, list[i].0.clone());
    s.advanced = false;
}
/// The start of a question about the review in front, or one of its files,
/// and what to attach so Medousa can look for itself. Only names and links:
/// nothing is read for it.
fn question(
    s: &State,
    path: Option<&str>,
) -> Option<(String, Option<medousa_types::TurnResourceReference>)> {
    let about = |what: String| match path {
        Some(p) => format!("About `{p}` in {what}:\n\n"),
        None => format!("About {what}:\n\n"),
    };
    if let Some(r) = &s.hosted.open {
        let what = format!(
            "pull request {}#{}, “{}” ({})",
            r.reference.repository, r.reference.native_id, r.title, r.url
        );
        return Some((about(what), None));
    }
    let work = s.work.clone()?;
    if s.review.is_null() {
        return None;
    }
    let title = string(&s.review, "title");
    let what = format!(
        "the Forge review “{title}” (revision {})",
        s.review["attempt_seq"]
    );
    Some((
        about(what),
        Some(medousa_types::TurnResourceReference::CodeProject {
            work_id: work,
            title,
        }),
    ))
}
/// Opens a review: in the tab already showing it, or in the one in front.
fn go(s: &mut State, next: Next) {
    tabs::settle(s);
    if let Some(i) = tabs::find(s, &next).filter(|i| *i != s.active) {
        tabs::switch(s, i);
        return;
    }
    match next {
        Next::Forge(work) => open_review(s, work),
        Next::Hosted(key) => {
            if let Some(review) = s
                .hosted
                .rows
                .iter()
                .find(|r| hosted::key(&r.reference) == key)
                .cloned()
            {
                hosted::open(s, review);
            }
        }
    }
}
fn enqueue(s: &mut State, kind: Kind) -> u64 {
    s.serial += 1;
    let serial = s.serial;
    s.commands.push(Command { serial, kind });
    serial
}
fn refresh(s: &mut State) {
    if s.mutation_pending.is_some() {
        return;
    }
    s.queue_pending = Some(enqueue(s, Kind::Queue));
    if let Some(work) = s.work.clone() {
        // Pin the revision already being read, even if a new candidate arrives.
        let attempt = s.review["attempt_id"].as_str().map(str::to_owned);
        s.read_pending = Some(enqueue(s, Kind::Review { work, attempt }));
    }
    s.confirmation = None;
    s.redraw = true;
}
fn capture(w: &World, s: &mut State) {
    if let Some(v) = s.body.and_then(|e| w.get::<Label>(e)) {
        s.draft.body = v.text.clone();
    }
    if let Some(v) = s.line.and_then(|e| w.get::<Label>(e)) {
        s.draft.line = v.text.clone();
    } // Words typed beside belong to the review drawn there.
    if s.split {
        let body = s
            .beside_body
            .and_then(|e| w.get::<Label>(e))
            .map(|l| l.text.clone());
        let line = s
            .beside_line
            .and_then(|e| w.get::<Label>(e))
            .map(|l| l.text.clone());
        tabs::beside_draft(s, body, line);
    }
}
fn draft_key(s: &State) -> (String, String) {
    (
        string(&s.review, "evidence_id"),
        s.file.as_ref().map(|f| f.0.clone()).unwrap_or_default(),
    )
}
fn save_draft(s: &mut State) {
    s.drafts.insert(draft_key(s), s.draft.clone());
}
fn load_draft(s: &mut State) {
    s.draft = s.drafts.get(&draft_key(s)).cloned().unwrap_or_default();
}
// Cache and expansion state never outlive their exact sealed revision. Reads are
// serialized so Expand all cannot flood the daemon with unbounded concurrency.
fn clear_files(s: &mut State) {
    s.expanded.clear();
    s.context.clear();
    s.context_cache.clear();
    s.file_cache.clear();
    s.file_errors.clear();
    s.loading_path = None;
    s.diff_positions.clear();
    s.file_pending = None;
}
fn select_file(s: &mut State, path: &str) {
    save_draft(s);
    s.file = Some((
        path.into(),
        s.file_cache.get(path).cloned().unwrap_or(Value::Null),
    ));
    load_draft(s);
}
fn load_next_file(s: &mut State) {
    if s.file_pending.is_some() || s.read_pending.is_some() || s.mutation_pending.is_some() {
        return;
    }
    let Some(revision) = revision(&s.review) else {
        return;
    };
    let path = s.review["changed_files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["path"].as_str())
        .find(|path| {
            s.expanded.contains(*path)
                && !s.file_cache.contains_key(*path)
                && !s.file_errors.contains(*path)
        })
        .map(str::to_owned);
    if let Some(path) = path {
        s.loading_path = Some(path.clone());
        s.file_pending = Some(enqueue(s, Kind::File { revision, path }));
    }
}
fn known_file(s: &State, path: &str) -> bool {
    s.review["changed_files"]
        .as_array()
        .is_some_and(|files| files.iter().any(|f| f["path"].as_str() == Some(path)))
}

pub(crate) fn can_rebind(w: &mut World) -> bool {
    let Some(mut s) = w.resource_mut::<State>().map(std::mem::take) else {
        return true;
    };
    capture(w, &mut s);
    let safe = s.mutation_pending.is_none()
        && !s.uncertain
        && s.confirmation.is_none()
        && s.draft.body.trim().is_empty()
        && s.drafts.values().all(|d| d.body.trim().is_empty());
    w.insert_resource(s);
    safe
}
/// Current review's retained detail + decision form (not its queue sidebar).
pub(crate) fn workspace_item(w: &World) -> Option<(String, Entity)> {
    let s = w.resource::<State>()?;
    let detail = s.detail?;
    Some((s.work.clone()?, w.get::<Parent>(detail)?.entity))
}
/// Reviews owns one retained detail form; refuse switching while a decision is pending.
pub(crate) fn workspace_open(w: &mut World, work_id: &str) -> bool {
    if work_id.is_empty() || w.resource::<State>().is_none() {
        return false;
    }
    if w.resource::<State>()
        .is_some_and(|s| s.work.as_deref() == Some(work_id))
    {
        return true;
    }
    if !can_rebind(w) {
        return false;
    }
    let mut s = std::mem::take(w.resource_mut::<State>().unwrap());
    capture(w, &mut s);
    open_review(&mut s, work_id.to_owned());
    w.insert_resource(s);
    true
}
fn open_review(s: &mut State, work: String) {
    if s.hosted.open.is_some() {
        hosted::close(s);
        s.draft = Draft::default();
    }
    save_draft(s);
    s.changes = false;
    s.about = false;
    s.work = Some(work.clone());
    s.seen.opened(&seen::forge(&work));
    s.cursor = None;
    s.review = Value::Null;
    s.file = None;
    clear_files(s);
    s.confirmation = None;
    s.uncertain = false;
    s.message.clear();
    load_draft(s);
    s.read_pending = Some(enqueue(
        s,
        Kind::Review {
            work,
            attempt: None,
        },
    ));
    s.redraw = true;
}
pub fn mount(w: &mut World, parent: Entity) {
    view::mount(w, parent);
}
pub fn activate(w: &mut World) {
    let Some(mut s) = w.resource_mut::<State>().map(std::mem::take) else {
        return;
    };
    if !s.loaded {
        s.loaded = true;
        refresh(&mut s);
        hosted::setup(&mut s);
        s.seen.start();
    }
    w.insert_resource(s);
}
/// Review keys, while Reviews is in front and no text field has the keys
/// (a focused field takes its own keys first): j/k move between files, o
/// opens one, v marks it viewed, [ and ] change review, 1–4 change tab, and
/// c goes to the reply.
pub fn keyboard(w: &mut World) {
    if crate::terminal::focused(w)
        || menus::is_open(w)
        || w.resource::<State>().is_none()
        || w.resource::<Input>()
            .is_some_and(|i| !i.ime_preedit.is_empty() || !i.ime_commit.is_empty())
        || w.resource::<Focus>()
            .and_then(|f| f.entity)
            .is_some_and(|e| w.has::<TextField>(e) || w.has::<Prompt>(e))
    {
        return;
    }
    let platform = w
        .resource::<Platform>()
        .copied()
        .unwrap_or_else(Platform::host);
    let keys = w
        .resource_mut::<Input>()
        .map(|i| std::mem::take(&mut i.keys))
        .unwrap_or_default();
    let mut kept = Vec::with_capacity(keys.len());
    let mut consumed = false;
    for event in keys {
        let pressed = !event.released && !event.synthetic;
        let found = [
            ('j', Some(Action::Step(1))),
            ('k', Some(Action::Step(-1))),
            ('o', Some(Action::OpenCursor)),
            ('v', Some(Action::ViewedCursor)),
            (']', Some(Action::NextReview(1))),
            ('[', Some(Action::NextReview(-1))),
            ('1', Some(Action::Tab(1))),
            ('2', Some(Action::Tab(2))),
            ('3', Some(Action::Tab(3))),
            ('4', Some(Action::Tab(4))),
            ('a', Some(Action::AskHere)),
            ('c', None),
        ]
        .into_iter()
        .find(|(ch, _)| pressed && Keystroke::character(*ch).matches(&event, platform));
        match found {
            // Holding j or k keeps moving; the rest act once.
            Some((ch, Some(a))) if !event.repeat || matches!(ch, 'j' | 'k') => {
                let id = view::next();
                w.resource_mut::<State>().unwrap().actions.insert(id, a);
                action(w, &HostIntent::Command(id));
                consumed = true;
            }
            Some(('c', None)) if !event.repeat => {
                if let Some(body) = w.resource::<State>().and_then(|s| s.body) {
                    if let Some(f) = w.resource_mut::<Focus>() {
                        f.entity = Some(body);
                    }
                    consumed = true;
                } else {
                    kept.push(event);
                }
            }
            Some(_) => consumed = true,
            None => kept.push(event),
        }
    }
    if let Some(input) = w.resource_mut::<Input>() {
        if consumed {
            input.key = kept
                .iter()
                .find(|e| !e.released)
                .and_then(|e| rndr_core::legacy_key(e, platform));
        }
        input.keys = kept;
    }
}
pub fn sync(w: &mut World) {
    let Some(mut s) = w.resource_mut::<State>().map(std::mem::take) else {
        return;
    };
    capture(w, &mut s);
    if s.seen.poll() {
        s.redraw = true;
    }
    // The cursor's header was drawn last frame; now it has a place to show.
    if let Some(e) = s.reveal.take()
        && w.get::<Rect>(e).is_some()
    {
        rndr_core::reveal_entity(w, e);
    }
    let viewport = w
        .resource::<Viewport>()
        .map_or((true, 850), |v| (v.width >= 1100., v.height as u32));
    if viewport != s.viewport {
        s.viewport = viewport;
        s.redraw = true;
    }
    let query = s
        .search
        .and_then(|e| w.get::<Label>(e))
        .map(|v| v.text.clone())
        .unwrap_or_default();
    if query != s.query {
        s.query = query;
        s.redraw = true;
    }
    if s.redraw && !menus::is_open(w) {
        view::render(w, &mut s);
        s.redraw = false;
    }
    w.insert_resource(s);
}
pub fn action(w: &mut World, host: &HostIntent) -> bool {
    let HostIntent::Command(id) = host else {
        return false;
    };
    let Some(a) = w
        .resource::<State>()
        .and_then(|s| s.actions.get(id))
        .cloned()
    else {
        return false;
    };
    // A click in the pane beside brings that review to the front first, so
    // what it does applies to the review it was drawn for.
    let a = match a {
        Action::Beside(inner) => {
            let mut s = std::mem::take(w.resource_mut::<State>().unwrap());
            capture(w, &mut s);
            let moved = tabs::focus_beside(&mut s);
            if moved {
                view::render(w, &mut s);
                s.redraw = false;
            }
            w.insert_resource(s);
            if !moved {
                return true;
            }
            *inner
        }
        a => a,
    };
    // Menus only choose; picking an entry runs its action as a click would.
    if matches!(
        a,
        Action::FilterMenu | Action::StrategyMenu | Action::HostedFolderMenu | Action::HostedMenu
    ) {
        let s = w.resource::<State>().unwrap();
        let menu = match a {
            Action::FilterMenu => s.filter_button.map(|at| (at, filter_menu(s.filter))),
            Action::HostedFolderMenu => s.hosted.folder_button.map(|at| (at, folder_menu(s))),
            Action::HostedMenu => s.hosted.more_button.map(|at| (at, pull_request_menu(s))),
            _ => s.strategy_button.map(|at| (at, strategy_menu(s.strategy))),
        };
        if let Some((at, menu)) = menu {
            menus::open_below(w, at, menu);
        }
        return true;
    }
    match &a {
        Action::Ask(_) | Action::AskHere => {
            let s = w.resource::<State>().unwrap();
            let path = match &a {
                Action::Ask(path) => path.clone(),
                _ => s.cursor.clone().filter(|_| {
                    if s.hosted.open.is_some() {
                        s.hosted.lens == hosted::Lens::Changes
                    } else {
                        s.changes
                    }
                }),
            };
            if let Some((text, reference)) = question(s, path.as_deref()) {
                crate::ui::ask_about(w, crate::surfaces::SurfaceId::Reviews, &text, reference);
            }
            return true;
        }
        Action::HostedLink(url) => {
            let _ = request_open_url(w, url);
            return true;
        }
        Action::HostedAccounts => {
            crate::settings::show_accounts(w);
            return true;
        }
        _ => {}
    }
    let mut s = std::mem::take(w.resource_mut::<State>().unwrap());
    capture(w, &mut s);
    if s.mutation_pending.is_none() {
        match a {
            Action::Refresh => {
                refresh(&mut s);
                hosted::refresh(&mut s);
            }
            Action::HostedOpen(key) => {
                go(&mut s, Next::Hosted(key));
                s.advanced = false;
            }
            Action::HostedMore => hosted::list(&mut s, true),
            Action::HostedLookup(value) => hosted::lookup(&mut s, &value),
            Action::HostedFolder(folder) => hosted::choose_folder(&mut s, folder),
            Action::HostedLens(lens) => hosted::lens(&mut s, lens),
            Action::HostedFile(path) => hosted::toggle_file(&mut s, path),
            Action::HostedAsk(write) => hosted::ask(&mut s, write),
            Action::HostedSend => hosted::send(&mut s),
            Action::HostedCancel => s.hosted.confirm = None,
            Action::Fold(group) => {
                if !s.toggled.remove(&group) {
                    s.toggled.insert(group);
                }
            }
            Action::Open(work) => {
                go(&mut s, Next::Forge(work));
                s.advanced = false;
            }
            Action::ShowTab(i) => tabs::switch(&mut s, i),
            Action::CloseTab(i) => tabs::close(&mut s, i),
            Action::OpenNew(next) => {
                if tabs::find(&s, &next).is_some() || tabs::add(&mut s) {
                    go(&mut s, next);
                }
            }
            Action::OpenBeside(next) => tabs::open_beside(&mut s, next),
            Action::ShowBeside(i) => tabs::show_beside(&mut s, i),
            Action::Alone => s.beside = None,
            Action::Viewed(path) => {
                mark_viewed(&mut s, &path);
            }
            Action::Step(delta) => step(&mut s, delta),
            Action::OpenCursor => {
                if let Some(path) = s.cursor.clone() {
                    show_changes(&mut s);
                    toggle_diff(&mut s, &path);
                }
            }
            Action::ViewedCursor => viewed_cursor(&mut s),
            Action::NextReview(delta) => step_review(&mut s, delta),
            Action::Tab(n) => match (s.hosted.open.is_some(), n) {
                (true, 1) => hosted::lens(&mut s, hosted::Lens::Summary),
                (true, 2) => hosted::lens(&mut s, hosted::Lens::Changes),
                (true, 3) => hosted::lens(&mut s, hosted::Lens::Discussion),
                (true, 4) => hosted::lens(&mut s, hosted::Lens::Checks),
                (false, 1) => {
                    s.changes = false;
                    save_draft(&mut s);
                    s.file = None;
                    load_draft(&mut s);
                }
                (false, 2) => s.changes = true,
                _ => {}
            },
            Action::Candidate(attempt) => {
                if let Some(work) = s.work.clone() {
                    save_draft(&mut s); s.review = Value::Null; s.file = None; clear_files(&mut s); s.file_pending = None; s.confirmation = None; load_draft(&mut s);
                    s.read_pending = Some(enqueue(&mut s,Kind::Review { work,attempt:Some(attempt) }));
                }
            }
            Action::File(path) if known_file(&s, &path) && s.read_pending.is_none() => {
                s.changes = true;
                s.expanded.insert(path.clone());
                s.file_errors.remove(&path);
                select_file(&mut s, &path);
                load_next_file(&mut s);
            }
            Action::ToggleFile(path) if known_file(&s, &path) && s.read_pending.is_none() => {
                if !s.expanded.remove(&path) {
                    s.expanded.insert(path.clone());
                    s.file_errors.remove(&path);
                    select_file(&mut s, &path);
                    load_next_file(&mut s);
                }
            }
            Action::ExpandAll if s.read_pending.is_none() => {
                s.expanded = s.review["changed_files"].as_array().into_iter().flatten()
                    .filter_map(|f| f["path"].as_str().map(str::to_owned)).collect();
                s.file_errors.clear();
                load_next_file(&mut s);
            }
            Action::Context(path) if known_file(&s, &path) => {
                if !s.context.remove(&path) { s.context.insert(path.clone()); }
                s.diff_positions.remove(&path);
            }
            Action::CollapseAll => s.expanded.clear(),
            Action::Changes => s.changes = true,
            Action::About => s.about = !s.about,
            Action::OpenInCode(path) if known_file(&s, &path) => {
                if let Some(work) = s.work.clone() { s.open_code = Some((work, path)); }
            }
            Action::Restore(path) if ready(&s) && known_file(&s, &path) => {
                if let Some(oid) = s.file_cache.get(&path).and_then(|v| v["reviewed_oid"].as_str()).filter(|o| !o.is_empty()) {
                    s.confirmation = Some(Mutation::Restore { path: path.clone(), oid: oid.to_owned() });
                }
            }
            Action::Symbols(path) => { if !s.symbols.remove(&path) { s.symbols.insert(path); } }
            Action::Filter(filter) => s.filter = filter,
            Action::Summary => { s.changes = false; save_draft(&mut s); s.file = None; load_draft(&mut s); }
            Action::Side => s.draft.old = !s.draft.old,
            Action::Strategy => s.strategy = !s.strategy,
            Action::Cancel => s.confirmation = None,
            Action::Approve if ready(&s) && approvable(&s.review) => s.confirmation = Some(Mutation::Approve { strategy: if s.strategy {"fast_forward_only"} else {"preserve_branch"}.into(), rationale:s.draft.body.trim().into() }),
            Action::Request if ready(&s) && allowed(&s.review,"review") && !s.draft.body.trim().is_empty() => s.confirmation = Some(Mutation::Request(s.draft.body.trim().into())),
            Action::Apply if ready(&s) && allowed(&s.review,"apply") => {
                let id = string(&s.review["decision"],"id");
                if !id.is_empty() { s.confirmation = Some(Mutation::Apply(id)); }
            }
            Action::Comment if ready(&s) && comment_valid(&s) => {
                let path = s.file.as_ref().unwrap().0.clone(); let line = s.draft.line.trim().parse().unwrap();
                s.confirmation = Some(Mutation::Comment {path,side:if s.draft.old {"old"} else {"new"}.into(),line,body:s.draft.body.trim().into(),anchor:comment_anchor(&s)});
            }
            Action::Resolve(id) if ready(&s) => s.confirmation = Some(Mutation::Resolve(id)),
            Action::Confirm if ready(&s) => {
                if let (Some(revision),Some(mutation)) = (revision(&s.review),s.confirmation.take()) {
                    // Recheck local affordances; the daemon revalidates exact evidence before committing.
                    if mutation_allowed(&s,&mutation) {
                        s.mutation_pending = Some(enqueue(&mut s,Kind::Mutate {revision,mutation}));
                    }
                }
            }
            Action::Comment => s.message = "Enter a nonempty comment and a valid line number shown in the selected old/new diff side.".into(),
            Action::Request => s.message = "Enter a change-request rationale first.".into(),
            _ => {}
        }
    }
    view::render(w, &mut s);
    s.redraw = false;
    let open = s.open_code.take();
    w.insert_resource(s);
    if let Some((work, path)) = open {
        crate::code::open_file(w, &work, &path);
    }
    true
}
fn run(w: &mut World, a: Action) {
    let id = view::next();
    w.resource_mut::<State>().unwrap().actions.insert(id, a);
    action(w, &HostIntent::Command(id));
}
fn filter_menu(filter: u8) -> Menu {
    let mut menu = Menu::default().heading("Show");
    for (value, label) in [(0, "All reviews"), (1, "Active"), (2, "Reviewed")] {
        menu = menu
            .item(label, move |w| run(w, Action::Filter(value)))
            .checked(filter == value);
    }
    menu
}
fn strategy_menu(fast_forward: bool) -> Menu {
    let pick = move |want: bool| {
        move |w: &mut World| {
            if want != fast_forward {
                run(w, Action::Strategy)
            }
        }
    };
    Menu::default()
        .heading("When approved")
        .item("Keep reviewed branch", pick(false))
        .checked(!fast_forward)
        .item("Apply to starting branch", pick(true))
        .checked(fast_forward)
}
fn folder_menu(s: &State) -> Menu {
    let mut menu = Menu::default().heading("Pull requests");
    for folder in hosted::Folder::ALL {
        menu = menu
            .item(folder.label(), move |w| {
                run(w, Action::HostedFolder(folder))
            })
            .checked(s.hosted.repository.is_none() && s.hosted.folder == folder);
    }
    menu
}
/// What can be done to the open pull request besides answering it.
fn pull_request_menu(s: &State) -> Menu {
    let Some(review) = &s.hosted.open else {
        return Menu::default();
    };
    let idle = s.hosted.writing.is_none();
    let can = |action: &str| review.actions.iter().any(|a| a == action);
    let mut merge = Menu::default();
    let methods = if review.merge_methods.is_empty() {
        vec!["merge".to_owned()]
    } else {
        review.merge_methods.clone()
    };
    for method in methods {
        let method: &'static str = match method.as_str() {
            "squash" => "squash",
            "rebase" => "rebase",
            _ => "merge",
        };
        merge = merge
            .item(hosted::merge_label(method), move |w| {
                run(w, Action::HostedAsk(hosted::Write::Merge(method)))
            })
            .enabled(idle && review.merge_conflicts != Some(true));
    }
    let mut menu = Menu::default();
    if can("merge") {
        menu = menu.submenu("Merge", merge);
    }
    for state in ["ready", "draft", "close", "reopen"] {
        if can(state) {
            menu = menu
                .item(hosted::state_label(state), move |w| {
                    run(w, Action::HostedAsk(hosted::Write::State(state)))
                })
                .enabled(idle);
        }
    }
    let (url, copied) = (review.url.clone(), review.url.clone());
    menu.separator()
        .item("Open on GitHub", move |w| run(w, Action::HostedLink(url)))
        .item("Copy link", move |w| menus::copy(w, copied))
}
fn review_menu(work: String, title: String) -> Menu {
    Menu::default()
        .item("Open", {
            let work = work.clone();
            move |w| run(w, Action::Open(work))
        })
        .item("Open in new tab", {
            let work = work.clone();
            move |w| run(w, Action::OpenNew(Next::Forge(work)))
        })
        .item("Open beside", move |w| {
            run(w, Action::OpenBeside(Next::Forge(work)))
        })
        .item("Copy title", move |w| menus::copy(w, title))
}
fn file_menu(w: &mut World, path: &str) -> Menu {
    let s = w.resource::<State>().unwrap();
    let on = |make: fn(String) -> Action| {
        let path = path.to_owned();
        move |w: &mut World| run(w, make(path))
    };
    let busy = s.mutation_pending.is_some();
    let copied = path.to_owned();
    let label = if s.expanded.contains(path) {
        "Collapse"
    } else {
        "Expand"
    };
    Menu::default()
        .item(label, on(Action::ToggleFile))
        .enabled(!busy && s.read_pending.is_none())
        .item("Open in Code", on(Action::OpenInCode))
        .enabled(!busy)
        .item("Ask Medousa about this file", {
            let path = path.to_owned();
            move |w| run(w, Action::Ask(Some(path)))
        })
        .item("Copy path", move |w| menus::copy(w, copied))
        .separator()
        .item("Restore before this change…", on(Action::Restore))
        .enabled(ready(s) && s.file_cache.contains_key(path))
}
fn comment_menu(w: &mut World, id: &str, body: &str, open: bool) -> Menu {
    let usable = ready(w.resource::<State>().unwrap());
    let (id, body) = (id.to_owned(), body.to_owned());
    let menu = Menu::default().item("Copy comment", move |w| menus::copy(w, body));
    if !open {
        return menu;
    }
    menu.item("Resolve thread", move |w| run(w, Action::Resolve(id)))
        .enabled(usable)
}
fn ready(s: &State) -> bool {
    !s.uncertain
        && s.read_pending.is_none()
        && s.mutation_pending.is_none()
        && revision(&s.review).is_some()
}
fn mutation_allowed(s: &State, m: &Mutation) -> bool {
    match m {
        Mutation::Approve { .. } => approvable(&s.review),
        Mutation::Request(body) => allowed(&s.review, "review") && !body.is_empty(),
        Mutation::Apply(id) => {
            allowed(&s.review, "apply") && s.review["decision"]["id"].as_str() == Some(id)
        }
        Mutation::Comment { .. } => comment_valid(s),
        // As medousa-home: the daemon checks the reviewed blob before writing.
        Mutation::Restore { path, .. } => known_file(s, path),
        Mutation::Resolve(id) => {
            allowed(&s.review, "review")
                && s.review["comments"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|c| c["id"].as_str() == Some(id) && c["resolved_at"].is_null())
                })
        }
    }
}
fn comment_valid(s: &State) -> bool {
    if !allowed(&s.review, "review") || s.draft.body.trim().is_empty() {
        return false;
    }
    let Some((_, v)) = &s.file else {
        return false;
    };
    let Ok(line) = s.draft.line.trim().parse::<u64>() else {
        return false;
    };
    let key = if s.draft.old { "old_line" } else { "new_line" };
    v["binary"] != true
        && line > 0
        && v["hunks"].as_array().is_some_and(|h| {
            h.iter().any(|h| {
                h["lines"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|l| l[key].as_u64() == Some(line)))
            })
        })
}
fn comment_anchor(s: &State) -> String {
    let key = if s.draft.old { "old_line" } else { "new_line" };
    let line = s.draft.line.trim().parse::<u64>().ok();
    s.file
        .as_ref()
        .and_then(|(_, v)| v["hunks"].as_array())
        .into_iter()
        .flatten()
        .flat_map(|h| h["lines"].as_array().into_iter().flatten())
        .find(|l| l[key].as_u64().is_some() && l[key].as_u64() == line)
        .and_then(|l| l["content"].as_str())
        .unwrap_or_default()
        .to_owned()
}
pub fn take_commands(w: &mut World) -> Vec<Command> {
    w.resource_mut::<State>()
        .map(|s| std::mem::take(&mut s.commands))
        .unwrap_or_default()
}
fn route(op: ops::Operation, work: &str) -> String {
    op.path.replace("{work_id}", &urlencoding::encode(work))
}
pub(crate) async fn queue(client: &MedousaClient) -> Result<Value, medousa_sdk::SdkError> {
    let mut items = Vec::new();
    let mut cursor = None;
    let mut seen = HashSet::new();
    loop {
        let mut query = vec![("limit", "256".to_owned())];
        if let Some(cursor) = cursor.take() {
            query.push(("cursor", cursor));
        }
        let v: Value = client
            .http()
            .get_query(ops::FORGE_ITEMS_GET.path, &query)
            .await?;
        if let Some(a) = v.as_array() {
            items.extend(a.iter().cloned());
            break;
        }
        items.extend(
            v["items"]
                .as_array()
                .ok_or_else(|| medousa_sdk::SdkError::Serde("Missing review queue".into()))?
                .iter()
                .cloned(),
        );
        if v["truncated"] != true {
            break;
        }
        let next = v["next_cursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| medousa_sdk::SdkError::Serde("Incomplete review queue".into()))?;
        if !seen.insert(next.to_owned()) || seen.len() > 64 {
            return Err(medousa_sdk::SdkError::Serde(
                "Review pagination exceeded bounds".into(),
            ));
        }
        cursor = Some(next.to_owned());
    }
    Ok(Value::Array(items))
}
fn mutation_body(r: &Revision, m: &Mutation) -> (ops::Operation, Value) {
    match m {
        Mutation::Approve {
            strategy,
            rationale,
        } => (
            ops::FORGE_ITEMS_BY_WORK_ID_DECISIONS_POST,
            json!({"evidence_id":r.evidence,"evidence_digest":r.digest,"strategy":strategy,"rationale":rationale,"acknowledged_violations":[]}),
        ),
        Mutation::Request(summary) => (
            ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_REQUEST_CHANGES_POST,
            json!({"evidence_id":r.evidence,"evidence_digest":r.digest,"summary":summary}),
        ),
        Mutation::Apply(id) => (
            ops::FORGE_ITEMS_BY_WORK_ID_APPLY_POST,
            json!({"decision_id":id}),
        ),
        Mutation::Comment {
            path,
            side,
            line,
            body,
            anchor,
        } => (
            ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_COMMENTS_POST,
            json!({"evidence_id":r.evidence,"attempt_id":r.attempt,"path":path,"side":side,"start_line":line,"end_line":line,"body":body,"anchor_text":anchor}),
        ),
        Mutation::Resolve(_) => (
            ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_COMMENTS_BY_COMMENT_ID_PATCH,
            json!({"resolve":true}),
        ),
        Mutation::Restore { path, oid } => (
            ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_FILE_POST,
            json!({"path":path,"expected_reviewed_oid":oid,"attempt_id":r.attempt}),
        ),
    }
}
pub async fn execute(client: &MedousaClient, command: Command) -> Update {
    if command.kind.hosted() {
        let result = hosted::execute(client, &command.kind).await;
        return Update { command, result };
    }
    let result: Result<Value, medousa_sdk::SdkError> = async {
        match &command.kind {
            Kind::Queue => queue(client).await,
            Kind::Review { work, attempt } => {
                let query: Vec<_> = attempt.iter().map(|s| ("attempt_id", s.clone())).collect();
                client
                    .http()
                    .get_query(&route(ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_GET, work), &query)
                    .await
            }
            Kind::File { revision: r, path } => {
                client
                    .http()
                    .get_query(
                        &route(ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_FILE_GET, &r.work),
                        &[("attempt_id", r.attempt.clone()), ("path", path.clone())],
                    )
                    .await
            }
            Kind::Mutate {
                revision: r,
                mutation,
            } => {
                // Check fresh affordances and full sealed identity immediately before any write.
                let fresh: Value = client
                    .http()
                    .get_query(
                        &route(ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_GET, &r.work),
                        &[("attempt_id", r.attempt.clone())],
                    )
                    .await?;
                let state = State {
                    review: fresh.clone(),
                    ..Default::default()
                };
                let permitted = match mutation {
                    Mutation::Comment { .. } => allowed(&fresh, "review"),
                    _ => mutation_allowed(&state, mutation),
                };
                if revision(&fresh).as_ref() != Some(r) || !permitted {
                    return Err(medousa_sdk::SdkError::Serde(
                        "Review changed or action is no longer allowed. Refresh before deciding."
                            .into(),
                    ));
                }
                let (op, body) = mutation_body(r, mutation);
                let mut path = route(op, &r.work);
                if let Mutation::Resolve(id) = mutation {
                    path = path.replace("{comment_id}", &urlencoding::encode(id));
                    client.http().patch(&path, &body).await
                } else {
                    client.http().post(&path, &body).await
                }
            }
            // Answered above.
            Kind::HostedSetup | Kind::HostedRead { .. } | Kind::HostedWrite { .. } => Err(
                medousa_sdk::SdkError::Serde("Unrouted review request".into()),
            ),
        }
    }
    .await;
    Update { command, result:result.map_err(|_| "Review request failed or its outcome is unconfirmed. Refresh to reconcile; no mutation was retried.".into()) }
}
pub fn apply(w: &mut World, u: Update) {
    let Some(mut s) = w.resource_mut::<State>().map(std::mem::take) else {
        return;
    };
    capture(w, &mut s);
    let serial = u.command.serial;
    if u.command.kind.hosted() {
        hosted::apply(&mut s, serial, u.command.kind, u.result);
        view::render(w, &mut s);
        s.redraw = false;
        w.insert_resource(s);
        return;
    }
    let expected = match &u.command.kind {
        Kind::Queue => s.queue_pending,
        Kind::Review { .. } => s.read_pending,
        Kind::File { .. } => s.file_pending,
        Kind::Mutate { .. } => s.mutation_pending,
        _ => None,
    };
    if expected != Some(serial) {
        w.insert_resource(s);
        return;
    }
    match &u.command.kind {
        Kind::Queue => s.queue_pending = None,
        Kind::Review { .. } => s.read_pending = None,
        Kind::File { .. } => s.file_pending = None,
        Kind::Mutate { .. } => s.mutation_pending = None,
        _ => {}
    }
    match (u.command.kind, u.result) {
        (Kind::Queue, Ok(v)) => {
            s.items = v.as_array().cloned().unwrap_or_default();
            // What moved while you were reading it is not news later.
            if let Some(work) = s.work.clone()
                && let Some(item) = s.items.iter().find(|i| string(i, "id") == work)
            {
                let at = string(item, "updated_at");
                s.seen.touch(&seen::forge(&work), &at);
            }
        }
        (Kind::Review { work, attempt }, Ok(v)) => {
            if s.work.as_ref() == Some(&work)
                && v["work_id"].as_str() == Some(&work)
                && attempt
                    .as_ref()
                    .is_none_or(|a| v["attempt_id"].as_str() == Some(a))
            {
                save_draft(&mut s);
                let changed = revision(&s.review) != revision(&v);
                s.review = v;
                record_forge(&mut s);
                s.uncertain = false;
                s.confirmation = None;
                if changed {
                    s.file = None;
                    clear_files(&mut s);
                }
                load_draft(&mut s);
                s.message.clear();
            } else {
                s.uncertain = true;
                s.message = "Review identity mismatch. Refresh before deciding.".into();
            }
        }
        (Kind::File { revision: r, path }, Ok(v)) => {
            if revision(&s.review).as_ref() == Some(&r)
                && s.loading_path.as_deref() == Some(&path)
                && file_matches(&v, &r, &path)
            {
                s.file_cache.insert(path.clone(), v.clone());
                if s.file.as_ref().is_some_and(|f| f.0 == path) {
                    s.file = Some((path, v));
                }
            } else {
                s.file_errors.insert(path);
                s.message = "Sealed diff identity mismatch. No file was substituted.".into();
            }
        }
        (Kind::Mutate { mutation, .. }, Ok(v)) => {
            s.confirmation = None;
            s.message = "Action accepted. Refreshing review…".into();
            if let (Mutation::Restore { path, .. }, Some(work)) = (&mutation, s.work.clone()) {
                let path = v["path"].as_str().unwrap_or(path).to_owned();
                s.message = format!("Restored {path} to before this change. Refreshing review…");
                s.open_code = Some((work, path));
            }
            if matches!(mutation, Mutation::Comment { .. } | Mutation::Request(_)) {
                s.draft.body.clear();
                save_draft(&mut s);
            }
            s.uncertain = true;
            refresh(&mut s);
            // Requesting changes or applying settles this review for now.
            if let (Mutation::Request(_) | Mutation::Apply(_), Some(work)) =
                (&mutation, s.work.clone())
            {
                advance(&mut s, Next::Forge(work));
            }
        }
        (kind, Err(error)) => {
            if let Kind::File { path, .. } = &kind {
                s.file_errors.insert(path.clone());
            }
            s.message = error;
            if matches!(kind, Kind::Mutate { .. } | Kind::Review { .. }) {
                s.uncertain = true;
            }
            s.confirmation = None;
        }
        // Applied above.
        (Kind::HostedSetup | Kind::HostedRead { .. } | Kind::HostedWrite { .. }, Ok(_)) => {}
    }
    if s.file_pending.is_none() {
        s.loading_path = None;
    }
    load_next_file(&mut s);
    view::render(w, &mut s);
    s.redraw = false;
    let open = s.open_code.take();
    w.insert_resource(s);
    if let Some((work, path)) = open {
        crate::code::open_file(w, &work, &path);
    }
}
fn file_matches(v: &Value, r: &Revision, path: &str) -> bool {
    v["work_id"].as_str() == Some(&r.work)
        && v["attempt_id"].as_str() == Some(&r.attempt)
        && v["path"].as_str() == Some(path)
        && v["baseline_oid"].as_str() == Some(&r.baseline)
        && v["reviewed_oid"].as_str() == Some(&r.head)
}

#[cfg(test)]
mod workspace_open_tests {
    use super::*;
    #[test]
    fn workspace_open_exact_review_without_navigation_and_preserves_draft() {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        let before = crate::surfaces::active(w);
        assert!(workspace_open(w, "exact-work"));
        assert_eq!(crate::surfaces::active(w), before);
        assert!(w.resource::<State>().unwrap().commands.iter().any(
            |c| matches!(&c.kind, Kind::Review { work, attempt: None } if work == "exact-work")
        ));
        w.resource_mut::<State>().unwrap().draft.body = "unsubmitted decision".into();
        // No mounted body exists until render, so capture leaves the draft intact.
        assert!(!workspace_open(w, "different-work"));
        assert_eq!(
            w.resource::<State>().unwrap().work.as_deref(),
            Some("exact-work")
        );
        assert!(workspace_open(w, "exact-work"));
    }
}
