use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use medousa_types::DEFAULT_DAEMON_URL;

use crate::operator_http::{cli_daemon_client, daemon_http_healthy, find_arg_value, has_flag};

pub(crate) fn run_workspace(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("snapshot");
    let daemon_url = find_arg_value(args, "--daemon-url")
        .map(str::to_string)
        .or_else(|| std::env::var("MEDOUSA_DAEMON_URL").ok())
        .unwrap_or_else(|| DEFAULT_DAEMON_URL.to_string());
    let daemon_url = daemon_url.trim_end_matches('/').to_string();

    if !daemon_http_healthy(&daemon_url) {
        return Err(anyhow!(
            "daemon not healthy at {daemon_url} — run: medousa start daemon"
        ));
    }

    let client = cli_daemon_client(&daemon_url, Duration::from_secs(10))?;

    let (method, path, body) = match sub {
        "cancel" => {
            let card_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa workspace cancel <card-id>"))?;
            (
                "POST".to_string(),
                format!("/v1/workspace/cards/{card_id}/cancel"),
                None,
            )
        }
        "retry" => {
            let card_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa workspace retry <card-id>"))?;
            (
                "POST".to_string(),
                format!("/v1/workspace/cards/{card_id}/retry"),
                None,
            )
        }
        "link-vault" => {
            let card_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| {
                    anyhow!("usage: medousa workspace link-vault <card-id> --path <vault-path>")
                })?;
            let vault_path = find_arg_value(args, "--path").ok_or_else(|| {
                anyhow!("usage: medousa workspace link-vault <card-id> --path <vault-path>")
            })?;
            let payload = serde_json::json!({ "vault_path": vault_path });
            (
                "POST".to_string(),
                format!("/v1/workspace/cards/{card_id}/link-vault"),
                Some(payload.to_string()),
            )
        }
        "cards" => {
            let mut query = Vec::new();
            if let Some(limit) = find_arg_value(args, "--limit") {
                query.push(format!("limit={limit}"));
            }
            if has_flag(args, "--include-terminal") {
                query.push("include_terminal=true".to_string());
            }
            if let Some(session) = find_arg_value(args, "--session") {
                query.push(format!("session_id={session}"));
            }
            if let Some(column) = find_arg_value(args, "--column") {
                query.push(format!("column={column}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            (
                "GET".to_string(),
                format!("/v1/workspace/cards{suffix}"),
                None,
            )
        }
        "feed" => {
            let mut query = Vec::new();
            if let Some(limit) = find_arg_value(args, "--limit") {
                query.push(format!("limit={limit}"));
            }
            if let Some(since) = find_arg_value(args, "--since-id") {
                query.push(format!("since_id={since}"));
            }
            if let Some(card) = find_arg_value(args, "--card") {
                query.push(format!("card_id={card}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            (
                "GET".to_string(),
                format!("/v1/workspace/feed{suffix}"),
                None,
            )
        }
        "card" => {
            let card_id = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa workspace card <card-id>"))?;
            (
                "GET".to_string(),
                format!("/v1/workspace/cards/{card_id}"),
                None,
            )
        }
        "stream" => {
            return run_workspace_stream(&daemon_url, args);
        }
        _ => {
            let mut query = Vec::new();
            if let Some(limit) = find_arg_value(args, "--feed-tail") {
                query.push(format!("feed_tail_limit={limit}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            (
                "GET".to_string(),
                format!("/v1/workspace/snapshot{suffix}"),
                None,
            )
        }
    };

    let url = format!("{daemon_url}{path}");
    let response = if method == "POST" {
        let mut request = client.post(&url);
        if let Some(payload) = body {
            request = request
                .header("content-type", "application/json")
                .body(payload);
        }
        request
            .send()
            .with_context(|| format!("POST {url} failed"))?
    } else {
        client
            .get(&url)
            .send()
            .with_context(|| format!("GET {url} failed"))?
    };
    let status = response.status();
    let body = response
        .text()
        .context("failed to read workspace response")?;
    if !status.is_success() {
        return Err(anyhow!("workspace request failed ({status}): {body}"));
    }

    let parsed: serde_json::Value =
        serde_json::from_str(&body).context("workspace response was not valid JSON")?;
    println!("{}", serde_json::to_string_pretty(&parsed)?);
    Ok(())
}

pub(crate) fn run_workspace_stream(daemon_url: &str, args: &[String]) -> Result<()> {
    let mut query = Vec::new();
    if let Some(revision) = find_arg_value(args, "--since-revision") {
        query.push(format!("since_revision={revision}"));
    }
    if let Some(session) = find_arg_value(args, "--session") {
        query.push(format!("session_id={session}"));
    }
    if let Some(limit) = find_arg_value(args, "--feed-tail") {
        query.push(format!("feed_tail_limit={limit}"));
    }
    let suffix = if query.is_empty() {
        String::new()
    } else {
        format!("?{}", query.join("&"))
    };
    let url = format!("{daemon_url}/v1/workspace/stream{suffix}");
    let max_events = find_arg_value(args, "--max-events")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);

    let client = cli_daemon_client(daemon_url, Duration::from_secs(600))?;

    let response = client
        .get(&url)
        .send()
        .with_context(|| format!("GET {url} failed"))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(anyhow!("workspace stream failed ({status}): {body}"));
    }

    let mut buf = String::new();
    let mut event_count = 0usize;
    let mut response = response;
    let mut chunk_buf = [0u8; 8192];
    loop {
        let n = response
            .read(&mut chunk_buf)
            .context("workspace stream read failed")?;
        if n == 0 {
            break;
        }
        buf.push_str(&String::from_utf8_lossy(&chunk_buf[..n]));

        while let Some(idx) = buf.find("\n\n") {
            let frame = buf[..idx].to_string();
            buf = buf[idx + 2..].to_string();
            let Some(data) = parse_workspace_sse_data(&frame) else {
                continue;
            };
            println!("{data}");
            event_count += 1;
            if max_events > 0 && event_count >= max_events {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub(crate) fn run_vault(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let daemon_url = find_arg_value(args, "--daemon-url")
        .map(str::to_string)
        .or_else(|| std::env::var("MEDOUSA_DAEMON_URL").ok())
        .unwrap_or_else(|| DEFAULT_DAEMON_URL.to_string());
    let daemon_url = daemon_url.trim_end_matches('/').to_string();

    if !daemon_http_healthy(&daemon_url) {
        return Err(anyhow!(
            "daemon not healthy at {daemon_url} — run: medousa start daemon"
        ));
    }

    let client = cli_daemon_client(&daemon_url, Duration::from_secs(30))?;

    let (method, path, body) = match sub {
        "list" => {
            let mut query = Vec::new();
            if let Some(prefix) = find_arg_value(args, "--prefix") {
                query.push(format!("prefix={prefix}"));
            }
            if let Some(limit) = find_arg_value(args, "--limit") {
                query.push(format!("limit={limit}"));
            }
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!("?{}", query.join("&"))
            };
            ("GET".to_string(), format!("/v1/vault/notes{suffix}"), None)
        }
        "read" => {
            let note_path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa vault read <path>"))?;
            (
                "GET".to_string(),
                format!("/v1/vault/notes/{note_path}"),
                None,
            )
        }
        "write" => {
            let note_path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| {
                    anyhow!("usage: medousa vault write <path> [--content <text>|--stdin]")
                })?;
            let content = if has_flag(args, "--stdin") {
                let mut buf = String::new();
                std::io::stdin().read_to_string(&mut buf)?;
                buf
            } else {
                find_arg_value(args, "--content")
                    .map(str::to_string)
                    .ok_or_else(|| {
                        anyhow!("usage: medousa vault write <path> --content <markdown>")
                    })?
            };
            let payload = serde_json::json!({ "path": note_path, "content": content });
            (
                "POST".to_string(),
                "/v1/vault/notes".to_string(),
                Some(payload.to_string()),
            )
        }
        "search" => {
            let query = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa vault search <query>"))?;
            let encoded = urlencoding_encode(query);
            let mut suffix = format!("?q={encoded}");
            if let Some(limit) = find_arg_value(args, "--limit") {
                suffix.push_str(&format!("&limit={limit}"));
            }
            ("GET".to_string(), format!("/v1/vault/search{suffix}"), None)
        }
        "delete" => {
            let note_path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa vault delete <path>"))?;
            (
                "DELETE".to_string(),
                format!("/v1/vault/notes/{note_path}"),
                None,
            )
        }
        "backlinks" => {
            let note_path = args
                .get(1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow!("usage: medousa vault backlinks <path>"))?;
            let encoded = urlencoding_encode(note_path);
            (
                "GET".to_string(),
                format!("/v1/vault/backlinks?path={encoded}"),
                None,
            )
        }
        other => return Err(anyhow!("unknown vault subcommand: {other}")),
    };

    let url = format!("{daemon_url}{path}");
    let response = match method.as_str() {
        "POST" => {
            let mut request = client.post(&url);
            if let Some(payload) = body {
                request = request
                    .header("content-type", "application/json")
                    .body(payload);
            }
            request
                .send()
                .with_context(|| format!("POST {url} failed"))?
        }
        "DELETE" => client
            .delete(&url)
            .send()
            .with_context(|| format!("DELETE {url} failed"))?,
        _ => client
            .get(&url)
            .send()
            .with_context(|| format!("GET {url} failed"))?,
    };

    let status = response.status();
    let body = response.text().context("failed to read vault response")?;
    if !status.is_success() {
        return Err(anyhow!("vault request failed ({status}): {body}"));
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&body).context("vault response was not valid JSON")?;
    println!("{}", serde_json::to_string_pretty(&parsed)?);
    Ok(())
}

fn urlencoding_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn parse_workspace_sse_data(frame: &str) -> Option<String> {
    let mut data_lines = Vec::new();
    for line in frame.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start());
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    let joined = data_lines.join("\n");
    let parsed: serde_json::Value = serde_json::from_str(&joined).ok()?;
    serde_json::to_string_pretty(&parsed).ok()
}
