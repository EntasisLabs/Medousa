//! Loopback HTTP fixtures; only the explicitly ignored, opt-in smoke test uses a live daemon.
use super::*;

/// No UI/bootstrap/process entry point: attach with the native read-only credential
/// loader, then exercise the exact native handshake/catalog/history/settings readers.
/// Never print identifiers, content, credentials, settings values or error bodies.
#[tokio::test]
#[ignore = "requires explicit MEDOUSA_NATIVE_READ_ONLY_LIVE=1 and an existing local daemon"]
async fn configured_local_daemon_native_reads_read_only() {
    assert_eq!(
        std::env::var("MEDOUSA_NATIVE_READ_ONLY_LIVE").as_deref(),
        Ok("1")
    );
    medousa_desktop_host::paths::load_env_overlay();
    let connection = medousa_desktop_host::connection::discover(Default::default());
    assert!(
        connection.is_ok(),
        "configured local connection resolution failed"
    );
    let connection = connection.ok().unwrap();
    // discover is a pure read. In particular, do not call ensure_ready here.
    // The shared loader may migrate legacy keyring records. Refuse those in
    // this opt-in probe: user state must remain untouched, even for compatibility.
    let credentials = medousa_local_credential::list_local_credentials(&connection.data_dir);
    assert!(credentials.is_ok(), "credential metadata inspection failed");
    assert!(
        credentials
            .ok()
            .unwrap()
            .iter()
            .any(|c| c.name == medousa_local_credential::HOME_LOCAL_NAME
                && c.secret_store == "owner_only_file"),
        "read-only probe refuses legacy credential storage migration"
    );
    let mut paths = vec![
        medousa_desktop_host::workshop_registry::workshops_registry_path(),
        medousa_desktop_host::paths::medousa_config_dir().join("native-sources.json"),
        medousa_desktop_host::paths::medousa_config_dir().join("native-workspace.json"),
        connection.data_dir.join("tui_defaults.json"),
    ];
    paths.extend(
        std::fs::read_dir(connection.data_dir.join("credentials"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p.is_file()),
    );
    let snapshot = || {
        use sha2::{Digest, Sha256};
        paths
            .iter()
            .map(|p| {
                std::fs::read(p)
                    .ok()
                    .map(|bytes| Sha256::digest(bytes).to_vec())
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot();
    let client = super::client(&connection.origin, &connection.data_dir);
    assert!(client.is_ok(), "native existing credential load failed");
    let client = client.ok().unwrap();
    let public = client
        .transport()
        .get_json(client.base_url(), "/health")
        .await;
    assert!(public.is_ok(), "public liveness read failed");
    let public = public.ok().unwrap();
    eprintln!(
        "live public_health=ok keys={} runtime_present={}",
        public.as_object().map_or(0, |v| v.len()),
        public.get("runtime").is_some()
    );
    let owner = crate::workshops::authority_fixture(&client).await;
    assert!(owner.is_ok(), "native runtime authority handshake failed");
    let owner = owner.ok().unwrap();
    eprintln!("live native_authority=ok");
    let page = sessions(&client, "", None).await;
    assert!(page.is_ok(), "native session catalog read failed");
    let Update::SessionsPage { rows, .. } = page.ok().unwrap() else {
        panic!("unexpected native catalog result")
    };
    eprintln!("live native_sessions=ok page_count={}", rows.len());
    assert!(
        !rows.is_empty(),
        "no existing history available for live verification"
    );
    let id = rows[0].0.clone();
    let history = read_history(&client, &id).await;
    assert!(history.is_ok(), "native bracketed history read failed");
    let Update::History(raw, observed, turns, _) = history.ok().unwrap() else {
        panic!("history did not stabilize")
    };
    assert!(
        observed == owner,
        "history owner does not match runtime identity"
    );
    eprintln!(
        "live native_history=ok turn_count={} owner_matches=true",
        turns.len()
    );
    // Exercise the immutable source sink used by native UI replies, not merely SDK decoding.
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(16));
    let sink = Sink::new(tx, owner.clone(), 100);
    assert!(emit(&sink, 1, Update::History(raw, observed, turns, None)));
    app.update();
    let replies = rndr_core::events::<Reply>(app.world());
    assert!(replies.iter().any(|r| matches!(&r.update, Update::History(s, a, ..)
        if a == &owner && crate::routing::SessionKey::parse(s).is_some_and(|k| k.authority == owner))));
    eprintln!("live native_source_sink=ok");
    let first = crate::settings::agent::read(&client).await;
    assert!(first.is_ok(), "native settings read failed");
    let second = crate::settings::agent::read(&client).await;
    assert!(second.is_ok(), "native settings re-read failed");
    eprintln!(
        "live native_settings=ok keys={} unchanged={}",
        first
            .as_ref()
            .ok()
            .and_then(|v| v.as_object())
            .map_or(0, |v| v.len()),
        first.ok() == second.ok()
    );
    let rechecked = crate::workshops::authority_fixture(&client).await;
    assert!(
        rechecked.is_ok_and(|a| a == owner),
        "native authority recheck failed"
    );
    eprintln!("live native_authority_recheck=ok writes=0 bootstrap_calls=0");
    assert!(
        before == snapshot(),
        "monitored local user state changed during probe"
    );
    eprintln!(
        "live monitored_local_state=unchanged path_count={}",
        paths.len()
    );
}

#[tokio::test]
async fn two_authorities_with_colliding_ids_fail_and_recover_without_fallback() {
    let a = format!("auth_{}", "a".repeat(64));
    let b = format!("auth_{}", "b".repeat(64));
    let mut body_b = history_body(true);
    body_b["authority_id"] = json!(b);
    for row in body_b["turns"].as_array_mut().unwrap() {
        row["caused_by"]["authority_id"] = json!(b);
    }
    let mut unavailable = active_wire(false);
    unavailable.status = 503;
    let (ca, sa) = fixture(vec![
        unavailable,
        active_wire(false),
        history_wire(true),
        active_wire(false),
    ]);
    let (cb, sb) = fixture(vec![
        active_wire(false),
        json_wire("GET", "/v1/sessions/s/history", body_b),
        active_wire(false),
    ]);
    let ka = crate::routing::qualify(&a, "s");
    let kb = crate::routing::qualify(&b, "s");
    assert_ne!(ka, kb);
    assert!(Command::Open(ka.clone()).into_wire(&b).is_err());
    let Command::Open(raw_a) = Command::Open(ka.clone()).into_wire(&a).unwrap() else {
        panic!()
    };
    let Command::Open(raw_b) = Command::Open(kb.clone()).into_wire(&b).unwrap() else {
        panic!()
    };
    assert_eq!(raw_a, "s");
    assert_eq!(raw_b, "s");
    let (ra, rb) = tokio::join!(history(&ca, &raw_a), history(&cb, &raw_b));
    assert!(ra.is_err());
    let rb = rb.unwrap();
    let recovered = history(&ca, &raw_a).await.unwrap();
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(16));
    assert!(emit(&Sink::new(tx.clone(), a.clone(), 100), 1, recovered));
    assert!(emit(&Sink::new(tx, b.clone(), 101), 2, rb));
    app.update();
    let replies = rndr_core::events::<Reply>(app.world());
    assert_eq!(replies.len(), 2);
    assert!(
        replies
            .iter()
            .any(|r| matches!(&r.update,Update::History(s,owner,..) if s==&ka&&owner==&a))
    );
    assert!(
        replies
            .iter()
            .any(|r| matches!(&r.update,Update::History(s,owner,..) if s==&kb&&owner==&b))
    );
    sa.join().unwrap();
    sb.join().unwrap();
}

use rndr_core::{App, FeedConfig};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

#[tokio::test]
async fn linked_execution_transport_uses_binding_not_requested_or_agent_session() {
    use crate::ui::collaboration::peers;
    let row = peers::tests::row();
    let authority = row.proposal.request.owner_session.authority_id.as_str();
    let selected = format!(
        "peer:{}",
        serde_json::to_string(&(&row.proposal.request.channel, &row.proposal.proposal_id)).unwrap()
    );
    let active = json!({"active":true,"turn":{"turn_id":"live","session_id":"execution","stream_url":"/v1/interactive/turn/live/stream","phase":"running","composer_handoff":false,"started_at":"2026-11-15T00:00:00Z"}});
    let (client, server) = fixture(vec![
        json_wire(
            "GET",
            "/v1/coordination/proposals?session_id=parent",
            json!({"proposals":[row],"next_cursor":"page two"}),
        ),
        json_wire(
            "GET",
            "/v1/coordination/proposals?session_id=parent&after=page%20two",
            json!({"proposals":[],"next_cursor":null}),
        ),
        json_wire("GET", "/v1/sessions/execution/active-turn", active.clone()),
        json_wire(
            "GET",
            "/v1/sessions/execution/history",
            json!({"session_id":"execution","authority_id":authority,"turns":[]}),
        ),
        json_wire("GET", "/v1/sessions/execution/active-turn", active),
    ]);
    let reading = peers::fetch(&client, "parent", authority, Some(&selected))
        .await
        .unwrap();
    assert_eq!(
        reading.stream(),
        Some((
            selected,
            "live".into(),
            "/v1/interactive/turn/live/stream".into()
        ))
    );
    server.join().unwrap();
}
#[tokio::test]
async fn linked_execution_transport_never_follows_foreign_or_unbound_sessions() {
    use crate::ui::collaboration::peers;
    for unbound in [false, true] {
        let mut row = peers::tests::row();
        let authority = row.proposal.request.owner_session.authority_id.to_string();
        let selected = format!(
            "peer:{}",
            serde_json::to_string(&(&row.proposal.request.channel, &row.proposal.proposal_id))
                .unwrap()
        );
        if unbound {
            row.binding = None;
        } else {
            row.binding.as_mut().unwrap().execution_session.authority_id =
                format!("auth_{}", "b".repeat(64)).parse().unwrap();
        }
        let (client, server) = fixture(vec![json_wire(
            "GET",
            "/v1/coordination/proposals?session_id=parent",
            json!({"proposals":[row],"next_cursor":null}),
        )]);
        assert!(
            peers::fetch(&client, "parent", &authority, Some(&selected))
                .await
                .unwrap()
                .stream()
                .is_none()
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn collaboration_reads_are_session_bound_and_changed_card_only() {
    let card = json!({"id":"worker","column":"in_flight","title":"Review","status_label":"running","created_at_utc":"2026-11-15T00:00:00Z","updated_at_utc":"2026-11-15T00:01:00Z"});
    let page = json!({"workspace_revision":1,"cards":[card.clone()]});
    let detail = json!({"card":card,"kind":"turn_worker","session_id":"parent","work_id":"worker","terminal":false,"live_output":"Working"});
    let path = "/v1/workspace/cards?session_id=parent&limit=100&include_terminal=true";
    let (client, server) = fixture(vec![
        json_wire("GET", path, page.clone()),
        json_wire("GET", "/v1/workspace/cards/worker", detail),
        json_wire("GET", path, page),
    ]);
    let rows = collaboration_transport::fetch(&client, "parent", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let known = vec![("worker".into(), rows[0].card.updated_at_utc.to_rfc3339())];
    assert!(
        collaboration_transport::fetch(&client, "parent", &known)
            .await
            .unwrap()
            .is_empty()
    );
    server.join().unwrap();
}

#[tokio::test]
async fn collaboration_transport_rejects_cross_session_transcript_identity() {
    let card = json!({"id":"worker","column":"in_flight","title":"Review","status_label":"running","created_at_utc":"2026-11-15T00:00:00Z","updated_at_utc":"2026-11-15T00:01:00Z"});
    let detail = json!({"card":card.clone(),"kind":"turn_worker","session_id":"parent","work_id":"worker","terminal":false,"worker_transcript":{"work_id":"worker","session_id":"other","parent_runtime_id":"native","execution_runtime_id":"native","task_prompt":"wrong conversation","steer_messages":[],"retention_note":""}});
    let (client, server) = fixture(vec![
        json_wire(
            "GET",
            "/v1/workspace/cards?session_id=parent&limit=100&include_terminal=true",
            json!({"workspace_revision":1,"cards":[card]}),
        ),
        json_wire("GET", "/v1/workspace/cards/worker", detail),
    ]);
    assert!(
        collaboration_transport::fetch(&client, "parent", &[])
            .await
            .unwrap_err()
            .contains("identity")
    );
    server.join().unwrap();
}

#[tokio::test]
async fn thread_reply_uses_exact_session_work_and_verified_queue_receipt() {
    let mut wire = json_wire(
        "POST",
        "/v1/sessions/parent%20room/workshop/steer",
        json!({"ok":true,"work_id":"worker","queued":1,"speaker_profile_id":"person"}),
    );
    wire.check = Some(|raw| {
        let body: Value = serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"work_id":"worker","message":"reply"}));
    });
    let (client, server) = fixture(vec![wire]);
    assert!(
        thread_reply(&client, "parent room", "worker", "reply")
            .await
            .is_ok()
    );
    server.join().unwrap();
}

#[tokio::test]
async fn thread_reply_unknown_delivery_is_redacted_and_never_replayed() {
    for body in [
        json!({"ok":true}),
        json!({"ok":true,"work_id":"other","queued":1,"speaker_profile_id":null}),
        json!({"ok":true,"work_id":"worker","queued":0,"speaker_profile_id":null}),
        json!({"ok":false,"error":"secret credential"}),
    ] {
        let (client, server) = fixture(vec![json_wire(
            "POST",
            "/v1/sessions/parent/workshop/steer",
            body,
        )]);
        let error = thread_reply(&client, "parent", "worker", "reply")
            .await
            .unwrap_err();
        assert!(error.contains("unconfirmed"));
        assert!(!error.contains("secret"));
        server.join().unwrap();
    }
    let mut wire = json_wire(
        "POST",
        "/v1/sessions/parent/workshop/steer",
        json!({"error":"secret"}),
    );
    wire.status = 500;
    let (client, server) = fixture(vec![wire]);
    assert!(
        !thread_reply(&client, "parent", "worker", "reply")
            .await
            .unwrap_err()
            .contains("secret")
    );
    server.join().unwrap();
}

#[tokio::test]
async fn thread_reply_preserves_generation_nonce_and_lower_session_routes() {
    let mut wires = vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
    ];
    for session in ["b", "a"] {
        wires.push(json_wire(
            "POST",
            &format!("/v1/sessions/{session}/workshop/steer"),
            json!({"ok":true,"work_id":"worker","queued":1,"speaker_profile_id":null}),
        ));
    }
    let (client, server) = fixture(wires);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    for (generation, session, nonce) in [(9, "b", 80), (2, "a", 81)] {
        commands
            .send(Request {
                generation,
                command: Command::ThreadReply {
                    session: session.into(),
                    work_id: "worker".into(),
                    message: "reply".into(),
                    nonce,
                },
            })
            .unwrap();
    }
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    for (generation, expected, expected_nonce) in [(9, "b", 80), (2, "a", 81)] {
        assert!(replies.iter().any(|r| r.generation == generation
            && matches!(&r.update,
            Update::ThreadReply { session, work_id, nonce, result: Ok(()) }
            if session == expected && work_id == "worker" && *nonce == expected_nonce)));
    }
    server.join().unwrap();
}

struct Wire {
    method: &'static str,
    path: String,
    status: u16,
    content_type: &'static str,
    body: String,
    check: Option<fn(&str)>,
}
fn json_wire(method: &'static str, path: &str, body: Value) -> Wire {
    Wire {
        method,
        path: path.into(),
        status: 200,
        content_type: "application/json",
        body: body.to_string(),
        check: None,
    }
}
fn fixture(wires: Vec<Wire>) -> (Arc<MedousaClient>, thread::JoinHandle<()>) {
    fixture_gated(wires, None)
}

fn fixture_gated(
    mut wires: Vec<Wire>,
    gate: Option<(
        &'static str,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    )>,
) -> (Arc<MedousaClient>, thread::JoinHandle<()>) {
    if wires.iter().any(|w| w.path == "/v1/models/catalog")
        && !wires.iter().any(|w| w.path == "/v1/runtime/tui-defaults")
    {
        // Optional startup settings read is independent of other metadata.
        let mut defaults = json_wire("GET", "/v1/runtime/tui-defaults", json!({}));
        defaults.status = 404;
        wires.push(defaults);
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut pending = wires;
        let mut gate = gate;
        let mut blocked_response = None;
        while !pending.is_empty() {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut socket = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!(
                        "missing fixture request {} {}: {e}",
                        pending[0].method, pending[0].path
                    ),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buffer = [0; 4096];
            let header_end = loop {
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
                if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
            };
            let header = String::from_utf8(raw[..header_end].to_vec()).unwrap();
            let length = header
                .lines()
                .find_map(|s| {
                    s.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|s| s.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            while raw.len() < header_end + length {
                let n = socket.read(&mut buffer).unwrap();
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
            }
            // Independent catalogs may arrive in any order. Match wire routes,
            // preserving same-route order (e.g. active/history reconciliation).
            let index = pending
                .iter()
                .position(|expected| {
                    header.starts_with(&format!("{} {} HTTP/1.1", expected.method, expected.path))
                })
                .unwrap_or_else(|| panic!("unexpected request: {header}"));
            let expected = pending.remove(index);
            if let Some(check) = expected.check {
                check(std::str::from_utf8(&raw).unwrap());
            }
            let release = if gate
                .as_ref()
                .is_some_and(|(path, _, _)| *path == expected.path)
            {
                gate.take().map(|(_, release, started)| {
                    started.send(()).unwrap();
                    release
                })
            } else {
                None
            };
            let gated = release.is_some();
            let respond = move || {
                if let Some(release) = release {
                    release
                        .recv_timeout(Duration::from_secs(5))
                        .expect("test must release gated response");
                }
                let result = write!(
                    socket,
                    "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    expected.status,
                    expected.content_type,
                    expected.body.len(),
                    expected.body
                );
                // Gated read-only work may be intentionally cancelled by newer
                // navigation or a mode mutation before its response is released.
                if !gated {
                    result.unwrap();
                }
            };
            // Keep accepting requests while a deliberately blocked endpoint waits.
            if gated {
                blocked_response = Some(thread::spawn(respond));
            } else {
                respond();
            }
        }
        if let Some(response) = blocked_response {
            response.join().unwrap();
        }
    });
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    (
        Arc::new(MedousaClient::with_transport(
            Arc::new(HttpTransport::with_client(http)),
            origin,
        )),
        handle,
    )
}
fn mode_body(effective: &str) -> Value {
    json!({"session_id":"s", "selected_mode":"general", "effective_mode":effective,
        "effective_source":"task", "revision":7})
}
fn mode_wire(effective: &str) -> Wire {
    json_wire("GET", "/v1/sessions/s/agent-mode", mode_body(effective))
}
fn registry_wire() -> Wire {
    json_wire(
        "GET",
        "/v1/agent-modes",
        json!({"modes":[
            {"mode":"general","label":"General","available":true},
            {"mode":"coder","label":"Coder","available":false,"unavailable_reason":"Fixture"}
        ]}),
    )
}
fn sse(seq: u64, event: Value) -> String {
    format!(
        "data: {}\n\n",
        json!({"schema_version":3,"turn_id":"t","seq":seq,"emitted_at_utc":"2026-11-07T00:00:00Z","event":event})
    )
}
fn active_body(active: bool) -> Value {
    if active {
        json!({"active":true,"turn":{"turn_id":"t","session_id":"s","stream_url":"/v1/interactive/turn/t/stream","phase":"running","composer_handoff":false,"started_at":"2026-11-07T00:00:00Z"}})
    } else {
        json!({"active":false})
    }
}
fn history_body(assistant: bool) -> Value {
    let authority = format!("auth_{}", "a".repeat(64));
    let cause = json!({"authority_id":authority,"session_id":"s","execution_id":"t"});
    let mut entries = vec![
        json!({"entry_id":format!("ent_{}", "b".repeat(32)),"entry_seq":1,"caused_by":cause,"content_digest":"sha256:user","role":"user","content":"unique user prose","timestamp":"2026-11-07T00:00:00Z","tool_names":[]}),
    ];
    if assistant {
        entries.push(json!({"entry_id":format!("ent_{}", "c".repeat(32)),"entry_seq":2,"caused_by":cause,"content_digest":"sha256:assistant","role":"assistant","content":"unique assistant prose","timestamp":"2026-11-07T00:00:01Z","tool_names":[]}));
    }
    json!({"authority_id":authority,"session_id":"s","turns":entries})
}
fn active_wire(active: bool) -> Wire {
    json_wire("GET", "/v1/sessions/s/active-turn", active_body(active))
}
fn history_wire(assistant: bool) -> Wire {
    json_wire("GET", "/v1/sessions/s/history", history_body(assistant))
}
#[tokio::test]
async fn completion_between_history_and_active_reads_retries_fresh_history() {
    let (client, server) = fixture(vec![
        active_wire(true),
        history_wire(false),
        active_wire(false),
        active_wire(false),
        history_wire(true),
        active_wire(false),
    ]);
    let Update::History(_, _, messages, None) = history(&client, "s").await.unwrap() else {
        panic!("stale history")
    };
    assert_eq!(
        pairs(&messages),
        vec![
            ("user".into(), "unique user prose".into()),
            ("assistant".into(), "unique assistant prose".into()),
        ]
    );
    server.join().unwrap();
}
#[tokio::test]
async fn continuous_activity_is_bounded_and_remains_uncertain() {
    let mut wires = vec![];
    for _ in 0..3 {
        wires.extend([active_wire(true), history_wire(false), active_wire(false)]);
    }
    let (client, server) = fixture(wires);
    assert!(matches!(
        history(&client, "s").await.unwrap(),
        Update::Failure(_)
    ));
    server.join().unwrap();
}
#[tokio::test]
async fn terminal_reconciliation_is_by_execution_not_ticket_cleanup() {
    // The terminal ticket may remain visible after durable history is ready.
    let (client, server) = fixture(vec![
        active_wire(true),
        history_wire(true),
        active_wire(true),
    ]);
    assert!(
        matches!(settled_history(&client, "s", "t", "unique assistant prose").await,
        Update::SettledHistory(_, _, _, turn, None) if turn == "t")
    );
    server.join().unwrap();
}

#[tokio::test]
async fn late_durable_history_is_retried_without_discarding_live_text() {
    let mut wires = vec![active_wire(false), history_wire(false), active_wire(false)];
    wires.extend([active_wire(false), history_wire(true), active_wire(false)]);
    let (client, server) = fixture(wires);
    assert!(matches!(
        settled_history(&client, "s", "t", "unique assistant prose").await,
        Update::SettledHistory(..)
    ));
    server.join().unwrap();
    let mut wires = vec![];
    for _ in 0..3 {
        wires.extend([active_wire(false), history_wire(false), active_wire(false)]);
    }
    let (client, server) = fixture(wires);
    assert!(
        matches!(settled_history(&client, "s", "t", "unique assistant prose").await,
        Update::Failure(message) if message.contains("not confirmed"))
    );
    server.join().unwrap();
}

#[tokio::test]
async fn newer_active_turn_is_followed_after_exact_terminal_history() {
    let mut newer = active_body(true);
    newer["turn"]["turn_id"] = json!("next");
    newer["turn"]["stream_url"] = json!("/v1/interactive/turn/next/stream");
    let completed = json!({"type":"turn_completed", "outcome":"completed", "aggregate_text":"unique assistant prose"});
    let next_completed =
        json!({"type":"turn_completed", "outcome":"completed", "aggregate_text":""});
    let (client, server) = fixture(vec![
        Wire {
            method: "GET",
            path: "/v1/interactive/turn/t/stream".into(),
            status: 200,
            content_type: "text/event-stream",
            check: None,
            body: sse(1, completed),
        },
        json_wire("GET", "/v1/sessions/s/active-turn", newer.clone()),
        history_wire(true),
        json_wire("GET", "/v1/sessions/s/active-turn", newer),
        mode_wire("general"),
        Wire {
            method: "GET",
            path: "/v1/interactive/turn/next/stream".into(),
            status: 200,
            content_type: "text/event-stream",
            check: None,
            body: sse(1, next_completed).replace("\"turn_id\":\"t\"", "\"turn_id\":\"next\""),
        },
        active_wire(false),
        history_wire(true),
        active_wire(false),
        mode_wire("general"),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    follow(
        client,
        "/v1/interactive/turn/t/stream".into(),
        tx,
        8,
        "s".into(),
    )
    .await;
    app.update();
    let replies = observed(&app);
    assert_eq!(replies.len(), 6);
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.update, Update::Failure(_)))
    );
    assert!(matches!(&replies[1].update,
        Update::SettledHistory(_, _, _, turn, Some(active)) if turn == "t" && active.turn_id == "next"));
    assert!(matches!(&replies[3].update, Update::Stream(e) if e.turn_id == "next"));
    assert!(matches!(&replies[4].update,
        Update::SettledHistory(_, _, _, turn, None) if turn == "next"));
    server.join().unwrap();
}

#[tokio::test]
async fn unrelated_or_partial_assistant_history_is_not_durable_confirmation() {
    let mut partial = history_body(true);
    partial["turns"][1]["content"] = json!("unique assistant");
    let mut unrelated = history_body(true);
    unrelated["turns"][1]["caused_by"]["execution_id"] = json!("old");
    let mut wires = vec![];
    for body in [partial, unrelated, history_body(true)] {
        wires.extend([
            active_wire(false),
            json_wire("GET", "/v1/sessions/s/history", body),
            active_wire(false),
        ]);
    }
    let (client, server) = fixture(wires);
    assert!(matches!(
        settled_history(&client, "s", "t", "unique assistant prose").await,
        Update::SettledHistory(..)
    ));
    server.join().unwrap();
}

#[tokio::test]
async fn catalog_uses_real_snake_case_record_and_is_read_only() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire(
            "GET",
            "/v1/models/catalog",
            json!({"freshness":{},"models":[{"provider":"mock","model_id":"test-only","display_name":"Fixture","input_modalities":["text"],"output_modalities":["text"]}]}),
        ),
        registry_wire(),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    assert!(matches!(&observed(&app)[1].update,
        Update::Models(models) if models == &vec![("mock".into(), "test-only".into())]));
    server.join().unwrap();
}
#[tokio::test]
async fn session_mode_mutation_uses_session_scope_and_server_effective_value() {
    let mut change = json_wire("PUT", "/v1/sessions/s/agent-mode", mode_body("teacher"));
    change.check = Some(|raw| {
        let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, json!({"mode":"coder", "scope":"session"}));
    });
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        change,
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 9,
            command: Command::SetMode("s".into(), AgentModeId::Coder),
        })
        .unwrap();
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert!(matches!(&replies[2].update, Update::Modes(modes)
        if modes == &vec![("general".into(), "General".into(), true), ("coder".into(), "Coder".into(), false)]));
    assert_eq!(replies[3].generation, 9);
    assert!(matches!(&replies[3].update, Update::Mode(value) if value == "teacher"));
    server.join().unwrap();
}

#[tokio::test]
async fn mode_errors_are_redacted_nonfatal_and_mutation_is_not_retried() {
    let mut get = json_wire(
        "GET",
        "/v1/sessions/s/agent-mode",
        json!({"error":"private diagnostic"}),
    );
    get.status = 401;
    let mut put = json_wire(
        "PUT",
        "/v1/sessions/s/agent-mode",
        json!({"error":"private diagnostic"}),
    );
    put.status = 409;
    let (client, server) = fixture(vec![get, put]);
    assert!(
        matches!(mode(&client, "s").await, Update::Notice(value) if !value.contains("private diagnostic"))
    );
    assert!(
        matches!(set_mode(&client, "s", AgentModeId::Coder).await, Update::Notice(value)
        if value.contains("outcome may be unknown") && !value.contains("private diagnostic"))
    );
    server.join().unwrap();
}

#[test]
fn connected_client_missing_auth_is_load_only_and_sanitized() {
    let temp = tempfile::tempdir().unwrap();
    let error = client("http://127.0.0.1:7419", temp.path())
        .err()
        .expect("missing auth must fail");
    assert!(error.contains("Local credential unavailable"));
    assert_eq!(
        std::fs::read_dir(temp.path()).unwrap().count(),
        0,
        "client must not provision credentials"
    );
    let error = client("http://user:fixture-secret@remote.invalid", temp.path())
        .err()
        .unwrap();
    assert!(!error.contains("fixture-secret"));
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

fn pairs(messages: &[Value]) -> Vec<(String, String)> {
    messages
        .iter()
        .map(|entry| {
            (
                entry["role"].as_str().unwrap().into(),
                entry["content"].as_str().unwrap().into(),
            )
        })
        .collect()
}

#[test]
fn streams_cannot_escape_local_api_origin() {
    assert!(stream_path("/v1/interactive/turn/t/stream", "http://127.0.0.1:9775").is_ok());
    for path in [
        "https://remote/stream",
        "//remote/stream",
        "/v1/../secret",
        "/v1/%2e%2e/secret",
        "/v1/stream?redirect=http://remote",
        "/v1/stream\\remote",
    ] {
        assert!(
            stream_path(path, "http://127.0.0.1:9775").is_err(),
            "{path}"
        );
    }
}

fn list_wire() -> Wire {
    json_wire("GET", "/v1/sessions?limit=100", json!({"sessions":[]}))
}

#[tokio::test]
async fn catalog_search_and_cursor_use_encoded_query_and_preserve_request_identity() {
    let (client, server) = fixture(vec![json_wire(
        "GET",
        "/v1/sessions?limit=100&q=hello%20world&cursor=opaque%2B%2F%3D",
        json!({"sessions":[
            {"session_id":"s", "display_name":"Named chat", "preview":"prose", "turns":1,"verification_runs":0}
        ], "next_cursor":"next"}),
    )]);
    assert!(
        matches!(sessions(&client, " hello world ", Some("opaque+/=")).await.unwrap(),
        Update::SessionsPage { query, rows, cursor, append: true, .. }
        if query == "hello world" && rows == vec![("s".into(), "Named chat".into())] && cursor.as_deref() == Some("next"))
    );
    server.join().unwrap();
}

#[tokio::test]
async fn fatal_stream_emits_failure_without_replacing_live_facts() {
    let (client, server) = fixture(vec![Wire {
        method: "GET",
        path: "/v1/interactive/turn/t/stream".into(),
        status: 200,
        content_type: "text/event-stream",
        check: None,
        body: sse(
            1,
            json!({"type":"content_append", "segment_id":"a", "text":"unsaved"}),
        ) + &sse(
            2,
            json!({"type":"turn_completed", "outcome":"fatal", "aggregate_text":"unsaved"}),
        ),
    }]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    follow(
        client,
        "/v1/interactive/turn/t/stream".into(),
        tx,
        7,
        "s".into(),
    )
    .await;
    app.update();
    let replies = observed(&app);
    assert_eq!(replies.len(), 3);
    assert!(replies.iter().all(|reply| reply.generation == 7));
    assert!(matches!(replies[0].update, Update::Stream(_)));
    assert!(matches!(replies[1].update, Update::Stream(_)));
    assert!(matches!(replies[2].update, Update::Failure(_)));
    server.join().unwrap();
}

#[tokio::test]
async fn terminal_stream_reconciles_canonical_history_and_mode() {
    let (client, server) = fixture(vec![
        Wire {
            method: "GET",
            path: "/v1/interactive/turn/t/stream".into(),
            status: 200,
            content_type: "text/event-stream",
            check: None,
            body: sse(
                1,
                json!({"type":"content_append", "segment_id":"a", "text":"unique assistant prose"}),
            ) + &sse(
                2,
                json!({"type":"turn_completed", "outcome":"completed", "aggregate_text":"unique assistant prose"}),
            ),
        },
        active_wire(false),
        history_wire(true),
        active_wire(false),
        mode_wire("general"),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    follow(
        client,
        "/v1/interactive/turn/t/stream".into(),
        tx,
        8,
        "s".into(),
    )
    .await;
    app.update();
    let replies = observed(&app);
    assert_eq!(replies.len(), 4);
    assert!(replies.iter().all(|reply| reply.generation == 8));
    assert!(
        matches!(&replies[2].update, Update::SettledHistory(id, _, messages, _, _)
        if id == "s" && pairs(messages).len() == 2)
    );
    assert!(matches!(&replies[3].update, Update::Mode(mode) if mode == "general"));
    server.join().unwrap();
}

#[tokio::test]
async fn lower_session_route_is_not_rejected_after_a_higher_route() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        json_wire("PUT", "/v1/sessions/b/agent-mode", mode_body("teacher")),
        json_wire("PUT", "/v1/sessions/a/agent-mode", mode_body("general")),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    for (generation, id, mode) in [
        (2, "b", AgentModeId::Teacher),
        (1, "a", AgentModeId::General),
    ] {
        commands
            .send(Request {
                generation,
                command: Command::SetMode(id.into(), mode),
            })
            .unwrap();
    }
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert!(
        replies
            .iter()
            .any(|r| r.generation == 2 && matches!(&r.update, Update::Mode(m) if m == "teacher"))
    );
    assert!(
        replies
            .iter()
            .any(|r| r.generation == 1 && matches!(&r.update, Update::Mode(m) if m == "general"))
    );
    server.join().unwrap();
}

#[tokio::test]
async fn list_uses_canonical_titles_and_preview_fallback() {
    let (client, server) = fixture(vec![json_wire(
        "GET",
        "/v1/sessions?limit=100",
        json!({"sessions":[
            {"session_id":"s", "display_name":"Title", "preview":"prose", "turns":1, "verification_runs":0},
            {"session_id":"t", "preview":"Fallback", "turns":1, "verification_runs":0},
            {"session_id":"u", "display_name":"   ", "preview":"", "turns":0, "verification_runs":0}
        ]}),
    )]);
    assert!(
        matches!(sessions(&client, "  ", None).await.unwrap(), Update::SessionsPage {rows, append: false, query, cursor: None, ..}
        if query.is_empty() && rows == vec![("s".into(), "Title".into()), ("t".into(), "Fallback".into()), ("u".into(), "u".into())])
    );
    server.join().unwrap();
}

#[tokio::test]
async fn startup_lists_generation_zero_even_when_model_catalog_fails() {
    let mut broken = json_wire("GET", "/v1/models/catalog", json!({"error":"private"}));
    broken.status = 503;
    let (client, server) = fixture(vec![list_wire(), broken, registry_wire()]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert_eq!(replies[0].generation, 0);
    assert!(
        matches!(&replies[0].update, Update::SessionsPage { query, append: false, .. } if query.is_empty())
    );
    assert!(
        matches!(&replies[1].update, Update::Notice(s) if !s.contains("existing app") && !s.contains("private"))
    );
    server.join().unwrap();
}

#[tokio::test]
async fn rename_delete_and_search_preserve_routes_and_do_not_replay_mutations() {
    let mut rename = json_wire(
        "PUT",
        "/v1/sessions/s/name",
        json!({"session_id":"s","display_name":"Canonical title"}),
    );
    rename.check = Some(|raw| {
        let value: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(value, json!({"display_name":"Requested title"}));
    });
    let mut delete = json_wire(
        "DELETE",
        "/v1/sessions/s?purge_memory=false",
        json!({"error":"private diagnostic"}),
    );
    delete.status = 503;
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        rename,
        json_wire(
            "GET",
            "/v1/sessions?limit=100&q=other",
            json!({"sessions":[]}),
        ),
        delete,
        json_wire(
            "PUT",
            "/v1/sessions/background/name",
            json!({"session_id":"background","display_name":"Background title"}),
        ),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    for (generation, command) in [
        (
            2,
            Command::Rename {
                session: "s".into(),
                title: "Requested title".into(),
            },
        ),
        (99, Command::List("other".into())),
        (2, Command::Delete("s".into())),
        (
            1,
            Command::Rename {
                session: "background".into(),
                title: "Background title".into(),
            },
        ),
    ] {
        commands
            .send(Request {
                generation,
                command,
            })
            .unwrap();
    }
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert!(
        matches!(&replies[3].update, Update::Renamed {session,title} if session == "s" && title == "Canonical title")
    );
    assert_eq!(replies[4].generation, 99);
    assert!(
        matches!(&replies[5].update, Update::Notice(message) if message.contains("outcome may be unknown") && !message.contains("private"))
    );
    assert_eq!(replies.len(), 7);
    assert!(
        replies[6].generation == 1
            && matches!(&replies[6].update, Update::Renamed {session, ..} if session == "background")
    );
    server.join().unwrap();
}

#[tokio::test]
async fn delete_success_is_only_reported_for_complete_deletion() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        json_wire(
            "DELETE",
            "/v1/sessions/s?purge_memory=false",
            json!({
                "session_id":"s", "status":"complete", "deleted":true, "locus_purged":false,
                "locus_nodes_deleted":0,"cancelled_active_turn":false
            }),
        ),
        json_wire(
            "DELETE",
            "/v1/sessions/t?purge_memory=false",
            json!({
                "session_id":"t", "status":"retryable_partial", "deleted":false, "locus_purged":false,
                "locus_nodes_deleted":0,"cancelled_active_turn":false
            }),
        ),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    for id in ["s", "t"] {
        commands
            .send(Request {
                generation: 2,
                command: Command::Delete(id.into()),
            })
            .unwrap();
    }
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert!(matches!(&replies[3].update, Update::Deleted(id) if id == "s"));
    assert!(matches!(&replies[4].update, Update::Notice(s) if s.contains("not complete")));
    server.join().unwrap();
}

#[tokio::test]
async fn fork_freezes_committed_range_and_unknown_derivation_is_not_replayed() {
    let mut derive = json_wire("POST", "/v1/sessions/derive", json!({"error":"private"}));
    derive.status = 503;
    derive.check = Some(|raw| {
        assert!(
            raw.to_ascii_lowercase()
                .contains("idempotency-key: native-fork-")
        );
        let v: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(v["intent"], "fork");
        assert_eq!(v["sources"][0]["session"]["session_id"], "s");
        assert_eq!(v["sources"][0]["through_entry_seq"], 2);
        assert_eq!(v["target"]["catalog"], "single");
    });
    let (client, server) = fixture(vec![history_wire(true), derive]);
    assert!(fork(&client, "s").await.is_err());
    server.join().unwrap();
}

#[tokio::test]
async fn unknown_admission_never_emits_admitted_or_replays_prompt_and_can_reload() {
    let mut admission = json_wire(
        "POST",
        "/v1/interactive/turn",
        json!({"error":"private diagnostic"}),
    );
    admission.status = 503;
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        admission,
        active_wire(false),
        history_wire(false),
        active_wire(false),
        mode_wire("general"),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    let request: InteractiveTurnRequest = serde_json::from_value(json!({
        "session_id":"s","prompt":"retain this draft","persist_user_turn":true,
        "response_depth_mode":"normal","provider":"fixture","model":"fixture","stage_routing":medousa_types::StageRoutingMatrix::default_for("fixture", "fixture")
    }))
    .unwrap();
    commands
        .send(Request {
            generation: 1,
            command: Command::Send(Box::new(request)),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    let mut failure = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(5)).await;
        app.update();
        let replies = observed(&app);
        assert!(
            !replies
                .iter()
                .any(|r| matches!(r.update, Update::Admitted(_, _)))
        );
        if replies.iter().any(|r| matches!(&r.update, Update::Failure(s) if s.contains("outcome may be unknown") && !s.contains("private"))) {
            failure = true;
            break;
        }
    }
    assert!(failure, "unknown admission not reported");
    commands
        .send(Request {
            generation: 2,
            command: Command::Open("s".into()),
        })
        .unwrap();
    drop(commands);
    task.await.unwrap();
    app.update();
    assert!(
        observed(&app)
            .iter()
            .any(|r| matches!(r.update, Update::History(_, _, _, None)))
    );
    server.join().unwrap();
}

#[tokio::test]
async fn paging_keeps_search_query_even_with_same_view_generation() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        json_wire(
            "GET",
            "/v1/sessions?limit=100&q=first",
            json!({"sessions":[],"next_cursor":"page2"}),
        ),
        json_wire(
            "GET",
            "/v1/sessions?limit=100&q=second",
            json!({"sessions":[]}),
        ),
        json_wire(
            "GET",
            "/v1/sessions?limit=100&q=first&cursor=page2",
            json!({"sessions":[]}),
        ),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    for command in [
        Command::List("first".into()),
        Command::List("second".into()),
        Command::More {
            query: "first".into(),
            cursor: "page2".into(),
        },
    ] {
        commands
            .send(Request {
                generation: 7,
                command,
            })
            .unwrap();
    }
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    let replies = observed(&app);
    assert!(replies[3..].iter().all(|r| r.generation == 7));
    assert!(
        matches!(&replies[3].update, Update::SessionsPage {query, cursor:Some(c),append:false,..} if query == "first" && c == "page2")
    );
    assert!(
        matches!(&replies[4].update, Update::SessionsPage {query,append:false,..} if query == "second")
    );
    assert!(
        matches!(&replies[5].update, Update::SessionsPage {query,append:true,..} if query == "first")
    );
    server.join().unwrap();
}

fn admission_wire(turn: &str) -> Wire {
    json_wire(
        "POST",
        "/v1/interactive/turn",
        json!({
            "turn_id":turn,"accepted_at_utc":"2026-11-07T00:00:00Z",
            "stream_url":format!("/v1/interactive/turn/{turn}/stream"),
            "stream_ready":true,"fallback_to_local":false
        }),
    )
}
fn stream_wire(turn: &str, outcome: &str) -> Wire {
    Wire {
        method: "GET",
        path: format!("/v1/interactive/turn/{turn}/stream"),
        status: 200,
        content_type: "text/event-stream",
        check: None,
        body: sse(
            1,
            json!({"type":"turn_completed","outcome":outcome,"aggregate_text":"done"}),
        )
        .replace("\"turn_id\":\"t\"", &format!("\"turn_id\":\"{turn}\"")),
    }
}
fn send_command(session: &str) -> Command {
    Command::Send(Box::new(
        serde_json::from_value(json!({
            "session_id":session,"prompt":"fixture draft","persist_user_turn":true,
            "response_depth_mode":"normal","provider":"fixture","model":"fixture",
            "stage_routing":medousa_types::StageRoutingMatrix::default_for("fixture", "fixture")
        }))
        .unwrap(),
    ))
}
fn open_wires(session: &str, active: bool) -> Vec<Wire> {
    let mut wires = vec![
        active_wire(active),
        history_wire(false),
        active_wire(active),
        mode_wire("general"),
    ];
    for wire in &mut wires {
        wire.path = wire
            .path
            .replace("/sessions/s/", &format!("/sessions/{session}/"));
        wire.body = wire.body.replace(
            "\"session_id\":\"s\"",
            &format!("\"session_id\":\"{session}\""),
        );
    }
    wires
}
async fn collect_until(
    app: &mut App,
    replies: &mut Vec<Reply>,
    predicate: impl Fn(&[Reply]) -> bool,
) {
    for _ in 0..400 {
        tokio::time::sleep(Duration::from_millis(5)).await;
        app.update();
        replies.extend(observed(app).into_iter().cloned());
        if predicate(replies) {
            return;
        }
    }
    panic!("expected backend replies did not arrive");
}

#[tokio::test]
async fn opening_other_and_same_session_preserves_follow_and_allows_parallel_send() {
    let (release, wait) = std::sync::mpsc::channel();
    let (started, requested) = std::sync::mpsc::channel();
    let mut wires = vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
    ];
    wires.extend(open_wires("s", true));
    wires.push(stream_wire("t", "completed"));
    wires.extend(open_wires("b", false));
    wires.extend(open_wires("s", true));
    wires.push(admission_wire("tb"));
    wires.push(stream_wire("tb", "fatal"));
    // Settlement confirms the exact prose emitted by stream_wire, not the
    // unrelated assistant text used by the generic history fixture.
    let mut settled = history_wire(true);
    settled.body = settled.body.replace("unique assistant prose", "done");
    wires.extend([
        active_wire(false),
        settled,
        active_wire(false),
        mode_wire("teacher"),
    ]);
    let (client, server) = fixture_gated(
        wires,
        Some(("/v1/interactive/turn/t/stream", wait, started)),
    );
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(128));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 1,
            command: Command::Open("s".into()),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    let mut replies = vec![];
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| r.generation == 1 && matches!(r.update, Update::Mode(_)))
    })
    .await;
    assert!(requested.recv_timeout(Duration::from_secs(1)).is_ok());
    // Opening B and reopening A must neither abort A nor create a second SSE
    // request. The fixture has exactly one stream response for A.
    for (generation, command) in [
        (2, Command::Open("b".into())),
        (1, Command::Open("s".into())),
        (1, send_command("s")),
        (2, send_command("b")),
    ] {
        commands
            .send(Request {
                generation,
                command,
            })
            .unwrap();
    }
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| r.generation == 2 && matches!(r.update, Update::Failure(_)))
    })
    .await;
    assert!(replies.iter().any(|r| r.generation == 1
        && matches!(&r.update, Update::Notice(n) if n.contains("already active"))));
    assert!(
        replies.iter().any(
            |r| r.generation == 2 && matches!(&r.update, Update::Admitted(id, _) if id == "tb")
        )
    );
    release.send(()).unwrap();
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| r.generation == 1 && matches!(&r.update, Update::Mode(m) if m == "teacher"))
    })
    .await;
    assert!(
        replies.iter().any(|r| r.generation == 1
            && matches!(&r.update, Update::SettledHistory(id, ..) if id == "s"))
    );
    assert!(
        replies.iter().any(
            |r| r.generation == 1 && matches!(&r.update, Update::Stream(e) if e.turn_id == "t")
        )
    );
    assert!(
        !replies.iter().any(
            |r| r.generation == 2 && matches!(&r.update, Update::Stream(e) if e.turn_id == "t")
        )
    );
    drop(commands);
    task.await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn pending_admission_survives_navigation_and_does_not_block_another_session() {
    let (release, wait) = std::sync::mpsc::channel();
    let (started, requested) = std::sync::mpsc::channel();
    let mut wires = vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        admission_wire("t"),
        stream_wire("t", "fatal"),
    ];
    wires.extend(open_wires("b", false));
    wires.extend([admission_wire("tb"), stream_wire("tb", "fatal")]);
    let (client, server) = fixture_gated(wires, Some(("/v1/interactive/turn", wait, started)));
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(128));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 1,
            command: send_command("s"),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    // Let the runtime dispatch A's POST, without blocking its single test thread.
    for _ in 0..200 {
        if requested.try_recv().is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    commands
        .send(Request {
            generation: 2,
            command: Command::Open("b".into()),
        })
        .unwrap();
    commands
        .send(Request {
            generation: 1,
            command: send_command("s"),
        })
        .unwrap();
    commands
        .send(Request {
            generation: 2,
            command: send_command("b"),
        })
        .unwrap();
    let mut replies = vec![];
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| r.generation == 2 && matches!(r.update, Update::Failure(_)))
    })
    .await;
    assert!(
        !replies
            .iter()
            .any(|r| r.generation == 1 && matches!(r.update, Update::Admitted(_, _)))
    );
    assert!(replies.iter().any(|r| r.generation == 1
        && matches!(&r.update, Update::Notice(n) if n.contains("already active"))));
    release.send(()).unwrap();
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| r.generation == 1 && matches!(r.update, Update::Failure(_)))
    })
    .await;
    assert!(replies.iter().any(|r| r.generation == 1 && matches!(&r.update, Update::Admitted(id, _) if id == "t")));
    drop(commands);
    task.await.unwrap();
    server.join().unwrap();
}

// Startup catalogs are deliberately unordered; only normalize them for older
// assertions about subsequent serialized mutation replies.
fn observed(app: &App) -> Vec<&Reply> {
    let mut replies: Vec<_> = rndr_core::events::<Reply>(app.world())
        .iter()
        .filter(|r| !matches!(r.update, Update::Defaults(_)))
        .collect();
    replies.sort_by_key(|r| {
        if r.generation != 0 {
            return 3;
        }
        match r.update {
            Update::SessionsPage { .. } => 0,
            Update::Modes(_) => 2,
            _ => 1,
        }
    });
    replies
}

#[tokio::test]
async fn blocked_model_catalog_does_not_gate_navigation_or_other_catalogs() {
    let (release, wait) = std::sync::mpsc::channel();
    let (started, requested) = std::sync::mpsc::channel();
    let (client, server) = fixture_gated(
        vec![
            list_wire(),
            json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
            registry_wire(),
            active_wire(false),
            history_wire(true),
            active_wire(false),
            mode_wire("general"),
        ],
        Some(("/v1/models/catalog", wait, started)),
    );
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 3,
            command: Command::Open("s".into()),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    let mut loaded = false;
    let mut sessions = false;
    let mut modes = false;
    let mut model_requested = false;
    for _ in 0..200 {
        model_requested |= requested.try_recv().is_ok();
        tokio::time::sleep(Duration::from_millis(5)).await;
        app.update();
        for reply in observed(&app) {
            loaded |=
                matches!(reply.update, Update::History(_, _, _, None)) && reply.generation == 3;
            sessions |= matches!(reply.update, Update::SessionsPage { .. });
            modes |= matches!(reply.update, Update::Modes(_));
            assert!(
                !matches!(reply.update, Update::Models(_)),
                "blocked response escaped gate"
            );
        }
        if loaded && sessions && modes && model_requested {
            break;
        }
    }
    // Release even on failure so the fixture cannot hang in teardown.
    release.send(()).unwrap();
    drop(commands);
    task.await.unwrap();
    server.join().unwrap();
    assert!(
        loaded && sessions && modes && model_requested,
        "history, sessions and modes must load while model response is blocked"
    );
}

#[tokio::test]
async fn blocked_session_mode_does_not_gate_or_overwrite_same_generation_mutation() {
    let (release, wait) = std::sync::mpsc::channel();
    let (started, requested) = std::sync::mpsc::channel();
    let (client, server) = fixture_gated(
        vec![
            list_wire(),
            json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
            registry_wire(),
            active_wire(false),
            history_wire(true),
            active_wire(false),
            mode_wire("general"),
            json_wire("PUT", "/v1/sessions/s/agent-mode", mode_body("teacher")),
        ],
        Some(("/v1/sessions/s/agent-mode", wait, started)),
    );
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 1,
            command: Command::Open("s".into()),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    let mut history_loaded = false;
    let mut mode_requested = false;
    for _ in 0..200 {
        mode_requested |= requested.try_recv().is_ok();
        tokio::time::sleep(Duration::from_millis(5)).await;
        app.update();
        if observed(&app)
            .iter()
            .any(|r| matches!(r.update, Update::History(_, _, _, _)))
        {
            history_loaded = true;
        }
        if history_loaded && mode_requested {
            break;
        }
    }
    commands
        .send(Request {
            generation: 1,
            command: Command::SetMode("s".into(), AgentModeId::Teacher),
        })
        .unwrap();
    let mut mutation_finished = false;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(5)).await;
        app.update();
        if observed(&app)
            .iter()
            .any(|r| r.generation == 1 && matches!(&r.update, Update::Mode(m) if m == "teacher"))
        {
            mutation_finished = true;
            break;
        }
    }
    release.send(()).unwrap();
    drop(commands);
    task.await.unwrap();
    app.update();
    assert!(
        !observed(&app)
            .iter()
            .any(|r| matches!(&r.update, Update::Mode(m) if m == "general")),
        "cancelled metadata must not overwrite the newer mutation"
    );
    server.join().unwrap();
    assert!(
        history_loaded && mode_requested && mutation_finished,
        "session metadata must not block commands"
    );
}

#[test]
fn daemon_absolute_stream_urls_are_local_only() {
    let origin = "http://127.0.0.1:9775";
    assert_eq!(
        stream_path("http://127.0.0.1:9775/v1/interactive/turn/t/stream", origin),
        Ok("/v1/interactive/turn/t/stream")
    );
    for path in [
        "http://127.0.0.1:9776/v1/stream",
        "http://127.0.0.1:9775.evil/v1/stream",
        "http://127.0.0.1:9775@evil/v1/stream",
        "http://127.0.0.1:9775/v1/../secret",
    ] {
        assert!(stream_path(path, origin).is_err(), "{path}");
    }
}

#[test]
fn advertised_lan_stream_is_rebased_without_following_its_host() {
    assert_eq!(
        stream_path(
            "http://10.27.27.180:7419/v1/interactive/turn/daemon-turn-abcd/stream",
            "http://127.0.0.1:7419"
        ),
        Ok("/v1/interactive/turn/daemon-turn-abcd/stream")
    );
    for path in [
        "http://remote/v1/interactive/turn/../stream",
        "http://remote/v1/interactive/turn/%61/stream",
        "http://remote/v1/interactive/turn/a/stream?token=x",
        "http://remote/v1/interactive/turn/a/stream#x",
    ] {
        assert!(stream_path(path, "http://127.0.0.1:7419").is_err());
    }
}

#[tokio::test]
async fn idle_refresh_discovers_callback_after_original_stream_is_gone() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        // No Open or old follow is alive: a much later callback owns this ticket.
        active_wire(true),
        history_wire(false),
        active_wire(true),
        Wire {
            method: "GET",
            path: "/v1/interactive/turn/t/stream".into(),
            status: 200,
            content_type: "text/event-stream",
            check: None,
            body: sse(
                1,
                json!({"type":"turn_completed", "outcome":"completed", "aggregate_text":""}),
            ),
        },
        active_wire(false),
        history_wire(true),
        active_wire(false),
        mode_wire("general"),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(64));
    let (commands, rx) = mpsc::unbounded_channel();
    commands
        .send(Request {
            generation: 7,
            command: Command::Refresh("s".into(), 42),
        })
        .unwrap();
    let task = tokio::spawn(serve(client, rx, tx));
    let mut replies = vec![];
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| matches!(r.update, Update::IdleHistory { .. }))
    })
    .await;
    let active = replies
        .iter()
        .find_map(|r| match &r.update {
            Update::IdleHistory {
                snapshot: Some((_, _, Some(turn))),
                ..
            } => Some(turn.clone()),
            _ => None,
        })
        .unwrap();
    commands
        .send(Request {
            generation: 7,
            command: Command::Attach("s".into(), active),
        })
        .unwrap();
    collect_until(&mut app, &mut replies, |rs| {
        rs.iter()
            .any(|r| matches!(r.update, Update::SettledHistory(..)))
    })
    .await;
    assert!(replies.iter().any(|r| r.generation == 7
        && matches!(&r.update,
        Update::IdleHistory { session, revision: 42, snapshot: Some((_, _, Some(turn))) }
            if session == "s" && turn.turn_id == "t")));
    assert!(
        replies
            .iter()
            .any(|r| matches!(&r.update, Update::Stream(e) if e.turn_id == "t"))
    );
    drop(commands);
    task.await.unwrap();
    server.join().unwrap();
}

#[tokio::test]
async fn startup_reads_saved_chat_defaults_from_owning_workshop() {
    let (client, server) = fixture(vec![
        list_wire(),
        json_wire("GET", "/v1/models/catalog", json!({"models":[]})),
        registry_wire(),
        json_wire(
            "GET",
            "/v1/runtime/tui-defaults",
            json!({
                "provider":"preferred", "model":"saved", "response_depth_mode":"deep",
                "reasoning_effort":"high"
            }),
        ),
    ]);
    let mut app = App::new();
    let (_feed, tx) = feed::open::<Reply>(app.world_mut(), FeedConfig::queue(32));
    let (commands, rx) = mpsc::unbounded_channel();
    drop(commands);
    serve(client, rx, tx).await;
    app.update();
    assert!(rndr_core::events::<Reply>(app.world()).iter().any(|r| matches!(
        &r.update, Update::Defaults(d) if d.provider.as_deref() == Some("preferred")
            && d.model.as_deref() == Some("saved") && d.response_depth_mode.as_deref() == Some("deep")
            && d.reasoning_effort.as_deref() == Some("high")
    )));
    server.join().unwrap();
}

#[tokio::test]
async fn new_chat_applies_selected_mode_before_publishing_history() {
    for selected in [AgentModeId::Assistant, AgentModeId::Teacher] {
        let mut change = json_wire(
            "PUT",
            "/v1/sessions/s/agent-mode",
            mode_body(selected.as_str()),
        );
        change.check = Some(|raw| {
            let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["scope"], "session");
            assert!(body["mode"] == "assistant" || body["mode"] == "teacher");
        });
        let (client, server) = fixture(vec![
            json_wire(
                "POST",
                "/v1/sessions",
                json!({"authority_id":format!("auth_{}", "a".repeat(64)), "session_id":"s", "catalog":"single"}),
            ),
            change,
            active_wire(false),
            history_wire(false),
            active_wire(false),
        ]);
        assert!(
            matches!(create_chat(&client, selected).await.unwrap(), Update::History(id, _, _, None) if id == "s")
        );
        server.join().unwrap();
    }
}
#[tokio::test]
async fn new_chat_mode_failure_never_publishes_sendable_history() {
    let mut change = json_wire(
        "PUT",
        "/v1/sessions/s/agent-mode",
        json!({"error":"unavailable"}),
    );
    change.status = 409;
    let (client, server) = fixture(vec![
        json_wire(
            "POST",
            "/v1/sessions",
            json!({"authority_id":format!("auth_{}", "a".repeat(64)), "session_id":"s", "catalog":"single"}),
        ),
        change,
    ]);
    assert!(create_chat(&client, AgentModeId::Assistant).await.is_err());
    server.join().unwrap();
}

#[tokio::test]
async fn composer_project_creates_and_persists_binding_without_dispatch() {
    let repo = json!({"repo_id":"repo","path":"/workshop/project","display_name":"Project",
        "current_branch":"main","suggested_base_ref":"main","has_commits":true,
        "existing_projects":[],"state_explanation":"Ready"});
    let mut start = json_wire(
        "POST",
        "/v1/forge/items/start",
        json!({"id":"work-1","title":"Fix issue",
        "state":"ready","workspace_mode":"isolated","workspace_present":true,
        "allowed_actions":{"provision":{"allowed":false}}}),
    );
    start.check = Some(|body| {
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["repo_path"], "/workshop/project");
        assert_eq!(body["workspace_mode"], "isolated");
        assert_eq!(body["request_key"], "create-1");
    });
    let mut put = json_wire(
        "PUT",
        "/v1/sessions/s/code-binding",
        json!({"session_id":"s",
        "work_id":"work-1","repo_id":"repo","execution_runtime_id":"runtime"}),
    );
    put.check = Some(|body| {
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(
            body,
            json!({"work_id":"work-1","repo_id":"repo","execution_runtime_id":"runtime"})
        );
    });
    let (client, server) = fixture(vec![
        active_wire(false),
        json_wire(
            "GET",
            "/v1/execution-targets",
            json!({"parent_runtime_id":"runtime"}),
        ),
        json_wire("POST", "/v1/forge/repositories/inspect", repo.clone()),
        start,
        put,
    ]);
    let result = project::run(
        &client,
        "s",
        project::Action::Create {
            repository: serde_json::from_value(repo).unwrap(),
            input: project::Creation {
                title: "Fix issue".into(),
                brief: "Fix issue".into(),
                repo_path: "/workshop/project".into(),
                base_ref: "main".into(),
                workspace_mode: project::WorkspaceMode::Isolated,
                request_key: "create-1".into(),
            },
            acknowledge_existing: false,
        },
    )
    .await
    .unwrap();
    assert!(matches!(result, project::Reading::Binding(binding)
        if binding.saved.work_id.as_deref() == Some("work-1")));
    server.join().unwrap();
}

#[tokio::test]
async fn composer_project_refuses_active_session_mutation() {
    let (client, server) = fixture(vec![active_wire(true)]);
    let result = project::run(&client, "s", project::Action::Clear).await;
    assert!(matches!(result, Err(message) if message.contains("active turn")));
    server.join().unwrap();
}
