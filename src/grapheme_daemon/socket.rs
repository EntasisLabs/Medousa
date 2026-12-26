//! One upgrade over an in-memory pipe. There is no TCP listener or network
//! address, and the script cannot control the request line or auth headers.
use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio::io::DuplexStream;
use tokio_tungstenite::{client_async, tungstenite::Message};
struct Pipe(Option<DuplexStream>);
impl axum::serve::Listener for Pipe {
    type Io = DuplexStream;
    type Addr = ();
    async fn accept(&mut self) -> (Self::Io, ()) {
        match self.0.take() {
            Some(io) => (io, ()),
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> std::io::Result<()> {
        Ok(())
    }
}
struct ListenerGuard(tokio::task::JoinHandle<()>);
impl Drop for ListenerGuard {
    fn drop(&mut self) {
        self.0.abort()
    }
}
impl Host {
    pub(super) async fn exchange(
        &self,
        principal: &RequestPrincipal,
        spec: &OperationSpec,
        args: &Value,
    ) -> Result<Value> {
        let (client, server) = tokio::io::duplex(65536);
        let mut app = self
            .routes
            .clone()
            .layer(axum::Extension(principal.clone()))
            .layer(axum::Extension(Expected(spec.path.clone())))
            .layer(axum::Extension(ScriptCall));
        if let Some(lease) = self.lifecycle.lease(principal) {
            ensure!(
                !self
                    .lifecycle
                    .is_revoked(lease.credential_id(), lease.generation()),
                "revoked"
            );
            app = app.layer(axum::Extension(lease));
        }
        let _guard = ListenerGuard(tokio::spawn(async move {
            let _ = axum::serve(Pipe(Some(server)), app).await;
        }));
        let (mut stream, _) =
            client_async(format!("ws://localhost{}", uri(spec, args)?), client).await?;
        if let Some(messages) = args["messages"].as_array() {
            ensure!(
                messages.len() <= 32 && serde_json::to_vec(messages)?.len() <= 65536,
                "socket input too large"
            );
            for message in messages {
                let text = message
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| message.to_string());
                stream.send(Message::Text(text.into())).await?;
            }
        }
        let mut frames = vec![];
        let mut total = 0;
        let limit = args["take"].as_u64().unwrap_or(1).min(64) as usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while frames.len() < limit {
            let Ok(Some(frame)) = tokio::time::timeout_at(deadline, stream.next()).await else {
                break;
            };
            let frame = frame?;
            total += frame.len();
            ensure!(total <= 1024 * 1024, "socket output too large");
            match frame {
                Message::Text(text) => frames
                    .push(serde_json::from_str(&text).unwrap_or_else(|_| json!(text.as_str()))),
                Message::Binary(b) => {
                    use base64::Engine;
                    frames
                        .push(json!({"base64":base64::engine::general_purpose::STANDARD.encode(b)}))
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = stream.close(None).await;
        Ok(json!({"frames":frames}))
    }
}
