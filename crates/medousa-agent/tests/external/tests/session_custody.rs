//! Characterize the pre-convergence public facade, not the desired host API.
use medousa_agent::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Store {
    inner: InMemoryStorage,
    operations: Mutex<Vec<(String, &'static str, usize)>>,
}
impl SessionStorage for Store {
    fn load(&self, id: &str) -> Result<Vec<ChatMessage>> {
        let history = self.inner.load(id)?;
        self.operations
            .lock()
            .unwrap()
            .push((id.into(), "load", history.len()));
        Ok(history)
    }
    fn commit(&self, id: &str, history: Vec<ChatMessage>) -> Result<()> {
        let len = history.len();
        self.inner.commit(id, history)?;
        self.operations
            .lock()
            .unwrap()
            .push((id.into(), "commit", len));
        Ok(())
    }
}
struct Local;
#[async_trait]
impl Model for Local {
    async fn complete(&self, _: ChatRequest, _: Option<&ChatOptions>) -> ModelResult<ChatResponse> {
        Ok(text_response("done"))
    }
}

#[tokio::test]
async fn stateless_prompt_bypasses_storage_and_clones_keep_session_identity() {
    let store = Arc::new(Store::default());
    let agent = Agent::builder()
        .model(Local)
        .storage(store.clone())
        .build()
        .unwrap();
    agent.prompt("stateless").await.unwrap();
    assert!(store.operations.lock().unwrap().is_empty());
    let session = agent.session();
    let clone = session.clone();
    let other = agent.session();
    assert_ne!(session.id(), other.id());
    assert_eq!(session.id(), clone.id());
    session.prompt("first").await.unwrap();
    clone.prompt("second").await.unwrap();
    other.prompt("independent").await.unwrap();
    assert_eq!(
        *store.operations.lock().unwrap(),
        vec![
            (session.id().to_owned(), "load", 0),
            (session.id().to_owned(), "commit", 2),
            (session.id().to_owned(), "load", 2),
            (session.id().to_owned(), "commit", 4),
            (other.id().to_owned(), "load", 0),
            (other.id().to_owned(), "commit", 2),
        ]
    );
}
