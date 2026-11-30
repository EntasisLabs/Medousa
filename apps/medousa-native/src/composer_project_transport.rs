//! Narrow projections of Forge responses not yet typed by the SDK. All paths
//! and identities are workshop-authored; the client never opens them locally.
use medousa_sdk::{MedousaClient, generated::ops};
use medousa_types::SessionCodeBindingResponse;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Repository {
    pub repo_id: String,
    pub path: String,
    pub display_name: String,
    pub current_branch: Option<String>,
    pub suggested_base_ref: Option<String>,
    pub has_commits: bool,
    pub state_explanation: String,
    pub existing_projects: Vec<Undertaking>,
}

impl Repository {
    pub fn base_ref(&self) -> &str {
        self.suggested_base_ref
            .as_deref()
            .or(self.current_branch.as_deref())
            .unwrap_or(if self.has_commits { "" } else { "main" })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Undertaking {
    pub id: String,
    pub title: String,
    pub human_phase: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct CatalogEntry {
    #[serde(flatten)]
    pub repository: Repository,
    pub archived: bool,
    pub available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkspaceMode {
    Isolated,
    AttachedCheckout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Creation {
    pub title: String,
    pub brief: String,
    pub repo_path: String,
    pub base_ref: String,
    pub workspace_mode: WorkspaceMode,
    pub request_key: String,
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
    Binding,
    Catalog,
    Inspect(String),
    Bind {
        repository: Repository,
        work_id: String,
    },
    Create {
        repository: Repository,
        input: Creation,
        acknowledge_existing: bool,
    },
    Clear,
}

impl Action {
    pub fn writes(&self) -> bool {
        matches!(self, Self::Bind { .. } | Self::Create { .. } | Self::Clear)
    }
}

#[derive(Clone)]
pub(crate) struct Binding {
    pub saved: SessionCodeBindingResponse,
    pub title: Option<String>,
    pub notice: Option<String>,
}

#[derive(Clone)]
pub(crate) enum Reading {
    Binding(Binding),
    Catalog(Binding, Vec<CatalogEntry>),
    Repository(Repository),
}

#[derive(Deserialize)]
struct Runtime {
    parent_runtime_id: String,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    title: String,
    state: String,
    workspace_mode: WorkspaceMode,
    workspace_present: bool,
    allowed_actions: AllowedActions,
}

#[derive(Deserialize)]
struct AllowedActions {
    provision: Allowance,
}

#[derive(Deserialize)]
struct Allowance {
    allowed: bool,
    reason: Option<String>,
}

async fn get<T: DeserializeOwned>(client: &MedousaClient, path: &str) -> Result<T, String> {
    let value = client
        .transport()
        .get_json(client.base_url(), path)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

async fn post<T: DeserializeOwned>(
    client: &MedousaClient,
    path: &str,
    body: Value,
) -> Result<T, String> {
    let value = client
        .transport()
        .post_json(client.base_url(), path, body)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

async fn runtime(client: &MedousaClient) -> Result<String, String> {
    let identity: Runtime = get(client, ops::EXECUTION_TARGETS_GET.path).await?;
    if identity.parent_runtime_id.trim().is_empty() {
        return Err("The owning workshop did not report a Forge runtime identity.".into());
    }
    Ok(identity.parent_runtime_id)
}

fn work_path(op: ops::Operation, id: &str) -> String {
    op.path.replace("{work_id}", &urlencoding::encode(id))
}

async fn item(client: &MedousaClient, work_id: &str) -> Result<Item, String> {
    let path = work_path(ops::FORGE_ITEMS_BY_WORK_ID_GET, work_id);
    get(client, &path).await
}

async fn inspect(client: &MedousaClient, path: &str) -> Result<Repository, String> {
    post(
        client,
        ops::FORGE_REPOSITORIES_INSPECT_POST.path,
        json!({"path": path}),
    )
    .await
}

async fn read_binding(client: &MedousaClient, session: &str) -> Result<Binding, String> {
    let saved = client
        .sessions()
        .code_binding(session)
        .await
        .map_err(|e| e.to_string())?;
    let mut binding = Binding {
        saved,
        title: None,
        notice: None,
    };
    if let Some(id) = binding.saved.work_id.as_deref() {
        // Never resolve a remote binding by looking up a coincidentally equal
        // work ID on the chat's own daemon.
        if let Some(owner) = binding.saved.execution_runtime_id.as_deref() {
            match runtime(client).await {
                Ok(local) if local == owner => {}
                Ok(_) => {
                    binding.notice = Some(format!(
                        "Bound to undertaking {id} on runtime {owner}. This picker manages repositories on the conversation’s workshop only."
                    ));
                    return Ok(binding);
                }
                Err(error) => {
                    binding.notice = Some(format!("Could not verify the bound runtime: {error}"));
                    return Ok(binding);
                }
            }
        }
        match item(client, id).await {
            Ok(item) if !matches!(item.state.as_str(), "discarded" | "accepted") => {
                binding.title = Some(item.title)
            }
            Ok(_) => {
                binding.notice = Some(
                    "The bound undertaking is closed. Choose another or clear the binding.".into(),
                )
            }
            Err(error) => {
                binding.notice = Some(format!("Could not load bound undertaking {id}: {error}"))
            }
        }
    }
    Ok(binding)
}

async fn bind(
    client: &MedousaClient,
    session: &str,
    repository: &Repository,
    item: Item,
    runtime: &str,
) -> Result<Reading, String> {
    if !item.workspace_present {
        return Err("The undertaking has no available workspace on this workshop.".into());
    }
    let saved = client.sessions().set_code_binding_authority(session, &item.id, Some(runtime), Some(&repository.repo_id)).await
        .map_err(|error| format!("Could not bind undertaking {} to this chat: {error}. It can be selected from the repository’s existing undertakings.", item.id))?;
    Ok(Reading::Binding(Binding {
        saved,
        title: Some(item.title),
        notice: None,
    }))
}

pub(crate) async fn run(
    client: &MedousaClient,
    session: &str,
    action: Action,
) -> Result<Reading, String> {
    if action.writes()
        && client
            .sessions()
            .active_turn(session)
            .await
            .map_err(|e| e.to_string())?
            .active
    {
        return Err("Wait for the active turn to finish before changing project context.".into());
    }
    match action {
        Action::Binding => Ok(Reading::Binding(read_binding(client, session).await?)),
        Action::Catalog => {
            let (binding, entries) = tokio::join!(
                read_binding(client, session),
                get(client, ops::FORGE_REPOSITORIES_GET.path)
            );
            Ok(Reading::Catalog(binding?, entries?))
        }
        Action::Inspect(path) => Ok(Reading::Repository(inspect(client, &path).await?)),
        Action::Clear => {
            let saved = client
                .sessions()
                .clear_code_binding(session)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Reading::Binding(Binding {
                saved,
                title: None,
                notice: None,
            }))
        }
        Action::Bind {
            repository,
            work_id,
        } => {
            let runtime = runtime(client).await?;
            let current = inspect(client, &repository.path).await?;
            // Recheck membership on the owning workshop before provisioning or
            // binding a selection made from a potentially stale catalog.
            if current.repo_id != repository.repo_id
                || !current
                    .existing_projects
                    .iter()
                    .any(|row| row.id == work_id)
            {
                return Err("This undertaking no longer belongs to the selected repository or is closed. Refresh projects and try again.".into());
            }
            let mut work = item(client, &work_id).await?;
            if !work.workspace_present && work.allowed_actions.provision.allowed {
                let path = work_path(ops::FORGE_ITEMS_BY_WORK_ID_PROVISION_POST, &work_id);
                work = post(client, &path, json!({})).await?;
            }
            if !work.workspace_present {
                return Err(work
                    .allowed_actions
                    .provision
                    .reason
                    .unwrap_or_else(|| "The undertaking’s workspace is unavailable.".into()));
            }
            if matches!(work.state.as_str(), "discarded" | "accepted") {
                return Err(
                    "This undertaking is closed. Refresh projects and choose another.".into(),
                );
            }
            bind(client, session, &current, work, &runtime).await
        }
        Action::Create {
            repository,
            input,
            acknowledge_existing,
        } => {
            let runtime = runtime(client).await?;
            let current = inspect(client, &repository.path).await?;
            if current.repo_id != repository.repo_id || current.path != input.repo_path {
                return Err(
                    "The repository identity changed. Refresh projects before creating work."
                        .into(),
                );
            }
            if !acknowledge_existing && !current.existing_projects.is_empty() {
                return Err("This repository already has an undertaking. Refresh projects to continue it or explicitly choose to create another.".into());
            }
            if input.workspace_mode == WorkspaceMode::AttachedCheckout
                && current.current_branch.as_deref() != Some(input.base_ref.as_str())
            {
                return Err("The checked-out branch changed. Refresh projects before attaching to the live checkout.".into());
            }
            let work: Item = post(
                client,
                ops::FORGE_ITEMS_START_POST.path,
                serde_json::to_value(&input).map_err(|e| e.to_string())?,
            )
            .await?;
            if work.workspace_mode != input.workspace_mode {
                return Err("The workshop did not provide the requested workspace mode. No chat binding was changed.".into());
            }
            bind(client, session, &current, work, &runtime).await
        }
    }
}
