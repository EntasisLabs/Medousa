#![cfg(feature = "locus")]
use medousa_agent::{memory::*, *};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

struct Reader {
    calls: AtomicUsize,
    fail: bool,
}
#[async_trait]
impl MemoryContextReader for Reader {
    async fn recall(&self, req: &MemoryRecallRequest) -> ModelResult<MemoryRecallResponse> {
        self.calls.fetch_add(1, SeqCst);
        assert_eq!(req.scope.tenant_id.as_deref(), Some("tenant"));
        assert_eq!(
            req.scope.session_ids.as_deref(),
            Some(&[String::from("allowed")][..])
        );
        assert_eq!(req.limit, 3);
        assert_eq!(req.query_text.as_deref(), Some("favorite color?"));
        assert_eq!(req.fallback_policy, MemoryFallbackPolicy::Never);
        if self.fail {
            return Err(StasisError::PortFailure("offline".into()));
        }
        Ok(MemoryRecallResponse {
            nodes: vec![
                MemoryNode {
                    session_id: "outside".into(),
                    raw: "SECRET".into(),
                    ..Default::default()
                },
                MemoryNode {
                    session_id: "allowed".into(),
                    sync_key: "large".into(),
                    raw: "OVERSIZE".repeat(1000),
                    ..Default::default()
                },
                MemoryNode {
                    session_id: "allowed".into(),
                    sync_key: "color".into(),
                    raw: "raw data".into(),
                    context_summary: Some("favorite color is blue".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
    }
    async fn find(&self, _: &MemoryFindRequest) -> ModelResult<MemoryFindResponse> {
        panic!("ungranted find")
    }
    async fn graph(&self, _: &MemoryGraphRequest) -> ModelResult<MemoryGraphResponse> {
        panic!("ungranted graph")
    }
}
struct Inspect(bool);
#[async_trait]
impl Model for Inspect {
    async fn complete(
        &self,
        request: ChatRequest,
        _: Option<&ChatOptions>,
    ) -> ModelResult<ChatResponse> {
        let messages = serde_json::to_string(&request.messages).unwrap();
        assert_eq!(messages.contains("favorite color is blue"), self.0);
        assert!(!messages.contains("SECRET") && !messages.contains("OVERSIZE"));
        Ok(text_response("done"))
    }
}
#[tokio::test]
async fn scoped_recall_is_read_only_bounded_optional_and_graceful() {
    for fail in [false, true] {
        let reader = Arc::new(Reader {
            calls: AtomicUsize::new(0),
            fail,
        });
        assert!(
            RecallGrant::new(
                reader.clone(),
                MemoryScope::default(),
                3,
                256,
                Duration::from_millis(100)
            )
            .is_err()
        );
        let scope = MemoryScope {
            tenant_id: Some("tenant".into()),
            session_ids: Some(vec!["allowed".into()]),
            ..Default::default()
        };
        let grant =
            RecallGrant::new(reader.clone(), scope, 3, 256, Duration::from_millis(100)).unwrap();
        let agent = Agent::builder()
            .profile(Profile::Compact)
            .recall(grant)
            .model(Inspect(!fail))
            .build()
            .unwrap();
        assert_eq!(agent.prompt("favorite color?").await.unwrap().text, "done");
        assert_eq!(reader.calls.load(SeqCst), 1);
        let absent = Agent::builder()
            .profile(Profile::Compact)
            .model(Inspect(false))
            .build()
            .unwrap();
        absent.prompt("favorite color?").await.unwrap();
        assert_eq!(reader.calls.load(SeqCst), 1);
    }
}
