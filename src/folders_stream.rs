//! Bounded, lossy invalidation stream. The filesystem remains authoritative;
//! a reset requires re-reading open files, not replaying events. Every stream
//! opens with one, which covers changes made while a client was reconnecting.
use super::*;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, stream};
use notify::{
    RecursiveMode, Watcher,
    event::{EventKind, ModifyKind, RenameMode},
};
use std::{
    collections::BTreeMap,
    convert::Infallible,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, mpsc};

const BATCH: usize = 32;
const QUEUE: usize = 64;
const SESSION: Duration = Duration::from_secs(300);

struct Watch {
    _watcher: notify::RecommendedWatcher,
    _permit: OwnedSemaphorePermit,
    receiver: mpsc::Receiver<notify::Result<notify::Event>>,
    overflow: Arc<AtomicBool>,
    root: PathBuf,
    opened: bool,
}

pub(super) async fn changes(
    State(state): State<FolderState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> std::result::Result<
    Sse<impl Stream<Item = std::result::Result<Event, Infallible>>>,
    DeclaredApiError,
> {
    let permit = state
        .0
        .stream_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            http(
                FolderError::new(
                    Status::TOO_MANY_REQUESTS,
                    "all folder stream slots are in use",
                ),
                &headers,
            )
        })?;
    let watch = run(state.clone(), headers.clone(), VaultIoClass::Scan, {
        let id = id.clone();
        move |s| {
            with_root(s, &id, |folder| {
                let root = folder.watch_root().to_owned();
                let (sender, receiver) = mpsc::channel(QUEUE);
                let overflow = Arc::new(AtomicBool::new(false));
                let lost = overflow.clone();
                let failed =
                    |_| FolderError::new(Status::SERVICE_UNAVAILABLE, "folder watch unavailable");
                let mut noise = super::super::folders_fs::Noise::new(root.clone());
                let mut watcher = notify::recommended_watcher(move |event| {
                    let event = match event {
                        Ok(event) => match relevant(event, &mut noise) {
                            Some(event) => Ok(event),
                            None => return,
                        },
                        error => error,
                    };
                    if sender.try_send(event).is_err() {
                        lost.store(true, Ordering::Release);
                    }
                })
                .map_err(failed)?;
                watcher
                    .watch(&root, RecursiveMode::Recursive)
                    .map_err(failed)?;
                Ok(Watch {
                    _watcher: watcher,
                    _permit: permit,
                    receiver,
                    overflow,
                    root,
                    opened: false,
                })
            })
        }
    })
    .await?;
    // Expire sessions to bound resource use; the next one opens with a reset.
    let end = tokio::time::Instant::now() + SESSION;
    Ok(Sse::new(stream::unfold(Some(watch), move |watch| {
        let (state, id, headers) = (state.clone(), id.clone(), headers.clone());
        async move {
            let mut watch = watch?;
            let mut raw = Vec::new();
            let opening = !std::mem::replace(&mut watch.opened, true);
            if !opening {
                // The end of a session or watcher closes the stream.
                let first = tokio::time::timeout_at(end, watch.receiver.recv())
                    .await
                    .ok()
                    .flatten()?;
                raw.push(first);
                tokio::time::sleep(Duration::from_millis(125)).await;
            }
            while raw.len() < BATCH {
                match watch.receiver.try_recv() {
                    Ok(event) => raw.push(event),
                    Err(_) => break,
                }
            }
            let root = watch.root.clone();
            let reset =
                opening || raw.len() == BATCH || watch.overflow.swap(false, Ordering::AcqRel);
            let result = run(state, headers, VaultIoClass::Scan, move |s| {
                with_root(s, &id, |folder| {
                    if folder.watch_root() != root {
                        return Err(missing_root());
                    }
                    Ok(batch(folder, raw, reset))
                })
            })
            .await;
            let (event, next) = match result {
                Ok(value) => (value, Some(watch)),
                Err(_) => (
                    FolderChangeBatch {
                        reset: true,
                        changes: vec![],
                    },
                    None,
                ),
            };
            Some((
                Ok(Event::default()
                    .data(serde_json::to_string(&event).expect("folder change batch serializes"))),
                next,
            ))
        }
    }))
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(10))))
}

/// Drop reads and changes nobody browsing the folder can see.
fn relevant(
    mut event: notify::Event,
    noise: &mut super::super::folders_fs::Noise,
) -> Option<notify::Event> {
    if event.need_rescan() {
        return Some(event);
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    event.paths.retain(|path| !noise.drops(path));
    (!event.paths.is_empty()).then_some(event)
}

fn batch(
    folder: super::super::folders_fs::Folder<'_>,
    raw: Vec<notify::Result<notify::Event>>,
    mut reset: bool,
) -> FolderChangeBatch {
    let mut paths = BTreeMap::new();
    for event in raw {
        let Ok(event) = event else {
            reset = true;
            continue;
        };
        if event.need_rescan() {
            reset = true;
        }
        if event.paths.len() > BATCH {
            reset = true;
            continue;
        }
        let renamed = matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::Both))
        ) && event.paths.len() == 2;
        if renamed
            && let (Some(from), Some(to)) = (
                folder.event_path(&event.paths[0]),
                folder.event_path(&event.paths[1]),
            )
        {
            paths.insert(to, (FolderChangeKind::Renamed, Some(from)));
            continue;
        }
        for path in event.paths {
            if let Some(path) = folder.event_path(&path) {
                let kind = match event.kind {
                    EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                        FolderChangeKind::Created
                    }
                    EventKind::Remove(_)
                    | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                        FolderChangeKind::Removed
                    }
                    // macOS does not say which side of a rename this is.
                    EventKind::Modify(ModifyKind::Name(RenameMode::Any))
                        if folder.exists(&path) =>
                    {
                        FolderChangeKind::Created
                    }
                    EventKind::Modify(ModifyKind::Name(RenameMode::Any)) => {
                        FolderChangeKind::Removed
                    }
                    _ => FolderChangeKind::Changed,
                };
                paths.insert(path, (kind, None));
            }
            if paths.len() >= BATCH {
                reset = true;
                break;
            }
        }
        if paths.len() >= BATCH {
            break;
        }
    }
    let changes = paths
        .into_iter()
        .map(|(path, (kind, from))| {
            let digest = if kind == FolderChangeKind::Removed {
                None
            } else {
                folder.event_digest(&path)
            };
            FolderChange {
                path,
                kind,
                from,
                digest,
            }
        })
        .collect();
    FolderChangeBatch { reset, changes }
}
