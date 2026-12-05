use super::*;
use medousa_sdk::HttpTransport;
use rndr_core::motion::Prop;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
fn review() -> Value {
    json!({"work_id":"work","title":"Review terminal lifecycle","state":"sealed","human_phase":"review","attempt_id":"attempt","attempt_seq":2,"evidence_id":"evidence","evidence_digest":"digest","baseline_oid":"base","sealed_head_oid":"head","changed_files":[{"path":"src/main.rs","lines_added":1,"lines_removed":1}],"allowed_actions":{"review":{"allowed":true},"apply":{"allowed":true}},"synthesis":{"outcome":"Persistent workshop terminal sessions, with explicit reconnect and new shell controls.","status":"ready_for_review","status_summary":"The requested terminal integration is ready for review.","risk":"medium","risk_summary":"Changes touch session ownership and terminal input handling.","verification":{"label":"Native regression suite","success":true,"exit_code":0,"command":["cargo","test"]},"issues":[],"recommended_next_action":"Inspect the sealed changes, then approve or request changes."},"candidates":[{"attempt_id":"attempt","attempt_seq":2},{"attempt_id":"older","attempt_seq":1}],"decision":{"id":"decision"},"comments":[]})
}
fn diff() -> Value {
    json!({"work_id":"work","attempt_id":"attempt","path":"src/main.rs","baseline_oid":"base","reviewed_oid":"head","hunks":[{"old_start":1,"old_count":1,"new_start":1,"new_count":1,"lines":[{"kind":"deletion","old_line":1,"new_line":null,"content":"old text\n"},{"kind":"addition","old_line":null,"new_line":1,"content":"new text\n"}]}]})
}
fn world() -> World {
    let mut app = App::new();
    app.add_plugin(rndr_ui::UiPlugin);
    let mut w = std::mem::take(app.world_mut());
    let p = w.spawn((Layout {
        width: Size::Px(1100.),
        height: Size::Px(800.),
        ..Layout::column()
    },));
    mount(&mut w, p);
    w
}
fn seeded() -> World {
    let mut w = world();
    let s = w.resource_mut::<State>().unwrap();
    s.work = Some("work".into());
    s.review = review();
    s.redraw = true;
    sync(&mut w);
    w
}
fn act(w: &mut World, a: Action) {
    w.resource_mut::<State>().unwrap().actions.insert(7, a);
    assert!(action(w, &HostIntent::Command(7)));
}
fn body(w: &mut World, text: &str) {
    let e = w.resource::<State>().unwrap().body.unwrap();
    w.get_mut::<Label>(e).unwrap().text = text.into();
}
fn read_command(serial: u64, work: &str) -> Command {
    Command {
        serial,
        kind: Kind::Review {
            work: work.into(),
            attempt: None,
        },
    }
}
#[test]
fn approval_fails_closed_for_missing_or_blocked_evidence() {
    let good = review();
    assert!(approvable(&good));
    for path in [
        "evidence_id",
        "evidence_digest",
        "attempt_id",
        "sealed_head_oid",
        "baseline_oid",
    ] {
        let mut v = good.clone();
        v[path] = Value::Null;
        assert!(!approvable(&v), "{path}");
    }
    for key in ["truncated", "base_advanced"] {
        let mut v = good.clone();
        v[key] = true.into();
        assert!(!approvable(&v));
    }
    let mut v = good.clone();
    v["synthesis"]["issues"] = json!([{"blocks_approval":true}]);
    assert!(!approvable(&v));
    v = good.clone();
    v["synthesis"]["verification"]["success"] = false.into();
    assert!(!approvable(&v));
    v = good.clone();
    v["policy"] = json!({"violations":["unsafe"]});
    assert!(!approvable(&v));
    v = good.clone();
    v["allowed_actions"]["review"]["allowed"] = false.into();
    assert!(!approvable(&v));
    v = good;
    v["changed_files"] = json!([]);
    assert!(!approvable(&v));
}
#[test]
fn delayed_review_and_file_cannot_replace_new_selection() {
    let mut w = seeded();
    let s = w.resource_mut::<State>().unwrap();
    s.read_pending = Some(11);
    s.work = Some("other".into());
    apply(
        &mut w,
        Update {
            command: read_command(10, "work"),
            result: Ok(review()),
        },
    );
    assert_eq!(
        w.resource::<State>().unwrap().work.as_deref(),
        Some("other")
    );
    assert_eq!(w.resource::<State>().unwrap().read_pending, Some(11));
    let r = revision(&review()).unwrap();
    let s = w.resource_mut::<State>().unwrap();
    s.file = Some(("another.rs".into(), Value::Null));
    s.file_pending = Some(12);
    apply(
        &mut w,
        Update {
            command: Command {
                serial: 12,
                kind: Kind::File {
                    revision: r,
                    path: "src/main.rs".into(),
                },
            },
            result: Ok(diff()),
        },
    );
    assert_eq!(
        w.resource::<State>().unwrap().file.as_ref().unwrap().0,
        "another.rs"
    );
    assert!(
        w.resource::<State>()
            .unwrap()
            .file
            .as_ref()
            .unwrap()
            .1
            .is_null()
    );
}
#[test]
fn diff_identity_and_markers_are_exact() {
    let r = revision(&review()).unwrap();
    assert!(file_matches(&diff(), &r, "src/main.rs"));
    for key in [
        "work_id",
        "attempt_id",
        "path",
        "baseline_oid",
        "reviewed_oid",
    ] {
        let mut v = diff();
        v[key] = "different".into();
        assert!(!file_matches(&v, &r, "src/main.rs"));
    }
    let (rows, _) = crate::diff_presentation::rows(&World::new(), &diff());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].marker, rndr_ui::diff::DiffMarker::Removed);
    assert_eq!(rows[2].marker, rndr_ui::diff::DiffMarker::Added);
}
#[test]
fn explicit_confirmation_and_unknown_write_never_replay() {
    let mut w = seeded();
    body(&mut w, "Looks good");
    act(&mut w, Action::Approve);
    assert!(take_commands(&mut w).is_empty());
    act(&mut w, Action::Confirm);
    let mut commands = take_commands(&mut w);
    assert_eq!(commands.len(), 1);
    let c = commands.remove(0);
    let Kind::Mutate {
        revision: r,
        mutation: Mutation::Approve { rationale, .. },
    } = &c.kind
    else {
        panic!()
    };
    assert_eq!(r.digest, "digest");
    assert_eq!(rationale, "Looks good");
    act(&mut w, Action::Confirm);
    assert!(take_commands(&mut w).is_empty());
    apply(
        &mut w,
        Update {
            command: c,
            result: Err("Delivery unknown".into()),
        },
    );
    assert!(w.resource::<State>().unwrap().uncertain);
    act(&mut w, Action::Approve);
    act(&mut w, Action::Confirm);
    assert!(take_commands(&mut w).is_empty());
    act(&mut w, Action::Refresh);
    assert!(
        take_commands(&mut w)
            .iter()
            .all(|c| !matches!(c.kind, Kind::Mutate { .. }))
    );
}
#[test]
fn request_changes_requires_rationale_and_clears_only_on_success() {
    let mut w = seeded();
    act(&mut w, Action::Request);
    assert!(w.resource::<State>().unwrap().confirmation.is_none());
    body(&mut w, "Handle disconnects");
    act(&mut w, Action::Request);
    act(&mut w, Action::Confirm);
    let c = take_commands(&mut w).remove(0);
    apply(
        &mut w,
        Update {
            command: c,
            result: Ok(json!({})),
        },
    );
    assert!(w.resource::<State>().unwrap().draft.body.is_empty());
    sync(&mut w);
    assert!(w.resource::<State>().unwrap().draft.body.is_empty());
}
#[test]
fn comment_requires_real_side_line_and_sealed_anchor() {
    let mut w = seeded();
    let s = w.resource_mut::<State>().unwrap();
    s.file = Some(("src/main.rs".into(), diff()));
    s.redraw = true;
    sync(&mut w);
    body(&mut w, "Please explain this");
    let e = w.resource::<State>().unwrap().line.unwrap();
    w.get_mut::<Label>(e).unwrap().text = "999".into();
    act(&mut w, Action::Comment);
    assert!(w.resource::<State>().unwrap().confirmation.is_none());
    let e = w.resource::<State>().unwrap().line.unwrap();
    w.get_mut::<Label>(e).unwrap().text = "1".into();
    act(&mut w, Action::Comment);
    act(&mut w, Action::Confirm);
    let c = take_commands(&mut w).remove(0);
    let Kind::Mutate {
        revision: r,
        mutation: m,
    } = c.kind
    else {
        panic!()
    };
    let (_, v) = mutation_body(&r, &m);
    assert_eq!(v["side"], "new");
    assert_eq!(v["anchor_text"], "new text\n");
    assert_eq!(v["attempt_id"], "attempt");
    assert_eq!(v["evidence_id"], "evidence");
}
#[test]
fn drafts_survive_file_navigation_and_are_isolated_by_evidence() {
    let mut w = seeded();
    body(&mut w, "Summary draft");
    act(&mut w, Action::File("src/main.rs".into()));
    assert!(w.resource::<State>().unwrap().draft.body.is_empty());
    body(&mut w, "File draft");
    act(&mut w, Action::Summary);
    assert_eq!(w.resource::<State>().unwrap().draft.body, "Summary draft");
    sync(&mut w);
    assert_eq!(w.resource::<State>().unwrap().draft.body, "Summary draft");
    act(&mut w, Action::File("src/main.rs".into()));
    assert_eq!(w.resource::<State>().unwrap().draft.body, "File draft");
    let s = w.resource_mut::<State>().unwrap();
    s.read_pending = Some(99);
    let mut v = review();
    v["evidence_id"] = "new-evidence".into();
    apply(
        &mut w,
        Update {
            command: read_command(99, "work"),
            result: Ok(v),
        },
    );
    assert!(w.resource::<State>().unwrap().draft.body.is_empty());
}
#[test]
fn refresh_invalidates_confirmation_and_duplicate_activation_does_not_reload() {
    let mut w = seeded();
    act(&mut w, Action::Approve);
    act(&mut w, Action::Refresh);
    assert!(w.resource::<State>().unwrap().confirmation.is_none());
    assert!(!ready(w.resource::<State>().unwrap()));
    take_commands(&mut w);
    w.resource_mut::<State>().unwrap().loaded = true;
    activate(&mut w);
    assert!(take_commands(&mut w).is_empty());
}
#[tokio::test]
async fn paginated_queue_uses_canonical_queries() {
    let (client, h) = fixture(vec![
        json_wire(
            "GET",
            "/v1/forge/items?limit=256",
            json!({"items":[{"id":"one"}],"truncated":true,"next_cursor":"next"}),
        ),
        json_wire(
            "GET",
            "/v1/forge/items?limit=256&cursor=next",
            json!({"items":[{"id":"two"}],"truncated":false}),
        ),
    ]);
    let u = execute(
        &client,
        Command {
            serial: 1,
            kind: Kind::Queue,
        },
    )
    .await;
    assert_eq!(u.result.unwrap().as_array().unwrap().len(), 2);
    h.join().unwrap();
}
#[tokio::test]
async fn incomplete_pagination_fails_instead_of_showing_partial_queue() {
    let (client, h) = fixture(vec![json_wire(
        "GET",
        "/v1/forge/items?limit=256",
        json!({"items":[],"truncated":true}),
    )]);
    assert!(
        execute(
            &client,
            Command {
                serial: 1,
                kind: Kind::Queue
            }
        )
        .await
        .result
        .is_err()
    );
    h.join().unwrap();
}
#[tokio::test]
async fn approval_preflight_stops_if_evidence_changes() {
    let mut fresh = review();
    fresh["evidence_digest"] = "new".into();
    let (client, h) = fixture(vec![json_wire(
        "GET",
        "/v1/forge/items/work/review?attempt_id=attempt",
        fresh,
    )]);
    let u = execute(
        &client,
        Command {
            serial: 1,
            kind: Kind::Mutate {
                revision: revision(&review()).unwrap(),
                mutation: Mutation::Approve {
                    strategy: "preserve_branch".into(),
                    rationale: "ok".into(),
                },
            },
        },
    )
    .await;
    assert!(u.result.is_err());
    h.join().unwrap();
}
#[tokio::test]
async fn approve_then_separate_apply_have_exact_authority_payloads() {
    let mut wire = json_wire(
        "POST",
        "/v1/forge/items/work/decisions",
        json!({"id":"decision"}),
    );
    wire.check = Some(|raw| {
        let v: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(v["evidence_id"], "evidence");
        assert_eq!(v["evidence_digest"], "digest");
        assert_eq!(v["strategy"], "preserve_branch");
    });
    let (client, h) = fixture(vec![
        json_wire(
            "GET",
            "/v1/forge/items/work/review?attempt_id=attempt",
            review(),
        ),
        wire,
    ]);
    assert!(
        execute(
            &client,
            Command {
                serial: 1,
                kind: Kind::Mutate {
                    revision: revision(&review()).unwrap(),
                    mutation: Mutation::Approve {
                        strategy: "preserve_branch".into(),
                        rationale: "Reviewed".into()
                    }
                }
            }
        )
        .await
        .result
        .is_ok()
    );
    h.join().unwrap();
    let mut wire = json_wire("POST", "/v1/forge/items/work/apply", json!({"ok":true}));
    wire.check = Some(|raw| {
        let v: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(v, json!({"decision_id":"decision"}));
    });
    let (client, h) = fixture(vec![
        json_wire(
            "GET",
            "/v1/forge/items/work/review?attempt_id=attempt",
            review(),
        ),
        wire,
    ]);
    assert!(
        execute(
            &client,
            Command {
                serial: 2,
                kind: Kind::Mutate {
                    revision: revision(&review()).unwrap(),
                    mutation: Mutation::Apply("decision".into())
                }
            }
        )
        .await
        .result
        .is_ok()
    );
    h.join().unwrap();
}
#[tokio::test]
async fn failed_mutation_is_not_retried_or_leaked() {
    let mut wire = json_wire(
        "POST",
        "/v1/forge/items/work/review/request-changes",
        json!({"secret":"DO_NOT_RENDER"}),
    );
    wire.status = 409;
    let (client, h) = fixture(vec![
        json_wire(
            "GET",
            "/v1/forge/items/work/review?attempt_id=attempt",
            review(),
        ),
        wire,
    ]);
    let error = execute(
        &client,
        Command {
            serial: 1,
            kind: Kind::Mutate {
                revision: revision(&review()).unwrap(),
                mutation: Mutation::Request("Fix it".into()),
            },
        },
    )
    .await
    .result
    .unwrap_err();
    assert!(!error.contains("DO_NOT_RENDER"));
    h.join().unwrap();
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
    wires: Vec<Wire>,
    gate: Option<(
        &'static str,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    )>,
) -> (Arc<MedousaClient>, thread::JoinHandle<()>) {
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
pub(crate) fn seed_visual(w: &mut World, changes: bool, confirm: bool) {
    let s = w.resource_mut::<State>().unwrap();
    s.loaded = true;
    s.queue_pending = None;
    s.work = Some("work".into());
    s.review = review();
    s.review["title"] = json!("Rust CI Engine — MVP");
    s.review["synthesis"]["outcome"] = json!(
        "Implement the Rust CI Engine with deterministic execution, durable results and bounded native workers. Includes failure and cancellation cleanup, artifact provenance, and isolated work for review. No credentials, permission expansion, publishing or deployment."
    );
    s.review["candidates"][0]["executor"] = json!("medousa-assistant");
    s.review["candidates"][0]["branch"] = json!("worktree/rust-ci-engine");
    s.review["synthesis"]["unresolved_issues"] = json!([
        "No project check was recorded for this revision.",
        "Reconnect after daemon restart is untested."
    ]);
    s.review["changed_files"] = json!([
        {"path":"src/main.rs","lines_added":14,"lines_removed":2,"scopes":[{"id":"a","label":"engine::main","kind":"function","line_start":1,"line_end":20,"lines_added":9,"lines_removed":2},{"id":"b","label":"engine::Config","kind":"struct","line_start":22,"line_end":40,"lines_added":5,"lines_removed":0}]},
        {"path":"Cargo.toml","lines_added":14,"lines_removed":0},
        {"path":"Cargo.lock","lines_added":107,"lines_removed":0},
        {"path":"README.md","lines_added":25,"lines_removed":0},
        {"path":"docs/CONTRACT-v1.md","lines_added":223,"lines_removed":0},
        {"path":"docs/DEVELOPMENT.md","lines_added":71,"lines_removed":0},
        {"path":"docs/SDK-MAPPING.md","lines_added":155,"lines_removed":0},
        {"path":"docs/VERIFICATION.md","lines_added":138,"lines_removed":0},
        {"path":"examples/request.json","lines_added":5,"lines_removed":0},
        {"path":"examples/skipped-result.json","lines_added":62,"lines_removed":0},
        {"path":"src/admission.rs","lines_added":55,"lines_removed":0},
        {"path":"src/contract.rs","lines_added":82,"lines_removed":0},
        {"path":"src/executor.rs","lines_added":28,"lines_removed":0},
        {"path":"src/grapheme_host.rs","lines_added":16,"lines_removed":0},
        {"path":"src/lib.rs","lines_added":8,"lines_removed":0},
        {"path":"src/stasis_adapter.rs","lines_added":23,"lines_removed":0},
        {"path":"tests/cli.rs","lines_added":48,"lines_removed":0},
        {"path":"tests/contracts.rs","lines_added":405,"lines_removed":0}
    ]);
    s.items = vec![
        json!({"id":"work","title":"Terminal integration","human_phase":"review","state":"sealed","updated_at":chrono::Utc::now().to_rfc3339()}),
        json!({"id":"fix","title":"Daemon restart reconnect","human_phase":"needs_attention","state":"sealed","updated_at":chrono::Utc::now().to_rfc3339()}),
        json!({"id":"next","title":"Composer attachment handling","human_phase":"work","state":"running","updated_at":(chrono::Utc::now() - chrono::Duration::days(3)).to_rfc3339()}),
        json!({"id":"done","title":"Chat navigation polish","human_phase":"complete","state":"applied","updated_at":"2026-11-02T09:00:00Z"}),
    ];
    s.changes = changes;
    if changes {
        let mut value = diff();
        value["hunks"][0]["new_count"] = json!(80);
        value["hunks"][0]["lines"] = json!((1..=80).map(|line| json!({
            "kind":"addition", "old_line":null, "new_line":line,
            "content": if line == 3 {
                "Long sealed source line with punctuation, descenders (gypq), and a trailing marker beyond the pane edge — END_OF_LONG_LINE".to_owned()
            } else { format!("let result_{line} = inspect_sealed_changes(); // gypq") }
        })).collect::<Vec<_>>());
        s.expanded.insert("src/main.rs".into());
        s.symbols.insert("src/main.rs".into());
        s.file_cache.insert("src/main.rs".into(), value.clone());
        s.file = Some(("src/main.rs".into(), value));
    }
    if confirm {
        s.confirmation = Some(Mutation::Approve {
            strategy: "preserve_branch".into(),
            rationale: "Regression suite and sealed diff reviewed.".into(),
        });
    }
    s.redraw = true;
    sync(w);
}

#[test]
fn presentation_tabs_keep_file_navigation_out_of_summary_and_details_collapsed() {
    let mut w = seeded();
    let s = w.resource::<State>().unwrap();
    assert!(!s.changes);
    assert!(
        !s.actions
            .values()
            .any(|a| matches!(a, Action::File(_) | Action::ToggleFile(_)))
    );
    assert!(
        !w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text.starts_with("Evidence "))
    );
    act(&mut w, Action::About);
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text.starts_with("Evidence "))
    );
    act(&mut w, Action::Changes);
    assert!(w.resource::<State>().unwrap().changes);
    assert!(
        w.resource::<State>()
            .unwrap()
            .actions
            .values()
            .any(|a| matches!(a, Action::File(_) | Action::ToggleFile(_)))
    );
    assert!(take_commands(&mut w).is_empty()); // Reading tab selection is local, never a write.
    act(&mut w, Action::Summary);
    assert!(!w.resource::<State>().unwrap().changes);
}

#[test]
fn inbox_filters_are_local_and_resize_preserves_review_drafts() {
    let mut w = seeded();
    seed_visual(&mut w, false, false);
    act(&mut w, Action::Filter(2));
    let s = w.resource::<State>().unwrap();
    assert!(
        s.actions
            .values()
            .any(|a| matches!(a, Action::Open(id) if id == "done"))
    );
    assert!(
        !s.actions
            .values()
            .any(|a| matches!(a, Action::Open(id) if id == "work"))
    );
    assert!(take_commands(&mut w).is_empty());
    body(&mut w, "Keep this rationale while resizing.");
    w.insert_resource(Viewport::new(760., 760.));
    sync(&mut w);
    assert!(!w.resource::<State>().unwrap().viewport.0);
    assert_eq!(
        w.resource::<State>().unwrap().draft.body,
        "Keep this rationale while resizing."
    );
    w.insert_resource(Viewport::new(1200., 850.));
    sync(&mut w);
    assert!(w.resource::<State>().unwrap().viewport.0);
    assert_eq!(
        w.resource::<State>().unwrap().draft.body,
        "Keep this rationale while resizing."
    );
}

pub(crate) fn assert_visual_geometry(w: &World, changes: bool) {
    let detail = w.resource::<State>().unwrap().detail.unwrap();
    let viewport = w.resource::<Viewport>().unwrap();
    let detail_rect = w.get::<Rect>(detail).unwrap();
    assert!(detail_rect.w > 240. && detail_rect.h > 100.);
    assert!(detail_rect.x + detail_rect.w <= viewport.width + 1.);
    let label_rect = |text: &str| {
        let entity = w
            .query::<Label>()
            .into_iter()
            .find(|(e, l)| l.text == text && crate::surfaces::descendant(w, *e, detail))
            .unwrap_or_else(|| panic!("Missing review label: {text}"))
            .0;
        *w.get::<Rect>(entity).unwrap()
    };
    if !changes {
        let title = label_rect("Rust CI Engine — MVP");
        let checks = label_rect("Checks");
        assert!(title.w > 150. && title.h > 10.);
        assert!(title.x + title.w <= detail_rect.x + detail_rect.w + 1.);
        if viewport.width >= 1100. {
            assert!(
                checks.x >= title.x + title.w,
                "Metadata must sit beside the reading column"
            );
        } else {
            assert!(
                checks.y > title.y + title.h,
                "Metadata must stack in narrow windows"
            );
        }
    } else {
        let files = label_rect(&format!(
            "{} changed files",
            w.resource::<State>().unwrap().review["changed_files"]
                .as_array()
                .unwrap()
                .len()
        ));
        let diff = w
            .query::<Semantics>()
            .into_iter()
            .find(|(e, sem)| {
                sem.name.as_deref() == Some("Sealed changes to src/main.rs")
                    && crate::surfaces::descendant(w, *e, detail)
            })
            .unwrap()
            .0;
        let rect = w.get::<Rect>(diff).unwrap();
        assert!(
            rect.h > 150.,
            "Diff must retain a usable viewport: {rect:?}"
        );
        assert!(
            rect.w > detail_rect.w - 12.,
            "Accordion diffs use the full reading width: {rect:?}; detail {detail_rect:?}"
        );
        assert_eq!(w.get::<Layout>(diff).unwrap().height, Size::Fill);
        for (e, label) in w.query::<Label>() {
            if label.text.contains("inspect_sealed_changes") {
                let row = w.get::<Rect>(e).unwrap();
                assert!(
                    row.h >= crate::diff_presentation::row_height(w) - 0.1,
                    "Diff code line must not clip: {row:?}"
                );
            }
        }
        assert!(
            files.w > 80. && files.w <= detail_rect.w + 1.,
            "File header {files:?}; detail {detail_rect:?}"
        );
        assert!(
            w.query::<Scroll>()
                .iter()
                .any(|(e, s)| crate::surfaces::descendant(w, *e, detail)
                    && s.content[1] > w.get::<Rect>(*e).unwrap().h + 10.),
            "Large reviews need a bounded scrolling file list"
        );
    }
}

#[test]
fn diff_rows_use_code_metrics_without_altering_source() {
    let mut value = diff();
    let long = "gypq ".repeat(100);
    value["hunks"][0]["lines"][1]["content"] = json!(format!("{long}\n"));
    let w = World::new();
    let (rows, _) = crate::diff_presentation::rows(&w, &value);
    assert!(
        rows.iter()
            .all(|r| r.height == crate::diff_presentation::row_height(&w))
    );
    assert!(rows[2].text.ends_with(&long));
}

pub(crate) fn scroll_visual_diff_to_end(w: &mut World) {
    let root = w
        .query::<Semantics>()
        .into_iter()
        .find(|(_, sem)| sem.name.as_deref() == Some("Sealed changes to src/main.rs"))
        .unwrap()
        .0;
    rndr_ui::collections::VirtualViewHandle { root }
        .jump(w, rndr_ui::collections::ItemId(81), 0)
        .unwrap();
}
pub(crate) fn assert_visual_diff_end(w: &World) {
    assert!(
        w.query::<Label>().into_iter().any(|(_, label)| label
            .text
            .contains("let result_80 = inspect_sealed_changes()")),
        "Last sealed diff row must be reachable"
    );
}

fn multi_file(w: &mut World) {
    w.resource_mut::<State>().unwrap().review["changed_files"] = json!([
        {"path":"src/main.rs","lines_added":1,"lines_removed":1},
        {"path":"src/other.rs","lines_added":2,"lines_removed":0}
    ]);
}
fn complete_file(w: &mut World, command: Command) {
    let Kind::File { path, .. } = &command.kind else {
        panic!("expected file read")
    };
    let mut value = diff();
    value["path"] = json!(path);
    apply(
        w,
        Update {
            command,
            result: Ok(value),
        },
    );
}
#[test]
fn accordions_serialize_expand_all_cache_exact_files_and_collapse_locally() {
    let mut w = seeded();
    multi_file(&mut w);
    act(&mut w, Action::ExpandAll);
    let mut reads = take_commands(&mut w);
    assert_eq!(reads.len(), 1);
    assert_eq!(w.resource::<State>().unwrap().expanded.len(), 2);
    complete_file(&mut w, reads.remove(0));
    let mut reads = take_commands(&mut w);
    assert_eq!(reads.len(), 1);
    complete_file(&mut w, reads.remove(0));
    assert_eq!(w.resource::<State>().unwrap().file_cache.len(), 2);
    assert!(take_commands(&mut w).is_empty());
    act(&mut w, Action::CollapseAll);
    assert!(w.resource::<State>().unwrap().expanded.is_empty());
    act(&mut w, Action::ToggleFile("src/other.rs".into()));
    assert!(
        take_commands(&mut w).is_empty(),
        "Cached reopening is local"
    );
    assert_eq!(
        w.resource::<State>().unwrap().file.as_ref().unwrap().1["path"],
        "src/other.rs"
    );
}
#[test]
fn collapse_all_stops_queued_reads_and_revision_change_rejects_inflight_cache() {
    let mut w = seeded();
    multi_file(&mut w);
    act(&mut w, Action::ExpandAll);
    let read = take_commands(&mut w).remove(0);
    act(&mut w, Action::CollapseAll);
    complete_file(&mut w, read);
    assert!(take_commands(&mut w).is_empty());
    assert_eq!(w.resource::<State>().unwrap().file_cache.len(), 1);
    act(&mut w, Action::ToggleFile("src/other.rs".into()));
    let old = take_commands(&mut w).remove(0);
    act(&mut w, Action::Candidate("older".into()));
    take_commands(&mut w);
    complete_file(&mut w, old);
    assert!(w.resource::<State>().unwrap().file_cache.is_empty());
    assert!(w.resource::<State>().unwrap().expanded.is_empty());
}
#[test]
fn accordion_failure_is_not_retried_until_explicit_action() {
    let mut w = seeded();
    act(&mut w, Action::ToggleFile("src/main.rs".into()));
    let read = take_commands(&mut w).remove(0);
    apply(
        &mut w,
        Update {
            command: read,
            result: Err("Unavailable".into()),
        },
    );
    assert!(take_commands(&mut w).is_empty());
    assert!(
        w.resource::<State>()
            .unwrap()
            .file_errors
            .contains("src/main.rs")
    );
    act(&mut w, Action::File("src/main.rs".into()));
    assert_eq!(take_commands(&mut w).len(), 1);
}
#[test]
fn loading_other_accordion_never_changes_comment_file_or_draft() {
    let mut w = seeded();
    multi_file(&mut w);
    act(&mut w, Action::File("src/main.rs".into()));
    let read = take_commands(&mut w).remove(0);
    complete_file(&mut w, read);
    body(&mut w, "Keep this exact file draft");
    act(&mut w, Action::ExpandAll);
    let read = take_commands(&mut w).remove(0);
    complete_file(&mut w, read);
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.file.as_ref().unwrap().0, "src/main.rs");
    assert_eq!(s.draft.body, "Keep this exact file draft");
    act(&mut w, Action::File("outside-review.rs".into()));
    assert!(take_commands(&mut w).is_empty());
    assert_eq!(
        w.resource::<State>().unwrap().file.as_ref().unwrap().0,
        "src/main.rs"
    );
}

#[test]
fn accordion_rerender_preserves_diff_anchor_without_crossing_revision() {
    let mut app = crate::ui::app();
    app.update();
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Reviews);
    take_commands(app.world_mut());
    seed_visual(app.world_mut(), true, false);
    for _ in 0..4 {
        rndr_paint::frame(&mut app);
    }
    scroll_visual_diff_to_end(app.world_mut());
    for _ in 0..4 {
        rndr_paint::frame(&mut app);
    }
    let root = |w: &World| {
        w.query::<Semantics>()
            .into_iter()
            .find(|(_, s)| s.name.as_deref() == Some("Sealed changes to src/main.rs"))
            .unwrap()
            .0
    };
    let before = rndr_ui::collections::VirtualViewHandle {
        root: root(app.world()),
    }
    .anchor(app.world())
    .unwrap();
    act(app.world_mut(), Action::CollapseAll);
    act(app.world_mut(), Action::ToggleFile("src/main.rs".into()));
    for _ in 0..4 {
        rndr_paint::frame(&mut app);
    }
    let after = rndr_ui::collections::VirtualViewHandle {
        root: root(app.world()),
    }
    .anchor(app.world())
    .unwrap();
    assert_eq!(before, after);
    act(app.world_mut(), Action::Candidate("older".into()));
    assert!(
        app.world()
            .resource::<State>()
            .unwrap()
            .diff_positions
            .is_empty()
    );
}

pub(crate) fn visual_accordions(w: &mut World, expanded: bool) {
    let s = w.resource_mut::<State>().unwrap();
    s.review["changed_files"] = json!([
        {"path":"src/main.rs","lines_added":18,"lines_removed":7},
        {"path":"src/other.rs","lines_added":2,"lines_removed":1}
    ]);
    let mut other = diff();
    other["path"] = json!("src/other.rs");
    s.file_cache.insert("src/other.rs".into(), other);
    act(
        w,
        if expanded {
            Action::ExpandAll
        } else {
            Action::CollapseAll
        },
    );
}

pub(crate) fn visual_context(w: &mut World, expanded: bool) {
    let mut value = diff();
    value["baseline"] = json!({"content":"// Sealed before and after versions\nlet café = old(10);\n\n// Unchanged context from Git, not the checkout\nfinish();\n"});
    value["reviewed"] = json!({"content":"// Sealed before and after versions\nlet café = new(20);\n\n// Unchanged context from Git, not the checkout\nfinish();\n"});
    value["hunks"] = json!([{"old_start":2,"old_count":1,"new_start":2,"new_count":1,"lines":[
        {"kind":"deletion","old_line":2,"content":"let café = old(10);\n"},
        {"kind":"addition","new_line":2,"content":"let café = new(20);\n"}]}]);
    let s = w.resource_mut::<State>().unwrap();
    s.expanded.clear();
    s.expanded.insert("src/main.rs".into());
    s.context.clear();
    s.context_cache.clear();
    if expanded {
        s.context.insert("src/main.rs".into());
    }
    s.file_cache.insert("src/main.rs".into(), value.clone());
    s.file = Some(("src/main.rs".into(), value));
    s.diff_positions.clear();
    s.changes = true;
    s.redraw = true;
    sync(w);
}

#[test]
fn context_toggle_is_local_preserves_comment_authority_and_resets_on_revision_change() {
    let mut w = seeded();
    visual_context(&mut w, false);
    take_commands(&mut w);
    body(&mut w, "Keep my anchored draft");
    let original = w.resource::<State>().unwrap().file.clone();
    act(&mut w, Action::Context("src/main.rs".into()));
    sync(&mut w);
    let s = w.resource::<State>().unwrap();
    assert!(s.context.contains("src/main.rs"));
    assert_eq!(s.file, original);
    assert_eq!(s.draft.body, "Keep my anchored draft");
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text == "Collapse unchanged context")
    );
    assert!(take_commands(&mut w).is_empty());
    act(&mut w, Action::Context("src/main.rs".into()));
    sync(&mut w);
    assert!(w.resource::<State>().unwrap().context.is_empty());
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text == "Show unchanged context")
    );
    act(&mut w, Action::Context("src/main.rs".into()));
    act(&mut w, Action::Candidate("older".into()));
    assert!(w.resource::<State>().unwrap().context.is_empty());
}

#[test]
fn incomplete_sealed_file_has_no_context_control() {
    let mut w = seeded();
    visual_context(&mut w, false);
    let s = w.resource_mut::<State>().unwrap();
    s.file_cache.get_mut("src/main.rs").unwrap()["truncated"] = json!(true);
    s.context_cache.clear();
    s.redraw = true;
    sync(&mut w);
    assert!(
        !w.resource::<State>()
            .unwrap()
            .actions
            .values()
            .any(|a| matches!(a, Action::Context(_)))
    );
}

#[test]
fn change_kinds_match_medousa_home_path_hints() {
    use super::view::change_kind;
    for (path, kind) in [
        ("src/main.rs", 0),
        ("apps/web/App.svelte", 0),
        ("tests/cli.rs", 1),
        ("src/reviews_tests.rs", 1),
        ("web/button.test.ts", 1),
        ("test_parser.py", 1),
        (".github/workflows/ci.yml", 2),
        ("Jenkinsfile", 2),
        ("docs/CONTRACT-v1.md", 3),
        ("README", 3),
        ("CHANGELOG.md", 3),
        ("Cargo.toml", 4),
        ("examples/request.json", 4),
    ] {
        assert_eq!(change_kind(path), kind, "{path}");
    }
}

#[test]
fn restore_needs_the_loaded_reviewed_blob_and_explicit_confirmation() {
    let mut w = seeded();
    act(&mut w, Action::Restore("src/main.rs".into()));
    assert!(w.resource::<State>().unwrap().confirmation.is_none());
    act(&mut w, Action::Restore("not/in/review.rs".into()));
    assert!(w.resource::<State>().unwrap().confirmation.is_none());
    w.resource_mut::<State>()
        .unwrap()
        .file_cache
        .insert("src/main.rs".into(), diff());
    act(&mut w, Action::Restore("src/main.rs".into()));
    assert!(take_commands(&mut w).is_empty());
    act(&mut w, Action::Confirm);
    let c = take_commands(&mut w).remove(0);
    let Kind::Mutate {
        revision: r,
        mutation: m @ Mutation::Restore { .. },
    } = &c.kind
    else {
        panic!()
    };
    let (op, body) = mutation_body(r, m);
    assert_eq!(op.path, ops::FORGE_ITEMS_BY_WORK_ID_REVIEW_FILE_POST.path);
    assert_eq!(
        body,
        json!({"path":"src/main.rs","expected_reviewed_oid":"head","attempt_id":"attempt"})
    );
    apply(
        &mut w,
        Update {
            command: c,
            result: Ok(json!({"path":"src/main.rs"})),
        },
    );
    let s = w.resource::<State>().unwrap();
    assert!(s.message.starts_with("Restored src/main.rs"));
    assert!(s.open_code.is_none(), "Handed to Code, never left pending");
}

#[test]
fn symbols_toggle_per_file() {
    let mut w = seeded();
    act(&mut w, Action::Symbols("src/main.rs".into()));
    assert!(
        w.resource::<State>()
            .unwrap()
            .symbols
            .contains("src/main.rs")
    );
    act(&mut w, Action::Symbols("src/main.rs".into()));
    assert!(w.resource::<State>().unwrap().symbols.is_empty());
}
fn menu_app() -> App {
    let mut a = crate::ui::app();
    a.world_mut().insert_resource(Viewport::new(1200., 800.));
    a.update();
    crate::surfaces::select(a.world_mut(), crate::surfaces::SurfaceId::Reviews);
    seed_visual(a.world_mut(), true, false);
    for _ in 0..4 {
        a.update();
    }
    a
}
fn labelled(w: &World, text: &str) -> Entity {
    let found = |e: &Entity| {
        // A closed tooltip can hold the same text.
        w.get::<Label>(*e).unwrap().text == text
            && w.get::<Rect>(*e).is_some_and(|r| r.w > 0.)
            && rndr_core::interaction_visible(w, *e)
    };
    w.entities_with::<Label>().into_iter().find(found).unwrap()
}
#[test]
fn reviews_and_files_have_their_own_menus() {
    use crate::menus::tests::{labels, middle, pick, right_click};
    let mut a = menu_app();
    let at = middle(a.world(), labelled(a.world(), "main.rs"));
    right_click(&mut a, at);
    let items = [
        "Collapse",
        "Open in Code",
        "Ask Medousa about this file",
        "Copy path",
        "Restore before this change…",
    ];
    assert_eq!(labels(a.world()), items);
    pick(&mut a, "Collapse");
    let s = a.world().resource::<State>().unwrap();
    assert!(!s.expanded.contains("src/main.rs"));
    for _ in 0..4 {
        a.update();
    }
    // In progress is folded until opened.
    let s = a.world_mut().resource_mut::<State>().unwrap();
    s.toggled.insert("In progress".into());
    s.redraw = true;
    for _ in 0..4 {
        a.update();
    }
    let at = middle(
        a.world(),
        labelled(a.world(), "Composer attachment handling"),
    );
    right_click(&mut a, at);
    assert_eq!(
        labels(a.world()),
        ["Open", "Open in new tab", "Open beside", "Copy title"]
    );
    pick(&mut a, "Open");
    let s = a.world().resource::<State>().unwrap();
    assert_eq!(s.work.as_deref(), Some("next"));
}
#[test]
fn comments_can_be_copied_and_resolved() {
    use crate::menus::tests::{labels, middle, pick, right_click};
    let mut a = menu_app();
    let s = a.world_mut().resource_mut::<State>().unwrap();
    s.changes = false;
    s.file = None;
    s.review["comments"] =
        json!([{"id":"c","body":"Why?","path":"src/main.rs","resolved_at":null}]);
    s.redraw = true;
    let detail = s.detail.unwrap();
    for _ in 0..4 {
        a.update();
    }
    a.world_mut().get_mut::<Scroll>(detail).unwrap().offset[1] = -1e8;
    for _ in 0..4 {
        a.update();
    }
    let at = middle(a.world(), labelled(a.world(), "Why?"));
    right_click(&mut a, at);
    assert_eq!(labels(a.world()), ["Copy comment", "Resolve thread"]);
    pick(&mut a, "Resolve thread");
    let s = a.world().resource::<State>().unwrap();
    assert!(matches!(&s.confirmation, Some(Mutation::Resolve(id)) if id == "c"));
}
#[test]
#[ignore = "GPU capture of the file menu"]
fn file_menu_visual_acceptance() {
    let mut a = menu_app();
    crate::menus::tests::render(&mut a, "review-menu", |w| labelled(w, "main.rs"));
}
#[test]
fn filter_and_approval_target_are_quiet_menus() {
    use crate::menus::tests::{labels, pick};
    let mut a = menu_app();
    let open = |a: &mut App, action: Action| {
        a.world_mut()
            .resource_mut::<State>()
            .unwrap()
            .actions
            .insert(7, action);
        assert!(super::action(a.world_mut(), &HostIntent::Command(7)));
        for _ in 0..4 {
            a.update();
        }
    };
    open(&mut a, Action::FilterMenu);
    assert!(labels(a.world()).ends_with(&[
        "All reviews".into(),
        "Active".into(),
        "Reviewed".into()
    ]));
    pick(&mut a, "Reviewed");
    assert_eq!(a.world().resource::<State>().unwrap().filter, 2);
    // Choosing where an approval lands asks nothing of Forge.
    let s = a.world_mut().resource_mut::<State>().unwrap();
    s.changes = false;
    s.file = None;
    s.redraw = true;
    for _ in 0..4 {
        a.update();
    }
    open(&mut a, Action::StrategyMenu);
    pick(&mut a, "Apply to starting branch");
    assert!(a.world().resource::<State>().unwrap().strategy);
    open(&mut a, Action::StrategyMenu);
    pick(&mut a, "Apply to starting branch");
    assert!(
        a.world().resource::<State>().unwrap().strategy,
        "picking the current choice keeps it"
    );
    assert!(take_commands(a.world_mut()).is_empty());
}

pub(crate) fn pull_request(id: u64, title: &str) -> Value {
    json!({
        "reference": {"provider_id":"github","host":"github.com","repository":"entasis/medousa","native_id": id.to_string()},
        "url": format!("https://github.com/entasis/medousa/pull/{id}"),
        "title": title, "body": "Moves the review queue onto RNDR rows.\n\n## What changed\n\n- **Queue:** one line per review, with what's waiting on you first.\n- **Decisions:** a composer-shaped card with `Approve` at its edge.\n\nSee #40 for the earlier pass.",
        "author": "octocat", "state": "open", "native_state": "OPEN",
        "base_branch": "main", "head_branch": "native-reviews",
        "base_revision": "base", "head_revision": format!("head{id}"),
        "updated_at": chrono::Utc::now().to_rfc3339(),
        "additions": 120, "deletions": 14, "changed_files": 2,
        "actions": ["comment","approve","request_changes","merge","close","draft"],
        "requested_reviewers": ["theelevators"], "merge_methods": ["squash","merge"]
    })
}
fn hosted_command(w: &mut World, pick: fn(&Kind) -> bool) -> Command {
    take_commands(w)
        .into_iter()
        .find(|c| pick(&c.kind))
        .expect("hosted command")
}
fn read_op(c: &Command) -> &'static str {
    match &c.kind {
        Kind::HostedRead { query } => query.request.name(),
        _ => "",
    }
}
fn answer(w: &mut World, command: Command, result: Value) {
    apply(
        w,
        Update {
            command,
            result: Ok(result),
        },
    );
}
/// Reviews with GitHub found, signed in, and an inbox of two.
pub(crate) fn hosted_world(w: &mut World) {
    let s = w.resource_mut::<State>().unwrap();
    s.loaded = true;
    s.hosted.setup_pending = None;
    hosted::setup(s);
    let setup = hosted_command(w, |k| matches!(k, Kind::HostedSetup));
    answer(
        w,
        setup,
        json!({"provider":{"protocol_version":1,"id":"github","label":"GitHub","hosts":["github.com"],"operations":["inbox","get","files","diff","checks","discussion","comment","submit_review"]},"connection":"conn_a"}),
    );
    let inbox = hosted_command(w, |k| matches!(k, Kind::HostedRead { .. }));
    assert_eq!(read_op(&inbox), "inbox");
    let Kind::HostedRead { query } = &inbox.kind else {
        unreachable!()
    };
    assert_eq!(query.connection_id.as_deref(), Some("conn_a"));
    answer(
        w,
        inbox,
        json!({"kind":"reviews","reviews":[pull_request(41, "Native reviews polish"), pull_request(42, "GitHub in Accounts")],"next_cursor":"page2"}),
    );
}
/// Open #41 and answer its first reads.
pub(crate) fn open_pull_request(w: &mut World) {
    let key = "github|github.com|entasis/medousa|41".to_owned();
    w.resource_mut::<State>()
        .unwrap()
        .actions
        .insert(7, Action::HostedOpen(key));
    assert!(action(w, &HostIntent::Command(7)));
    // Reading the pull request comes first; its files and checks follow.
    let first = take_commands(w);
    assert!(
        first.iter().all(|c| read_op(c) == "get"),
        "files wait for the head revision"
    );
    for c in first {
        let result = json!({"kind":"review","review":pull_request(41, "Native reviews polish")});
        answer(w, c, result);
    }
    for c in take_commands(w) {
        let result = match read_op(&c) {
            "files" => json!({"kind":"files","files":[
                {"path":"apps/medousa-native/src/reviews_view.rs","previous_path":null,"status":"modified","additions":110,"deletions":12},
                {"path":"docs/guides/reviews.md","previous_path":null,"status":"modified","additions":10,"deletions":2}
            ],"next_cursor":null}),
            "checks" => json!({"kind":"checks","checks":[
                {"id":"1","name":"clippy","status":"completed","conclusion":"success","url":"https://github.com/entasis/medousa/runs/1"},
                {"id":"2","name":"native tests","status":"in_progress","conclusion":null,"url":null}
            ],"next_cursor":null}),
            _ => continue,
        };
        answer(w, c, result);
    }
}

#[test]
fn provider_patches_keep_their_line_numbers() {
    let v = hosted::hunks("@@ -3,2 +3,3 @@ fn main\n keep\n-old\n+new\n+added\n\\ No newline");
    let lines = v["hunks"][0]["lines"].as_array().unwrap();
    assert_eq!(v["hunks"][0]["new_count"], 3);
    let numbers: Vec<_> = lines
        .iter()
        .map(|l| {
            (
                l["kind"].as_str().unwrap(),
                l["old_line"].as_u64(),
                l["new_line"].as_u64(),
            )
        })
        .collect();
    assert_eq!(
        numbers,
        [
            ("context", Some(3), Some(3)),
            ("deletion", Some(4), None),
            ("addition", None, Some(4)),
            ("addition", None, Some(5)),
        ]
    );
}

#[test]
fn pull_requests_list_under_forge_and_links_open_them() {
    let mut w = seeded();
    hosted_world(&mut w);
    let labels: Vec<_> = w
        .query::<Label>()
        .iter()
        .map(|(_, l)| l.text.clone())
        .collect();
    // Both ask for your review, so they lead the queue rather than its GitHub group.
    assert!(labels.iter().any(|l| l == "Up next  2"), "{labels:?}");
    assert!(labels.iter().any(|l| l.ends_with("GitHub  0")));
    assert!(labels.iter().any(|l| l == "Native reviews polish"));
    act(&mut w, Action::HostedMore);
    let more = hosted_command(&mut w, |k| matches!(k, Kind::HostedRead { .. }));
    let Kind::HostedRead { query } = &more.kind else {
        unreachable!()
    };
    assert!(
        matches!(&query.request, medousa_types::ReviewProviderOperation::Inbox { cursor: Some(c), .. } if c == "page2")
    );
    // A pasted link resolves; owner/name lists that repository.
    let s = w.resource::<State>().unwrap();
    assert!(matches!(
        hosted::lookup_kind(s, "https://github.com/entasis/medousa/pull/9"),
        Some(hosted::Lookup::Url(_))
    ));
    assert!(matches!(
        hosted::lookup_kind(s, "entasis/medousa"),
        Some(hosted::Lookup::Repository(_))
    ));
    assert!(hosted::lookup_kind(s, "terminal lifecycle").is_none());
    assert!(hosted::lookup_kind(s, "https://example.com/a/b").is_none());
}

#[test]
fn opening_a_pull_request_reads_it_and_sets_forge_aside() {
    let mut w = seeded();
    hosted_world(&mut w);
    open_pull_request(&mut w);
    let s = w.resource::<State>().unwrap();
    assert!(s.work.is_none() && s.review.is_null());
    assert_eq!(s.hosted.files.as_ref().unwrap().len(), 2);
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text == "1 running")
    );
    // A file's diff loads when it opens.
    act(&mut w, Action::HostedLens(hosted::Lens::Changes));
    act(&mut w, Action::HostedFile("docs/guides/reviews.md".into()));
    let diff = hosted_command(&mut w, |k| matches!(k, Kind::HostedRead { .. }));
    assert_eq!(read_op(&diff), "diff");
    answer(
        &mut w,
        diff,
        json!({"kind":"diff","path":"docs/guides/reviews.md","patch":"@@ -1 +1 @@\n-old\n+new","message":null}),
    );
    assert!(
        w.query::<Semantics>()
            .iter()
            .any(|(_, s)| s.name.as_deref() == Some("Changes to docs/guides/reviews.md"))
    );
    // Opening Forge work again closes the pull request.
    act(&mut w, Action::Open("work".into()));
    assert!(w.resource::<State>().unwrap().hosted.open.is_none());
}

#[test]
fn answers_are_confirmed_sent_once_and_keep_their_words_on_failure() {
    let mut w = seeded();
    hosted_world(&mut w);
    open_pull_request(&mut w);
    act(&mut w, Action::HostedAsk(hosted::Write::RequestChanges));
    let s = w.resource::<State>().unwrap();
    assert!(s.hosted.confirm.is_none(), "a change request needs words");
    body(&mut w, "Split the view from the state.");
    act(&mut w, Action::HostedAsk(hosted::Write::RequestChanges));
    assert!(take_commands(&mut w).is_empty(), "asking writes nothing");
    act(&mut w, Action::HostedSend);
    let write = hosted_command(&mut w, |k| matches!(k, Kind::HostedWrite { .. }));
    let Kind::HostedWrite { mutation, .. } = &write.kind else {
        unreachable!()
    };
    let request = serde_json::to_value(&mutation.request).unwrap();
    assert_eq!(request["operation"], "submit_review");
    assert_eq!(request["decision"], "request_changes");
    assert_eq!(request["revision"], "head41");
    assert_eq!(request["body"], "Split the view from the state.");
    // While it is out, nothing else is sent.
    act(&mut w, Action::HostedAsk(hosted::Write::Approve));
    act(&mut w, Action::HostedSend);
    assert!(
        take_commands(&mut w)
            .iter()
            .all(|c| !matches!(c.kind, Kind::HostedWrite { .. }))
    );
    apply(
        &mut w,
        Update {
            command: write,
            result: Err("Pull request head changed".into()),
        },
    );
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.hosted.message, "Pull request head changed");
    assert_eq!(s.draft.body, "Split the view from the state.");
    assert!(s.hosted.writing.is_none());
}
/// For pictures: switch the open pull request to a lens, with a diff open.
pub(crate) fn show_lens(w: &mut World, lens: &str) {
    let lens = match lens {
        "changes" => hosted::Lens::Changes,
        "checks" => hosted::Lens::Checks,
        _ => hosted::Lens::Discussion,
    };
    act(w, Action::HostedLens(lens));
    if lens == hosted::Lens::Changes {
        act(
            w,
            Action::HostedFile("apps/medousa-native/src/reviews_view.rs".into()),
        );
        let diff = hosted_command(w, |k| matches!(k, Kind::HostedRead { .. }));
        let patch = format!(
            "@@ -10,3 +10,12 @@ fn render\n context();\n-old_row();\n{}",
            (1..=10)
                .map(|i| format!("+let row_{i} = nav(w, q, s, title, meta);\n"))
                .collect::<String>()
        );
        answer(
            w,
            diff,
            json!({"kind":"diff","path":"apps/medousa-native/src/reviews_view.rs","patch":patch,"message":null}),
        );
    }
}

#[test]
fn merging_and_closing_are_confirmed_and_bound_to_the_read_revision() {
    let mut w = seeded();
    hosted_world(&mut w);
    open_pull_request(&mut w);
    for (write, operation, field, value) in [
        (hosted::Write::Merge("squash"), "merge", "method", "squash"),
        (hosted::Write::State("close"), "set_state", "state", "close"),
    ] {
        act(&mut w, Action::HostedAsk(write));
        assert!(take_commands(&mut w).is_empty());
        act(&mut w, Action::HostedSend);
        let sent = hosted_command(&mut w, |k| matches!(k, Kind::HostedWrite { .. }));
        let Kind::HostedWrite { mutation, .. } = &sent.kind else {
            unreachable!()
        };
        let request = serde_json::to_value(&mutation.request).unwrap();
        assert_eq!(request["operation"], operation);
        assert_eq!(request[field], value);
        if operation == "merge" {
            assert_eq!(request["revision"], "head41");
        }
        answer(&mut w, sent, json!({"kind":"updated","message":"Merged."}));
        // Success reads the pull request again rather than guessing its state.
        let reads: Vec<_> = take_commands(&mut w);
        assert!(reads.iter().any(|c| read_op(c) == "get"));
    }
}

#[test]
fn a_list_that_fails_says_so_instead_of_loading() {
    let mut w = seeded();
    hosted_world(&mut w);
    let key = "github|github.com|entasis/medousa|42".to_owned();
    act(&mut w, Action::HostedOpen(key));
    let get = take_commands(&mut w).pop().unwrap();
    answer(
        &mut w,
        get,
        json!({"kind":"review","review":pull_request(42, "GitHub in Accounts")}),
    );
    for c in take_commands(&mut w) {
        let Kind::HostedRead { query } = &c.kind else {
            continue;
        };
        // Asked at the head the pull request reported, not the listing's.
        if let medousa_types::ReviewProviderOperation::Checks { revision, .. } = &query.request {
            assert_eq!(revision, "head42");
        }
        apply(
            &mut w,
            Update {
                command: c,
                result: Err("Invalid review revision.".into()),
            },
        );
    }
    let labels: Vec<_> = w
        .query::<Label>()
        .iter()
        .map(|(_, l)| l.text.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "Checks unavailable"));
    assert!(!labels.iter().any(|l| l == "Loading checks…"));
    act(&mut w, Action::HostedLens(hosted::Lens::Changes));
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text.starts_with("Couldn't read the changed files."))
    );
}

#[test]
fn a_decision_opens_the_next_review_but_a_comment_stays() {
    let mut w = seeded();
    hosted_world(&mut w);
    open_pull_request(&mut w);
    let open = |w: &World| w.resource::<State>().unwrap().hosted.open_key();
    body(&mut w, "Looks right.");
    act(&mut w, Action::HostedAsk(hosted::Write::Comment));
    act(&mut w, Action::HostedSend);
    let sent = hosted_command(&mut w, |k| matches!(k, Kind::HostedWrite { .. }));
    answer(
        &mut w,
        sent,
        json!({"kind":"updated","message":"Commented."}),
    );
    take_commands(&mut w);
    assert!(
        open(&w).unwrap().ends_with("|41"),
        "a comment keeps you here"
    );
    act(&mut w, Action::HostedAsk(hosted::Write::Approve));
    act(&mut w, Action::HostedSend);
    let sent = hosted_command(&mut w, |k| matches!(k, Kind::HostedWrite { .. }));
    answer(
        &mut w,
        sent,
        json!({"kind":"updated","message":"Approved."}),
    );
    assert!(open(&w).unwrap().ends_with("|42"), "approving moves on");
    assert!(w.resource::<State>().unwrap().advanced);
    assert!(
        w.query::<Label>()
            .iter()
            .any(|(_, l)| l.text == "Sent. This is the next review waiting on you.")
    );
    // Choosing a review yourself clears the note.
    act(
        &mut w,
        Action::HostedOpen("github|github.com|entasis/medousa|41".into()),
    );
    assert!(!w.resource::<State>().unwrap().advanced);
}
fn texts(w: &World) -> Vec<String> {
    w.query::<Label>()
        .iter()
        .map(|(_, l)| l.text.clone())
        .collect()
}
fn read_review(w: &mut World, v: Value) {
    let serial = w.resource::<State>().unwrap().read_pending.unwrap();
    apply(
        w,
        Update {
            command: read_command(serial, "work"),
            result: Ok(v),
        },
    );
    sync(w);
}
#[test]
fn a_new_revision_shows_what_changed_since_you_looked() {
    let mut w = world();
    let queued = |at: &str| {
        vec![
            json!({"id":"work","title":"Review terminal lifecycle","human_phase":"review","state":"sealed","updated_at":at}),
        ]
    };
    w.resource_mut::<State>().unwrap().items = queued("2026-12-01T10:00:00Z");
    act(&mut w, Action::Open("work".into()));
    read_review(&mut w, review());
    // A first read has nothing to compare with.
    assert!(
        !texts(&w)
            .iter()
            .any(|t| t.starts_with("Updated since you looked"))
    );
    let key = seen::forge("work");
    let s = w.resource_mut::<State>().unwrap();
    assert!(!s.seen.updated(&key, "2026-12-01T10:00:00Z"));
    // While away, the agent seals another revision.
    assert!(s.seen.updated(&key, "2026-12-02T10:00:00Z"));
    s.items = queued("2026-12-02T10:00:00Z");
    let mut next = review();
    next["attempt_id"] = json!("attempt3");
    next["evidence_id"] = json!("evidence3");
    next["candidates"] =
        json!([{"attempt_id":"attempt3","attempt_seq":3},{"attempt_id":"attempt","attempt_seq":2}]);
    next["changed_files"] = json!([
        {"path":"src/main.rs","lines_added":4,"lines_removed":1},
        {"path":"src/lib.rs","lines_added":9,"lines_removed":0}
    ]);
    act(&mut w, Action::Open("work".into()));
    read_review(&mut w, next.clone());
    assert!(
        texts(&w)
            .contains(&"Updated since you looked today: 1 file changed, 1 new file".to_owned()),
        "{:?}",
        texts(&w)
    );
    act(&mut w, Action::Changes);
    let shown = texts(&w);
    assert!(shown.contains(&"Changed".to_owned()) && shown.contains(&"New".to_owned()));
    // Reading it is what you have now seen: the queue no longer calls it new.
    let s = w.resource::<State>().unwrap();
    assert!(!s.seen.updated(&key, "2026-12-02T10:00:00Z"));
    assert_eq!(s.seen.looks[&key].revision, "evidence3");
    // An older candidate opened on purpose is not recorded as read.
    let mut older = next;
    older["attempt_id"] = json!("attempt");
    older["evidence_id"] = json!("evidence");
    let serial = 99;
    w.resource_mut::<State>().unwrap().read_pending = Some(serial);
    apply(
        &mut w,
        Update {
            command: Command {
                serial,
                kind: Kind::Review {
                    work: "work".into(),
                    attempt: Some("attempt".into()),
                },
            },
            result: Ok(older),
        },
    );
    assert_eq!(
        w.resource::<State>().unwrap().seen.looks[&key].revision,
        "evidence3"
    );
}
/// The open pull request is read again after another push: one file edited
/// further, one new.
pub(crate) fn push_again(w: &mut World) {
    let key = "github|github.com|entasis/medousa|41".to_owned();
    act(w, Action::HostedOpen(key));
    let mut pushed = pull_request(41, "Native reviews polish");
    pushed["head_revision"] = json!("head41b");
    for c in take_commands(w) {
        answer(w, c, json!({"kind":"review","review":pushed}));
    }
    for c in take_commands(w) {
        let result = match read_op(&c) {
            "files" => json!({"kind":"files","files":[
                {"path":"apps/medousa-native/src/reviews_view.rs","previous_path":null,"status":"modified","additions":110,"deletions":12},
                {"path":"docs/guides/reviews.md","previous_path":null,"status":"modified","additions":14,"deletions":2},
                {"path":"docs/README.md","previous_path":null,"status":"modified","additions":1,"deletions":0}
            ],"next_cursor":null}),
            _ => json!({"kind":"checks","checks":[],"next_cursor":null}),
        };
        answer(w, c, result);
    }
}
#[test]
fn a_pull_request_pushed_to_again_shows_what_changed_since_you_looked() {
    let mut w = seeded();
    hosted_world(&mut w);
    open_pull_request(&mut w);
    let key = "github|github.com|entasis/medousa|41".to_owned();
    assert_eq!(
        w.resource::<State>().unwrap().seen.looks[&key].revision,
        "head41"
    );
    push_again(&mut w);
    sync(&mut w);
    assert!(
        texts(&w)
            .contains(&"Updated since you looked today: 1 file changed, 1 new file".to_owned()),
        "{:?}",
        texts(&w)
    );
    act(&mut w, Action::HostedLens(hosted::Lens::Changes));
    let shown = texts(&w);
    assert_eq!(shown.iter().filter(|t| *t == "Changed").count(), 1);
    assert_eq!(shown.iter().filter(|t| *t == "New").count(), 1);
    assert_eq!(
        w.resource::<State>().unwrap().seen.looks[&key].revision,
        "head41b"
    );
}
fn press(w: &mut World, ch: char) {
    w.resource_mut::<Input>().unwrap().keys = vec![KeyEvent::character(ch, Modifiers::default())];
    keyboard(w);
    sync(w);
}
#[test]
fn files_are_marked_viewed_by_key_or_click_until_edited_again() {
    let mut w = world();
    let mut v = review();
    v["changed_files"] = json!([
        {"path":"src/main.rs","lines_added":1,"lines_removed":1},
        {"path":"src/lib.rs","lines_added":5,"lines_removed":0},
        {"path":"README.md","lines_added":2,"lines_removed":0}
    ]);
    act(&mut w, Action::Open("work".into()));
    read_review(&mut w, v.clone());
    // j goes to the first file, in Changes.
    press(&mut w, 'j');
    let s = w.resource::<State>().unwrap();
    assert!(s.changes);
    assert_eq!(s.cursor.as_deref(), Some("src/main.rs"));
    // v marks it and moves on to the next not yet viewed.
    press(&mut w, 'v');
    assert_eq!(
        w.resource::<State>().unwrap().cursor.as_deref(),
        Some("src/lib.rs")
    );
    assert!(
        texts(&w).contains(&"3 changed files · 1 viewed".to_owned()),
        "{:?}",
        texts(&w)
    );
    // o opens the file under the cursor; marking it viewed folds it away.
    press(&mut w, 'o');
    assert!(
        w.resource::<State>()
            .unwrap()
            .expanded
            .contains("src/lib.rs")
    );
    act(&mut w, Action::Viewed("src/lib.rs".into()));
    assert!(
        !w.resource::<State>()
            .unwrap()
            .expanded
            .contains("src/lib.rs")
    );
    assert!(texts(&w).contains(&"3 changed files · 2 viewed".to_owned()));
    // Clicking it again unmarks it.
    act(&mut w, Action::Viewed("src/lib.rs".into()));
    assert!(texts(&w).contains(&"3 changed files · 1 viewed".to_owned()));
    // A new revision that edits a viewed file again takes its mark away.
    v["attempt_id"] = json!("attempt3");
    v["evidence_id"] = json!("evidence3");
    v["candidates"] = json!([{"attempt_id":"attempt3","attempt_seq":3}]);
    v["changed_files"][0]["lines_added"] = json!(6);
    act(&mut w, Action::Open("work".into()));
    read_review(&mut w, v);
    act(&mut w, Action::Changes);
    assert!(texts(&w).contains(&"3 changed files".to_owned()));
    // 1 goes back to Summary.
    press(&mut w, '1');
    assert!(!w.resource::<State>().unwrap().changes);
}
#[test]
fn review_keys_wait_while_a_text_field_has_focus() {
    let mut w = seeded();
    let field = w.spawn((TextField, Label::new("")));
    w.resource_mut::<Focus>().unwrap().entity = Some(field);
    press(&mut w, 'j');
    assert!(w.resource::<State>().unwrap().cursor.is_none());
    assert_eq!(w.resource::<Input>().unwrap().keys.len(), 1);
}
/// One file of the open pull request viewed, the keyboard on the next.
pub(crate) fn view_first_file(w: &mut World) {
    act(w, Action::Step(1));
    act(w, Action::ViewedCursor);
}
#[test]
fn reviews_open_in_tabs_that_keep_their_reading_and_words() {
    let mut w = seeded();
    hosted_world(&mut w);
    // Only one review: no row of tabs.
    let strip = w.resource::<State>().unwrap().strip.unwrap();
    assert!(w.has::<Hidden>(strip));
    body(&mut w, "Check the reconnect path.");
    sync(&mut w);
    let pr = "github|github.com|entasis/medousa|41".to_owned();
    act(&mut w, Action::OpenNew(Next::Hosted(pr.clone())));
    for c in take_commands(&mut w) {
        if read_op(&c) == "get" {
            answer(
                &mut w,
                c,
                json!({"kind":"review","review":pull_request(41, "Native reviews polish")}),
            );
        }
    }
    take_commands(&mut w);
    sync(&mut w);
    let s = w.resource::<State>().unwrap();
    assert_eq!((s.tabs.len(), s.active), (2, 1));
    assert!(s.work.is_none() && s.hosted.open.is_some());
    assert!(!w.has::<Hidden>(strip));
    let shown = texts(&w);
    assert!(
        shown.contains(&"Review terminal lifecycle".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"Native reviews polish".to_owned()));
    // Back to the first: what it showed and the words written come back,
    // and it is read again at the revision it was showing.
    act(&mut w, Action::ShowTab(0));
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.work.as_deref(), Some("work"));
    assert_eq!(s.review["title"], "Review terminal lifecycle");
    assert_eq!(s.draft.body, "Check the reconnect path.");
    assert!(s.hosted.open.is_none());
    let reread = take_commands(&mut w);
    assert!(reread.iter().any(|c| matches!(
        &c.kind,
        Kind::Review { work, attempt: Some(a) } if work == "work" && a == "attempt"
    )));
    // Opening the pull request from the queue goes to its tab, not over this one.
    act(&mut w, Action::HostedOpen(pr));
    let s = w.resource::<State>().unwrap();
    assert_eq!(s.active, 1);
    assert_eq!(s.tabs[0].id, Some(Next::Forge("work".into())));
    // Nothing moves while an answer is out.
    w.resource_mut::<State>().unwrap().hosted.writing = Some(5);
    act(&mut w, Action::ShowTab(0));
    assert_eq!(w.resource::<State>().unwrap().active, 1);
    w.resource_mut::<State>().unwrap().hosted.writing = None;
    // Closing the front tab shows the other; one left hides the row.
    act(&mut w, Action::CloseTab(1));
    let s = w.resource::<State>().unwrap();
    assert_eq!((s.tabs.len(), s.active), (1, 0));
    assert_eq!(s.work.as_deref(), Some("work"));
    assert!(w.has::<Hidden>(strip));
}
/// A second pull request open in its own tab, in front; `beside` keeps
/// the first in view next to it.
pub(crate) fn open_second_tab(w: &mut World, beside: bool) {
    let second = Next::Hosted("github|github.com|entasis/medousa|42".into());
    act(
        w,
        if beside {
            Action::OpenBeside(second)
        } else {
            Action::OpenNew(second)
        },
    );
    for _ in 0..2 {
        for c in take_commands(w) {
            let result = match read_op(&c) {
                "get" => json!({"kind":"review","review":pull_request(42, "GitHub in Accounts")}),
                "files" => json!({"kind":"files","files":[
                    {"path":"apps/medousa-native/src/settings.rs","previous_path":null,"status":"modified","additions":40,"deletions":3}
                ],"next_cursor":null}),
                _ => json!({"kind":"checks","checks":[],"next_cursor":null}),
            };
            answer(w, c, result);
        }
    }
}
/// Runs the first action drawn for the pane beside whose inner action matches.
fn act_beside(w: &mut World, pick: fn(&Action) -> bool) {
    let id = w
        .resource::<State>()
        .unwrap()
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Beside(inner) if pick(inner)))
        .map(|(id, _)| *id)
        .expect("an action beside");
    assert!(action(w, &HostIntent::Command(id)));
    sync(w);
}
#[test]
fn a_review_opens_beside_another_and_each_pane_acts_for_its_own() {
    let mut w = seeded();
    // Two panes need a wide window.
    w.insert_resource(Viewport::new(1300., 850.));
    hosted_world(&mut w);
    let pr = "github|github.com|entasis/medousa|41".to_owned();
    act(&mut w, Action::OpenBeside(Next::Hosted(pr.clone())));
    for c in take_commands(&mut w) {
        if read_op(&c) == "get" {
            answer(
                &mut w,
                c,
                json!({"kind":"review","review":pull_request(41, "Native reviews polish")}),
            );
        }
    }
    take_commands(&mut w);
    sync(&mut w);
    let s = w.resource::<State>().unwrap();
    assert!(s.split, "both reviews are on screen");
    assert_eq!((s.active, s.beside), (1, Some(0)));
    assert!(!w.has::<Hidden>(s.right.unwrap()));
    let shown = texts(&w);
    assert!(
        shown.contains(&"Review terminal lifecycle".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"Native reviews polish".to_owned()));
    // The Forge review sits beside; its Changes tab brings it forward first.
    act_beside(&mut w, |a| matches!(a, Action::Changes));
    let s = w.resource::<State>().unwrap();
    assert_eq!((s.active, s.beside), (0, Some(1)));
    assert_eq!(s.work.as_deref(), Some("work"));
    assert!(s.changes && s.split);
    // Words typed in the pull request's pane, now beside, stay with it.
    let field = w.resource::<State>().unwrap().beside_body.unwrap();
    w.get_mut::<Label>(field).unwrap().text = "Looks right to me.".into();
    sync(&mut w);
    act_beside(&mut w, |a| matches!(a, Action::HostedLens(_)));
    let s = w.resource::<State>().unwrap();
    assert!(s.hosted.open.is_some());
    assert_eq!(s.draft.body, "Looks right to me.");
    // Show alone: one pane again, both tabs kept.
    act(&mut w, Action::Alone);
    let s = w.resource::<State>().unwrap();
    assert!(!s.split && s.tabs.len() == 2);
    assert!(w.has::<Hidden>(s.right.unwrap()));
}
#[test]
fn asking_medousa_starts_a_chat_about_the_file_with_the_review_attached() {
    use crate::menus::tests::{middle, pick, right_click};
    let mut a = menu_app();
    let at = middle(a.world(), labelled(a.world(), "main.rs"));
    right_click(&mut a, at);
    pick(&mut a, "Ask Medousa about this file");
    for _ in 0..2 {
        a.update();
    }
    assert_eq!(
        crate::surfaces::active(a.world()),
        crate::surfaces::SurfaceId::Chat
    );
    // Written, not sent: the question is the person's to finish.
    let (text, refs) = crate::ui::composer_draft(a.world());
    assert!(
        text.starts_with("About `src/main.rs` in the Forge review “"),
        "{text:?}"
    );
    assert!(matches!(
        refs.as_slice(),
        [medousa_types::TurnResourceReference::CodeProject { work_id, .. }] if work_id == "work"
    ));
}
#[test]
fn the_underline_glides_and_a_confirmation_fades_in() {
    let mut w = seeded();
    let keyed = |w: &World, prefix: &str| {
        w.query::<super::flip::Keyed>()
            .into_iter()
            .find(|(_, k)| k.0.starts_with(prefix))
            .map(|(e, _)| e)
    };
    // As if laid out: things are somewhere before the next redraw.
    let all: Vec<_> = w
        .query::<super::flip::Keyed>()
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    for e in all {
        w.insert(
            e,
            Rect {
                x: 10.,
                y: 10.,
                w: 60.,
                h: 20.,
            },
        );
    }
    act(&mut w, Action::Changes);
    let underline = keyed(&w, "underline:forge:").unwrap();
    assert!(rndr_core::motion::is_animating(&w, underline));
    let card = keyed(&w, "card:forge:").unwrap();
    assert_ne!(rndr_core::motion::value(&w, card, Prop::Opacity), Some(0.));
    w.insert(
        card,
        Rect {
            x: 10.,
            y: 400.,
            w: 600.,
            h: 120.,
        },
    );
    body(&mut w, "Looks good");
    act(&mut w, Action::Approve);
    let card = keyed(&w, "card:forge:work:true").unwrap();
    assert_eq!(rndr_core::motion::value(&w, card, Prop::Opacity), Some(0.));
    assert_eq!(rndr_core::motion::target(&w, card, Prop::Opacity), Some(1.));
}
#[test]
fn a_review_still_loading_shows_a_named_placeholder() {
    let mut w = world();
    let s = w.resource_mut::<State>().unwrap();
    s.work = Some("work".into());
    s.read_pending = Some(1);
    s.redraw = true;
    sync(&mut w);
    assert!(!texts(&w).iter().any(|t| t == "Loading sealed review…"));
    let (bars, _) = w
        .query::<Semantics>()
        .into_iter()
        .find(|(_, m)| m.name.as_deref() == Some("Loading sealed review…"))
        .unwrap();
    assert!(rndr_core::motion::is_playing(&w, bars, Prop::Opacity));
}
