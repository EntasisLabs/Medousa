//! Clap front-end for the `medousa` operator binary.
//!
//! Parses argv (so `--help` never runs side effects and unknown flags error),
//! then rebuilds a legacy `&[String]` for the existing hand-rolled handlers.

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "medousa",
    about = "Medousa operator CLI — run and troubleshoot your engine.",
    long_about = "Everyday chat → open the Medousa app. This CLI is for operators and automation.\n\nRun medousa <command> --help for flags."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    Ask(AskArgs),
    Bot(BotArgs),
    Project(ProjectArgs),
    #[command(visible_aliases = ["setup", "init"])]
    Onboard(OnboardArgs),
    Start(StartArgs),
    Tui(PassthroughArgs),
    Daemon(PassthroughArgs),
    Discord(AdapterPassthroughArgs),
    Telegram(TelegramArgs),
    Slack(SlackArgs),
    Whatsapp(WhatsappArgs),
    Doctor(DoctorArgs),
    #[command(name = "session-storage")]
    SessionStorage(SessionStorageArgs),
    Status,
    Stop(StopArgs),
    #[command(name = "identity-export")]
    IdentityExport(IdentityExportArgs),
    #[command(name = "identity-remember")]
    IdentityRemember(IdentityRememberArgs),
    #[command(name = "identity-profiles")]
    IdentityProfiles(IdentityProfilesArgs),
    #[command(name = "manuscript-list")]
    ManuscriptList,
    #[command(name = "manuscript-validate")]
    ManuscriptValidate {
        id: String,
    },
    #[command(name = "manuscript-install")]
    ManuscriptInstall {
        path: String,
        #[arg(long)]
        project: bool,
    },
    #[command(name = "skill-import")]
    SkillImport(SkillImportArgs),
    #[command(name = "openshell-probe")]
    OpenshellProbe(OpenshellProbeArgs),
    Workspace(WorkspaceArgs),
    Vault(VaultArgs),
    Pair(PairArgs),
    Credentials(CredentialsArgs),
    Peer(PeerArgs),
    #[cfg(feature = "iroh-transport")]
    Iroh(IrohArgs),
    Models(ModelsArgs),
    Pull(PullArgs),
    Update(UpdateArgs),
    Packages(PackagesArgs),
}

#[derive(Debug, Args)]
pub struct ProjectArgs {
    #[command(subcommand)]
    pub command: ProjectCommand,
    #[arg(long = "daemon-url", global = true)]
    pub daemon_url: Option<String>,
    #[arg(long, global = true, help = "Print the daemon response as JSON")]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Create and provision a governed project on this workshop.
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        brief: String,
        #[arg(long, help = "Existing Git repository path on the workshop daemon")]
        repo_path: Option<String>,
        #[arg(long)]
        base_ref: Option<String>,
    },
    /// List projects and their work IDs.
    List {
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Repair a legacy OID-as-branch target and revoke its prior approvals.
    RepairTarget {
        work_id: String,
        #[arg(long)]
        expected_old_ref: String,
        #[arg(long)]
        expected_baseline_oid: String,
        #[arg(long)]
        branch: String,
        #[arg(long)]
        reason: String,
    },
    /// Inspect a project by its Forge work ID.
    Inspect { work_id: String },
}

#[derive(Debug, Args)]
pub struct BotArgs {
    #[command(subcommand)]
    pub command: BotCommand,
    #[arg(long = "daemon-url", global = true)]
    pub daemon_url: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum BotCommand {
    List,
    Enroll {
        bot: String,
        #[arg(long, default_value = "codex", value_parser = ["codex", "cursor", "hermes", "claude", "devin", "pi", "muse_code", "hades"])]
        runtime: String,
        #[arg(long = "workshop-id")]
        workshop_id: String,
        #[arg(long = "work-id")]
        work_id: String,
        #[arg(long = "repo-id")]
        repo_id: String,
    },
}

#[derive(Debug, Args)]
pub struct AskArgs {
    /// Instructions for the enrolled Bot.
    pub prompt: Option<String>,
    #[arg(long, conflicts_with = "agent", help = "Exact Bot name or ID")]
    pub bot: Option<String>,
    #[arg(
        long,
        conflicts_with = "bot",
        help = "Find an enrolled Codex, Cursor, or Hermes Bot"
    )]
    pub agent: Option<String>,
    #[arg(long, help = "Eligible workshop name or ID; must match the Bot home")]
    pub workshop: Option<String>,
    #[arg(
        long = "request-id",
        help = "Stable ID for safe retries after a lost response"
    )]
    pub request_id: Option<String>,
    #[arg(
        long,
        conflicts_with = "prompt",
        help = "Reconnect to a durable Bot job"
    )]
    pub resume: Option<String>,
    #[arg(long, conflicts_with_all = ["prompt", "resume"], help = "Explicitly cancel one Bot job")]
    pub cancel: Option<String>,
    #[arg(long, help = "Return the job handle after durable admission")]
    pub detach: bool,
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
}

#[derive(Debug, Args)]
pub struct OnboardArgs {
    #[arg(long)]
    pub yes: bool,
    #[arg(long)]
    pub daemon: bool,
    #[arg(long = "no-daemon")]
    pub no_daemon: bool,
    #[arg(long)]
    pub tui: bool,
    #[arg(long = "no-tui")]
    pub no_tui: bool,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub backend: Option<String>,
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long = "base-url")]
    pub base_url: Option<String>,
    #[arg(long = "api-key")]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, ValueEnum)]
pub enum StartService {
    Daemon,
    #[value(name = "daemon-restart", alias = "restart-daemon")]
    DaemonRestart,
    #[value(name = "mcp-gateway", alias = "mcp_gateway", alias = "mcp")]
    McpGateway,
    Discord,
    Telegram,
    Slack,
    Whatsapp,
    All,
}

#[derive(Debug, Args)]
pub struct StartArgs {
    pub service: StartService,
    #[arg(long)]
    pub backend: Option<String>,
    #[arg(long)]
    pub bind: Option<String>,
    #[arg(long)]
    pub public: bool,
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long, visible_alias = "local-engine", alias = "private-brain")]
    pub inference: bool,
}

#[derive(Debug, Args)]
pub struct PassthroughArgs {
    #[arg(long)]
    pub backend: Option<String>,
    #[arg(long)]
    pub bind: Option<String>,
    #[arg(long)]
    pub public: bool,
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long, visible_alias = "local-engine", alias = "private-brain")]
    pub inference: bool,
    #[arg(long = "no-daemon")]
    pub no_daemon: bool,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct AdapterPassthroughArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long)]
    pub token: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct TelegramArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long)]
    pub token: Option<String>,
    #[arg(long = "allow-user-ids")]
    pub allow_user_ids: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SlackArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long = "bot-token")]
    pub bot_token: Option<String>,
    #[arg(long = "app-token")]
    pub app_token: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct WhatsappArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(long = "deliver-bind")]
    pub deliver_bind: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    #[arg(long)]
    pub config: bool,
    #[arg(long)]
    pub json: bool,
    #[arg(long = "local-engine")]
    pub local_engine: bool,
}

#[derive(Debug, Args)]
pub struct SessionStorageArgs {
    /// Apply safe, unambiguous migrations. The default is a read-only dry run.
    #[arg(long)]
    pub apply: bool,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    #[arg(long = "local-engine")]
    pub local_engine: bool,
    #[arg(long)]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct IdentityExportArgs {
    #[arg(long = "user-id")]
    pub user_id: Option<String>,
    #[arg(long)]
    pub dir: Option<String>,
}

#[derive(Debug, Args)]
pub struct IdentityRememberArgs {
    #[arg(long)]
    pub kind: String,
    #[arg(long)]
    pub subject: String,
    #[arg(long)]
    pub statement: String,
    #[arg(long, default_value = "user_direct")]
    pub source: String,
    #[arg(long = "user-id")]
    pub user_id: Option<String>,
    #[arg(long)]
    pub attributes: Option<String>,
}

#[derive(Debug, Args)]
pub struct IdentityProfilesArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SkillImportArgs {
    pub path: Option<String>,
    #[arg(long)]
    pub project: bool,
    #[arg(long)]
    pub force: bool,
    #[arg(long, default_value = "base-researcher")]
    pub extends: String,
    #[arg(long = "no-extends")]
    pub no_extends: bool,
    #[arg(long = "from-hermes")]
    pub from_hermes: bool,
    #[arg(long = "from-openclaw")]
    pub from_openclaw: bool,
    #[arg(long = "from-cursor")]
    pub from_cursor: bool,
}

#[derive(Debug, Args)]
pub struct OpenshellProbeArgs {
    pub manuscript_id_pos: Option<String>,
    #[arg(long = "from")]
    pub from: Option<String>,
    #[arg(long)]
    pub policy: Option<String>,
    #[arg(long = "skip-grapheme")]
    pub skip_grapheme: bool,
    #[arg(long = "manuscript-id")]
    pub manuscript_id: Option<String>,
    #[arg(long)]
    pub script: Option<String>,
}

#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct VaultArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct CredentialsArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct PairArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[command(subcommand)]
    pub command: Option<PairCommand>,
}

#[derive(Debug, Subcommand)]
pub enum PairCommand {
    Status,
    List,
    Qr {
        #[arg(long)]
        term: bool,
        #[arg(long)]
        open: bool,
        #[arg(long)]
        full: bool,
    },
    Remove {
        pairing_id: String,
        #[arg(long = "daemon-url")]
        daemon_url: Option<String>,
    },
    /// Pair this local daemon as a worker of another workshop.
    Join {
        pairing_url: String,
        #[arg(long = "worker-url")]
        worker_url: Option<String>,
        #[arg(long)]
        label: Option<String>,
    },
    /// List daemon-owned outbound worker connections.
    Workers,
    /// Remove a daemon-owned outbound worker connection.
    WorkerRemove {
        worker_id: String,
    },
    /// List local and paired execution targets.
    Targets,
    /// Select the default execution target.
    Target {
        #[command(subcommand)]
        action: PairTargetAction,
    },
    Lan {
        #[command(subcommand)]
        action: PairLanAction,
    },
    /// Inspect or change what a paired device may do on this workshop.
    Permissions {
        #[command(subcommand)]
        action: PairPermissionsAction,
    },
}

#[derive(Debug, Subcommand)]
pub enum PairTargetAction {
    Use { runtime_id: String },
    Local,
}

#[derive(Debug, Subcommand)]
pub enum PairLanAction {
    Status,
    On,
    Off,
}

#[derive(Debug, Subcommand)]
pub enum PairPermissionsAction {
    /// List the effective inbound policy for every paired device.
    List,
    /// Replace one paired device's inbound execution policy.
    Set {
        device_id: String,
        #[arg(long, value_enum)]
        preset: PairPermissionPreset,
        #[arg(long = "project")]
        projects: Vec<String>,
        #[arg(long = "root-ref")]
        root_refs: Vec<String>,
        #[arg(long = "tool-domain")]
        tool_domains: Vec<String>,
        #[arg(long = "mcp-server")]
        mcp_servers: Vec<String>,
        #[arg(long = "secret-ref")]
        secret_refs: Vec<String>,
        #[arg(long)]
        assistant_work: bool,
        #[arg(long)]
        sandbox_execution: bool,
        #[arg(long)]
        host_shell: bool,
        #[arg(long)]
        coder_work: bool,
        #[arg(long)]
        work_environment_materialization: bool,
        #[arg(long)]
        allow_agent_targeting: bool,
        #[arg(long, value_enum, default_value = "deny")]
        network: PairNetworkPolicy,
        /// RFC 3339 timestamp after which the permission expires.
        #[arg(long)]
        expires_at: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PairPermissionPreset {
    ConnectedOnly,
    AssistantWork,
    SandboxedWork,
    ApprovedProjects,
    Custom,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PairNetworkPolicy {
    Deny,
    WebOnly,
    Unrestricted,
}

#[derive(Debug, Args)]
pub struct PeerArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[command(subcommand)]
    pub command: Option<PeerCommand>,
}

#[derive(Debug, Subcommand)]
pub enum PeerCommand {
    Nearby {
        #[arg(long)]
        portal: bool,
    },
    Connect {
        daemon_url: String,
        #[arg(long)]
        name: Option<String>,
    },
    List,
    Remove {
        id_or_label: String,
    },
    Send {
        id_or_label: String,
        message: Vec<String>,
    },
    Inbox {
        #[arg(long)]
        unread: bool,
    },
    Read {
        message_id: String,
    },
}

#[cfg(feature = "iroh-transport")]
#[derive(Debug, Args)]
pub struct IrohArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ModelsArgs {
    #[arg(long = "daemon-url")]
    pub daemon_url: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

#[derive(Debug, Args)]
pub struct PullArgs {
    pub name: String,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    pub name: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct PackagesArgs {
    #[arg(long)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<PackagesCommand>,
}

#[derive(Debug, Subcommand)]
pub enum PackagesCommand {
    List,
    Status,
}

fn push_flag(out: &mut Vec<String>, flag: &str, on: bool) {
    if on {
        out.push(flag.to_string());
    }
}

fn push_opt(out: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value {
        out.push(flag.to_string());
        out.push(v.to_string());
    }
}

fn push_many(out: &mut Vec<String>, flag: &str, values: &[String]) {
    for value in values {
        push_opt(out, flag, Some(value));
    }
}

impl OnboardArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_flag(&mut out, "--yes", self.yes);
        push_flag(&mut out, "--daemon", self.daemon);
        push_flag(&mut out, "--no-daemon", self.no_daemon);
        push_flag(&mut out, "--tui", self.tui);
        push_flag(&mut out, "--no-tui", self.no_tui);
        push_opt(&mut out, "--provider", self.provider.as_deref());
        push_opt(&mut out, "--model", self.model.as_deref());
        push_opt(&mut out, "--backend", self.backend.as_deref());
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_opt(&mut out, "--base-url", self.base_url.as_deref());
        push_opt(&mut out, "--api-key", self.api_key.as_deref());
        out
    }
}

impl StartArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = vec![match self.service {
            StartService::Daemon => "daemon".into(),
            StartService::DaemonRestart => "daemon-restart".into(),
            StartService::McpGateway => "mcp-gateway".into(),
            StartService::Discord => "discord".into(),
            StartService::Telegram => "telegram".into(),
            StartService::Slack => "slack".into(),
            StartService::Whatsapp => "whatsapp".into(),
            StartService::All => "all".into(),
        }];
        push_opt(&mut out, "--backend", self.backend.as_deref());
        push_opt(&mut out, "--bind", self.bind.as_deref());
        push_flag(&mut out, "--public", self.public);
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_flag(&mut out, "--inference", self.inference);
        out
    }
}

impl PassthroughArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--backend", self.backend.as_deref());
        push_opt(&mut out, "--bind", self.bind.as_deref());
        push_flag(&mut out, "--public", self.public);
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_flag(&mut out, "--inference", self.inference);
        push_flag(&mut out, "--no-daemon", self.no_daemon);
        out.extend(self.rest.clone());
        out
    }
}

impl AdapterPassthroughArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_opt(&mut out, "--token", self.token.as_deref());
        out.extend(self.rest.clone());
        out
    }
}

impl TelegramArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_opt(&mut out, "--token", self.token.as_deref());
        push_opt(&mut out, "--allow-user-ids", self.allow_user_ids.as_deref());
        out.extend(self.rest.clone());
        out
    }
}

impl SlackArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_opt(&mut out, "--bot-token", self.bot_token.as_deref());
        push_opt(&mut out, "--app-token", self.app_token.as_deref());
        out.extend(self.rest.clone());
        out
    }
}

impl WhatsappArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        push_opt(&mut out, "--deliver-bind", self.deliver_bind.as_deref());
        out.extend(self.rest.clone());
        out
    }
}

impl DoctorArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_flag(&mut out, "--config", self.config);
        push_flag(&mut out, "--json", self.json);
        push_flag(&mut out, "--local-engine", self.local_engine);
        out
    }
}

impl StopArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_flag(&mut out, "--local-engine", self.local_engine);
        push_flag(&mut out, "--all", self.all);
        out
    }
}

impl IdentityExportArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--user-id", self.user_id.as_deref());
        push_opt(&mut out, "--dir", self.dir.as_deref());
        out
    }
}

impl IdentityRememberArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--kind", Some(self.kind.as_str()));
        push_opt(&mut out, "--subject", Some(self.subject.as_str()));
        push_opt(&mut out, "--statement", Some(self.statement.as_str()));
        push_opt(&mut out, "--source", Some(self.source.as_str()));
        push_opt(&mut out, "--user-id", self.user_id.as_deref());
        push_opt(&mut out, "--attributes", self.attributes.as_deref());
        out
    }
}

impl SkillImportArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(path) = &self.path {
            out.push(path.clone());
        }
        push_flag(&mut out, "--project", self.project);
        push_flag(&mut out, "--force", self.force);
        if self.no_extends {
            push_flag(&mut out, "--no-extends", true);
        } else {
            push_opt(&mut out, "--extends", Some(self.extends.as_str()));
        }
        push_flag(&mut out, "--from-hermes", self.from_hermes);
        push_flag(&mut out, "--from-openclaw", self.from_openclaw);
        push_flag(&mut out, "--from-cursor", self.from_cursor);
        out
    }
}

impl OpenshellProbeArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(id) = &self.manuscript_id_pos {
            out.push(id.clone());
        }
        push_opt(&mut out, "--from", self.from.as_deref());
        push_opt(&mut out, "--policy", self.policy.as_deref());
        push_flag(&mut out, "--skip-grapheme", self.skip_grapheme);
        push_opt(&mut out, "--manuscript-id", self.manuscript_id.as_deref());
        push_opt(&mut out, "--script", self.script.as_deref());
        out
    }
}

impl PairArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        match &self.command {
            None | Some(PairCommand::Status) | Some(PairCommand::List) => {
                out.insert(0, "status".into());
            }
            Some(PairCommand::Qr { term, open, full }) => {
                out.insert(0, "qr".into());
                push_flag(&mut out, "--term", *term);
                push_flag(&mut out, "--open", *open);
                push_flag(&mut out, "--full", *full);
            }
            Some(PairCommand::Remove {
                pairing_id,
                daemon_url,
            }) => {
                out.insert(0, "remove".into());
                out.push(pairing_id.clone());
                push_opt(&mut out, "--daemon-url", daemon_url.as_deref());
            }
            Some(PairCommand::Join {
                pairing_url,
                worker_url,
                label,
            }) => {
                out.insert(0, "join".into());
                out.push(pairing_url.clone());
                push_opt(&mut out, "--worker-url", worker_url.as_deref());
                push_opt(&mut out, "--label", label.as_deref());
            }
            Some(PairCommand::Workers) => out.insert(0, "workers".into()),
            Some(PairCommand::WorkerRemove { worker_id }) => {
                out.insert(0, "worker-remove".into());
                out.push(worker_id.clone());
            }
            Some(PairCommand::Targets) => out.insert(0, "targets".into()),
            Some(PairCommand::Target { action }) => {
                out.insert(0, "target".into());
                match action {
                    PairTargetAction::Use { runtime_id } => {
                        out.push("use".into());
                        out.push(runtime_id.clone());
                    }
                    PairTargetAction::Local => out.push("local".into()),
                }
            }
            Some(PairCommand::Lan { action }) => {
                out.insert(0, "lan".into());
                out.push(match action {
                    PairLanAction::Status => "status".into(),
                    PairLanAction::On => "on".into(),
                    PairLanAction::Off => "off".into(),
                });
            }
            Some(PairCommand::Permissions { action }) => {
                out.insert(0, "permissions".into());
                match action {
                    PairPermissionsAction::List => out.push("list".into()),
                    PairPermissionsAction::Set {
                        device_id,
                        preset,
                        projects,
                        root_refs,
                        tool_domains,
                        mcp_servers,
                        secret_refs,
                        assistant_work,
                        sandbox_execution,
                        host_shell,
                        coder_work,
                        work_environment_materialization,
                        allow_agent_targeting,
                        network,
                        expires_at,
                    } => {
                        out.push("set".into());
                        out.push(device_id.clone());
                        push_opt(&mut out, "--preset", Some(preset.as_str()));
                        push_many(&mut out, "--project", projects);
                        push_many(&mut out, "--root-ref", root_refs);
                        push_many(&mut out, "--tool-domain", tool_domains);
                        push_many(&mut out, "--mcp-server", mcp_servers);
                        push_many(&mut out, "--secret-ref", secret_refs);
                        push_flag(&mut out, "--assistant-work", *assistant_work);
                        push_flag(&mut out, "--sandbox-execution", *sandbox_execution);
                        push_flag(&mut out, "--host-shell", *host_shell);
                        push_flag(&mut out, "--coder-work", *coder_work);
                        push_flag(
                            &mut out,
                            "--work-environment-materialization",
                            *work_environment_materialization,
                        );
                        push_flag(&mut out, "--allow-agent-targeting", *allow_agent_targeting);
                        push_opt(&mut out, "--network", Some(network.as_str()));
                        push_opt(&mut out, "--expires-at", expires_at.as_deref());
                    }
                }
            }
        }
        out
    }
}

impl PairPermissionPreset {
    fn as_str(self) -> &'static str {
        match self {
            Self::ConnectedOnly => "connected_only",
            Self::AssistantWork => "assistant_work",
            Self::SandboxedWork => "sandboxed_work",
            Self::ApprovedProjects => "approved_projects",
            Self::Custom => "custom",
        }
    }
}

impl PairNetworkPolicy {
    fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::WebOnly => "web_only",
            Self::Unrestricted => "unrestricted",
        }
    }
}

impl PeerArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.command {
            None => {
                // No subcommand → peer prints help (do not put flags first).
                return out;
            }
            Some(PeerCommand::Nearby { portal }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "nearby".into());
                push_flag(&mut out, "--portal", *portal);
            }
            Some(PeerCommand::Connect { daemon_url, name }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "connect".into());
                out.push(daemon_url.clone());
                push_opt(&mut out, "--name", name.as_deref());
            }
            Some(PeerCommand::List) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "list".into());
            }
            Some(PeerCommand::Remove { id_or_label }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "remove".into());
                out.push(id_or_label.clone());
            }
            Some(PeerCommand::Send {
                id_or_label,
                message,
            }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "send".into());
                out.push(id_or_label.clone());
                out.extend(message.clone());
            }
            Some(PeerCommand::Inbox { unread }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "inbox".into());
                push_flag(&mut out, "--unread", *unread);
            }
            Some(PeerCommand::Read { message_id }) => {
                push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
                out.insert(0, "read".into());
                out.push(message_id.clone());
            }
        }
        out
    }
}

impl PullArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = vec![self.name.clone()];
        push_flag(&mut out, "--json", self.json);
        out
    }
}

impl UpdateArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(name) = &self.name {
            out.push(name.clone());
        }
        push_flag(&mut out, "--json", self.json);
        out
    }
}

impl PackagesArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = Vec::new();
        match self.command {
            None | Some(PackagesCommand::List) => out.push("list".into()),
            Some(PackagesCommand::Status) => out.push("status".into()),
        }
        push_flag(&mut out, "--json", self.json);
        out
    }
}

impl ModelsArgs {
    pub fn to_legacy(&self) -> Vec<String> {
        let mut out = self.rest.clone();
        push_opt(&mut out, "--daemon-url", self.daemon_url.as_deref());
        out
    }
}

pub fn print_operator_help(data_dir: &std::path::Path) {
    println!("Medousa operator CLI — run and troubleshoot your engine.");
    println!("Everyday chat → open the Medousa app. This CLI is for operators and automation.");
    println!();
    println!("Lifecycle (run the engine):");
    println!(
        "  medousa start <service>     daemon, mcp-gateway, discord, telegram, slack, whatsapp, all"
    );
    println!("  medousa stop [--local-engine]   Graceful engine shutdown");
    println!("  medousa status              Engine bind, health, data dir");
    println!("  medousa daemon [--backend <name>] [--bind <host:port>] [--public]");
    println!("  medousa tui [--daemon-url <url>] [--no-daemon]");
    println!();
    println!("Packages (CDN install into data dir):");
    println!("  medousa pull <name> [--json]     engine, mcp-gateway, telegram, local-brain, …");
    println!("  medousa update [<name>] [--json] Update installed packages when newer");
    println!("  medousa packages list|status [--json]");
    println!();
    println!("Diagnose:");
    println!("  medousa doctor [--config] [--json] [--local-engine]");
    println!("  medousa session-storage [--apply] [--json]   Inventory/migrate legacy sessions");
    println!("  medousa models probe|catalog|list|download|remove|engine-status|engine-load");
    println!();
    println!("Workshop (sessions, artifacts, remote):");
    println!("  medousa workspace …");
    println!("  medousa vault …");
    println!("  medousa pair status|list|qr|remove|lan …   host pairing + LAN window");
    println!("  medousa peer nearby|connect|list|send|inbox …  headless peer/portal client");
    #[cfg(feature = "iroh-transport")]
    println!("  medousa iroh …");
    println!();
    println!("Configure:");
    println!("  medousa setup|onboard|init [--yes] [--provider <name>] [--model <name>] …");
    println!("  medousa doctor --config      Paths, profiles, MCP — script with --json");
    println!();
    println!("Extend:");
    println!("  medousa identity-export|identity-remember|identity-profiles …");
    println!("  medousa manuscript-list|manuscript-install|skill-import|openshell-probe");
    println!();
    println!("Channels (adapters):");
    println!("  medousa discord|telegram|slack|whatsapp …");
    println!();
    println!("Data dir: {}", data_dir.display());
    println!();
    println!("EXAMPLES:");
    println!("  medousa status");
    println!("  medousa doctor --config");
    println!("  medousa start daemon --inference");
    println!("  medousa tui");
    println!();
    println!("Run medousa <command> --help for flags.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn update_help_does_not_parse_as_update_all() {
        let err = Cli::try_parse_from(["medousa", "update", "--help"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn unknown_flag_errors() {
        let err = Cli::try_parse_from(["medousa", "status", "--deamon-url", "x"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
    }

    #[test]
    fn project_repair_requires_explicit_branch_baseline_and_reason() {
        let repair = Cli::try_parse_from([
            "medousa",
            "project",
            "repair-target",
            "work-1",
            "--expected-old-ref",
            "legacy-oid",
            "--expected-baseline-oid",
            "baseline-oid",
            "--branch",
            "main",
            "--reason",
            "legacy target",
        ])
        .expect("explicit repair");
        assert!(
            matches!(repair.command, Some(Commands::Project(ProjectArgs {
            command: ProjectCommand::RepairTarget { branch, .. }, ..
        })) if branch == "main")
        );
        assert!(Cli::try_parse_from(["medousa", "project", "repair-target", "work-1"]).is_err());
    }

    #[test]
    fn project_commands_expose_local_forge_create_and_inspect() {
        let create = Cli::try_parse_from([
            "medousa",
            "project",
            "create",
            "--title",
            "App",
            "--brief",
            "Fix the app",
            "--repo-path",
            "/srv/app",
        ])
        .expect("project create");
        assert!(matches!(
            create.command,
            Some(Commands::Project(ProjectArgs {
                command: ProjectCommand::Create {
                    repo_path: Some(_),
                    ..
                },
                ..
            }))
        ));
        let inspect = Cli::try_parse_from(["medousa", "project", "inspect", "work-1", "--json"])
            .expect("project inspect");
        assert!(matches!(
            inspect.command,
            Some(Commands::Project(ProjectArgs {
                command: ProjectCommand::Inspect { work_id },
                json: true,
                ..
            })) if work_id == "work-1"
        ));
    }

    #[test]
    fn pair_daemon_url_without_subcommand_defaults_to_status() {
        let cli = Cli::try_parse_from(["medousa", "pair", "--daemon-url", "http://127.0.0.1:7419"])
            .expect("parse");
        match cli.command {
            Some(Commands::Pair(args)) => {
                assert!(args.command.is_none());
                let legacy = args.to_legacy();
                assert_eq!(legacy.first().map(String::as_str), Some("status"));
                assert!(legacy.iter().any(|a| a == "--daemon-url"));
            }
            other => panic!("expected Pair, got {other:?}"),
        }
    }

    #[test]
    fn pair_permissions_supports_headless_assistant_grant() {
        let cli = Cli::try_parse_from([
            "medousa",
            "pair",
            "permissions",
            "set",
            "phone-device-id",
            "--preset",
            "assistant-work",
        ])
        .expect("parse");
        match cli.command {
            Some(Commands::Pair(args)) => {
                assert_eq!(
                    args.to_legacy(),
                    [
                        "permissions",
                        "set",
                        "phone-device-id",
                        "--preset",
                        "assistant_work",
                        "--network",
                        "deny",
                    ]
                );
            }
            other => panic!("expected Pair, got {other:?}"),
        }
    }

    #[test]
    fn packages_help_is_help_not_list() {
        let err = Cli::try_parse_from(["medousa", "packages", "--help"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn credentials_subcommand_preserves_operator_arguments() {
        let cli = Cli::try_parse_from([
            "medousa",
            "credentials",
            "rotate",
            "medousa-cli",
            "--daemon-url",
            "http://127.0.0.1:7419",
        ])
        .expect("parse");
        match cli.command {
            Some(Commands::Credentials(args)) => {
                assert_eq!(
                    args.rest,
                    [
                        "rotate",
                        "medousa-cli",
                        "--daemon-url",
                        "http://127.0.0.1:7419"
                    ]
                );
            }
            other => panic!("expected Credentials, got {other:?}"),
        }
    }

    #[test]
    fn enroll_selects_each_supported_runtime_and_rejects_unknown_ones() {
        for runtime in medousa_types::coordination::ExternalPeerRuntime::EXTERNAL
            .map(|runtime| runtime.as_str())
        {
            let parsed = Cli::try_parse_from([
                "medousa",
                "bot",
                "enroll",
                "Ada",
                "--runtime",
                runtime,
                "--workshop-id",
                "mini",
                "--work-id",
                "work-project",
                "--repo-id",
                "repo-project",
            ])
            .unwrap();
            match parsed.command {
                Some(Commands::Bot(BotArgs {
                    command:
                        BotCommand::Enroll {
                            runtime: selected, ..
                        },
                    ..
                })) => assert_eq!(selected, runtime),
                other => panic!("expected Bot enrollment, got {other:?}"),
            }
        }
        assert!(
            Cli::try_parse_from([
                "medousa",
                "bot",
                "enroll",
                "Ada",
                "--runtime",
                "grok",
                "--workshop-id",
                "mini",
                "--work-id",
                "work-project",
                "--repo-id",
                "repo-project"
            ])
            .is_err()
        );
    }

    #[test]
    fn session_storage_is_dry_run_unless_apply_is_explicit() {
        let dry_run = Cli::try_parse_from(["medousa", "session-storage"]).unwrap();
        match dry_run.command {
            Some(Commands::SessionStorage(args)) => assert!(!args.apply),
            other => panic!("expected SessionStorage, got {other:?}"),
        }
        let apply =
            Cli::try_parse_from(["medousa", "session-storage", "--apply", "--json"]).unwrap();
        match apply.command {
            Some(Commands::SessionStorage(args)) => {
                assert!(args.apply);
                assert!(args.json);
            }
            other => panic!("expected SessionStorage, got {other:?}"),
        }
    }

    #[cfg(not(feature = "iroh-transport"))]
    #[test]
    fn iroh_absent_without_feature() {
        let err = Cli::try_parse_from(["medousa", "iroh", "--help"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
}
