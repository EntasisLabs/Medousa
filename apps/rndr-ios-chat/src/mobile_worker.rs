//! UIKit owns the latest immutable view. One worker owns the journal and client.
use medousa_fixture_chat::{
    chat::{Chat, ChatView, State},
    client::{ChatError, Result},
    store::Store,
};
#[cfg(not(feature = "live"))]
type Backend = medousa_fixture_chat::fixture::Fixture;
#[cfg(feature = "live")]
type Backend = medousa_fixture_chat::live::Live;
use std::{
    ops::Deref,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};

type Job = Box<dyn FnOnce(&mut Chat<Backend>) -> Result<()> + Send>;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Draft,
    Action,
}

#[derive(Default)]
pub struct Changes {
    pub scene: bool,
    pub transcript: bool,
}

pub(crate) fn send_enabled(view: &ChatView, action_in_flight: bool) -> bool {
    view.can_send() && !action_in_flight
}
pub struct Model {
    view: Arc<ChatView>,
    tx: Sender<(Work, Job)>,
    rx: Receiver<(Work, Arc<ChatView>)>,
    outstanding: usize,
    actions: usize,
    worker_failed: bool,
    #[cfg(feature = "live")]
    interrupt: tokio::sync::watch::Sender<u64>,
}
impl Deref for Model {
    type Target = ChatView;
    fn deref(&self) -> &ChatView {
        &self.view
    }
}
impl Model {
    pub fn open(
        store: Store,
        #[cfg(not(feature = "live"))] scenario: medousa_fixture_chat::fixture::Scenario,
    ) -> Result<Self> {
        #[cfg(feature = "live")]
        let (interrupt, receiver) = tokio::sync::watch::channel(0u64);
        #[cfg(feature = "live")]
        let client = Backend::new(
            Box::new(medousa_fixture_chat::live::Keychain),
            store.clone(),
            receiver,
        )?;
        #[cfg(not(feature = "live"))]
        let client = Backend::open(store.clone(), scenario)?;
        let mut chat = Chat::open(store, client)?;
        #[cfg(feature = "live")]
        if chat.state == State::Unpaired && chat.client.load_grant().unwrap_or(false) {
            chat.pair();
        }
        let view = Arc::new((*chat).clone());
        let mut published = Arc::clone(&view);
        let (tx, commands) = mpsc::channel::<(Work, Job)>();
        let (updates, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("rndr-chat".into())
            .spawn(move || {
                for (kind, command) in commands {
                    if let Err(error) = command(&mut chat) {
                        chat.fail(error);
                    }
                    if !published.same_scene(&chat) || published.draft() != chat.draft() {
                        published = Arc::new((*chat).clone());
                    }
                    // A completion is required even if there is no new UI snapshot.
                    if updates.send((kind, Arc::clone(&published))).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| ChatError::Storage)?;
        Ok(Self {
            view,
            tx,
            rx,
            outstanding: 0,
            actions: 0,
            worker_failed: false,
            #[cfg(feature = "live")]
            interrupt,
        })
    }
    pub fn poll(&mut self) -> Changes {
        let mut latest = None;
        while let Ok((kind, view)) = self.rx.try_recv() {
            self.outstanding -= 1;
            self.actions -= usize::from(kind == Work::Action);
            // Publish completed actions even while newer draft saves are queued;
            // processing keyboard input must not hide a real status or reply.
            latest = Some(view);
        }
        let mut changes = Changes::default();
        if let Some(view) = latest
            && !Arc::ptr_eq(&self.view, &view)
        {
            changes.scene = !self.view.same_scene(&view);
            changes.transcript = !self.view.same_transcript(&view);
            self.view = view;
        }
        if std::mem::take(&mut self.worker_failed) {
            let view = Arc::make_mut(&mut self.view);
            view.state = State::Offline;
            view.error = Some(ChatError::Storage);
            changes.scene = true;
        }
        changes
    }
    pub fn busy(&self) -> bool {
        self.actions != 0
    }
    pub fn draft_pending(&self) -> bool {
        self.outstanding != self.actions
    }
    pub fn queue(
        &mut self,
        job: impl FnOnce(&mut Chat<Backend>) -> Result<()> + Send + 'static,
    ) -> bool {
        self.enqueue(Work::Action, Box::new(job))
    }
    pub fn edit(&mut self, value: String) {
        let selected = self.selected().cloned();
        self.enqueue(
            Work::Draft,
            Box::new(move |chat| {
                // Ignore events from the old field during an in-flight Back.
                if selected.is_some() && chat.selected() == selected.as_ref() {
                    chat.set_draft(value)?;
                }
                Ok(())
            }),
        );
    }
    fn enqueue(&mut self, kind: Work, job: Job) -> bool {
        if self.tx.send((kind, job)).is_ok() {
            self.outstanding += 1;
            self.actions += usize::from(kind == Work::Action);
            true
        } else {
            self.worker_failed = true;
            false
        }
    }
    pub fn lifecycle(&mut self, active: bool) {
        #[cfg(feature = "live")]
        if !active {
            self.interrupt.send_modify(|generation| *generation += 1);
        }
        self.queue(move |chat| {
            if active {
                chat.resume();
                Ok(())
            } else {
                chat.suspend()
            }
        });
    }
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;
    use medousa_fixture_chat::fixture::Scenario;
    use std::time::Duration;

    fn complete(model: &mut Model) -> Changes {
        for _ in 0..500 {
            let outstanding = model.outstanding;
            let changes = model.poll();
            if model.outstanding < outstanding {
                return changes;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("No worker completion");
    }

    #[test]
    fn draft_jobs_do_not_toggle_send_or_invalidate_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let mut model = Model::open(Store(dir.path().into()), Scenario::TallDelayed).unwrap();
        assert!(model.queue(|chat| {
            chat.pair();
            chat.tick()?;
            chat.tick()?;
            chat.select("workshop-chat")
        }));
        assert!(complete(&mut model).transcript);

        model.edit("First draft".into());
        assert!(model.draft_pending());
        assert!(send_enabled(&model, model.busy()));
        let changes = complete(&mut model);
        assert!(!changes.scene && !changes.transcript);
        assert_eq!(model.draft(), "First draft");

        let (started, ready) = mpsc::channel();
        let (unblock, blocked) = mpsc::channel();
        assert!(model.queue(move |chat| {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            chat.send("Explicitly submitted".into())
        }));
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        model.edit("Next draft".into());
        assert!(!send_enabled(&model, model.busy()));
        unblock.send(()).unwrap();
        assert!(complete(&mut model).transcript);
        if model.draft_pending() {
            assert!(!complete(&mut model).scene);
        }
        assert_eq!(model.draft(), "Next draft");
        assert_eq!(model.pending().unwrap().intent.text, "Explicitly submitted");

        let published = model.view.clone();
        assert!(model.queue(|chat| chat.tick())); // deterministic empty read
        let changes = complete(&mut model);
        assert!(!changes.scene && !changes.transcript);
        assert!(Arc::ptr_eq(&published, &model.view));
    }
}
