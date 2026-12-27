//! Model-facing reads of existing SSH receipts. Mutations and the stored
//! receipts keep their original outcome, including an uncertain remote effect.
use serde_json::Value;

pub(crate) fn observe_receipt(mut receipt: Value) -> Value {
    for field in ["stdout", "stderr"] {
        if let Some(Value::String(text)) = receipt.get_mut(field)
            && let Some(decoded) = windows_text(text)
        {
            *text = decoded;
        }
    }
    if receipt["status"] != "unknown" {
        return receipt;
    }

    // The registry interprets top-level status, error and exit_code as the
    // result of THIS dispatch. Here we only read an earlier execution.
    // Keep output at the top level for the tool observation byte budget.
    let fields = receipt.as_object_mut().expect("receipt has a status");
    let mut remote = serde_json::Map::new();
    for key in ["status", "exit_code", "error"] {
        if let Some(value) = fields.remove(key) {
            remote.insert(key.into(), value);
        }
    }
    receipt["remote"] = Value::Object(remote);
    receipt["status"] = "observed".into();
    receipt["remote_outcome_unknown"] = true.into();
    receipt["hint"] = "Remote outcome unknown. Inspect diagnostics and verify remote state with read-only checks. Do not replay the command or transfer, even under a new request key.".into();
    receipt
}

// Some Windows CLI programs (including wsl.exe) emit BOM-less UTF-16LE
// when redirected. Only reinterpret intact, consistently padded text.
// Ordinary UTF-8, mixed streams and lossy captures remain unchanged.
fn windows_text(text: &str) -> Option<String> {
    if !text.contains('\0') || !text.is_ascii() {
        return None;
    }
    // A Windows shell may insert CR before a wide LF and append its own
    // narrow line ending. Require consistent padding after normalization.
    let normalized = text
        .trim_end_matches(['\r', '\n'])
        .replace("\r\n\0", "\n\0");
    if normalized.len() < 8 || !normalized.len().is_multiple_of(2) {
        return None;
    }
    let pairs = normalized.as_bytes().chunks_exact(2);
    if !pairs
        .clone()
        .all(|p| p[1] == 0 && (p[0].is_ascii_graphic() || p[0].is_ascii_whitespace()))
    {
        return None;
    }
    Some(pairs.map(|p| char::from(p[0])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn padded(text: &str) -> String {
        text.chars().flat_map(|c| [c, '\0']).collect()
    }

    #[test]
    fn polling_exit_255_exposes_the_diagnostic_without_settling_the_command() {
        let raw = json!({
            "execution_id":"e", "status":"unknown", "exit_code":255, "error":null,
            "remote_outcome_unknown":true, "stdout":padded("WSL_E_DISTRO_NOT_FOUND\r\n"),
            "stderr":"ssh warning", "output_truncated":false
        });
        let read = observe_receipt(raw.clone());
        assert_eq!(read["status"], "observed");
        assert_eq!(read["execution_id"], "e");
        assert_eq!(read["remote"]["status"], "unknown");
        assert_eq!(read["remote"]["exit_code"], 255);
        assert_eq!(read["remote_outcome_unknown"], true);
        assert_eq!(read["stdout"], "WSL_E_DISTRO_NOT_FOUND\r\n");
        assert_eq!(read["stderr"], "ssh warning");
        assert!(read["hint"].as_str().unwrap().contains("Do not replay"));
        assert_eq!(raw["status"], "unknown");
    }

    #[test]
    fn timeout_and_unknown_transfer_are_observations_only() {
        for raw in [
            json!({"execution_id":"e","status":"unknown","exit_code":null,"error":"timed out"}),
            json!({"transfer_id":"t","status":"unknown","error":"publication uncertain"}),
        ] {
            let read = observe_receipt(raw.clone());
            assert_eq!(read["remote"]["error"], raw["error"]);
            assert_eq!(read["remote_outcome_unknown"], true);
            assert!(read.get("exit_code").is_none() && read.get("error").is_none());
            assert_eq!(read["status"], "observed");
        }
    }

    #[test]
    fn wsl_list_survives_windows_shell_newline_translation() {
        let listing = "* Ubuntu-24.04 Running 2\n\ndocker-desktop Running 2\n";
        let translated = padded(listing).replace('\n', "\r\n") + "\r\n";
        assert_eq!(windows_text(&translated).as_deref(), Some(listing));
    }

    #[test]
    fn known_receipts_preserve_status_and_only_decode_consistent_windows_text() {
        let mut list = json!({"status":"succeeded","stdout":padded("Ubuntu-24.04\r\n")});
        let read = observe_receipt(list.clone());
        list["stdout"] = "Ubuntu-24.04\r\n".into();
        assert_eq!(read, list);
        for text in ["café", "foo\0bar\0", "a\0b\0c\0d", "normal text", ""] {
            let raw = json!({"status":"failed","exit_code":2,"stdout":text});
            assert_eq!(observe_receipt(raw.clone()), raw);
        }
    }
}
