//! Private launcher/daemon command and onboarding protocol. Setup values travel over stdio.

use std::ffi::{OsStr, OsString};

pub(crate) const PROBE: &str = "__medousa_operator_v1";
pub(crate) const OPERATOR: &str = "__medousa_operator";
pub(crate) const ONBOARD_BOOTSTRAP: &str = "__medousa_onboard_bootstrap";
pub(crate) const ONBOARD_APPLY: &str = "__medousa_onboard_apply";
pub(crate) const LAUNCHER_DIR_ENV: &str = "MEDOUSA_LAUNCHER_DIR";

// Maintenance and protocol probes run from the same executable as the server.
#[allow(dead_code, reason = "used by daemon process discovery")]
pub(crate) fn is_serving_daemon(pid: u32, name: &OsStr, args: &[OsString]) -> bool {
    pid != std::process::id()
        && (name == "medousa_daemon" || (cfg!(windows) && name == "medousa_daemon.exe"))
        && !matches!(
            args.get(1).and_then(|arg| arg.to_str()),
            Some(PROBE | OPERATOR | ONBOARD_BOOTSTRAP | ONBOARD_APPLY)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_discovery_skips_the_caller_and_other_maintenance_processes() {
        let name = OsStr::new("medousa_daemon");
        let caller = std::process::id();
        let other = caller + 1;
        assert!(!is_serving_daemon(caller, name, &[]));
        for mode in [PROBE, OPERATOR, ONBOARD_BOOTSTRAP, ONBOARD_APPLY] {
            assert!(!is_serving_daemon(other, name, &[name.into(), mode.into()]));
        }
        assert!(is_serving_daemon(
            other,
            name,
            &[name.into(), "--bind".into()]
        ));
    }
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct WizardBootstrap {
    pub(crate) ollama_detected: bool,
    pub(crate) advanced_mode: bool,
    pub(crate) existing_api_key: bool,
    pub(crate) existing_discord_token: bool,
    pub(crate) existing_telegram_token: bool,
    pub(crate) existing_slack_bot_token: bool,
    pub(crate) existing_slack_app_token: bool,
    pub(crate) existing_mcp_gateway_config: bool,
    pub(crate) initial_telegram_allow_user_ids: Option<String>,
    pub(crate) initial_slack_allow_user_ids: String,
    pub(crate) initial_whatsapp_deliver_bind: String,
    pub(crate) initial_whatsapp_allow_user_ids: String,
    pub(crate) initial_daemon_bind: String,
    pub(crate) initial_discord_command_prefix: String,
    pub(crate) initial_discord_heartbeat_nudges: bool,
    pub(crate) initial_discord_heartbeat_channel_ids: String,
    pub(crate) initial_telegram_heartbeat_nudges: bool,
    pub(crate) initial_telegram_heartbeat_chat_ids: String,
    pub(crate) initial_tui_response_depth: String,
    pub(crate) initial_stasis_otel_enabled: bool,
    pub(crate) initial_provider: String,
    pub(crate) initial_model: String,
    pub(crate) initial_base_url: Option<String>,
    pub(crate) initial_api_key: Option<String>,
    pub(crate) initial_backend: String,
    pub(crate) initial_daemon_url: String,
    pub(crate) default_openai_model: String,
    pub(crate) default_ollama_model: String,
    pub(crate) default_ollama_base_url: String,
    pub(crate) surreal_kv_default_path: String,
    pub(crate) initial_surreal_username: String,
    pub(crate) initial_surreal_password: String,
    pub(crate) initial_surreal_namespace: String,
    pub(crate) initial_surreal_database: String,
    pub(crate) default_surreal_namespace: String,
    pub(crate) default_surreal_database: String,
    pub(crate) force_daemon: bool,
    pub(crate) force_no_daemon: bool,
    pub(crate) force_tui: bool,
    pub(crate) force_no_tui: bool,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct WizardOutput {
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) base_url: Option<String>,
    pub(crate) api_key: Option<String>,
    pub(crate) backend: String,
    pub(crate) daemon_url: String,
    pub(crate) start_daemon: bool,
    pub(crate) launch_tui: bool,
    pub(crate) configure_discord: bool,
    pub(crate) discord_token: Option<String>,
    pub(crate) start_discord: bool,
    pub(crate) configure_telegram: bool,
    pub(crate) telegram_token: Option<String>,
    pub(crate) telegram_allow_user_ids: Option<String>,
    pub(crate) start_telegram: bool,
    pub(crate) configure_slack: bool,
    pub(crate) slack_bot_token: Option<String>,
    pub(crate) slack_app_token: Option<String>,
    pub(crate) slack_allow_user_ids: Option<String>,
    pub(crate) start_slack: bool,
    pub(crate) configure_whatsapp: bool,
    pub(crate) whatsapp_deliver_bind: String,
    pub(crate) whatsapp_allow_user_ids: Option<String>,
    pub(crate) start_whatsapp: bool,
    pub(crate) configure_mcp_gateway: bool,
    pub(crate) start_mcp_gateway: bool,
    pub(crate) daemon_bind: String,
    pub(crate) discord_command_prefix: String,
    pub(crate) discord_heartbeat_nudges_enabled: bool,
    pub(crate) discord_heartbeat_channel_ids: Option<String>,
    pub(crate) telegram_heartbeat_nudges_enabled: bool,
    pub(crate) telegram_heartbeat_chat_ids: Option<String>,
    pub(crate) tui_response_depth_mode: String,
    pub(crate) stasis_otel_enabled: bool,
    pub(crate) surreal_endpoint: String,
    pub(crate) surreal_username: String,
    pub(crate) surreal_password: String,
    pub(crate) surreal_namespace: String,
    pub(crate) surreal_database: String,
}
