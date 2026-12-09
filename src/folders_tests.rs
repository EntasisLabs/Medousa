use std::fs;

use axum::body::{Body, to_bytes};
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::*;
use crate::folders_text::{MAX_BYTES, digest};
use crate::request_principal::TransportClass;

struct Fixtures {
    _temp: tempfile::TempDir,
    base: PathBuf,
    data: PathBuf,
    root: PathBuf,
}

impl Fixtures {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let data = base.join("daemon-data");
        let root = base.join("project");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&root).unwrap();
        Self {
            _temp: temp,
            base,
            data,
            root,
        }
    }

    fn state(&self) -> FolderState {
        FolderState::new(self.data.clone(), vec![self.data.clone()])
    }
}

async fn request(
    state: &FolderState,
    principal: RequestPrincipal,
    method: Method,
    path: &str,
    data: Value,
) -> (Status, Value) {
    let app = surface()
        .with_state(state.clone())
        .into_router()
        .layer(Extension(principal));
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(data.to_string()))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    (status, body)
}

fn admin() -> RequestPrincipal {
    RequestPrincipal::local_app_with_generation(
        Arc::from("test-local"),
        TransportClass::Loopback,
        0,
    )
}

fn reader() -> RequestPrincipal {
    RequestPrincipal::external_agent(
        Arc::from("test-reader"),
        "reader".into(),
        false,
        TransportClass::Direct,
    )
}

fn member() -> RequestPrincipal {
    RequestPrincipal::portal_for_test(Some("user:member"), false)
}

async fn register_path(state: &FolderState, path: &std::path::Path) -> String {
    let (status, body) =
        request(state, admin(), Method::POST, ROOTS, json!({ "path": path })).await;
    assert_eq!(status, Status::OK, "{body}");
    body["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn registered_roots_reload_and_role_checks_precede_io() {
    let f = Fixtures::new();
    fs::write(f.root.join("a.txt"), "original").unwrap();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    let new_state = f.state();
    let url = format!("/v1/folders/{id}/file");
    let (status, body) = request(
        &new_state,
        reader(),
        Method::GET,
        &format!("{url}?path=a.txt"),
        Value::Null,
    )
    .await;
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["readonly"], true);
    assert_eq!(body["content"], "original");
    for method in [Method::PUT, Method::POST, Method::PATCH, Method::DELETE] {
        assert_eq!(
            request(&new_state, reader(), method, &url, Value::Null)
                .await
                .0,
            Status::FORBIDDEN
        );
    }
    assert_eq!(
        request(&new_state, member(), Method::POST, ROOTS, Value::Null)
            .await
            .0,
        Status::FORBIDDEN
    );
    assert_eq!(
        request(&new_state, member(), Method::GET, BROWSE, Value::Null)
            .await
            .0,
        Status::FORBIDDEN
    );
    let root_url = format!("/v1/folders/{id}");
    assert_eq!(
        request(&new_state, member(), Method::DELETE, &root_url, Value::Null)
            .await
            .0,
        Status::FORBIDDEN
    );
    assert_eq!(
        request(&new_state, admin(), Method::DELETE, &root_url, Value::Null)
            .await
            .0,
        Status::NO_CONTENT
    );
    assert_eq!(
        request(
            &f.state(),
            member(),
            Method::GET,
            &format!("{url}?path=a.txt"),
            Value::Null
        )
        .await
        .0,
        Status::NOT_FOUND
    );
    assert_eq!(
        fs::read_to_string(f.root.join("a.txt")).unwrap(),
        "original"
    );
    assert!(!f.data.join("forge").exists());
    assert!(!f.data.join("vault").exists());
    assert!(!f.data.join("product_config.json").exists());
}

#[tokio::test]
async fn text_write_preserves_bytes_on_stale_and_preserves_bom_and_mode_on_success() {
    let f = Fixtures::new();
    let path = f.root.join("a.txt");
    let original = b"\xef\xbb\xbfa\r\n";
    fs::write(&path, original).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    }
    let id = register_path(&f.state(), &f.root).await;
    let url = format!("/v1/folders/{id}/file");
    let state = f.state();
    let (status, body) = request(
        &state,
        member(),
        Method::PUT,
        &url,
        json!({"path":"a.txt", "content":"stale\n", "expected_digest":digest(b"old")}),
    )
    .await;
    assert_eq!(status, Status::CONFLICT, "{body}");
    assert_eq!(body["code"], "conflict");
    assert_eq!(body["details"]["current_digest"], digest(original));
    assert_eq!(fs::read(&path).unwrap(), original);
    let (status, body) = request(
        &state,
        member(),
        Method::PUT,
        &url,
        json!({"path":"a.txt", "content":"fresh\n", "expected_digest":digest(original)}),
    )
    .await;
    let saved = b"\xef\xbb\xbffresh\r\n";
    assert_eq!(status, Status::OK, "{body}");
    assert_eq!(body["digest"], digest(saved));
    assert_eq!(fs::read(&path).unwrap(), saved);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
        );
    }
    assert_eq!(fs::read_dir(&f.root).unwrap().count(), 1);
    let events = f.state().0.registry.mutations().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].outcome, Outcome::Unconfirmed);
    assert_eq!(events[1].outcome, Outcome::Completed);
    assert_eq!(events[1].profile_id, "user:member");
    assert_eq!(events[1].folder_id, id);
    assert_eq!(events[1].path, "a.txt");
}

#[test]
fn binary_limits_and_no_clobber() {
    let f = Fixtures::new();
    fs::write(f.root.join("binary"), b"a\0b").unwrap();
    fs::write(f.root.join("text"), b"abc").unwrap();
    fs::File::create(f.root.join("huge"))
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    let protect = Protection::new([f.data.clone()]).unwrap();
    let grant = protect.admit(f.root.to_str().unwrap(), None).unwrap();
    let folder = protect.open(&grant).unwrap();
    assert!(matches!(
        folder.read("huge", true),
        Ok(FolderFileResponse::TooLarge { too_large: true })
    ));
    assert!(matches!(
        folder.read("binary", true),
        Ok(FolderFileResponse::Binary { binary: true })
    ));
    assert_eq!(
        folder
            .write(FolderWriteRequest {
                path: "binary".into(),
                content: "text".into(),
                expected_digest: digest(b"a\0b")
            })
            .unwrap_err()
            .status,
        Status::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        folder
            .create(FolderCreateRequest {
                path: "text".into(),
                kind: FolderCreateKind::File,
                content: None
            })
            .unwrap_err()
            .status,
        Status::CONFLICT
    );
    assert_eq!(
        folder
            .move_entry(FolderMoveRequest {
                path: "text".into(),
                destination: "binary".into()
            })
            .unwrap_err()
            .status,
        Status::CONFLICT
    );
    assert_eq!(
        folder
            .create(FolderCreateRequest {
                path: "huge-create".into(),
                kind: FolderCreateKind::File,
                content: Some("a".repeat(MAX_BYTES + 1))
            })
            .unwrap_err()
            .status,
        Status::PAYLOAD_TOO_LARGE
    );
    assert!(!f.root.join("huge-create").exists());
    assert_eq!(fs::read(f.root.join("binary")).unwrap(), b"a\0b");
    assert_eq!(fs::read(f.root.join("text")).unwrap(), b"abc");
}

#[test]
fn browse_does_not_create_a_grant_and_protected_storage_is_hidden() {
    let f = Fixtures::new();
    fs::write(f.data.join("secret.txt"), "protected").unwrap();
    let worktree = f.base.join(".medousa-worktree-example");
    fs::create_dir(&worktree).unwrap();
    let protect = Protection::new([f.data.clone()]).unwrap();
    let browse = protect.browse(f.base.to_str().unwrap()).unwrap();
    assert!(browse.entries.iter().any(|e| e.name == "project"));
    assert!(
        !browse
            .entries
            .iter()
            .any(|e| e.name == "daemon-data" || e.name == ".medousa-worktree-example")
    );
    assert!(f.state().0.registry.load().unwrap().is_empty());
    assert_eq!(
        protect
            .admit(f.data.to_str().unwrap(), None)
            .unwrap_err()
            .status,
        Status::FORBIDDEN
    );
    assert_eq!(
        protect
            .admit(worktree.to_str().unwrap(), None)
            .unwrap_err()
            .status,
        Status::FORBIDDEN
    );
    let grant = protect.admit(f.base.to_str().unwrap(), None).unwrap();
    let folder = protect.open(&grant).unwrap();
    for path in [
        "daemon-data/secret.txt",
        ".medousa-worktree-example/a",
        ".git/config",
    ] {
        assert_eq!(
            folder.read(path, true).unwrap_err().status,
            Status::FORBIDDEN
        );
    }
    assert!(folder.read("../secret.txt", true).is_err());
    assert!(folder.read("/secret.txt", true).is_err());
    assert!(folder.read("a\\b", true).is_err());
    let single_file = f.root.join("file.txt");
    fs::write(&single_file, "plain text").unwrap();
    assert!(protect.admit(single_file.to_str().unwrap(), None).is_err());
}

#[cfg(unix)]
#[test]
fn links_and_replaced_root_fail_closed() {
    use std::os::unix::fs::symlink;
    let f = Fixtures::new();
    let secret = f.data.join("secret.txt");
    fs::write(&secret, "protected").unwrap();
    symlink(&f.data, f.root.join("dir-alias")).unwrap();
    symlink(&secret, f.root.join("alias")).unwrap();
    fs::hard_link(&secret, f.root.join("hard")).unwrap();
    let protect = Protection::new([f.data.clone()]).unwrap();
    assert_eq!(
        protect
            .admit(f.root.join("dir-alias").to_str().unwrap(), None)
            .unwrap_err()
            .status,
        Status::FORBIDDEN
    );
    let grant = protect.admit(f.root.to_str().unwrap(), None).unwrap();
    let folder = protect.open(&grant).unwrap();
    for path in ["dir-alias/secret.txt", "alias", "hard"] {
        assert_eq!(
            folder.read(path, true).unwrap_err().status,
            Status::FORBIDDEN
        );
    }
    fs::rename(&f.root, f.base.join("original")).unwrap();
    fs::create_dir(&f.root).unwrap();
    assert!(protect.open(&grant).is_err());
}

#[tokio::test]
async fn updated_workshop_protection_applies_to_an_existing_broad_grant() {
    let f = Fixtures::new();
    let state = f.state();
    let sibling = f.base.join("another-workshop");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("secret"), "protected").unwrap();
    let id = register_path(&state, &f.base).await;
    fs::write(
        f.data.join("workshops.json"),
        json!({"workshops": [
            {"kind":"local", "dataDir": sibling}
        ]})
        .to_string(),
    )
    .unwrap();
    let url = format!("/v1/folders/{id}/file?path=another-workshop%2Fsecret");
    let (status, _) = request(&state, reader(), Method::GET, &url, Value::Null).await;
    assert_eq!(status, Status::FORBIDDEN);
}

#[test]
fn stale_trash_does_not_invoke_os_trash() {
    let f = Fixtures::new();
    let path = f.root.join("text");
    fs::write(&path, "newer").unwrap();
    let protect = Protection::new([f.data.clone()]).unwrap();
    let grant = protect.admit(f.root.to_str().unwrap(), None).unwrap();
    let folder = protect.open(&grant).unwrap();
    let error = folder.trash("text", Some(&digest(b"older"))).unwrap_err();
    assert_eq!(error.status, Status::CONFLICT);
    assert_eq!(error.current_digest.unwrap(), digest(b"newer"));
    assert_eq!(fs::read(&path).unwrap(), b"newer");
}

#[tokio::test]
async fn shared_unbound_and_unavailable_journal_cannot_mutate() {
    let f = Fixtures::new();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    let url = format!("/v1/folders/{id}/file");
    let unbound = RequestPrincipal::portal_for_test(None, false);
    let payload = json!({"path":"a.txt", "kind":"file", "content":"unchanged"});
    assert_eq!(
        request(&state, unbound, Method::POST, &url, payload.clone())
            .await
            .0,
        Status::FORBIDDEN
    );
    assert!(state.0.registry.mutations().unwrap().is_empty());
    fs::write(
        f.data.join("plain-folder-mutations-v1.json"),
        "not a journal",
    )
    .unwrap();
    assert_eq!(
        request(&state, member(), Method::POST, &url, payload)
            .await
            .0,
        Status::INTERNAL_SERVER_ERROR
    );
    assert!(!f.root.join("a.txt").exists());
}

#[tokio::test]
async fn create_and_move_record_authenticated_actor_without_changing_text() {
    let f = Fixtures::new();
    let id = register_path(&f.state(), &f.root).await;
    let url = format!("/v1/folders/{id}/file");
    let state = f.state();
    let content = "  source\r\nunchanged\n";
    assert_eq!(
        request(
            &state,
            member(),
            Method::POST,
            &url,
            json!({"path":"a.txt", "kind":"file", "content":content})
        )
        .await
        .0,
        Status::CREATED
    );
    let other = RequestPrincipal::portal_for_test(Some("user:other"), false);
    assert_eq!(
        request(
            &state,
            other,
            Method::PATCH,
            &url,
            json!({"path":"a.txt", "destination":"b.txt"})
        )
        .await
        .0,
        Status::OK
    );
    assert!(!f.root.join("a.txt").exists());
    assert_eq!(fs::read(f.root.join("b.txt")).unwrap(), content.as_bytes());
    let events = f.state().0.registry.mutations().unwrap();
    assert_eq!(events[0].profile_id, "user:member");
    assert_eq!(events[1].profile_id, "user:other");
    assert_eq!(events[1].destination.as_deref(), Some("b.txt"));
    assert!(
        events
            .iter()
            .all(|event| event.outcome == Outcome::Completed)
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "moves one disposable fixture into the current user's native Trash"]
async fn native_trash_round_trip_to_os() {
    let f = Fixtures::new();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    let name = format!("medousa-f0-trash-{}.txt", uuid::Uuid::new_v4());
    let source = f.root.join(&name);
    let bytes = b"disposable Medousa F0 native trash fixture\n";
    fs::write(&source, bytes).unwrap();
    let url = format!(
        "/v1/folders/{id}/file?path={name}&expected_digest={}",
        digest(bytes)
    );
    let (status, body) = request(&state, member(), Method::DELETE, &url, Value::Null).await;
    assert_eq!(
        status,
        Status::NO_CONTENT,
        "{body}; source still present: {}",
        source.exists()
    );
    assert!(!source.exists());
    let trashed = dirs::home_dir().unwrap().join(".Trash").join(&name);
    assert_eq!(
        fs::read(&trashed).unwrap_or_else(|error| panic!("cannot verify {trashed:?}: {error}")),
        bytes
    );
    let events = f.state().0.registry.mutations().unwrap();
    assert_eq!(events[0].operation, "trash");
    assert_eq!(events[0].outcome, Outcome::Completed);
    eprintln!("disposable native trash fixture verified at {trashed:?}");
}

#[tokio::test]
async fn folder_stream_reports_external_write_with_disk_digest() {
    use futures_util::StreamExt as _;
    let f = Fixtures::new();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    let file = f.root.join("draft.txt");
    fs::write(&file, "before\n").unwrap();
    let app = surface()
        .with_state(state)
        .into_router()
        .layer(Extension(reader()));
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/v1/folders/{id}/stream"))
                .header("accept", "text/event-stream")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    fs::write(&file, "external\n").unwrap();
    let mut body = response.into_body().into_data_stream();
    let latest = digest(b"external\n");
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while let Some(chunk) = body.next().await {
            let chunk = chunk.unwrap();
            let text = std::str::from_utf8(&chunk).unwrap();
            for frame in text.lines().filter_map(|line| line.strip_prefix("data: ")) {
                let batch: FolderChangeBatch = serde_json::from_str(frame).unwrap();
                if batch
                    .changes
                    .iter()
                    .any(|c| c.path == "draft.txt" && c.digest.as_deref() == Some(&latest))
                {
                    return;
                }
            }
        }
        panic!("stream ended before delivering the external write");
    })
    .await
    .expect("external write notification timed out");
}

#[tokio::test]
async fn folder_index_and_search_ignore_excluded_tree_and_return_lines() {
    let f = Fixtures::new();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    fs::write(f.root.join(".gitignore"), "ignored/\n").unwrap();
    fs::create_dir(f.root.join("ignored")).unwrap();
    fs::write(f.root.join("ignored/private.txt"), "Needle").unwrap();
    fs::write(f.root.join("visible.txt"), "zero\nUnicode é Needle\n").unwrap();
    let (status, index) = request(
        &state,
        reader(),
        Method::GET,
        &format!("/v1/folders/{id}/index"),
        Value::Null,
    )
    .await;
    assert_eq!(status, Status::OK, "{index}");
    assert!(
        index["paths"]
            .as_array()
            .unwrap()
            .contains(&json!("visible.txt"))
    );
    assert!(
        !index["paths"]
            .as_array()
            .unwrap()
            .contains(&json!("ignored/private.txt"))
    );
    let (status, search) = request(
        &state,
        reader(),
        Method::GET,
        &format!("/v1/folders/{id}/search?q=needle&glob=*.txt"),
        Value::Null,
    )
    .await;
    assert_eq!(status, Status::OK, "{search}");
    assert_eq!(
        search["matches"],
        json!([{"path":"visible.txt","line":2,"column":11,"preview":"Needle"}])
    );
}

#[tokio::test]
async fn ignore_rules_hold_past_many_folders() {
    let f = Fixtures::new();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    for i in 0..100 {
        let package = f.root.join(format!("package{i}"));
        fs::create_dir_all(package.join("node_modules")).unwrap();
        fs::write(package.join(".gitignore"), "node_modules/\n").unwrap();
        fs::write(package.join("node_modules/hidden.js"), "Needle").unwrap();
        fs::write(package.join("kept.js"), "").unwrap();
    }
    let get = |path: String| {
        let state = &state;
        async move {
            request(state, reader(), Method::GET, &path, Value::Null)
                .await
                .1
        }
    };
    let index = get(format!("/v1/folders/{id}/index")).await;
    let paths = index["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 200, "kept.js and .gitignore per package");
    let search = get(format!("/v1/folders/{id}/search?q=needle")).await;
    assert_eq!(search["matches"], json!([]));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn reads_do_not_wait_for_folder_mutations() {
    let f = Fixtures::new();
    fs::write(f.root.join("a.txt"), "a").unwrap();
    let state = f.state();
    let id = register_path(&state, &f.root).await;
    let _busy = state.0.serial.lock().unwrap();
    for route in ["file?path=a.txt", "tree", "index", "search?q=a"] {
        let (status, _) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            request(
                &state,
                reader(),
                Method::GET,
                &format!("/v1/folders/{id}/{route}"),
                Value::Null,
            ),
        )
        .await
        .expect(route);
        assert_eq!(status, Status::OK);
    }
}

#[test]
fn watch_noise_is_build_output_not_open_files() {
    let f = Fixtures::new();
    fs::create_dir_all(f.root.join("app/dist")).unwrap();
    fs::write(f.root.join(".gitignore"), "target/\n.env\n").unwrap();
    fs::write(f.root.join("app/.gitignore"), "dist\n").unwrap();
    let mut noise = crate::folders_fs::Noise::new(f.root.clone());
    for (path, dropped) in [
        ("target/debug/a.o", true),
        ("app/dist/a.js", true),
        (".git/index", true),
        ("app/main.rs", false),
        (".env", false),
        ("dist/kept.js", false),
    ] {
        assert_eq!(noise.drops(&f.root.join(path)), dropped, "{path}");
    }
}

#[test]
fn folders_move_whole_unless_they_hold_a_governed_checkout() {
    let f = Fixtures::new();
    fs::create_dir_all(f.root.join("old/.git")).unwrap();
    fs::write(f.root.join("old/a.png"), b"\0").unwrap();
    fs::create_dir_all(f.root.join("busy/.medousa-worktree-x")).unwrap();
    let protect = Protection::new([f.data.clone()]).unwrap();
    let grant = protect.admit(f.root.to_str().unwrap(), None).unwrap();
    let folder = protect.open(&grant).unwrap();
    let rename = |from: &str, to: &str| {
        folder.move_entry(FolderMoveRequest {
            path: from.into(),
            destination: to.into(),
        })
    };
    rename("old", "new").unwrap();
    assert!(f.root.join("new/a.png").exists());
    assert!(rename("new", "new/inside").is_err());
    assert_eq!(
        rename("busy", "idle").unwrap_err().status,
        Status::FORBIDDEN
    );
    assert_eq!(
        folder.trash("busy", None).unwrap_err().status,
        Status::FORBIDDEN
    );
}
