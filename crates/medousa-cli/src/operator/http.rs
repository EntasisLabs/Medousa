use std::time::Duration;

use anyhow::Result;

#[allow(dead_code, reason = "the launcher only needs the health boolean")]
pub(crate) struct DaemonHttpProbe {
    pub(crate) healthy: bool,
    pub(crate) label: &'static str,
    pub(crate) detail: String,
}

pub(crate) fn cli_daemon_client(
    daemon_url: &str,
    timeout: Duration,
) -> Result<reqwest::blocking::Client> {
    crate::local_daemon_auth::blocking_client_with_timeout(
        daemon_url,
        medousa_local_credential::CLI_LOCAL_NAME,
        timeout,
    )
}

pub(crate) fn daemon_http_healthy(daemon_url: &str) -> bool {
    probe_daemon_http(daemon_url).healthy
}

pub(crate) fn probe_daemon_http(daemon_url: &str) -> DaemonHttpProbe {
    let daemon_url = daemon_url.trim_end_matches('/');
    // `/health` is deliberately anonymous. Status and doctor must not unlock
    // the CLI credential just to determine whether the daemon is alive.
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            return DaemonHttpProbe {
                healthy: false,
                label: "client_error",
                detail: err.to_string(),
            };
        }
    };
    match client.get(format!("{daemon_url}/health")).send() {
        Ok(response) if response.status().is_success() => DaemonHttpProbe {
            healthy: true,
            label: "ok",
            detail: String::new(),
        },
        Ok(response) => DaemonHttpProbe {
            healthy: false,
            label: "http_error",
            detail: format!("GET /health returned {}", response.status()),
        },
        Err(err) if err.is_timeout() => DaemonHttpProbe {
            healthy: false,
            label: "timeout",
            detail: "GET /health timed out (daemon likely wedged on Surreal or startup)"
                .to_string(),
        },
        Err(err) => DaemonHttpProbe {
            healthy: false,
            label: "unreachable",
            detail: err.to_string(),
        },
    }
}

pub(crate) fn find_arg_value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    let idx = args.iter().position(|arg| arg == key)?;
    args.get(idx + 1).map(|value| value.as_str())
}

pub(crate) fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}
