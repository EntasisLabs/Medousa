//! Pull requests from an installed review provider (GitHub today), read and
//! answered through the workshop. The workshop runs the provider package and
//! holds the account; this window never talks to the host itself. Every write
//! is confirmed first, sent once, and never retried on its own.
use super::*;
use medousa_types::{
    HostedReview, HostedReviewCheck, HostedReviewDiscussionEntry, HostedReviewFile,
    HostedReviewRef, IntegrationConnectionListResponse, ReviewDecision, ReviewInboxFolder,
    ReviewLifecycle, ReviewMergeMethod, ReviewProviderDescriptor, ReviewProviderMutation,
    ReviewProviderOperation, ReviewProviderOutcome, ReviewProviderQuery, ReviewProviderResponse,
    ReviewProviderResult, ReviewProviderWrite,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Lens {
    #[default]
    Summary,
    Changes,
    Discussion,
    Checks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Folder {
    #[default]
    ReviewRequested,
    Authored,
    Participating,
}
impl Folder {
    pub(super) const ALL: [Folder; 3] = [
        Folder::ReviewRequested,
        Folder::Authored,
        Folder::Participating,
    ];
    pub(super) fn label(self) -> &'static str {
        match self {
            Folder::ReviewRequested => "Needs your review",
            Folder::Authored => "Your pull requests",
            Folder::Participating => "Participating",
        }
    }
    fn wire(self) -> ReviewInboxFolder {
        match self {
            Folder::ReviewRequested => ReviewInboxFolder::ReviewRequested,
            Folder::Authored => ReviewInboxFolder::Authored,
            Folder::Participating => ReviewInboxFolder::Participating,
        }
    }
}

/// What a provider read was for.
#[derive(Clone, Debug)]
pub(super) enum Read {
    List { more: bool },
    Resolve,
    Get,
    Files,
    Discussion,
    Checks,
    Diff(String),
}

/// An answer waiting for confirmation.
#[derive(Clone, Debug)]
pub(super) enum Write {
    Comment,
    Approve,
    RequestChanges,
    Merge(&'static str),
    State(&'static str),
}
impl Write {
    pub(super) fn question(&self) -> String {
        match self {
            Write::Comment => "Post this comment?".into(),
            Write::Approve => "Approve this pull request?".into(),
            Write::RequestChanges => "Request changes on this pull request?".into(),
            Write::Merge(method) => format!("{}?", merge_label(method)),
            Write::State(state) => format!("{}?", state_label(state)),
        }
    }
    /// The message goes with comments and reviews, not with state changes.
    fn carries_body(&self) -> bool {
        matches!(
            self,
            Write::Comment | Write::Approve | Write::RequestChanges
        )
    }
}
pub(super) fn merge_label(method: &str) -> &'static str {
    match method {
        "squash" => "Squash and merge",
        "rebase" => "Rebase and merge",
        _ => "Create a merge commit",
    }
}
pub(super) fn state_label(state: &str) -> &'static str {
    match state {
        "close" => "Close pull request",
        "reopen" => "Reopen pull request",
        "ready" => "Mark ready for review",
        _ => "Convert to draft",
    }
}

#[derive(Default)]
pub(super) struct Hosted {
    pub provider: Option<ReviewProviderDescriptor>,
    pub host: String,
    pub connection: Option<String>,
    /// The provider list has been read at least once.
    pub checked: bool,
    pub setup_pending: Option<u64>,
    pub folder: Folder,
    /// Listing one repository instead of an inbox.
    pub repository: Option<String>,
    pub rows: Vec<HostedReview>,
    pub next: Option<String>,
    pub open: Option<HostedReview>,
    pub lens: Lens,
    pub files: Option<Vec<HostedReviewFile>>,
    pub discussion: Option<Vec<HostedReviewDiscussionEntry>>,
    pub checks: Option<Vec<HostedReviewCheck>>,
    pub diffs: HashMap<String, Result<Value, String>>,
    /// Lists that couldn't be read, and why.
    pub failed: HashMap<&'static str, String>,
    pub expanded: HashSet<String>,
    pub pending: HashMap<u64, Read>,
    pub writing: Option<u64>,
    pub confirm: Option<Write>,
    pub drafts: HashMap<String, String>,
    pub message: String,
    pub error: String,
    /// Menu buttons as last drawn.
    pub folder_button: Option<Entity>,
    pub more_button: Option<Entity>,
}
impl Hosted {
    pub(super) fn listing(&self) -> bool {
        self.pending
            .values()
            .any(|r| matches!(r, Read::List { .. } | Read::Resolve))
    }
    pub(super) fn loading(&self, read: fn(&Read) -> bool) -> bool {
        self.pending.values().any(read)
    }
    pub(super) fn open_key(&self) -> Option<String> {
        self.open.as_ref().map(|r| key(&r.reference))
    }
}

/// Whether a pull request matches what's typed in the search.
pub(super) fn matches(r: &HostedReview, query: &str) -> bool {
    query.is_empty()
        || format!(
            "{} {} #{}",
            r.title, r.reference.repository, r.reference.native_id
        )
        .to_lowercase()
        .contains(query)
}
pub(super) fn key(r: &HostedReviewRef) -> String {
    format!(
        "{}|{}|{}|{}",
        r.provider_id, r.host, r.repository, r.native_id
    )
}
pub(super) fn short_repository(r: &HostedReviewRef) -> &str {
    r.repository.rsplit('/').next().unwrap_or(&r.repository)
}

/// Find the provider and the account to use, once.
pub(super) fn setup(s: &mut State) {
    if s.hosted.setup_pending.is_none() {
        s.hosted.setup_pending = Some(enqueue(s, Kind::HostedSetup));
    }
}
fn query(s: &mut State, read: Read, request: ReviewProviderOperation) {
    let Some(provider) = &s.hosted.provider else {
        return;
    };
    let query = ReviewProviderQuery {
        provider_id: provider.id.clone(),
        host: s.hosted.host.clone(),
        connection_id: s.hosted.connection.clone(),
        request,
    };
    let serial = enqueue(s, Kind::HostedRead { query });
    s.hosted.pending.insert(serial, read);
}
pub(super) fn list(s: &mut State, more: bool) {
    // One listing at a time; a new one replaces what an older one would show.
    s.hosted
        .pending
        .retain(|_, r| !matches!(r, Read::List { .. }));
    let cursor = if more { s.hosted.next.clone() } else { None };
    if more && cursor.is_none() {
        return;
    }
    s.hosted.error.clear();
    let request = match s.hosted.repository.clone() {
        Some(repository) => ReviewProviderOperation::List { repository, cursor },
        None => ReviewProviderOperation::Inbox {
            folder: s.hosted.folder.wire(),
            cursor,
        },
    };
    query(s, Read::List { more }, request);
}
pub(super) fn choose_folder(s: &mut State, folder: Folder) {
    s.hosted.folder = folder;
    s.toggled.remove("GitHub");
    s.hosted.repository = None;
    s.hosted.rows.clear();
    s.hosted.next = None;
    list(s, false);
}
/// A pasted pull-request link opens it; `owner/name` lists that repository.
pub(super) fn lookup(s: &mut State, value: &str) {
    match lookup_kind(s, value) {
        Some(Lookup::Url(url)) => query(s, Read::Resolve, ReviewProviderOperation::Resolve { url }),
        Some(Lookup::Repository(repository)) => {
            s.hosted.repository = Some(repository);
            s.hosted.rows.clear();
            s.hosted.next = None;
            list(s, false);
        }
        None => {}
    }
}
pub(super) enum Lookup {
    Url(String),
    Repository(String),
}
pub(super) fn lookup_kind(s: &State, value: &str) -> Option<Lookup> {
    let provider = s.hosted.provider.as_ref()?;
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or_default();
        return (provider.hosts.iter().any(|h| h == host) && rest.contains('/'))
            .then(|| Lookup::Url(value.to_owned()));
    }
    let mut parts = value.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let valid = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (parts.next().is_none() && valid(owner) && valid(name))
        .then(|| Lookup::Repository(value.to_owned()))
}

/// Keep the open pull request's unsent words before something else opens.
pub(super) fn stash(s: &mut State) {
    if let Some(key) = s.hosted.open_key() {
        s.hosted.drafts.insert(key, s.draft.body.clone());
    }
}
pub(super) fn close(s: &mut State) {
    stash(s);
    s.hosted.open = None;
    s.hosted.confirm = None;
    s.hosted
        .pending
        .retain(|_, r| matches!(r, Read::List { .. } | Read::Resolve));
}
pub(super) fn open(s: &mut State, review: HostedReview) {
    stash(s);
    // A Forge review that was open gives way, keeping its own draft.
    if s.work.is_some() {
        save_draft(s);
        s.work = None;
        s.review = Value::Null;
        s.file = None;
        clear_files(s);
        s.confirmation = None;
        s.read_pending = None;
    }
    let key = key(&review.reference);
    s.seen.opened(&key);
    s.cursor = None;
    let h = &mut s.hosted;
    h.pending
        .retain(|_, r| matches!(r, Read::List { .. } | Read::Resolve));
    h.open = Some(review);
    h.lens = Lens::Summary;
    h.files = None;
    h.discussion = None;
    h.checks = None;
    h.diffs.clear();
    h.expanded.clear();
    h.confirm = None;
    h.message.clear();
    s.draft = Draft {
        body: s.hosted.drafts.get(&key).cloned().unwrap_or_default(),
        ..Default::default()
    };
    read_open(s);
}
/// A tab comes back to the front: read the pull request again, keeping what
/// it shows until a newer head replaces it.
pub(super) fn resume(s: &mut State) {
    if let Some(review) = s.hosted.open.clone() {
        query(
            s,
            Read::Get,
            ReviewProviderOperation::Get {
                review: review.reference,
            },
        );
    }
}
/// The pull request itself, then what Summary shows from its changes and checks.
fn read_open(s: &mut State) {
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let r = review.reference.clone();
    // Files and checks follow once the pull request is read: a listing does
    // not carry the head revision they are asked at.
    query(s, Read::Get, ReviewProviderOperation::Get { review: r });
    s.hosted.files = None;
    s.hosted.checks = None;
    s.hosted.failed.clear();
    if s.hosted.lens == Lens::Discussion || s.hosted.discussion.is_some() {
        s.hosted.discussion = None;
        read_discussion(s, None);
    }
}
/// Every file of the open pull request has been read at its head: that is
/// what you have now seen.
fn record(s: &mut State) {
    let (Some(review), Some(files)) = (s.hosted.open.as_ref(), s.hosted.files.as_ref()) else {
        return;
    };
    let shapes = shapes(files);
    let (k, revision, at) = (
        key(&review.reference),
        review.head_revision.clone(),
        review.updated_at.clone(),
    );
    s.seen.record(&k, &revision, &at, shapes);
}
pub(super) fn shapes(files: &[HostedReviewFile]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|f| {
            (
                f.path.clone(),
                super::seen::shape(&f.status, f.additions, f.deletions),
            )
        })
        .collect()
}
fn read_files(s: &mut State, cursor: Option<String>) {
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let request = ReviewProviderOperation::Files {
        review: review.reference,
        revision: review.head_revision,
        cursor,
    };
    query(s, Read::Files, request);
}
fn read_checks(s: &mut State, cursor: Option<String>) {
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let request = ReviewProviderOperation::Checks {
        review: review.reference,
        revision: review.head_revision,
        cursor,
    };
    query(s, Read::Checks, request);
}
fn read_discussion(s: &mut State, cursor: Option<String>) {
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let request = ReviewProviderOperation::Discussion {
        review: review.reference,
        cursor,
    };
    query(s, Read::Discussion, request);
}
pub(super) fn lens(s: &mut State, lens: Lens) {
    s.hosted.lens = lens;
    if lens == Lens::Discussion && s.hosted.failed.remove("discussion").is_some() {
        s.hosted.discussion = None;
    }
    if lens == Lens::Discussion
        && s.hosted.discussion.is_none()
        && !s.hosted.loading(|r| matches!(r, Read::Discussion))
    {
        read_discussion(s, None);
    }
}
pub(super) fn toggle_file(s: &mut State, path: String) {
    if s.hosted.expanded.remove(&path) {
        return;
    }
    s.hosted.expanded.insert(path.clone());
    let loaded = matches!(s.hosted.diffs.get(&path), Some(Ok(_)));
    let loading = s.hosted.loading(|r| matches!(r, Read::Diff(_)))
        && s.hosted
            .pending
            .values()
            .any(|r| matches!(r, Read::Diff(p) if *p == path));
    if loaded || loading {
        return;
    }
    s.hosted.diffs.remove(&path);
    let Some(review) = s.hosted.open.clone() else {
        return;
    };
    let request = ReviewProviderOperation::Diff {
        review: review.reference,
        revision: review.head_revision,
        path: path.clone(),
    };
    query(s, Read::Diff(path), request);
}
pub(super) fn refresh(s: &mut State) {
    // Signing in or installing the package since the last look is found again.
    if s.hosted.provider.is_none() || s.hosted.connection.is_none() {
        s.hosted.setup_pending = None;
        setup(s);
        return;
    }
    list(s, false);
    if s.hosted.open.is_some() && s.hosted.writing.is_none() {
        s.hosted.confirm = None;
        s.hosted.diffs.retain(|_, d| d.is_ok());
        read_open(s);
    }
}
/// Ask before a write. Comments and change requests need words.
pub(super) fn ask(s: &mut State, write: Write) {
    if s.hosted.writing.is_some() {
        return;
    }
    let needs_words = matches!(write, Write::Comment | Write::RequestChanges);
    if needs_words && s.draft.body.trim().is_empty() {
        s.hosted.message = match write {
            Write::Comment => "Write the comment first.".into(),
            _ => "Say what should change first.".into(),
        };
        return;
    }
    s.hosted.message.clear();
    s.hosted.confirm = Some(write);
}
pub(super) fn send(s: &mut State) {
    let (Some(write), Some(review), Some(provider)) = (
        s.hosted.confirm.take(),
        s.hosted.open.clone(),
        s.hosted.provider.clone(),
    ) else {
        return;
    };
    if s.hosted.writing.is_some() {
        return;
    }
    let body = s.draft.body.trim().to_owned();
    let r = review.reference.clone();
    let revision = review.head_revision.clone();
    let submit = |decision| ReviewProviderWrite::SubmitReview {
        review: r.clone(),
        revision: revision.clone(),
        decision,
        body: body.clone(),
        comments: vec![],
    };
    let request = match &write {
        Write::Comment => ReviewProviderWrite::Comment {
            review: r.clone(),
            body: body.clone(),
            reply_to: None,
        },
        Write::Approve => submit(ReviewDecision::Approve),
        Write::RequestChanges => submit(ReviewDecision::RequestChanges),
        Write::Merge(method) => ReviewProviderWrite::Merge {
            review: r.clone(),
            revision: revision.clone(),
            method: match *method {
                "squash" => ReviewMergeMethod::Squash,
                "rebase" => ReviewMergeMethod::Rebase,
                _ => ReviewMergeMethod::Merge,
            },
        },
        Write::State(state) => ReviewProviderWrite::SetState {
            review: r.clone(),
            state: match *state {
                "close" => ReviewLifecycle::Close,
                "reopen" => ReviewLifecycle::Reopen,
                "ready" => ReviewLifecycle::Ready,
                _ => ReviewLifecycle::Draft,
            },
        },
    };
    let mutation = ReviewProviderMutation {
        provider_id: provider.id,
        host: s.hosted.host.clone(),
        connection_id: s.hosted.connection.clone(),
        request,
    };
    s.hosted.message.clear();
    s.hosted.writing = Some(enqueue(s, Kind::HostedWrite { write, mutation }));
}

fn outcome(response: ReviewProviderResponse) -> Result<Value, String> {
    if response.protocol_version != medousa_types::REVIEW_PROVIDER_PROTOCOL_VERSION {
        return Err("This workshop uses an unsupported review-provider protocol.".into());
    }
    match response.outcome {
        ReviewProviderOutcome::Success { result } => {
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        ReviewProviderOutcome::Error { error } => Err(error.message),
    }
}
pub(super) async fn execute(client: &MedousaClient, kind: &Kind) -> Result<Value, String> {
    match kind {
        Kind::HostedSetup => {
            let providers = client
                .reviews()
                .providers()
                .await
                .map_err(|e| e.to_string())?;
            // GitHub first; any other installed provider that can list works too.
            let provider = providers
                .providers
                .iter()
                .find(|p| p.id == "github")
                .or_else(|| {
                    providers
                        .providers
                        .iter()
                        .find(|p| p.operations.iter().any(|o| o == "inbox"))
                })
                .cloned();
            let Some(provider) = provider else {
                return Ok(json!({"provider": null, "connection": null}));
            };
            let host = provider.hosts.first().cloned().unwrap_or_default();
            let connections: IntegrationConnectionListResponse = client
                .http()
                .get("/v1/integrations")
                .await
                .map_err(|e| e.to_string())?;
            // The account signed in for this host; the latest if there are several.
            let connection = connections
                .connections
                .into_iter()
                .filter(|c| {
                    c.kind == provider.id
                        && (c.secrets.oauth_bundle || c.secrets.api_key)
                        && c.base_url.as_deref().is_none_or(|base| {
                            base.trim_start_matches("https://").starts_with(&host)
                        })
                })
                .max_by_key(|c| c.updated_at)
                .map(|c| c.connection_id.to_string());
            Ok(json!({"provider": provider, "connection": connection}))
        }
        Kind::HostedRead { query } => outcome(
            client
                .reviews()
                .query(query)
                .await
                .map_err(|e| e.to_string())?,
        ),
        Kind::HostedWrite { mutation, .. } => outcome(
            client
                .reviews()
                .mutate(mutation)
                .await
                // A failed transport may still have written.
                .map_err(|_| {
                    "Couldn't confirm this reached GitHub. Refresh and check before trying again."
                        .to_owned()
                })?,
        ),
        _ => Err("Not a hosted review request".into()),
    }
}

fn remember(h: &mut Hosted, review: &HostedReview) {
    let k = key(&review.reference);
    h.rows.retain(|r| key(&r.reference) != k);
    h.rows.push(HostedReview {
        body: String::new(),
        ..review.clone()
    });
    h.rows.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    h.rows.truncate(500);
}
/// The provider's unified patch as the diff view's hunks, keeping the
/// original old and new line numbers.
pub(super) fn hunks(patch: &str) -> Value {
    let mut hunks: Vec<Value> = vec![];
    let (mut old, mut new) = (0u64, 0u64);
    for line in patch.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            let Some((ranges, _)) = header.split_once(" @@") else {
                continue;
            };
            let Some((a, b)) = ranges.split_once(" +") else {
                continue;
            };
            let range = |r: &str| {
                let (start, count) = r.split_once(',').unwrap_or((r, "1"));
                (start.parse().unwrap_or(0u64), count.parse().unwrap_or(1u64))
            };
            let ((os, oc), (ns, nc)) = (range(a), range(b));
            (old, new) = (os, ns);
            hunks.push(json!({"old_start": os, "old_count": oc, "new_start": ns, "new_count": nc, "lines": []}));
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        let (kind, content) = match line.chars().next() {
            Some('+') => ("addition", &line[1..]),
            Some('-') => ("deletion", &line[1..]),
            Some(' ') => ("context", &line[1..]),
            _ => continue,
        };
        let old_line = (kind != "addition").then(|| {
            old += 1;
            old - 1
        });
        let new_line = (kind != "deletion").then(|| {
            new += 1;
            new - 1
        });
        hunk["lines"].as_array_mut().unwrap().push(
            json!({"kind": kind, "content": content, "old_line": old_line, "new_line": new_line}),
        );
    }
    json!({"hunks": hunks})
}

pub(super) fn apply(s: &mut State, serial: u64, kind: Kind, result: Result<Value, String>) {
    match kind {
        Kind::HostedSetup => {
            if s.hosted.setup_pending != Some(serial) {
                return;
            }
            s.hosted.setup_pending = None;
            s.hosted.checked = true;
            match result {
                Ok(v) => {
                    let provider: Option<ReviewProviderDescriptor> =
                        serde_json::from_value(v["provider"].clone()).ok();
                    s.hosted.host = provider
                        .as_ref()
                        .and_then(|p| p.hosts.first().cloned())
                        .unwrap_or_default();
                    s.hosted.connection = v["connection"].as_str().map(str::to_owned);
                    let found = provider.is_some();
                    s.hosted.provider = provider;
                    s.hosted.error.clear();
                    if found {
                        list(s, false);
                    }
                }
                Err(e) => s.hosted.error = e,
            }
        }
        Kind::HostedRead { query } => {
            let Some(read) = s.hosted.pending.remove(&serial) else {
                return;
            };
            let result = result.and_then(|v| {
                serde_json::from_value::<ReviewProviderResult>(v).map_err(|e| e.to_string())
            });
            let current = s.hosted.open_key();
            let ours = query.request.review_ref().map(key) == current;
            match (read, result) {
                (
                    Read::List { more },
                    Ok(ReviewProviderResult::Reviews {
                        reviews,
                        next_cursor,
                    }),
                ) => listed(&mut s.hosted, more, reviews, next_cursor),
                // A repository link lists its pull requests.
                (
                    Read::Resolve,
                    Ok(ReviewProviderResult::Reviews {
                        reviews,
                        next_cursor,
                    }),
                ) => listed(&mut s.hosted, false, reviews, next_cursor),
                (Read::Resolve, Ok(ReviewProviderResult::Review { review })) => {
                    remember(&mut s.hosted, &review);
                    open(s, *review);
                }
                (Read::Get, Ok(ReviewProviderResult::Review { review })) if ours => {
                    remember(&mut s.hosted, &review);
                    let moved = s
                        .hosted
                        .open
                        .as_ref()
                        .is_some_and(|r| r.head_revision != review.head_revision);
                    if let Some(key) = s.hosted.open_key() {
                        s.seen.touch(&key, &review.updated_at);
                    }
                    s.hosted.open = Some(*review);
                    // A new head makes what was read for the old one stale.
                    if moved || s.hosted.files.is_none() {
                        s.hosted.files = None;
                        s.hosted.diffs.clear();
                        s.hosted
                            .pending
                            .retain(|_, r| !matches!(r, Read::Files | Read::Diff(_)));
                        read_files(s, None);
                    }
                    if moved || s.hosted.checks.is_none() {
                        s.hosted.checks = None;
                        s.hosted.pending.retain(|_, r| !matches!(r, Read::Checks));
                        read_checks(s, None);
                    }
                    for path in s.hosted.expanded.clone() {
                        if !s.hosted.diffs.contains_key(&path) {
                            s.hosted.expanded.remove(&path);
                            toggle_file(s, path);
                        }
                    }
                }
                (Read::Files, Ok(ReviewProviderResult::Files { files, next_cursor })) if ours => {
                    let all = s.hosted.files.get_or_insert_with(Vec::new);
                    all.extend(files);
                    if let Some(cursor) = next_cursor.filter(|_| all.len() < 3000) {
                        read_files(s, Some(cursor));
                    } else {
                        record(s);
                    }
                }
                (
                    Read::Checks,
                    Ok(ReviewProviderResult::Checks {
                        checks,
                        next_cursor,
                    }),
                ) if ours => {
                    let all = s.hosted.checks.get_or_insert_with(Vec::new);
                    all.extend(checks);
                    if let Some(cursor) = next_cursor.filter(|_| all.len() < 300) {
                        read_checks(s, Some(cursor));
                    }
                }
                (
                    Read::Discussion,
                    Ok(ReviewProviderResult::Discussion {
                        entries,
                        next_cursor,
                    }),
                ) if ours => {
                    let all = s.hosted.discussion.get_or_insert_with(Vec::new);
                    all.extend(entries);
                    all.sort_by(|a, b| a.created_at.cmp(&b.created_at));
                    if let Some(cursor) = next_cursor.filter(|_| all.len() < 500) {
                        read_discussion(s, Some(cursor));
                    }
                }
                (Read::Diff(path), Ok(ReviewProviderResult::Diff { patch, message, .. }))
                    if ours =>
                {
                    let diff = match patch {
                        Some(patch) => Ok(hunks(&patch)),
                        None => {
                            Err(message.unwrap_or_else(|| "No text diff for this file.".into()))
                        }
                    };
                    s.hosted.diffs.insert(path, diff);
                }
                (Read::Diff(path), Err(e)) if ours => {
                    s.hosted.diffs.insert(path, Err(e));
                }
                (Read::List { .. } | Read::Resolve, Err(e)) => s.hosted.error = e,
                // A failed list says so in its own place instead of loading forever.
                (Read::Files, Err(e)) if ours => {
                    s.hosted.failed.insert("files", e);
                }
                (Read::Checks, Err(e)) if ours => {
                    s.hosted.failed.insert("checks", e);
                }
                (Read::Discussion, Err(e)) if ours => {
                    s.hosted.failed.insert("discussion", e);
                }
                (_, Err(e)) if ours => s.hosted.message = e,
                _ => {}
            }
        }
        Kind::HostedWrite { write, .. } => {
            if s.hosted.writing != Some(serial) {
                return;
            }
            s.hosted.writing = None;
            match result {
                Ok(v) => {
                    s.hosted.message = v["message"]
                        .as_str()
                        .filter(|m| !m.is_empty())
                        .unwrap_or("Done.")
                        .to_owned();
                    if write.carries_body() {
                        s.draft.body.clear();
                        stash(s);
                    }
                    refresh(s);
                    // A decision settles this pull request; a comment doesn't.
                    let settles = matches!(
                        write,
                        Write::Approve
                            | Write::RequestChanges
                            | Write::Merge(_)
                            | Write::State("close")
                    );
                    if let (true, Some(key)) = (settles, s.hosted.open_key()) {
                        advance(s, Next::Hosted(key));
                    }
                }
                Err(e) => s.hosted.message = e,
            }
        }
        _ => {}
    }
}
fn listed(h: &mut Hosted, more: bool, reviews: Vec<HostedReview>, next: Option<String>) {
    if !more {
        h.rows.clear();
    }
    for review in &reviews {
        remember(h, review);
    }
    h.next = next.filter(|_| h.rows.len() < 500);
}
