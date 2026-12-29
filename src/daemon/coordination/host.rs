//! Daemon-composed terminal inbox recovery. Never launches or reattaches a peer
//! process from a disk claim. Assistant-owned work resumes in its originating
//! chat with the current session authority.
use super::{LocalPeerDispatcher, MAX_CONTEXT_BYTES, OwnerIntakeResult};
use crate::{daemon::state::AppState, request_principal::RequestPrincipal};
use anyhow::{Result, bail};
use medousa_acp_client::coordination::store::CoordinationStore;
use medousa_forge::execution::ExecutionClass;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};
use tokio::sync::watch;

static HOST: OnceLock<Arc<LocalPeerDispatcher>> = OnceLock::new();

/// Internal service composition; model intent tools must authenticate the admitted
/// owner turn and cannot use this getter to infer operator approval.
pub fn local_coordination_host() -> Option<Arc<LocalPeerDispatcher>> {
    HOST.get().cloned()
}

pub(crate) fn wake_work_coordinator() {
    if let Some(host) = HOST.get() {
        host.wake.notify_one();
    }
}

pub async fn start_local_coordination_host(
    state: AppState,
    runtime_id: String,
    shutdown: watch::Receiver<bool>,
) -> Result<tokio::task::JoinHandle<()>> {
    if HOST.get().is_some() {
        bail!("local coordination host already composed");
    }
    let store = state
        .forge_execution
        .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, || {
            Ok(CoordinationStore::open(
                &crate::paths::medousa_data_dir().join("coordination"),
            ))
        })
        .await??;
    let host = Arc::new(LocalPeerDispatcher::new(
        state,
        runtime_id,
        Arc::new(store),
    )?);
    if let Err(error) = host.recover_launch_waits().await {
        tracing::warn!(%error, "rejected launch wait recovery deferred");
    }
    HOST.set(host.clone())
        .map_err(|_| anyhow::anyhow!("coordination host composition race"))?;
    Ok(tokio::spawn(run_host(host, shutdown)))
}

async fn run_host(host: Arc<LocalPeerDispatcher>, mut shutdown: watch::Receiver<bool>) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut workers = tokio::task::JoinSet::new();
    let mut active = HashMap::new();
    let mut retry_after = HashMap::new();
    let mut worker_keys = HashMap::new();
    let mut cursor: Option<String> = None;
    let mut work_cursor: Option<String> = None;
    let mut review_cursor: Option<String> = None;
    let mut intake_cursor: Option<String> = None;
    let mut work_workers = tokio::task::JoinSet::new();
    let mut intake_workers = tokio::task::JoinSet::new();
    loop {
        if *shutdown.borrow() {
            break;
        }
        let mut recover_work = false;
        tokio::select! {
            changed = shutdown.changed() => { if changed.is_err() || *shutdown.borrow() { break; } },
            _ = interval.tick() => { recover_work = true; },
            _ = host.wake.notified() => { recover_work = true; },
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)), if intake_cursor.is_some() && intake_workers.is_empty() => { recover_work = true; },
            finished = work_workers.join_next(), if !work_workers.is_empty() => {
                match finished {
                    Some(Ok(Err(error))) => tracing::warn!(%error, "work coordination retained for reconciliation"),
                    Some(Err(error)) => tracing::warn!(%error, "work coordination interrupted; native claims retained"),
                    _ => {},
                }
            },
            finished = intake_workers.join_next(), if !intake_workers.is_empty() => {
                match finished {
                    Some(Ok(Err(error))) => tracing::warn!(%error, "provider stage event retained for reconciliation"),
                    Some(Err(error)) => tracing::warn!(%error, "provider intake interrupted; journal decision remains atomic"),
                    _ => {},
                }
            },
            finished = workers.join_next_with_id(), if !workers.is_empty() => {
                match finished {
                    Some(Ok((worker_id, (key, id, outcome)))) => {
                        worker_keys.remove(&worker_id);
                        active.remove(&key);
                        match outcome {
                            Ok(OwnerIntakeResult::NeedsReconciliation) => {
                                tracing::warn!(event_id = %id, "owner intake retained for durable reconciliation");
                                retry_after.insert(key, tokio::time::Instant::now() + std::time::Duration::from_secs(30));
                            },
                            Ok(OwnerIntakeResult::DeferredBusy) => { retry_after.insert(key, tokio::time::Instant::now() + std::time::Duration::from_secs(30)); },
                            Ok(_) => {},
                            Err(error) => { tracing::warn!(event_id = %id, %error, "owner event retained; recovery approval/visibility unavailable"); retry_after.insert(key, tokio::time::Instant::now() + std::time::Duration::from_secs(300)); },
                        }
                    },
                    Some(Err(error)) => {
                        let key = worker_keys.remove(&error.id());
                        tracing::error!(%error, "owner intake worker lost; retry will reconcile the durable attempt without relaunching it");
                        if let Some(key) = key {
                            active.remove(&key);
                            retry_after.insert(key, tokio::time::Instant::now() + std::time::Duration::from_secs(30));
                        }
                    },
                    None => {},
                }
            },
        }
        if recover_work && crate::daemon::work_units::local_work_unit_host().is_some() {
            let after = review_cursor.clone();
            match host.work_io(move |native, work, _| {
                let authority = crate::workshop_authority::current().map_err(anyhow::Error::msg)?;
                let page = native.pending_review_projections(after.as_deref(), 8)?;
                for (_, assignment) in &page {
                    if assignment.channel.authority_id == *authority
                        && let Err(error) = native.project_handoff_review(&assignment.channel, &assignment.assignment_id, |record, review| work.publish_assignment_review(record, review))
                    {
                        tracing::warn!(%error, assignment = %assignment.assignment_id, "saved review awaiting Work Unit publication");
                    }
                }
                Ok(page.last().filter(|_| page.len() == 8).map(|(cursor, _)| cursor.clone()))
            }).await {
                Ok(next) => review_cursor = next,
                Err(error) => tracing::warn!(%error, "saved review recovery scan failed"),
            }
        }
        if recover_work && work_workers.is_empty() {
            let native = host.store.clone();
            let runtime = host.local_runtime_id.clone();
            let after = work_cursor.clone();
            let authority = match crate::workshop_authority::current() {
                Ok(authority) => authority.clone(),
                Err(_) => break,
            };
            let page = host
                .state
                .forge_execution
                .run(ExecutionClass::StoreIo, MAX_CONTEXT_BYTES, move || {
                    Ok(native.local_work_plans(&authority, &runtime, 2, after.as_deref()))
                })
                .await;
            match page {
                Ok(Ok(plans)) => {
                    if plans.is_empty() {
                        work_cursor = None;
                    }
                    for plan in plans {
                        work_cursor = CoordinationStore::work_plan_cursor(&plan).ok();
                        let host = host.clone();
                        work_workers
                            .spawn(async move { host.resume_work_coordination(plan).await });
                    }
                }
                other => {
                    tracing::warn!(error = ?other, "work coordination recovery scan failed closed")
                }
            }
        }
        if recover_work
            && intake_workers.is_empty()
            && let Some(work) = crate::daemon::work_units::local_work_unit_host()
        {
            let after = intake_cursor.clone();
            match work.coordinator_inboxes(after, 2).await {
                Ok(page) => {
                    intake_cursor = page.next_cursor;
                    // Two slots are reserved for each recovery family, so a
                    // backlog of native stages cannot starve provider callbacks.
                    for (domain, id) in page.assistant_units {
                        let host = host.clone();
                        intake_workers.spawn(async move {
                            host.resume_assistant_work(domain, id).await?;
                            Ok(super::work::WorkCoordinationProgress::ProviderIntake)
                        });
                    }
                    for inbox in page.inboxes {
                        let host = host.clone();
                        intake_workers
                            .spawn(async move { host.resume_provider_inbox(inbox).await });
                    }
                    for (domain, dispatch) in page.dispatches {
                        let state = host.state.clone();
                        intake_workers.spawn(async move {
                            crate::daemon::external_conversations::work_dispatch::resume(
                                state, domain, dispatch,
                            )
                            .await?;
                            Ok(super::work::WorkCoordinationProgress::ProviderIntake)
                        });
                    }
                    for (domain, wake) in page.wakes {
                        let state = host.state.clone();
                        intake_workers.spawn(async move {
                            crate::daemon::work_units::model_wake::resume(state, domain, wake)
                                .await?;
                            Ok(super::work::WorkCoordinationProgress::ProviderIntake)
                        });
                    }
                }
                Err(error) => tracing::warn!(%error, "work intake retained for reconciliation"),
            }
        }
        if workers.len() >= 4 {
            continue;
        }
        let store = host.store.clone();
        let runtime_id = host.local_runtime_id.clone();
        let after = cursor.clone();
        let authority = match crate::workshop_authority::current() {
            Ok(authority) => authority.clone(),
            Err(error) => {
                tracing::error!(%error, "coordination recovery authority unavailable");
                break;
            }
        };
        let pending = host
            .state
            .forge_execution
            .run(
                ExecutionClass::StoreIo,
                medousa_forge::execution::MAX_STORE_PAYLOAD_BYTES,
                move || {
                    Ok(store.pending_local_owner_events(
                        &authority,
                        &runtime_id,
                        8,
                        after.as_deref(),
                    ))
                },
            )
            .await;
        let events = match pending {
            Ok(Ok(events)) => events,
            other => {
                tracing::warn!(error = ?other, "coordination inbox recovery scan failed closed");
                continue;
            }
        };
        if *shutdown.borrow() {
            break;
        }
        // Rotate through the bounded inbox: blocked receipts must not starve
        // later pages. Started attempts are reconciled from their durable ticket
        // and transcript before any retry can consider a new admission.
        if events.is_empty() {
            cursor = None;
        }
        retry_after.retain(|_, when| *when > tokio::time::Instant::now());
        for event in events {
            let id = event.event_id.clone();
            let key = medousa_acp_client::coordination::store::owner_inbox::owner_event_cursor_key(
                &event,
            );
            if workers.len() >= 4 {
                break;
            }
            cursor = Some(key.clone());
            if active.contains_key(&key)
                || retry_after
                    .get(&key)
                    .is_some_and(|when| *when > tokio::time::Instant::now())
            {
                continue;
            }
            active.insert(key.clone(), ());
            let host = host.clone();
            let worker_key = key.clone();
            let abort_handle = workers.spawn(async move {
                let principal = RequestPrincipal::continuation(event.owner_principal_id.clone());
                let result = match &event.payload {
                    medousa_types::coordination::OwnerEventPayload::AssignmentTerminal {
                        assignment_id,
                        ..
                    } => {
                        host.resume_owner_intake(&principal, event.channel.clone(), assignment_id)
                            .await
                    }
                    medousa_types::coordination::OwnerEventPayload::AssignmentAccepted { .. } => {
                        host.resume_handoff_event(event.clone()).await
                    }
                    medousa_types::coordination::OwnerEventPayload::Approval { .. } => {
                        host.block_owner_event(
                            &event,
                            "approval observation requires a separate event-scoped continuation grant",
                            true,
                        )
                        .await
                    }
                    _ => host
                        .block_owner_event(
                            &event,
                            "owner event source has no admitted native continuation adapter",
                            true,
                        )
                        .await,
                };
                (worker_key, id, result)
            });
            worker_keys.insert(abort_handle.id(), key);
        }
    }
    workers.abort_all();
    intake_workers.abort_all();
    while intake_workers.join_next().await.is_some() {}
    work_workers.abort_all();
    while work_workers.join_next().await.is_some() {}
    while workers.join_next().await.is_some() {}
}
