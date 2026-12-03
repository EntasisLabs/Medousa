//! What a workshop has been doing, as one tree: conversations with their
//! tasks and tools, schedules with their runs, and code projects. The states,
//! order and nesting follow medousa-home's activity lens.
use chrono::{DateTime, Utc};
use medousa_types::{
    RecurringDefinitionEntry, RecurringRunEntry, WorkBoardColumn, WorkCard, WorkCardDetail,
    WorkCardKind, WorkspaceEvent, WorkspaceEventKind, tool_history::ToolHistoryRunEntry,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// In the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum State {
    Running,
    Attention,
    Idle,
    Finished,
}
impl State {
    fn of(status: &str, terminal: bool) -> Self {
        match status.trim().to_lowercase().as_str() {
            "blocked" | "failed" | "error" | "needs_attention" | "needs approval" | "review"
            | "dead_letter" | "budget_blocked" => Self::Attention,
            "done" | "complete" | "completed" | "succeeded" | "passed" | "cancelled"
            | "canceled" | "discarded" | "applied" | "sealed" | "satisfied" => Self::Finished,
            _ if terminal => Self::Finished,
            "running" | "ready" | "active" | "working" | "leased" | "enqueued" | "queued"
            | "accepted" | "in_flight" | "wrapping_up" | "backlog" | "streaming" => Self::Running,
            _ => Self::Idle,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Attention => "Needs you",
            Self::Idle => "Recent",
            Self::Finished => "Finished",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Filter {
    #[default]
    All,
    Running,
    Attention,
    Finished,
}
impl Filter {
    pub const ALL: [(Self, &str); 4] = [
        (Self::All, "All"),
        (Self::Running, "Running"),
        (Self::Attention, "Needs you"),
        (Self::Finished, "Finished"),
    ];
    fn wants(self, node: &Node) -> bool {
        match self {
            Self::All => true,
            Self::Running => node.state == State::Running,
            Self::Attention => node.state == State::Attention,
            Self::Finished => node.state == State::Finished || node.terminal,
        }
    }
}

/// What can be done with many tasks at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tidy {
    Retry,
    Failed,
    Stopped,
    Settled,
}
impl Tidy {
    /// The kind of tidying a task is ready for, if any.
    pub fn of(card: &WorkCard) -> Option<Self> {
        match card.column {
            WorkBoardColumn::Done => Some(Self::Settled),
            WorkBoardColumn::Blocked => match card.status_label.as_str() {
                "needs approval" | "needs input" => None,
                "canceled" | "cancelled" | "denied" | "expired" => Some(Self::Stopped),
                "failed" | "dead_letter" => Some(Self::Failed),
                _ => Some(Self::Retry),
            },
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Open {
    Chat(String),
    Note(String),
    Project { work: String, review: bool },
}

/// Where a row's full output is read from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Job(String),
    Card(String),
    Run { work: String, run: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub id: String,
    pub title: String,
    pub kind: &'static str,
    pub state: State,
    pub terminal: bool,
    pub status: String,
    pub at: Option<DateTime<Utc>>,
    pub summary: String,
    pub open: Option<Open>,
    pub output: Option<Source>,
    /// A task, and what tidying it is ready for.
    pub card: Option<(String, Option<Tidy>)>,
    pub children: Vec<Node>,
}
impl Node {
    fn new(id: String, kind: &'static str, title: &str, status: &str, terminal: bool) -> Self {
        Self {
            id,
            title: short(title, 200),
            kind,
            state: State::of(status, terminal),
            terminal,
            status: label(status),
            at: None,
            summary: String::new(),
            open: None,
            output: None,
            card: None,
            children: vec![],
        }
    }
}

/// One line of `text`, cut to `most` characters.
fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}
fn label(status: &str) -> String {
    let text = status.trim().replace('_', " ");
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
fn tool(name: &str) -> String {
    label(name.trim_start_matches("cognition_"))
}
fn first<'a>(options: &[Option<&'a str>]) -> &'a str {
    let mut filled = options.iter().flatten().filter(|s| !s.trim().is_empty());
    filled.next().copied().unwrap_or_default()
}

#[derive(Default)]
pub(crate) struct Sources {
    pub cards: Vec<WorkCard>,
    pub details: HashMap<String, WorkCardDetail>,
    pub feed: Vec<WorkspaceEvent>,
    pub schedules: Vec<(RecurringDefinitionEntry, Vec<RecurringRunEntry>)>,
    /// Code projects as the workshop lists them, with their command runs.
    pub projects: Vec<(Value, Vec<Value>)>,
    pub tools: Vec<ToolHistoryRunEntry>,
}

/// Conversations in the order they were first seen.
#[derive(Default)]
struct Chats(Vec<Node>);
impl Chats {
    fn of(&mut self, session: &str) -> &mut Node {
        let id = format!("session:{session}");
        let at = self.0.iter().position(|n| n.id == id).unwrap_or_else(|| {
            let mut node = Node::new(id, "Conversation", "Background conversation", "", false);
            node.open = Some(Open::Chat(session.into()));
            self.0.push(node);
            self.0.len() - 1
        });
        &mut self.0[at]
    }
}

fn card_node(card: &WorkCard, detail: Option<&WorkCardDetail>) -> Node {
    let column = match card.column {
        WorkBoardColumn::Backlog => "backlog",
        WorkBoardColumn::InFlight => "in_flight",
        WorkBoardColumn::WrappingUp => "wrapping_up",
        WorkBoardColumn::Done => "done",
        WorkBoardColumn::Blocked => "blocked",
    };
    let job = detail.and_then(|d| d.job_type.as_deref()).unwrap_or("");
    let kind = match detail.map(|d| d.kind) {
        Some(WorkCardKind::TurnWorker) => "Agent",
        Some(WorkCardKind::TurnBudgetRequest) => "Request",
        Some(WorkCardKind::InteractiveTurn) => "Chat turn",
        _ if ["grapheme", "script"]
            .iter()
            .any(|w| job.to_lowercase().contains(w)) =>
        {
            "Script run"
        }
        _ => "Task",
    };
    let title = card.title.trim().trim_start_matches("user_ack:").trim();
    let generic = title.to_lowercase();
    let generic = generic.is_empty()
        || generic.starts_with("workflow:")
        || generic.replace(['_', '-', ' '], "") == "turnworker";
    let title = match (generic, card.column, card.status_label.as_str()) {
        (false, ..) => title,
        (_, _, "dead_letter") => "Stuck, needs a look",
        (_, _, "failed") => "Didn't finish",
        (_, _, "canceled" | "cancelled") => "Stopped",
        (_, WorkBoardColumn::InFlight, _) => "Working on your request",
        (_, WorkBoardColumn::WrappingUp, _) => "Pulling it together",
        (_, WorkBoardColumn::Backlog, _) => "Queued up",
        (_, _, "needs approval" | "needs input") => "Waiting on you",
        _ => "Work item",
    };
    let status = first(&[Some(&card.status_label), Some(column)]);
    let terminal = detail.is_some_and(|d| d.terminal)
        || card.column == WorkBoardColumn::Done
        || State::of(status, false) == State::Finished;
    let mut node = Node::new(format!("card:{}", card.id.0), kind, title, status, terminal);
    if node.state == State::Idle {
        node.state = State::of(column, false);
    }
    node.at = Some(card.updated_at_utc);
    node.output = Some(Source::Card(card.id.0.clone()));
    node.card = Some((card.id.0.clone(), Tidy::of(card)));
    let Some(detail) = detail else {
        return node;
    };
    let about = first(&[
        detail.error.as_deref(),
        detail.live_status_line.as_deref(),
        detail.result_excerpt.as_deref(),
        detail.task_line.as_deref(),
    ]);
    node.summary = short(about, 300);
    node.open = detail.session_id.clone().map(Open::Chat);
    let activity = &detail.live_tool_activity;
    for run in &activity[activity.len().saturating_sub(40)..] {
        let id = format!("tool:{}:{}", card.id.0, run.run_id);
        let live = run.status == "running" && !terminal;
        let mut child = Node::new(id, "Tool run", &tool(&run.name), &run.status, !live);
        if run.status == "running" && terminal {
            child.state = State::Finished;
            child.status = "Unfinished".into();
        }
        child.at = run.finished_at.or(Some(run.started_at));
        let about = first(&[run.output_summary.as_deref(), run.input_summary.as_deref()]);
        child.summary = short(about, 300);
        child.open = node.open.clone();
        node.children.push(child);
    }
    node
}

fn time(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn project_node(project: &Value, runs: &[Value]) -> Option<Node> {
    let work = project["id"].as_str()?;
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
    let (state, phase) = (text(project, "state"), text(project, "human_phase"));
    let terminal =
        matches!(state.as_str(), "accepted" | "discarded" | "failed") || phase == "complete";
    let open = Open::Project {
        work: work.into(),
        review: phase == "review",
    };
    let title = first(&[project["title"].as_str(), Some("Untitled project")]);
    let mut node = Node::new(
        format!("project:{work}"),
        "Code project",
        title,
        &phase,
        terminal,
    );
    // Ready and accepted mean something else for a project than for a job.
    node.state = match state.as_str() {
        _ if matches!(phase.as_str(), "review" | "needs_attention") => State::Attention,
        "failed" => State::Attention,
        _ if terminal => State::Finished,
        "provisioning" | "executing" | "sealing" | "applying_decision" => State::Running,
        _ => State::Idle,
    };
    node.at = time(&project["updated_at"]).or_else(|| time(&project["created_at"]));
    node.summary = short(&text(project, "brief"), 300);
    node.open = Some(open.clone());
    for attempt in project["attempts"].as_array().into_iter().flatten() {
        let (id, state) = (text(attempt, "id"), text(attempt, "state"));
        let mut child = Node::new(
            format!("attempt:{work}:{id}"),
            "Code attempt",
            &format!("Attempt {}", attempt["seq"]),
            &state,
            state != "running",
        );
        if let Some(by) = attempt["executor"]["kind"].as_str() {
            child.summary = format!("Run by {}", by.replace('_', " "));
        }
        child.open = Some(open.clone());
        node.children.push(child);
    }
    for run in runs {
        let id = text(run, "run_id");
        let command = run["task"]["argv"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let mut child = Node::new(
            format!("run:{work}:{id}"),
            "Code run",
            first(&[run["task"]["label"].as_str(), Some(&command)]),
            &text(run, "state"),
            run["terminal"] == true,
        );
        child.at = time(&run["finished_at"]).or_else(|| time(&run["started_at"]));
        child.summary = short(&command, 300);
        child.open = Some(open.clone());
        child.output = Some(Source::Run {
            work: work.into(),
            run: id,
        });
        node.children.push(child);
    }
    Some(node)
}

pub(crate) fn build(from: Sources) -> Vec<Node> {
    let mut roots = vec![];
    let mut chats = Chats::default();
    // Jobs and cards that already have a place.
    let mut placed = HashSet::new();
    for (schedule, runs) in &from.schedules {
        if schedule.last_run_at_utc.is_none() && runs.is_empty() {
            continue;
        }
        let status = first(&[schedule.last_run_status.as_deref(), Some("recent activity")]);
        let mut node = Node::new(
            format!("schedule:{}", schedule.recurring_id),
            "Schedule",
            first(&[
                schedule.display_name.as_deref(),
                schedule.prompt_excerpt.as_deref(),
                Some("Scheduled activity"),
            ]),
            status,
            false,
        );
        node.at = schedule.last_run_at_utc;
        for run in runs {
            placed.insert(run.job_id.clone());
            let when = run.scheduled_at_utc.with_timezone(&chrono::Local);
            let mut child = Node::new(
                format!("job:{}", run.job_id),
                "Scheduled run",
                &format!("Run on {}", when.format("%b %-d at %H:%M")),
                &run.status,
                run.is_terminal,
            );
            child.at = Some(run.updated_at_utc);
            child.summary = short(run.latest_outcome.as_deref().unwrap_or_default(), 300);
            child.output = Some(Source::Job(run.job_id.clone()));
            node.children.push(child);
        }
        roots.push(node);
    }

    let detail = |card: &WorkCard| from.details.get(&card.id.0);
    let job = |card: &WorkCard| detail(card).and_then(|d| d.job_id.clone());
    let cards: Vec<_> = from
        .cards
        .iter()
        .filter(|c| !placed.contains(&job(c).unwrap_or_else(|| c.id.0.clone())))
        .collect();
    let index: HashMap<_, _> = cards
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.0.as_str(), i))
        .collect();
    let above = |i: usize| {
        let parent = detail(cards[i])?.correlation_id.as_deref()?.trim();
        index.get(parent).copied().filter(|p| *p != i)
    };
    // A task sits under the one that asked for it, unless they go in circles.
    let parents: Vec<_> = (0..cards.len())
        .map(|i| {
            let mut seen = HashSet::from([i]);
            let mut at = above(i);
            while let Some(up) = at {
                if !seen.insert(up) {
                    return None;
                }
                at = above(up);
            }
            above(i)
        })
        .collect();
    let mut runs_shown = HashSet::new();
    let mut nodes: Vec<_> = cards.iter().map(|c| card_node(c, detail(c))).collect();
    for card in &cards {
        placed.insert(card.id.0.clone());
        placed.extend(job(card));
        if let Some(d) = detail(card) {
            let session = d.session_id.clone().unwrap_or_default();
            let runs = d.live_tool_activity.iter();
            runs_shown.extend(runs.map(|r| (session.clone(), r.run_id.clone())));
        }
    }
    // Deepest first, so each task takes its own with it.
    let depth = |mut i: usize| {
        let mut n = 0;
        while let Some(up) = parents[i] {
            (i, n) = (up, n + 1);
        }
        n
    };
    let mut order: Vec<_> = (0..cards.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(depth(*i)));
    for i in order {
        let node = std::mem::replace(&mut nodes[i], Node::new(String::new(), "", "", "", false));
        let asked = detail(cards[i]).and_then(|d| d.correlation_id.clone());
        let run = asked.map(|id| format!("job:{id}"));
        if let Some(up) = parents[i] {
            nodes[up].children.push(node);
        } else if let Some(run) = roots
            .iter_mut()
            .flat_map(|r: &mut Node| &mut r.children)
            .find(|n| Some(&n.id) == run.as_ref())
        {
            run.children.push(node);
        } else if let Some(session) = detail(cards[i]).and_then(|d| d.session_id.as_deref()) {
            chats.of(session).children.push(node);
        } else {
            roots.push(node);
        }
    }

    for (project, runs) in &from.projects {
        roots.extend(project_node(project, runs));
    }

    for run in &from.tools {
        if runs_shown.contains(&(run.session_id.clone(), run.run_id.clone())) {
            continue;
        }
        let mut node = Node::new(
            format!("history:{}", run.entry_id),
            "Tool run",
            &tool(&run.tool_name),
            &run.status,
            true,
        );
        // A recorded failure is history, not a request for attention.
        node.state = State::Finished;
        if State::of(&run.status, false) == State::Running {
            (node.state, node.terminal) = (State::Running, false);
        }
        node.at = Some(run.timestamp);
        node.summary = short(
            first(&[run.output_preview.as_deref(), Some(&run.input_summary)]),
            300,
        );
        node.open = Some(Open::Chat(run.session_id.clone()));
        let chat = chats.of(&run.session_id);
        if let Some(name) = run.session_preview.as_deref() {
            let name = name.trim().trim_start_matches('#').trim();
            if !name.is_empty() {
                chat.title = short(name, 120);
            }
        }
        chat.children.push(node);
    }

    // Notes and runs without a task of their own; the latest word on each.
    let mut feed = from.feed;
    feed.sort_by_key(|e| std::cmp::Reverse(e.timestamp_utc));
    let mut heard = HashSet::new();
    for event in &feed {
        use WorkspaceEventKind as K;
        let named = |kind: &str| {
            let found = event.refs.iter().find(|r| r.ref_type == kind);
            found.map(|r| r.ref_id.as_str())
        };
        let (card, path, session) = (named("card"), named("vault_path"), named("session"));
        let job = named("job").or(card);
        if [job, card].iter().flatten().any(|id| placed.contains(*id)) {
            continue;
        }
        let (id, kind, open) = match (job, path, session) {
            (Some(job), ..) => (
                format!("job:{job}"),
                "Run",
                session.map(|s| Open::Chat(s.into())),
            ),
            (_, Some(path), _) => (
                format!("note:{path}"),
                "Note",
                Some(Open::Note(path.into())),
            ),
            (.., Some(session)) => {
                let id = format!("session:{session}");
                if chats.0.iter().any(|n| n.id == id) {
                    continue;
                }
                (id, "Conversation", Some(Open::Chat(session.into())))
            }
            _ => continue,
        };
        if !heard.insert(id.clone()) {
            continue;
        }
        let (status, state) = match event.kind {
            K::JobFailed => ("Failed", State::Attention),
            K::JobEnqueued | K::JobStarted | K::WorkDelegated => ("Started", State::Running),
            K::JobSucceeded | K::WorkCompleted | K::TurnCompleted => ("Finished", State::Finished),
            K::AgentReplied => ("Replied", State::Finished),
            K::VaultNoteCreated => ("Created", State::Finished),
            K::VaultNoteUpdated => ("Updated", State::Finished),
            _ => ("Recent", State::Idle),
        };
        let title = first(&[event.detail_line.as_deref(), Some(&event.summary)]);
        let mut node = Node::new(id, kind, title, status, false);
        node.state = state;
        node.at = Some(event.timestamp_utc);
        node.summary = short(event.context_line.as_deref().unwrap_or_default(), 300);
        node.output = match (card, job) {
            (Some(card), _) => Some(Source::Card(card.into())),
            (_, Some(job)) => Some(Source::Job(job.into())),
            _ => None,
        };
        node.open = open;
        roots.push(node);
    }

    roots.extend(chats.0);
    for node in &mut roots {
        roll_up(node);
    }
    sort(&mut roots);
    roots
}

fn sort(nodes: &mut [Node]) {
    nodes.sort_by(|a, b| {
        (a.state, std::cmp::Reverse(a.at), &a.id).cmp(&(b.state, std::cmp::Reverse(b.at), &b.id))
    });
}

/// A parent shows what its children are up to, and their latest time.
fn roll_up(node: &mut Node) {
    for child in &mut node.children {
        roll_up(child);
    }
    sort(&mut node.children);
    let any = |s: State| node.children.iter().any(|c| c.state == s);
    let waiting = node
        .children
        .iter()
        .any(|c| c.state == State::Attention && !c.terminal);
    let holder = node.kind == "Conversation" && !node.children.is_empty();
    if !node.terminal {
        if node.state == State::Attention || waiting {
            node.state = State::Attention;
        } else if any(State::Running) {
            node.state = State::Running;
        } else if holder {
            node.state = match any(State::Attention) {
                true => State::Attention,
                false if node.children.iter().all(|c| c.state == State::Finished) => {
                    State::Finished
                }
                false => State::Idle,
            };
        }
    }
    if holder {
        node.status = node.state.label().into();
    }
    node.at = node.children.iter().map(|c| c.at).fold(node.at, Ord::max);
}

/// What matches, with the rows above each match.
pub(crate) fn matching(nodes: &[Node], filter: Filter, query: &str) -> Vec<Node> {
    let query = query.trim().to_lowercase();
    fn visit(node: &Node, filter: Filter, query: &str, above: bool) -> Option<Node> {
        let named = above
            || [&node.title, node.kind, &node.status, &node.summary]
                .iter()
                .any(|text| text.to_lowercase().contains(query));
        let children: Vec<_> = node
            .children
            .iter()
            .filter_map(|c| visit(c, filter, query, named))
            .collect();
        let own = named && filter.wants(node);
        (own || !children.is_empty()).then(|| Node {
            children,
            card: node.card.clone().filter(|_| own),
            ..node.clone()
        })
    }
    nodes
        .iter()
        .filter_map(|n| visit(n, filter, &query, false))
        .collect()
}

pub(crate) fn find<'a>(nodes: &'a [Node], id: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| {
        if n.id == id {
            Some(n)
        } else {
            find(&n.children, id)
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    fn card(id: &str, column: &str, status: &str, minute: u32) -> WorkCard {
        let at = format!("2026-12-03T09:{minute:02}:00Z");
        serde_json::from_value(json!({"id":id,"column":column,"title":format!("Task {id}"),"status_label":status,"created_at_utc":at,"updated_at_utc":at})).unwrap()
    }
    fn detail(card: &WorkCard, more: Value) -> WorkCardDetail {
        let mut v = json!({"card":card,"kind":"stasis_job","terminal":false});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }
    /// A busy workshop with something of every kind.
    pub fn busy() -> Sources {
        let cards = vec![
            card("research", "in_flight", "running", 50),
            card("sources", "in_flight", "running", 51),
            card("approve", "blocked", "needs approval", 40),
            card("sync", "blocked", "failed", 30),
            card("import", "blocked", "lost worker", 20),
            card("digest", "done", "completed", 10),
        ];
        let more = [
            json!({"session_id":"plan","kind":"turn_worker","live_tool_activity":[{"run_id":"r1","name":"cognition_web_search","status":"running","started_at":"2026-12-03T09:50:30Z"}]}),
            json!({"session_id":"plan","correlation_id":"research","kind":"turn_worker","task_line":"Read the linked papers"}),
            json!({"session_id":"deploy"}),
            json!({"error":"The server did not answer"}),
            json!({}),
            json!({"session_id":"plan","terminal":true,"result_excerpt":"Five items worth reading"}),
        ];
        let details = cards
            .iter()
            .zip(more)
            .map(|(c, m)| (c.id.0.clone(), detail(c, m)))
            .collect();
        let schedule = json!({"recurring_id":"morning","queue":"q","job_type":"prompt","cron_expr":"0 8 * * *","timezone":"UTC","enabled":true,"next_run_at_utc":"2026-12-04T08:00:00Z","last_run_at_utc":"2026-12-03T08:00:00Z","display_name":"Morning brief","last_run_status":"succeeded"});
        let run = json!({"job_id":"brief","status":"succeeded","is_terminal":true,"attempt_count":1,"latest_outcome":"Sent","output_text":null,"scheduled_at_utc":"2026-12-03T08:00:00Z","updated_at_utc":"2026-12-03T08:01:00Z"});
        let project = json!({"id":"work","title":"Faster search","state":"sealed","human_phase":"review","updated_at":"2026-12-03T09:45:00Z","brief":"Cut search time in half","attempts":[{"id":"a","seq":1,"state":"sealed","executor":{"kind":"coding_agent"}}]});
        let test = json!({"run_id":"t","state":"failed","terminal":true,"task":{"label":"Test","argv":["cargo","test"]},"started_at":"2026-12-03T09:44:00Z"});
        let tool = |run: &str, status: &str| json!({"entry_id":run,"session_id":"plan","slice_id":"s","turn_index":0,"tool_round":0,"run_id":run,"tool_name":"cognition_read_note","status":status,"input_summary":"plans/launch.md","sanitized_input":{},"args_hash":"h","redacted":false,"timestamp":"2026-12-03T09:05:00Z","session_preview":"# Launch plan"});
        let event = json!({"id":"e","timestamp_utc":"2026-12-03T09:15:00Z","kind":"vault_note_updated","actor":"agent","summary":"Launch checklist","refs":[{"ref_type":"vault_path","ref_id":"plans/launch.md"}]});
        let known = json!({"id":"f","timestamp_utc":"2026-12-03T09:16:00Z","kind":"job_failed","actor":"system","summary":"Task sync","refs":[{"ref_type":"card","ref_id":"sync"}]});
        Sources {
            cards,
            details,
            feed: serde_json::from_value(json!([event, known])).unwrap(),
            schedules: vec![(
                serde_json::from_value(schedule).unwrap(),
                vec![serde_json::from_value(run).unwrap()],
            )],
            projects: vec![(project, vec![test])],
            tools: serde_json::from_value(json!([tool("r1", "running"), tool("r2", "failed")]))
                .unwrap(),
        }
    }
    fn titles(nodes: &[Node]) -> Vec<&str> {
        nodes.iter().map(|n| n.title.as_str()).collect()
    }

    #[test]
    fn work_nests_under_its_conversation_and_the_task_that_asked() {
        let tree = build(busy());
        assert_eq!(
            titles(&tree),
            [
                "Launch plan",
                "Faster search",
                "Background conversation",
                "Task sync",
                "Task import",
                "Launch checklist",
                "Morning brief",
            ]
        );
        let chat = &tree[0];
        assert_eq!(
            (chat.state, chat.status.as_str()),
            (State::Running, "Running")
        );
        // The running tool is listed once, under its task, and a failed one
        // from earlier doesn't ask for attention.
        assert_eq!(
            titles(&chat.children),
            ["Task research", "Task digest", "Read note"]
        );
        assert_eq!(chat.children[2].state, State::Finished);
        assert_eq!(
            titles(&chat.children[0].children),
            ["Task sources", "Web search"]
        );
        assert_eq!(tree[1].state, State::Attention);
        assert_eq!(titles(&tree[1].children), ["Test", "Attempt 1"]);
        assert_eq!(tree[6].children[0].kind, "Scheduled run");
    }

    #[test]
    fn tasks_that_ask_for_each_other_are_still_listed() {
        let mut from = busy();
        for (id, up) in [("research", "sources"), ("sources", "research")] {
            from.details.get_mut(id).unwrap().correlation_id = Some(up.into());
        }
        let tree = build(from);
        for id in ["card:research", "card:sources"] {
            assert!(find(&tree, id).is_some(), "{id}");
        }
    }

    #[test]
    fn filters_keep_the_rows_above_a_match() {
        let tree = build(busy());
        let waiting = matching(&tree, Filter::Attention, "");
        assert!(titles(&waiting).contains(&"Task sync"));
        assert!(!titles(&waiting).contains(&"Morning brief"));
        let found = matching(&tree, Filter::All, "papers");
        assert_eq!(titles(&found), ["Launch plan"]);
        assert_eq!(titles(&found[0].children), ["Task research"]);
        // A task shown only for context isn't one to act on.
        assert!(found[0].children[0].card.is_none());
        assert!(found[0].children[0].children[0].card.is_some());
    }
}
