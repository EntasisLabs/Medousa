//! The command center's activity page: the workshop's activity tree, which
//! rows are open, the output beside the active one, and tidying many tasks at
//! once. It is only read while the page is on show. `workshop_status` carries
//! its requests.
use super::{
    activity_tree::{self as tree, Filter, Node, Open, Source, Tidy},
    *,
};
use crate::{routing::Binding, surfaces::SurfaceId};
use futures_util::{StreamExt, stream};
use medousa_sdk::{MedousaClient, SdkError};
use serde_json::Value;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_secs(15);
/// An answer this late isn't coming.
const LOST: Duration = Duration::from_secs(60);
/// Tasks read in full, schedules and projects read with their runs.
const DETAILS: usize = 24;
const PROJECTS: usize = 12;
/// Most tasks tidied at once.
pub(crate) const MOST: usize = 24;

pub(crate) enum Command {
    Load,
    Read(Source),
    Tidy(Tidy, Vec<String>),
}
pub(crate) enum Update {
    Loaded(Vec<Node>, Vec<&'static str>),
    Read(Source, String),
    Tidied(String),
}

#[derive(Default)]
pub(crate) struct Activity {
    nodes: Vec<Node>,
    /// Kinds of activity the last refresh couldn't read.
    pub failed: Vec<&'static str>,
    loaded: Option<Instant>,
    loading: Option<Instant>,
    pub filter: Filter,
    expanded: HashSet<String>,
    /// The output wanted, and the last one read.
    wanted: Option<Source>,
    output: Option<(Source, String)>,
    reading: Option<Instant>,
    reread: bool,
    /// Tasks waiting on a yes, by id and title.
    pub asking: Option<(Tidy, Vec<(String, String)>)>,
    tidying: Option<Instant>,
    /// What the last tidying did.
    pub notice: Option<String>,
    pending: Vec<Command>,
    /// Changes with anything on show.
    pub version: u64,
}

pub(super) fn mount(world: &mut World) {
    world.insert_resource(Activity::default());
}
pub(super) fn get(world: &World) -> &Activity {
    world.resource::<Activity>().expect("activity")
}
fn change<T>(world: &mut World, change: impl FnOnce(&mut Activity) -> T) -> T {
    let state = world.resource_mut::<Activity>().expect("activity");
    state.version += 1;
    change(state)
}

/// Another workshop answers now.
pub(super) fn reset(world: &mut World) {
    change(world, |s| {
        *s = Activity {
            filter: s.filter,
            version: s.version,
            ..Default::default()
        }
    });
}

/// While the page is on show: refresh what is due.
pub(super) fn tick(world: &mut World) {
    let Some(s) = world.resource_mut::<Activity>() else {
        return;
    };
    let waiting = |at: Option<Instant>| at.is_some_and(|at| at.elapsed() < LOST);
    if s.loaded.is_none_or(|at| at.elapsed() >= REFRESH) && !waiting(s.loading) {
        s.loading = Some(Instant::now());
        s.pending.push(Command::Load);
    }
    let Some(wanted) = s.wanted.clone() else {
        return;
    };
    let have = s.output.as_ref().is_some_and(|(of, _)| *of == wanted);
    if (!have || s.reread) && !waiting(s.reading) {
        s.reread = false;
        s.reading = Some(Instant::now());
        s.pending.push(Command::Read(wanted));
    }
}

pub(super) fn refresh(world: &mut World) {
    change(world, |s| s.loaded = None);
}
pub(super) fn filter(world: &mut World, filter: Filter) {
    change(world, |s| (s.filter, s.notice) = (filter, None));
}
/// Open or close a row; `None` switches it.
pub(super) fn expand(world: &mut World, id: &str, open: Option<bool>) {
    change(world, |s| {
        if open.unwrap_or(!s.expanded.contains(id)) {
            s.expanded.insert(id.into());
        } else {
            s.expanded.remove(id);
        }
    });
}
/// Keep the active row's output at hand.
pub(super) fn want(world: &mut World, source: Option<Source>) {
    if let Some(s) = world.resource_mut::<Activity>() {
        s.wanted = source;
    }
}

impl Activity {
    /// Whether the first answer is still on its way.
    pub fn waiting(&self) -> bool {
        self.loaded.is_none()
    }
    pub fn find(&self, id: &str) -> Option<&Node> {
        tree::find(&self.nodes, id)
    }
    pub fn is_expanded(&self, id: &str) -> bool {
        self.expanded.contains(id)
    }
    pub fn output(&self, source: &Source) -> Option<&str> {
        let (of, text) = self.output.as_ref()?;
        (of == source).then_some(text)
    }
    pub fn busy(&self) -> bool {
        self.tidying.is_some_and(|at| at.elapsed() < LOST)
    }
    pub fn matching(&self, query: &str) -> Vec<Node> {
        tree::matching(&self.nodes, self.filter, query)
    }
    /// The listed tasks `tidy` would act on.
    pub fn tasks(&self, query: &str, tidy: Tidy) -> Vec<(String, String)> {
        fn visit(nodes: &[Node], tidy: Tidy, out: &mut Vec<(String, String)>) {
            for n in nodes {
                if let Some((id, Some(ready))) = &n.card
                    && *ready == tidy
                {
                    out.push((id.clone(), n.title.clone()));
                }
                visit(&n.children, tidy, out);
            }
        }
        let offered: &[Tidy] = match self.filter {
            Filter::Attention => &[Tidy::Failed, Tidy::Retry],
            Filter::Finished => &[Tidy::Settled, Tidy::Failed, Tidy::Stopped],
            _ => &[],
        };
        let mut out = vec![];
        if offered.contains(&tidy) {
            visit(&self.matching(query), tidy, &mut out);
            out.truncate(MOST);
        }
        out
    }
}

/// Hold these tasks until the question about them is answered.
pub(super) fn ask(world: &mut World, tidy: Tidy, tasks: Vec<(String, String)>) {
    change(world, |s| s.asking = Some((tidy, tasks)));
}
/// Yes: tidy the tasks that were asked about, and no others.
pub(super) fn confirm(world: &mut World) {
    change(world, |s| {
        if let Some((tidy, tasks)) = s.asking.take()
            && !s.busy()
        {
            let ids = tasks.into_iter().map(|t| t.0).collect();
            s.tidying = Some(Instant::now());
            s.notice = None;
            s.pending.push(Command::Tidy(tidy, ids));
        }
    });
}

/// Whether a surface shows the workshop this activity is from.
pub(super) fn reachable(world: &World, open: &Open) -> bool {
    let surface = match open {
        Open::Chat(_) => return true,
        Open::Note(_) => SurfaceId::Notes,
        Open::Project { review: true, .. } => SurfaceId::Reviews,
        Open::Project { .. } => SurfaceId::Code,
    };
    let owner = |s| crate::workshops::binding(world, s).map(|b: Binding| b.authority);
    owner(surface) == owner(SurfaceId::Settings)
}

pub(super) fn open(world: &mut World, target: Open) {
    match target {
        Open::Chat(session) => {
            crate::surfaces::select(world, SurfaceId::Chat);
            conversations::open(world, Some(session));
        }
        Open::Note(path) => crate::notes::open_path(world, path, None),
        Open::Project { work, review: true } => {
            crate::surfaces::select(world, SurfaceId::Reviews);
            crate::reviews::workspace_open(world, &work);
        }
        Open::Project { work, .. } => {
            crate::surfaces::select(world, SurfaceId::Code);
            crate::code::open_work(world, &work);
        }
    }
}

pub(super) fn take_commands(world: &mut World) -> Vec<Command> {
    world
        .resource_mut::<Activity>()
        .map(|s| std::mem::take(&mut s.pending))
        .unwrap_or_default()
}

pub(super) fn apply(world: &mut World, update: Update, authority: &str) {
    match update {
        Update::Loaded(mut nodes, failed) => {
            let names = conversations::workspace_catalog(world);
            for node in &mut nodes {
                own(node, authority, &names);
            }
            let s = world.resource_mut::<Activity>().expect("activity");
            s.loading = None;
            s.loaded = Some(Instant::now());
            s.reread = true;
            // Keep the last known tree when nothing could be read.
            if failed.len() < SOURCES {
                s.nodes = nodes;
            }
            s.failed = failed;
            s.version += 1;
        }
        Update::Read(source, text) => {
            let s = world.resource_mut::<Activity>().expect("activity");
            s.reading = None;
            let output = Some((source, text));
            if s.output != output {
                s.output = output;
                s.version += 1;
            }
        }
        Update::Tidied(notice) => change(world, |s| {
            s.tidying = None;
            s.notice = Some(notice);
            s.loaded = None;
        }),
    }
}

/// Conversations go by the app's own handles and names.
fn own(node: &mut Node, authority: &str, names: &[(String, String)]) {
    if let Some(Open::Chat(session)) = &mut node.open {
        *session = crate::routing::qualify(authority, session);
        let name = names.iter().find(|n| n.0 == *session).map(|n| n.1.trim());
        if let Some(name) = name.filter(|n| !n.is_empty() && node.kind == "Conversation") {
            node.title = name.into();
        }
    }
    for child in &mut node.children {
        own(child, authority, names);
    }
}

/// How many kinds of activity a refresh reads.
const SOURCES: usize = 5;

async fn load(client: &MedousaClient) -> Update {
    let cards = async {
        let query = medousa_types::WorkspaceCardsQuery {
            include_terminal: Some(true),
            limit: Some(120),
            ..Default::default()
        };
        let cards = client.workspace().list_cards(&query).await?.cards;
        let mut wanted: Vec<_> = cards.iter().collect();
        wanted.sort_by_key(|c| {
            use medousa_types::WorkBoardColumn as C;
            let rank = match c.column {
                C::Backlog | C::InFlight | C::WrappingUp => 0,
                C::Blocked => 1,
                C::Done => 2,
            };
            (rank, std::cmp::Reverse(c.updated_at_utc))
        });
        let ids: Vec<_> = wanted
            .iter()
            .take(DETAILS)
            .map(|c| c.id.0.clone())
            .collect();
        // A task whose details are gone keeps its row.
        let details = stream::iter(ids.into_iter().map(|id| async move {
            let detail = client.workspace().get_card(&id).await.ok();
            (id, detail)
        }))
        .buffered(4)
        .collect::<Vec<_>>()
        .await;
        let details = details.into_iter().filter_map(|(id, d)| Some((id, d?)));
        Ok::<_, SdkError>((cards, details.collect()))
    };
    let feed = async {
        let query = medousa_types::WorkspaceFeedQuery {
            limit: Some(60),
            ..Default::default()
        };
        Ok::<_, SdkError>(client.workspace().feed(&query).await?.events)
    };
    let schedules = async {
        let query = medousa_types::RecurringListQuery {
            enabled_only: Some(false),
        };
        let mut all = client.recurring().list(&query).await?.recurring;
        all.retain(|s| s.last_run_at_utc.is_some());
        all.sort_by_key(|s| std::cmp::Reverse(s.last_run_at_utc));
        all.truncate(DETAILS);
        let runs = stream::iter(all.into_iter().map(|schedule| async move {
            let query = medousa_types::RecurringRunsQuery { limit: Some(20) };
            let runs = client
                .recurring()
                .runs(&schedule.recurring_id, &query)
                .await;
            (schedule, runs.map(|r| r.runs).unwrap_or_default())
        }));
        Ok::<_, SdkError>(runs.buffered(4).collect::<Vec<_>>().await)
    };
    let projects = async {
        let Value::Array(mut all) = crate::reviews::queue(client).await? else {
            return Ok(vec![]);
        };
        let at = |p: &Value| {
            let at = p["updated_at"].as_str().or(p["created_at"].as_str());
            at.unwrap_or_default().to_owned()
        };
        all.sort_by_key(|p| std::cmp::Reverse(at(p)));
        all.truncate(DETAILS);
        let runs = stream::iter(all.into_iter().enumerate().map(|(i, project)| async move {
            let id = project["id"].as_str().unwrap_or_default();
            if i >= PROJECTS || id.is_empty() {
                return (project, vec![]);
            }
            let path = format!("/v1/forge/items/{}/task-runs", urlencoding::encode(id));
            let limit = [("limit", "20".to_owned())];
            let runs: Result<Value, _> = client.http().get_query(&path, &limit).await;
            let runs = runs.ok().and_then(|r| r["runs"].as_array().cloned());
            (project, runs.unwrap_or_default())
        }));
        Ok::<_, SdkError>(runs.buffered(4).collect::<Vec<_>>().await)
    };
    let tools = async {
        let limit = [("limit", "120".to_owned())];
        let found: medousa_types::tool_history::ToolHistoryListResponse = client
            .http()
            .get_query("/v1/tool-history/slices", &limit)
            .await?;
        Ok::<_, SdkError>(found.runs)
    };
    let (cards, feed, schedules, projects, tools) =
        tokio::join!(cards, feed, schedules, projects, tools);
    let mut failed = vec![];
    fn or<T: Default>(
        r: Result<T, SdkError>,
        what: &'static str,
        out: &mut Vec<&'static str>,
    ) -> T {
        r.unwrap_or_else(|_| {
            out.push(what);
            T::default()
        })
    }
    let (cards, details) = or(cards, "Tasks", &mut failed);
    let nodes = tree::build(tree::Sources {
        cards,
        details,
        feed: or(feed, "Recent events", &mut failed),
        schedules: or(schedules, "Schedules", &mut failed),
        projects: or(projects, "Code projects", &mut failed),
        tools: or(tools, "Tools", &mut failed),
    });
    Update::Loaded(nodes, failed)
}

async fn read(client: &MedousaClient, source: &Source) -> Result<String, SdkError> {
    async fn job(client: &MedousaClient, id: &str) -> Result<String, SdkError> {
        let job = client.jobs().result(id).await?;
        Ok(filled([
            job.output_text,
            job.interim_text,
            job.latest_outcome,
        ]))
    }
    fn filled<const N: usize>(options: [Option<String>; N]) -> String {
        let mut some = options.into_iter().flatten();
        some.find(|s| !s.trim().is_empty()).unwrap_or_default()
    }
    Ok(match source {
        Source::Job(id) => job(client, id).await?,
        Source::Card(id) => {
            let d = client.workspace().get_card(id).await?;
            let said = d.worker_transcript.and_then(|t| t.result_text);
            let text = filled([
                d.error,
                Some(d.live_output),
                said,
                d.result_excerpt,
                d.live_status_line,
            ]);
            match d.job_id {
                Some(id) if text.is_empty() => job(client, &id).await?,
                _ => text,
            }
        }
        Source::Run { work, run } => {
            let [work, run] = [work, run].map(|s| urlencoding::encode(s));
            let path = format!("/v1/forge/items/{work}/task-runs/{run}");
            let run: Value = client.http().get(&path).await?;
            let text = ["stdout", "stderr"].map(|s| run[s].as_str().unwrap_or_default());
            // The end of a command's output says how it went.
            let text = text.join("\n");
            let text = text.trim_end();
            let from = text.char_indices().rev().nth(399).map_or(0, |c| c.0);
            let line = text[from..].find('\n').filter(|_| from > 0);
            text[from + line.map_or(0, |i| i + 1)..].into()
        }
    })
}

async fn tidy(client: &MedousaClient, tidy: Tidy, ids: Vec<String>) -> Update {
    let (mut done, mut skipped, mut failed) = (0, 0, 0);
    let purge = medousa_types::ArchiveAskJobRequest { purge_output: true };
    for id in ids {
        let workspace = client.workspace();
        let Ok(task) = workspace.get_card(&id).await else {
            failed += 1;
            continue;
        };
        // It may have started again since it was listed.
        let job = task.kind == medousa_types::WorkCardKind::StasisJob;
        if Tidy::of(&task.card) != Some(tidy) || (tidy == Tidy::Retry && !job) {
            skipped += 1;
            continue;
        }
        let asked = task.job_id.filter(|j| j.starts_with("medousa-daemon-ask-"));
        let agent = task.work_id.is_some() || task.kind == medousa_types::WorkCardKind::TurnWorker;
        let ok = match asked {
            _ if tidy == Tidy::Retry => workspace.retry_card(&id).await.map(|r| r.ok),
            Some(job) => client
                .jobs()
                .archive(&job, &purge)
                .await
                .map(|r| r.archived),
            None if agent => workspace.archive_card(&id, &purge).await.map(|r| r.ok),
            None => workspace.cancel_card(&id).await.map(|r| r.ok),
        };
        if ok.unwrap_or(false) {
            done += 1;
        } else {
            failed += 1;
        }
    }
    let did = match tidy {
        Tidy::Retry => "Retried",
        Tidy::Settled => "Archived",
        _ => "Cleared",
    };
    let mut notice = format!("{did} {}", command_catalog::count(done, "task"));
    for (n, what) in [(skipped, "skipped"), (failed, "failed")] {
        if n > 0 {
            notice += &format!(" · {n} {what}");
        }
    }
    Update::Tidied(notice)
}

pub(super) async fn execute(client: &MedousaClient, command: Command) -> Update {
    match command {
        Command::Load => load(client).await,
        Command::Read(source) => {
            let text = read(client, &source).await;
            let text = text.unwrap_or_else(|_| "The output could not be read.".into());
            Update::Read(source, text.chars().take(2000).collect())
        }
        Command::Tidy(kind, ids) => tidy(client, kind, ids).await,
    }
}

#[cfg(test)]
pub(super) fn set(world: &mut World, from: tree::Sources) {
    apply(world, Update::Loaded(tree::build(from), vec![]), "");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        future::Future,
        pin::Pin,
        sync::{Arc, Mutex},
    };

    type Json<'a> = Pin<Box<dyn Future<Output = Result<Value, SdkError>> + Send + 'a>>;
    /// Answers each path it knows, and remembers what was asked to change.
    #[derive(Clone, Default)]
    struct Fake {
        answers: Arc<Vec<(&'static str, Value)>>,
        posted: Arc<Mutex<Vec<String>>>,
    }
    impl Fake {
        fn answer(&self, path: &str) -> Json<'_> {
            let path = path.split('?').next().unwrap_or_default();
            let known = self.answers.iter().find(|a| a.0 == path);
            let answer = known.map(|a| a.1.clone());
            Box::pin(async move { answer.ok_or(SdkError::Transport("no answer".into())) })
        }
        fn client(answers: Vec<(&'static str, Value)>) -> (Self, MedousaClient) {
            let fake = Fake {
                answers: Arc::new(answers),
                ..Default::default()
            };
            let client = MedousaClient::with_transport(Arc::new(fake.clone()), "");
            (fake, client)
        }
    }
    impl medousa_sdk::transport::Transport for Fake {
        fn get_json<'a>(&'a self, _: &'a str, path: &'a str) -> Json<'a> {
            self.answer(path)
        }
        fn post_json<'a>(&'a self, _: &'a str, path: &'a str, _: Value) -> Json<'a> {
            self.post_empty_json("", path)
        }
        fn post_empty_json<'a>(&'a self, _: &'a str, path: &'a str) -> Json<'a> {
            self.posted.lock().unwrap().push(path.into());
            self.answer(path)
        }
        fn delete_json<'a>(&'a self, _: &'a str, _: &'a str) -> Json<'a> {
            unreachable!()
        }
        fn put_json<'a>(&'a self, _: &'a str, _: &'a str, _: Value) -> Json<'a> {
            unreachable!()
        }
        fn patch_json<'a>(&'a self, _: &'a str, _: &'a str, _: Value) -> Json<'a> {
            unreachable!()
        }
        fn put_text<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            _: String,
            _: Vec<(&'static str, String)>,
        ) -> Json<'a> {
            unreachable!()
        }
        fn stream_sse<'a>(
            &'a self,
            _: &'a str,
            _: String,
        ) -> Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, SdkError>> + Send + 'a>>
        {
            unreachable!()
        }
    }
    fn task(id: &str, column: &str, status: &str) -> Value {
        let at = "2026-12-03T09:00:00Z";
        json!({"card":{"id":id,"column":column,"title":id,"status_label":status,"created_at_utc":at,"updated_at_utc":at},"kind":"stasis_job","terminal":false})
    }

    #[tokio::test]
    async fn one_unreadable_source_leaves_the_rest() {
        let running = task("a", "in_flight", "running");
        let cards = json!({"workspace_revision":1,"cards":[running["card"]]});
        let (_, client) = Fake::client(vec![
            ("/v1/workspace/cards", cards),
            ("/v1/workspace/cards/a", running),
            (
                "/v1/forge/items",
                json!([{"id":"w","title":"Search","state":"ready","human_phase":"draft"}]),
            ),
            ("/v1/tool-history/slices", json!({"count":0,"runs":[]})),
        ]);
        let Update::Loaded(nodes, failed) = load(&client).await else {
            panic!()
        };
        let titles: Vec<_> = nodes.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(titles, ["a", "Search"]);
        assert_eq!(failed, ["Recent events", "Schedules"]);
    }

    #[tokio::test]
    async fn a_task_that_started_again_is_left_alone() {
        let done =
            json!({"workspace_revision":1,"card_id":"x","action":"cancel","ok":true,"message":""});
        let (fake, client) = Fake::client(vec![
            (
                "/v1/workspace/cards/stuck",
                task("stuck", "blocked", "failed"),
            ),
            (
                "/v1/workspace/cards/again",
                task("again", "in_flight", "running"),
            ),
            ("/v1/workspace/cards/stuck/cancel", done),
        ]);
        let ids = ["stuck", "again", "gone"].map(String::from).to_vec();
        let Update::Tidied(notice) = tidy(&client, Tidy::Failed, ids).await else {
            panic!()
        };
        assert_eq!(notice, "Cleared 1 task · 1 skipped · 1 failed");
        let posted = fake.posted.lock().unwrap();
        assert_eq!(*posted, ["/v1/workspace/cards/stuck/cancel"]);
    }

    #[test]
    fn conversations_go_by_the_apps_handles() {
        let mut app = crate::ui::app();
        app.update();
        let nodes = tree::build(tree::tests::busy());
        apply(app.world_mut(), Update::Loaded(nodes, vec![]), "home");
        let chat = get(app.world()).find("session:plan").unwrap();
        let handle = crate::routing::qualify("home", "plan");
        assert_eq!(chat.open, Some(Open::Chat(handle)));
    }
}
