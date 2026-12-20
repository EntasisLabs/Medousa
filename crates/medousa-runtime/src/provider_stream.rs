use std::sync::{Arc, OnceLock};

use stasis::ports::outbound::ai_chat_client::StreamDelta;
use tokio::sync::{Semaphore, mpsc};

use medousa_engine::SharedAgentStreamSink;

pub const PROVIDER_STREAM_MESSAGE_CAPACITY: usize = 256;
const PROVIDER_ATTEMPT_INGRESS_CAPACITY: usize = 1;
pub const PROVIDER_STREAM_BYTE_CAPACITY: usize = 1024 * 1024;
const GLOBAL_PROVIDER_STREAM_BYTE_CAPACITY: usize = 64 * 1024 * 1024;

struct QueuedStreamDelta {
    delta: StreamDelta,
    _turn_bytes: tokio::sync::OwnedSemaphorePermit,
    _global_bytes: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProviderStreamReport {
    pub emitted: bool,
    pub overflowed: bool,
}

/// Owns the bounded side of a provider stream and serializes accepted deltas
/// into the turn sink. Draining this bridge is the terminal publication fence.
pub struct ProviderStreamBridge {
    sender: Option<mpsc::Sender<QueuedStreamDelta>>,
    turn_bytes: Arc<Semaphore>,
    global_bytes: Arc<Semaphore>,
    pump: Option<tokio::task::JoinHandle<()>>,
}

impl ProviderStreamBridge {
    pub fn new(sink: SharedAgentStreamSink, turn_id: u64) -> Self {
        static GLOBAL_BYTES: OnceLock<Arc<Semaphore>> = OnceLock::new();
        let (sender, mut receiver) =
            mpsc::channel::<QueuedStreamDelta>(PROVIDER_STREAM_MESSAGE_CAPACITY);
        let pump = tokio::spawn(async move {
            while let Some(queued) = receiver.recv().await {
                match queued.delta {
                    StreamDelta::Content(delta) => sink.content_chunk(turn_id, delta).await,
                    StreamDelta::Reasoning(delta) | StreamDelta::ThoughtSignature(delta) => {
                        sink.reasoning_chunk(turn_id, delta).await
                    }
                }
            }
        });
        Self {
            sender: Some(sender),
            turn_bytes: Arc::new(Semaphore::new(PROVIDER_STREAM_BYTE_CAPACITY)),
            global_bytes: Arc::clone(
                GLOBAL_BYTES
                    .get_or_init(|| Arc::new(Semaphore::new(GLOBAL_PROVIDER_STREAM_BYTE_CAPACITY))),
            ),
            pump: Some(pump),
        }
    }

    pub fn attempt(&self) -> ProviderStreamAttempt {
        ProviderStreamAttempt::new(
            self.sender
                .as_ref()
                .expect("provider stream attempt requested after drain")
                .clone(),
            Arc::clone(&self.turn_bytes),
            Arc::clone(&self.global_bytes),
        )
    }

    pub async fn drain(&mut self) {
        self.sender.take();
        if let Some(pump) = self.pump.as_mut() {
            let _ = pump.await;
        }
        self.pump.take();
    }

    #[cfg(test)]
    pub fn pump_abort_handle(&self) -> tokio::task::AbortHandle {
        self.pump.as_ref().unwrap().abort_handle()
    }

    #[cfg(test)]
    pub fn retained_sender(&self) -> impl Clone + Send + 'static {
        self.sender.as_ref().unwrap().clone()
    }
}

impl Drop for ProviderStreamBridge {
    fn drop(&mut self) {
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}

/// One provider attempt's bounded ingress. Stasis awaits this sender, so a slow
/// journal/UI path propagates capacity pressure all the way to the provider.
pub struct ProviderStreamAttempt {
    sender: Option<mpsc::Sender<StreamDelta>>,
    pump: Option<tokio::task::JoinHandle<ProviderStreamReport>>,
}

impl ProviderStreamAttempt {
    fn new(
        target: mpsc::Sender<QueuedStreamDelta>,
        turn_bytes: Arc<Semaphore>,
        global_bytes: Arc<Semaphore>,
    ) -> Self {
        let (sender, mut receiver) =
            mpsc::channel::<StreamDelta>(PROVIDER_ATTEMPT_INGRESS_CAPACITY);
        let pump = tokio::spawn(async move {
            let mut report = ProviderStreamReport::default();
            while let Some(delta) = receiver.recv().await {
                report.emitted |= !stream_delta_text(&delta).is_empty();
                if report.overflowed {
                    continue;
                }
                let bytes = stream_delta_text(&delta).len().max(1);
                if bytes > PROVIDER_STREAM_BYTE_CAPACITY {
                    report.overflowed = true;
                    continue;
                }
                let Ok(turn_permit) = Arc::clone(&turn_bytes)
                    .acquire_many_owned(bytes as u32)
                    .await
                else {
                    report.overflowed = true;
                    break;
                };
                let Ok(global_permit) = Arc::clone(&global_bytes)
                    .acquire_many_owned(bytes as u32)
                    .await
                else {
                    report.overflowed = true;
                    break;
                };
                if target
                    .send(QueuedStreamDelta {
                        delta,
                        _turn_bytes: turn_permit,
                        _global_bytes: global_permit,
                    })
                    .await
                    .is_err()
                {
                    report.overflowed = true;
                    break;
                }
            }
            report
        });
        Self {
            sender: Some(sender),
            pump: Some(pump),
        }
    }

    pub fn sender(&self) -> &mpsc::Sender<StreamDelta> {
        self.sender
            .as_ref()
            .expect("provider sender already closed")
    }

    pub async fn finish(mut self) -> ProviderStreamReport {
        self.sender.take();
        let report = match self.pump.as_mut() {
            Some(pump) => pump.await.unwrap_or(ProviderStreamReport {
                emitted: true,
                overflowed: true,
            }),
            None => ProviderStreamReport {
                emitted: true,
                overflowed: true,
            },
        };
        self.pump.take();
        report
    }

    #[cfg(test)]
    pub fn pump_abort_handle(&self) -> tokio::task::AbortHandle {
        self.pump.as_ref().unwrap().abort_handle()
    }
}

impl Drop for ProviderStreamAttempt {
    fn drop(&mut self) {
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}

fn stream_delta_text(delta: &StreamDelta) -> &str {
    match delta {
        StreamDelta::Content(text)
        | StreamDelta::Reasoning(text)
        | StreamDelta::ThoughtSignature(text) => text,
    }
}

pub fn fail_on_stream_overflow<T>(
    result: stasis::domain::errors::Result<T>,
    report: ProviderStreamReport,
) -> stasis::domain::errors::Result<T> {
    if report.overflowed {
        Err(stasis::domain::errors::StasisError::PortFailure(
            "provider stream exceeded the bounded turn ingress".to_string(),
        ))
    } else {
        result
    }
}

#[cfg(test)]
mod stream_bridge_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use medousa_engine::receipt::ArtifactReceiptMeta;

    use super::*;
    use super::{
        PROVIDER_STREAM_BYTE_CAPACITY as STREAM_BRIDGE_BYTE_CAPACITY,
        PROVIDER_STREAM_MESSAGE_CAPACITY as STREAM_BRIDGE_MESSAGE_CAPACITY,
        ProviderStreamBridge as TurnStreamBridge, ProviderStreamReport as AttemptStreamReport,
    };
    use medousa_engine::AgentStreamSink;
    use serde_json::Value;

    struct OrderedSink {
        events: Mutex<Vec<String>>,
        first_gate: Option<Arc<tokio::sync::Semaphore>>,
        first_blocked: AtomicBool,
    }

    impl Default for OrderedSink {
        fn default() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                first_gate: None,
                first_blocked: AtomicBool::new(false),
            }
        }
    }

    impl OrderedSink {
        fn push(&self, event: String) {
            self.events.lock().expect("events lock").push(event);
        }

        fn blocked_on_first(gate: Arc<tokio::sync::Semaphore>) -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                first_gate: Some(gate),
                first_blocked: AtomicBool::new(false),
            }
        }
    }

    #[async_trait]
    impl AgentStreamSink for OrderedSink {
        async fn content_chunk(&self, _turn_id: u64, delta: String) {
            if !self.first_blocked.swap(true, Ordering::Relaxed)
                && let Some(gate) = &self.first_gate
            {
                let _permit = gate.acquire().await.expect("test gate open");
            }
            tokio::task::yield_now().await;
            self.push(delta);
        }

        async fn reasoning_chunk(&self, _turn_id: u64, _delta: String) {}

        async fn agent_response(&self, _turn_id: u64, text: String, _tool_names: Vec<String>) {
            self.push(text);
        }

        async fn agent_error(&self, _turn_id: u64, _message: String) {}

        async fn notice(&self, _message: String) {}

        async fn tool_invoked(&self, _tool_name: String, _input_summary: String) {}

        async fn tool_payload(
            &self,
            _tool_name: String,
            _tool_input: Value,
            _tool_output: Value,
            _input_receipt: Option<ArtifactReceiptMeta>,
            _output_receipt: Option<ArtifactReceiptMeta>,
        ) {
        }
    }

    #[tokio::test]
    async fn drain_orders_all_streamed_deltas_before_terminal_delivery() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete.clone();
        let mut bridge = TurnStreamBridge::new(sink, 7);
        let attempt = bridge.attempt();

        attempt
            .sender()
            .send(StreamDelta::Content("first".to_string()))
            .await
            .expect("first delta");
        attempt
            .sender()
            .send(StreamDelta::Content("second".to_string()))
            .await
            .expect("second delta");
        let report = attempt.finish().await;
        assert_eq!(
            report,
            AttemptStreamReport {
                emitted: true,
                overflowed: false,
            }
        );
        bridge.drain().await;
        concrete
            .agent_response(7, "terminal".to_string(), Vec::new())
            .await;

        assert_eq!(
            *concrete.events.lock().expect("events lock"),
            vec!["first", "second", "terminal"]
        );
    }

    #[tokio::test]
    async fn attempt_bridge_reports_visible_output_before_retry_decision() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete.clone();
        let mut bridge = TurnStreamBridge::new(sink, 8);
        let attempt = bridge.attempt();

        attempt
            .sender()
            .send(StreamDelta::Content("visible".to_string()))
            .await
            .expect("attempt delta");

        assert_eq!(
            attempt.finish().await,
            AttemptStreamReport {
                emitted: true,
                overflowed: false,
            }
        );
        bridge.drain().await;
        assert_eq!(
            *concrete.events.lock().expect("events lock"),
            vec!["visible"]
        );
    }

    #[tokio::test]
    async fn attempt_bridge_allows_pre_output_failure_routing() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete;
        let mut bridge = TurnStreamBridge::new(sink, 9);
        let attempt = bridge.attempt();

        assert_eq!(attempt.finish().await, AttemptStreamReport::default());
        bridge.drain().await;
    }

    #[tokio::test]
    async fn oversized_provider_delta_fails_attempt_without_entering_turn_queue() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete.clone();
        let mut bridge = TurnStreamBridge::new(sink, 10);
        let attempt = bridge.attempt();
        attempt
            .sender()
            .send(StreamDelta::Content(
                "x".repeat(STREAM_BRIDGE_BYTE_CAPACITY + 1),
            ))
            .await
            .expect("provider delta");

        let report = attempt.finish().await;
        assert_eq!(
            report,
            AttemptStreamReport {
                emitted: true,
                overflowed: true,
            }
        );
        assert!(fail_on_stream_overflow(Ok(()), report).is_err());
        bridge.drain().await;
        assert!(concrete.events.lock().expect("events lock").is_empty());
    }

    #[tokio::test]
    async fn saturated_provider_queue_backpressures_without_growing_or_dropping() {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let concrete = Arc::new(OrderedSink::blocked_on_first(Arc::clone(&gate)));
        let sink: SharedAgentStreamSink = concrete;
        let mut bridge = TurnStreamBridge::new(sink, 11);
        let attempt = bridge.attempt();
        let sender = attempt.sender().clone();
        let mut producer = tokio::spawn(async move {
            for _ in 0..(STREAM_BRIDGE_MESSAGE_CAPACITY + 8) {
                sender
                    .send(StreamDelta::Content("x".to_string()))
                    .await
                    .expect("provider delta");
            }
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), &mut producer)
                .await
                .is_err(),
            "a stalled sink must propagate backpressure to the provider"
        );
        gate.add_permits(1);
        producer.await.unwrap();
        let report = attempt.finish().await;
        assert!(report.emitted);
        assert!(!report.overflowed);
        bridge.drain().await;
    }

    #[tokio::test]
    async fn dropped_stream_bridge_aborts_pump_with_live_sender_clone() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete;
        let bridge = TurnStreamBridge::new(sink, 10);
        let retained_sender = bridge.retained_sender();
        let pump = bridge.pump_abort_handle();

        drop(bridge);
        for _ in 0..10 {
            if pump.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }

        assert!(pump.is_finished());
        drop(retained_sender);
    }

    #[tokio::test]
    async fn dropped_attempt_bridge_aborts_pump_with_live_sender_clone() {
        let concrete = Arc::new(OrderedSink::default());
        let sink: SharedAgentStreamSink = concrete;
        let bridge = TurnStreamBridge::new(sink, 11);
        let attempt = bridge.attempt();
        let retained_sender = attempt.sender().clone();
        let pump = attempt.pump_abort_handle();

        drop(attempt);
        for _ in 0..10 {
            if pump.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }

        assert!(pump.is_finished());
        drop(retained_sender);
    }
}
