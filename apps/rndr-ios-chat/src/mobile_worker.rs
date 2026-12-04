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
    sync::mpsc::{self, Receiver, Sender},
};

type Job = Box<dyn FnOnce(&mut Chat<Backend>) -> Result<()> + Send>;
pub struct Model {
    view: ChatView,
    tx: Sender<Job>,
    rx: Receiver<ChatView>,
    outstanding: usize,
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
        let view = (*chat).clone();
        let (tx, commands) = mpsc::channel::<Job>();
        let (updates, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("rndr-chat".into())
            .spawn(move || {
                for command in commands {
                    if let Err(error) = command(&mut chat) {
                        chat.fail(error);
                    }
                    if updates.send((*chat).clone()).is_err() {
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
            #[cfg(feature = "live")]
            interrupt,
        })
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(view) = self.rx.try_recv() {
            self.outstanding -= 1;
            if self.outstanding == 0 {
                self.view = view;
                changed = true;
            }
        }
        changed
    }
    pub fn busy(&self) -> bool {
        self.outstanding != 0
    }
    pub fn queue(&mut self, job: impl FnOnce(&mut Chat<Backend>) -> Result<()> + Send + 'static) {
        if self.tx.send(Box::new(job)).is_ok() {
            self.outstanding += 1;
        } else {
            self.view.state = State::Offline;
            self.view.error = Some(ChatError::Storage);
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
