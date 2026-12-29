//! Receipts belong to the turn, independent of provider-generated call IDs.
use super::{HashSet, Sha256, Value};
use sha2::Digest;

#[derive(Default)]
pub(super) struct Recovery {
    dispatched: HashSet<[u8; 32]>,
    correcting: bool,
    inspection_start: Option<usize>,
}

fn inspection_read(name: &str) -> bool {
    matches!(
        name,
        "cognition_schema"
            | "cognition_chat_history_read"
            | "cognition_chat_history_search"
            | "cognition_tool_history_summary"
            | "cognition_tool_history_detail"
            | "cognition_runtime_query"
            | "cognition_workshop_query"
            | "cognition_store_read"
    )
}

impl Recovery {
    pub(super) fn key(name: &str, input: &Value) -> Option<[u8; 32]> {
        if inspection_read(name) {
            return None;
        }
        let mut canonical = input.clone();
        canonical.sort_all_objects();
        Some(Sha256::digest(serde_json::to_vec(&(name, canonical)).expect("JSON value")).into())
    }

    pub(super) fn guard(&self, key: Option<[u8; 32]>) -> Option<Value> {
        let key = key?;
        let status = if self.inspection_start.is_some() {
            "inspection_only"
        } else if self.correcting && self.dispatched.contains(&key) {
            "already_dispatched"
        } else {
            return None;
        };
        Some(
            serde_json::json!({"ok":false,"status":status,"dispatched":false,
            "hint":"This call was withheld. Inspect existing receipts. Do not repeat or rephrase prior actions."}),
        )
    }

    pub(super) fn dispatched(&mut self, key: Option<[u8; 32]>) {
        self.dispatched.extend(key);
    }

    pub(super) fn correct(&mut self) {
        self.correcting = true;
    }

    pub(super) fn inspect(&mut self, round: usize) {
        self.inspection_start.get_or_insert(round);
    }

    pub(super) fn inspection_start(&self) -> Option<usize> {
        self.inspection_start
    }
}
