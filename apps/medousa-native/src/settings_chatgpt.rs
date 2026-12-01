//! ChatGPT model-provider accounts belong to the selected workshop. The
//! desktop opens the browser and catches the redirect on its own loopback.
use medousa_desktop_host::oauth_callback::Session;
use medousa_sdk::{MedousaClient, generated::ops};
use medousa_types::{
    BeginChatGptOAuthRequest, BeginChatGptOAuthResponse, ChatGptAuthMethod as Method,
    ChatGptModelListResponse, ChatGptOAuthStatusResponse as Status, CompleteChatGptOAuthRequest,
    CompleteChatGptOAuthResponse, DisconnectChatGptOAuthResponse, SelectChatGptAccountRequest,
};
use tokio::sync::oneshot;

pub(super) struct Account {
    pub status: Option<Status>,
    pub method: Method,
    pub pending: Option<u64>,
    pub cancel: Option<oneshot::Sender<()>>,
    pub note: String,
}

impl Default for Account {
    fn default() -> Self {
        Self {
            status: None,
            method: Method::CodexLegacy,
            pending: None,
            cancel: None,
            note: String::new(),
        }
    }
}

impl Account {
    fn same_profile(&self) -> Option<&Status> {
        self.status
            .as_ref()
            .filter(|s| s.auth_method == Some(self.method))
    }

    pub fn consent_needed(&self) -> bool {
        self.method == Method::Registered
            && self
                .same_profile()
                .is_some_and(|s| s.status == "plan_usage_disabled")
    }

    pub fn login(&mut self, add: bool) -> Operation {
        let (cancel, cancelled) = oneshot::channel();
        self.cancel = Some(cancel);
        Operation::Login {
            method: self.method,
            client_id: self
                .same_profile()
                .filter(|_| !add)
                .and_then(|s| s.client_id.clone()),
            consent: !add && self.consent_needed(),
            cancelled,
        }
    }
}

pub(super) fn ready(s: &Status) -> bool {
    s.plan_usage_enabled && matches!(s.status.as_str(), "connected" | "refresh_required")
}

pub(super) enum Operation {
    Read,
    Login {
        method: Method,
        client_id: Option<String>,
        consent: bool,
        cancelled: oneshot::Receiver<()>,
    },
    Select(String),
    Disconnect,
}

pub(super) struct AccountUpdate {
    pub status: Status,
    pub models: Vec<String>,
    pub note: String,
}

pub(super) async fn execute(
    client: &MedousaClient,
    operation: Operation,
    open_browser: impl FnOnce(&str) -> Result<(), String>,
) -> Result<AccountUpdate, String> {
    let http = client.http();
    let mut note = String::new();
    let status: Status = match operation {
        Operation::Read => http.get(ops::AUTH_CHATGPT_GET.path).await,
        Operation::Select(client_id) => {
            http.post(
                ops::AUTH_CHATGPT_SELECT_POST.path,
                &SelectChatGptAccountRequest { client_id },
            )
            .await
        }
        Operation::Disconnect => {
            let result: DisconnectChatGptOAuthResponse = http
                .delete(ops::AUTH_CHATGPT_DELETE.path)
                .await
                .map_err(|e| e.to_string())?;
            note = if result.revoked {
                "Signed out of ChatGPT on this workshop."
            } else {
                "Signed out on this workshop. OpenAI did not confirm revocation."
            }
            .into();
            http.get(ops::AUTH_CHATGPT_GET.path).await
        }
        Operation::Login {
            method,
            client_id,
            consent,
            cancelled,
        } => {
            let callback_flow = async {
                let session = match method {
                    Method::CodexLegacy => Session::bind_codex().await?,
                    Method::Registered => Session::bind().await?,
                };
                let begin: BeginChatGptOAuthResponse = http
                    .post(
                        ops::AUTH_CHATGPT_BEGIN_POST.path,
                        &BeginChatGptOAuthRequest {
                            redirect_uri: session.redirect_uri().into(),
                            client_id,
                            auth_method: Some(method),
                            enable_plan_usage: consent,
                        },
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                open_browser(&begin.authorization_url)?;
                Ok::<_, String>((begin.login_id, session.wait().await?))
            };
            let (login_id, callback) = tokio::select! {
                biased;
                _ = cancelled => return Err("Sign-in cancelled.".into()),
                result = callback_flow => result?,
            };
            let done = http
                .post::<CompleteChatGptOAuthResponse, _>(
                    ops::AUTH_CHATGPT_COMPLETE_POST.path,
                    &CompleteChatGptOAuthRequest {
                        login_id,
                        callback_url: callback.url().into(),
                    },
                )
                .await;
            callback.finish(done.is_ok()).await;
            done.map(|r| r.connection)
        }
    }
    .map_err(|e| e.to_string())?;
    // This endpoint lists the active account's entitled models and updates the
    // daemon catalog. Keep a successful login visible even if discovery fails.
    let models = if ready(&status) {
        match http
            .get::<ChatGptModelListResponse>(ops::AUTH_CHATGPT_MODELS_GET.path)
            .await
        {
            Ok(list) => list.models,
            Err(e) => {
                note = format!(
                    "Connected. Couldn’t read this account’s models: {e}. Refresh status to retry."
                );
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    Ok(AccountUpdate {
        status,
        models,
        note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    use serde_json::json;
    use std::time::Duration;

    // Exercise the SDK against a workshop fixture and send an actual HTTP
    // redirect to Native's listener. Neither OpenAI nor a browser is needed.
    async fn round_trip(method: Method) {
        let (tx, rx) = oneshot::channel::<String>();
        let redirect = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
        let begin = post(
            move |Json(request): Json<BeginChatGptOAuthRequest>| async move {
                assert_eq!(request.auth_method, Some(method));
                assert_eq!(request.enable_plan_usage, method == Method::Registered);
                let uri = reqwest::Url::parse(&request.redirect_uri).unwrap();
                assert_eq!(uri.host_str(), Some("127.0.0.1"));
                match method {
                    Method::CodexLegacy => {
                        assert!(matches!(uri.port(), Some(1455 | 1457)));
                        assert_eq!(uri.path(), "/auth/callback");
                    }
                    Method::Registered => assert_eq!(uri.path(), "/oauth/callback"),
                }
                redirect
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(request.redirect_uri)
                    .unwrap();
                Json(
                    json!({"login_id":"test-login","authorization_url":"https://issuer.invalid/sign-in","expires_at_utc":"2030-01-01T00:00:00Z"}),
                )
            },
        );
        let complete = post(
            move |Json(request): Json<CompleteChatGptOAuthRequest>| async move {
                assert_eq!(request.login_id, "test-login");
                assert!(
                    request
                        .callback_url
                        .ends_with("?state=fixture&code=fixture")
                );
                Json(
                    json!({"status":"connected","first_connection":true,"connection":{
                        "status":"connected","connected":true,"plan_usage_enabled":true,
                        "auth_method":method,"profiles":[]
                    }}),
                )
            },
        );
        let app = Router::new()
            .route(ops::AUTH_CHATGPT_BEGIN_POST.path, begin)
            .route(ops::AUTH_CHATGPT_COMPLETE_POST.path, complete)
            .route(
                ops::AUTH_CHATGPT_MODELS_GET.path,
                get(|| async { Json(json!({"models":["fixture-model"],"display_names":{}})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = MedousaClient::new(format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (opened, browser) = oneshot::channel();
        let browser = async {
            browser.await.unwrap();
            let callback = format!("{}?state=fixture&code=fixture", rx.await.unwrap());
            assert!(reqwest::get(callback).await.unwrap().status().is_success());
        };
        let (_cancel, cancelled) = oneshot::channel();
        let login = execute(
            &client,
            Operation::Login {
                method,
                client_id: None,
                consent: method == Method::Registered,
                cancelled,
            },
            |url| {
                assert_eq!(url, "https://issuer.invalid/sign-in");
                opened.send(()).unwrap();
                Ok(())
            },
        );
        let (result, _) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(login, browser)
        })
        .await
        .unwrap();
        server.abort();
        let result = result.unwrap();
        assert!(ready(&result.status));
        assert_eq!(result.models, ["fixture-model"]);
    }

    #[tokio::test]
    async fn chatgpt_provider_completes_both_browser_flows() {
        round_trip(Method::CodexLegacy).await;
        round_trip(Method::Registered).await;
    }

    #[test]
    fn chatgpt_provider_consent_and_reconnect_follow_the_saved_method() {
        let mut account = Account {
            method: Method::Registered,
            status: Some(
                serde_json::from_value::<Status>(json!({
                    "status":"plan_usage_disabled","connected":true,"auth_method":"registered",
                    "client_id":"saved","plan_usage_enabled":false,"profiles":[]
                }))
                .unwrap(),
            ),
            ..Account::default()
        };
        assert!(
            matches!(account.login(false), Operation::Login {client_id: Some(id), consent: true, ..} if id == "saved")
        );
        assert!(matches!(
            account.login(true),
            Operation::Login {
                client_id: None,
                consent: false,
                ..
            }
        ));
        account.method = Method::CodexLegacy;
        assert!(matches!(
            account.login(false),
            Operation::Login {
                client_id: None,
                consent: false,
                ..
            }
        ));
    }
}
