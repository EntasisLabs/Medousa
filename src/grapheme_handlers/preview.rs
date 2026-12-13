//! Native-only saved script analysis. Never use the workflow engine here.
use crate::{
    capability_catalog::{
        CapabilityManifest, capabilities_manifest_path, embedded_capability_manifest,
    },
    grapheme_host_catalog::discover_modules_with_host,
    grapheme_script::store::GraphemeScriptStore,
    request_principal::{Capability, RequestPrincipal},
};
use axum::{Extension, Json, http::StatusCode};
use grapheme_runtime::ModuleManifest;
use medousa_script_preview::{Denial, DryRun, Outcome, Proposal, Script, Snapshot};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Catalog {
    workshop: String,
    modules: Vec<ModuleManifest>,
}

pub(super) async fn catalog() -> Result<Json<Catalog>, StatusCode> {
    Ok(Json(Catalog {
        workshop: crate::workshop_authority::current()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .to_string(),
        modules: discover_modules_with_host(),
    }))
}

// Unlike normal discovery, never fall back to an open allowlist on a broken overlay.
fn allowed_modules() -> Result<Vec<String>, Denial> {
    allowed_at(&capabilities_manifest_path())
}

pub(super) fn allowed_at(path: &std::path::Path) -> Result<Vec<String>, Denial> {
    let overlay = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => embedded_capability_manifest(),
        Ok(metadata) if metadata.is_file() && metadata.len() <= 1024 * 1024 => {
            let root = crate::store_root::StoreRoot::open_nofollow(
                path.parent().ok_or(Denial::Unavailable)?,
            )
            .map_err(|_| Denial::Unavailable)?;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or(Denial::Unavailable)?;
            let file =
                crate::store_root::StorePath::parse(name).map_err(|_| Denial::Unavailable)?;
            let bytes = root
                .read_limited(&file, 1024 * 1024)
                .map_err(|_| Denial::Unavailable)?;
            let raw = std::str::from_utf8(&bytes).map_err(|_| Denial::Unavailable)?;
            toml::from_str::<CapabilityManifest>(raw).map_err(|_| Denial::Unavailable)?
        }
        _ => return Err(Denial::Unavailable),
    };
    let mut allowed = overlay.grapheme.allowed_modules;
    for id in &mut allowed {
        *id = id.trim().to_ascii_lowercase();
        if id.is_empty() {
            return Err(Denial::Unavailable);
        }
    }
    Ok(allowed)
}

fn snapshot(id: &str) -> Result<Snapshot, Denial> {
    load(id, allowed_modules()?)
}

fn load(id: &str, allowed: Vec<String>) -> Result<Snapshot, Denial> {
    let authority = crate::workshop_authority::current()
        .map_err(|_| Denial::Unavailable)?
        .to_string();
    let (entry, source) =
        GraphemeScriptStore::preview_snapshot(id).map_err(|_| Denial::Unavailable)?;
    Ok(Snapshot {
        authority,
        saved: Script {
            id: entry.id,
            version: entry.version,
            body_hash: entry.body_hash,
        },
        declared_modules: entry.modules,
        source,
        catalog: discover_modules_with_host(),
        allowed,
    })
}

type Response = Result<Json<Outcome>, StatusCode>;
async fn analyze(
    principal: RequestPrincipal,
    job: impl FnOnce() -> Result<Outcome, Denial> + Send + 'static,
) -> Response {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let caps = principal.capabilities();
    if !caps.contains(Capability::ContentRead) || !caps.contains(Capability::AdminExecute) {
        return Err(StatusCode::FORBIDDEN);
    }
    let slot = SLOTS
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let result = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        job()
    })
    .await
    .unwrap_or(Err(Denial::Unavailable));
    Ok(Json(
        result.unwrap_or_else(|reason| Outcome::Denied { reason }),
    ))
}

pub(super) async fn validate(
    Extension(principal): Extension<RequestPrincipal>,
    Json(p): Json<Proposal>,
) -> Response {
    analyze(principal, move || {
        let plan = snapshot(&p.script.id)?.validate(&p)?;
        Ok(Outcome::Validated { plan })
    })
    .await
}

pub(super) async fn dry_run(
    Extension(principal): Extension<RequestPrincipal>,
    Json(request): Json<DryRun>,
) -> Response {
    analyze(principal, move || {
        snapshot(&request.proposal.script.id)?.dry_run(&request)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grapheme_script::{GraphemeScriptService, store::with_temp_grapheme_scripts};

    #[tokio::test]
    async fn member_cannot_read_for_preview() {
        let denied = analyze(RequestPrincipal::portal_for_test(None, false), || {
            panic!("must not read")
        })
        .await;
        assert!(matches!(denied, Err(StatusCode::FORBIDDEN)));
    }

    #[test]
    fn saved_and_legacy_preview_are_read_only() {
        with_temp_grapheme_scripts(|| {
            let source = r#"query Echo { core.echo(message: "ready") { message } }"#;
            let entry =
                GraphemeScriptService::save(None, "echo", source, vec![], vec![], None, None)
                    .unwrap();
            let root = GraphemeScriptStore::root_dir();
            let policy = root.join("capabilities.toml");
            std::fs::write(&policy, "[grapheme]\nallowed_modules=[\"CORE\"]").unwrap();
            let allowed = allowed_at(&policy).unwrap();
            assert_eq!(allowed, ["core"]);
            std::fs::write(&policy, "[broken").unwrap();
            assert!(allowed_at(&policy).is_err());
            let installation = medousa_types::secrets::InstallationId::parse(
                crate::workshop_authority::TEST_INSTALLATION_ID,
            )
            .unwrap();
            let authority = crate::workshop_authority::initialize(&installation).unwrap();
            let proposal:Proposal=serde_json::from_value(serde_json::json!({
                "workshop":authority.to_string(),"work_id":"work-a","subscriber":"review","expected_revision":0,"after_seq":1,"predicate":"merged",
                "script":{"id":entry.id,"version":entry.version,"body_hash":entry.body_hash}
            })).unwrap();
            let index = std::fs::read(root.join("index.jsonl")).unwrap();
            let opaque = root.join(&entry.body_path);
            let legacy = root.join("scripts/echo.grapheme");
            for path in [&opaque, &legacy] {
                if path == &legacy {
                    std::fs::rename(&opaque, &legacy).unwrap();
                }
                let (saved, body) = GraphemeScriptStore::preview_snapshot("echo").unwrap();
                let plan = load("echo", allowed.clone())
                    .unwrap()
                    .validate(&proposal)
                    .unwrap();
                assert_eq!(plan.operations, ["core.echo"]);
                assert_eq!(saved, entry);
                assert_eq!(body, source);
                assert_eq!(std::fs::read(path).unwrap(), source.as_bytes());
                assert_eq!(std::fs::read(root.join("index.jsonl")).unwrap(), index);
            }
            assert!(!opaque.exists());
            assert!(GraphemeScriptStore::preview_snapshot("../echo").is_err());
        });
    }
}
