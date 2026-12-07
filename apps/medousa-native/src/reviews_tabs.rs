//! Reviews held open at once. The review on screen lives in [`State`] as
//! before; the others wait here with what was read and written for them, and
//! are read again when they come back to the front.
use super::*;

/// One open review. The tab in front keeps only its name: its reading is
/// in [`State`].
#[derive(Default)]
pub(super) struct Tab {
    pub id: Option<Next>,
    pub title: String,
    forge: Forge,
    hosted: Hosted,
    since: Option<(String, seen::Look)>,
}
/// A Forge review's reading, as [`State`] holds it.
#[derive(Default)]
struct Forge {
    work: Option<String>,
    review: Value,
    file: Option<(String, Value)>,
    expanded: HashSet<String>,
    symbols: HashSet<String>,
    context: HashSet<String>,
    context_cache: HashMap<String, Option<Value>>,
    file_cache: HashMap<String, Value>,
    file_errors: HashSet<String>,
    diff_positions: HashMap<String, (rndr_ui::collections::VariableAnchor, f32)>,
    draft: Draft,
    changes: bool,
    about: bool,
    cursor: Option<String>,
    message: String,
    uncertain: bool,
}
/// A pull request's reading, as [`hosted::Hosted`] holds it.
#[derive(Default)]
struct Hosted {
    open: Option<medousa_types::HostedReview>,
    lens: hosted::Lens,
    files: Option<Vec<medousa_types::HostedReviewFile>>,
    discussion: Option<Vec<medousa_types::HostedReviewDiscussionEntry>>,
    checks: Option<Vec<medousa_types::HostedReviewCheck>>,
    diffs: HashMap<String, Result<Value, String>>,
    failed: HashMap<&'static str, String>,
    expanded: HashSet<String>,
    message: String,
}
macro_rules! swap {
    ($a:expr, $b:expr; $($f:ident),* $(,)?) => {
        $( std::mem::swap(&mut $a.$f, &mut $b.$f); )*
    };
}
/// Moves the reading on screen into `t`, and `t`'s onto the screen.
pub(super) fn exchange(s: &mut State, t: &mut Tab) {
    swap!(s, t.forge;
        work, review, file, expanded, symbols, context, context_cache, file_cache,
        file_errors, diff_positions, draft, changes, about, cursor, message, uncertain);
    swap!(s.hosted, t.hosted;
        open, lens, files, discussion, checks, diffs, failed, expanded, message);
    std::mem::swap(&mut s.seen.since, &mut t.since);
}
/// The review on screen, whichever source.
pub(super) fn current(s: &State) -> Option<Next> {
    match (&s.hosted.open, &s.work) {
        (Some(r), _) => Some(Next::Hosted(hosted::key(&r.reference))),
        (None, Some(work)) => Some(Next::Forge(work.clone())),
        _ => None,
    }
}
fn title(s: &State) -> String {
    if let Some(r) = &s.hosted.open {
        return r.title.clone();
    }
    let Some(work) = &s.work else {
        return String::new();
    };
    let title = string(&s.review, "title");
    if !title.is_empty() {
        return title;
    }
    s.items
        .iter()
        .find(|i| string(i, "id") == *work)
        .map(|i| string(i, "title"))
        .unwrap_or_else(|| "Review".into())
}
/// Keeps the front tab's name in step with what it shows.
pub(super) fn settle(s: &mut State) {
    if s.tabs.is_empty() {
        s.tabs.push(Tab::default());
        s.active = 0;
    }
    let (id, title) = (current(s), title(s));
    let t = &mut s.tabs[s.active];
    t.id = id;
    t.title = title;
}
/// Nothing is sent for a review while it waits; one in flight would be
/// lost. Writes stay where they started.
pub(super) fn can_switch(s: &State) -> bool {
    s.mutation_pending.is_none() && s.hosted.writing.is_none()
}
/// Puts the review on screen away, dropping reads still out for it.
fn put_away(s: &mut State) {
    save_draft(s);
    hosted::stash(s);
    s.read_pending = None;
    s.file_pending = None;
    s.loading_path = None;
    s.confirmation = None;
    s.hosted.confirm = None;
    s.hosted
        .pending
        .retain(|_, r| matches!(r, hosted::Read::List { .. } | hosted::Read::Resolve));
    let mut t = std::mem::take(&mut s.tabs[s.active]);
    exchange(s, &mut t);
    s.tabs[s.active] = t;
}
/// Brings tab `i` to the front and reads it again, keeping what it shows.
fn bring(s: &mut State, i: usize) {
    let mut t = std::mem::take(&mut s.tabs[i]);
    let (id, title) = (t.id.take(), std::mem::take(&mut t.title));
    exchange(s, &mut t);
    s.tabs[i] = Tab {
        id,
        title,
        ..Default::default()
    };
    s.active = i;
    if let Some(work) = s.work.clone() {
        let attempt = s.review["attempt_id"].as_str().map(str::to_owned);
        s.read_pending = Some(enqueue(s, Kind::Review { work, attempt }));
    }
    hosted::resume(s);
    s.advanced = false;
    s.redraw = true;
}
/// Shows tab `i`. The tab beside, brought to the front, trades places
/// with the one that was.
pub(super) fn switch(s: &mut State, i: usize) {
    settle(s);
    if i == s.active || i >= s.tabs.len() || !can_switch(s) {
        return;
    }
    let was = s.active;
    put_away(s);
    bring(s, i);
    if s.beside == Some(i) {
        s.beside = Some(was);
    }
}
/// The pane beside comes to the front. Returns whether it did.
pub(super) fn focus_beside(s: &mut State) -> bool {
    match s.beside {
        Some(b) if s.split => {
            switch(s, b);
            s.active == b
        }
        _ => false,
    }
}
/// `next` beside what is in front: in its own tab, which comes to the front
/// while the other stays in view.
pub(super) fn open_beside(s: &mut State, next: Next) {
    settle(s);
    if current(s).is_none() {
        go(s, next);
        return;
    }
    if current(s).as_ref() == Some(&next) || !can_switch(s) {
        return;
    }
    let was = s.active;
    match find(s, &next) {
        Some(i) => switch(s, i),
        None => {
            if add(s) {
                go(s, next);
            }
        }
    }
    if s.active != was {
        s.beside = Some(was);
    }
    s.redraw = true;
}
/// Tab `i` beside the one in front.
pub(super) fn show_beside(s: &mut State, i: usize) {
    if i < s.tabs.len() && i != s.active {
        s.beside = Some(i);
        s.redraw = true;
    }
}
/// Words typed in the pane beside, kept with its tab.
pub(super) fn beside_draft(s: &mut State, body: Option<String>, line: Option<String>) {
    let Some(t) = s.beside.and_then(|b| s.tabs.get_mut(b)) else {
        return;
    };
    if let Some(body) = body {
        t.forge.draft.body = body;
    }
    if let Some(line) = line {
        t.forge.draft.line = line;
    }
}
/// The tab already showing `id`, if any.
pub(super) fn find(s: &State, id: &Next) -> Option<usize> {
    s.tabs.iter().position(|t| t.id.as_ref() == Some(id))
}
/// A new tab in front, ready for a review to open in it.
pub(super) fn add(s: &mut State) -> bool {
    settle(s);
    if !can_switch(s) {
        return false;
    }
    put_away(s);
    s.tabs.push(Tab::default());
    s.active = s.tabs.len() - 1;
    s.redraw = true;
    true
}
/// Closes tab `i`. Closing the front tab shows its neighbour, or nothing.
pub(super) fn close(s: &mut State, i: usize) {
    settle(s);
    if i >= s.tabs.len() || !can_switch(s) {
        return;
    }
    // The tab beside keeps pointing at the same review, or at none.
    let beside = s
        .beside
        .filter(|b| *b != i)
        .map(|b| if b > i { b - 1 } else { b });
    s.beside = None;
    if i != s.active {
        s.tabs.remove(i);
        if i < s.active {
            s.active -= 1;
        }
        s.beside = beside;
        s.redraw = true;
        return;
    }
    // What the front tab shows is let go: drafts stay keyed by review.
    put_away(s);
    s.tabs.remove(i);
    if s.tabs.is_empty() {
        s.tabs.push(Tab::default());
        s.active = 0;
        s.advanced = false;
        s.redraw = true;
        return;
    }
    // What was beside takes the front; otherwise the neighbour does.
    let next = beside.unwrap_or(i.min(s.tabs.len() - 1));
    bring(s, next);
}
