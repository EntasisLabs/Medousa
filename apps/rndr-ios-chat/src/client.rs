//! Port consumed by the UI controller. A live adapter can feed the same DTOs
//! from a worker and deliver one stream envelope per UI update.
use medousa_types::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatError {
    InvalidInvite,
    AuthRequired,
    Forbidden,
    IdentityChanged,
    Offline,
    Busy,
    Missing,
    InvalidInput,
    Incompatible,
    Storage,
    DeliveryUnknown,
    Server(u16),
}
impl ChatError {
    pub fn label(self) -> &'static str {
        match self {
            Self::InvalidInvite => "Invalid pairing invite",
            Self::AuthRequired => "Pair again: grant revoked",
            Self::Forbidden => "Permission denied",
            Self::IdentityChanged => "Pair again: identity changed",
            Self::Offline => "Workshop offline",
            Self::Busy => "Reply in progress",
            Self::Missing => "Chat or ticket unavailable",
            Self::InvalidInput => "Check message or selection",
            Self::Incompatible => "Incompatible stream",
            Self::Server(_) => "Workshop request failed",
            Self::Storage => "Cannot access saved chat data",
            Self::DeliveryUnknown => "Delivery unknown",
        }
    }
}
pub type Result<T> = std::result::Result<T, ChatError>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub workshop_id: String,
    pub workshop_device_id: String,
    pub phone_id: String,
    pub pairing_id: String,
    pub label: String,
    pub authority_id: AuthorityId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Intent {
    pub id: Uuid,
    pub chat: SessionRef,
    pub text: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub chat: SessionRef,
    pub intent_id: Uuid,
    pub turn_id: String,
    pub stream_ready: bool,
}
pub struct Recovery {
    pub history: SessionHistoryResponse,
    pub active: Vec<TurnTicketRecord>,
}
pub trait ChatClient {
    fn pair(&mut self) -> Result<Ready>;
    fn connect(&mut self, pin: &Ready) -> Result<Ready>;
    fn list(&mut self, cursor: Option<&str>) -> Result<SessionHistoryListResponse>;
    fn history(
        &mut self,
        chat: &SessionRef,
        cursor: Option<&str>,
    ) -> Result<SessionHistoryResponse>;
    // Only a deliberate submit calls this port.
    fn send(&mut self, intent: &Intent) -> Result<Accepted>;
    fn receipt(&self, _intent: &Intent) -> Result<Option<Accepted>> {
        Ok(None)
    }
    fn follow(
        &mut self,
        chat: &SessionRef,
        turn: &str,
        after: u64,
    ) -> Result<Option<TurnStreamEnvelopeV3>>;
    fn terminal(
        &mut self,
        _chat: &SessionRef,
        _turn: &str,
    ) -> Result<Option<TurnCompletionOutcomeV3>> {
        Ok(None)
    }
    fn suspend(&mut self) -> Result<()>;
    fn recover(&mut self, chat: &SessionRef) -> Result<Recovery>;
}
