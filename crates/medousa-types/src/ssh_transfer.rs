//! Managed SSH file exchange wire types.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FileGrant {
    pub direction: Direction,
    pub local_path: String,
    pub remote_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TransferInput {
    pub target_id: String,
    pub request_key: String,
    pub file: TransferFile,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TransferQuery {
    pub transfer_id: String,
}

/// Operator-only update of the existing SSH target access policy.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccessInput {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_grants: Option<Vec<FileGrant>>,
}

/// Caller metadata is optional in full and whitelist modes; exact legacy grants
/// still require both fields. Actual content is always independently verified.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TransferFile {
    pub direction: Direction,
    pub local_path: String,
    pub remote_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}
impl From<FileGrant> for TransferFile {
    fn from(file: FileGrant) -> Self {
        Self {
            direction: file.direction,
            local_path: file.local_path,
            remote_path: file.remote_path,
            size_bytes: Some(file.size_bytes),
            sha256: Some(file.sha256),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransferPolicy {
    #[default]
    Off,
    Full,
    Restricted {
        #[serde(default)]
        rules: Vec<TransferRule>,
        #[serde(default)]
        legacy_grants: Vec<FileGrant>,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TransferRule {
    pub local: PathRule,
    pub remote: PathRule,
    pub direction: RuleDirection,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PathRule {
    pub kind: PathKind,
    pub path: String,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Exact,
    Directory,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleDirection {
    Upload,
    Download,
    Both,
}

/// Compare-and-replace request. The opaque revision comes from the target listing.
#[derive(Clone, Debug, Serialize)]
pub struct TransferPolicyUpdate {
    pub expected_revision: String,
    #[serde(flatten)]
    pub policy: TransferPolicy,
}

impl<'de> Deserialize<'de> for TransferPolicyUpdate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
        enum Wire {
            Off {
                expected_revision: String,
            },
            Full {
                expected_revision: String,
            },
            Restricted {
                expected_revision: String,
                #[serde(default)]
                rules: Vec<TransferRule>,
                #[serde(default)]
                legacy_grants: Vec<FileGrant>,
            },
        }
        let (expected_revision, policy) = match Wire::deserialize(deserializer)? {
            Wire::Off { expected_revision } => (expected_revision, TransferPolicy::Off),
            Wire::Full { expected_revision } => (expected_revision, TransferPolicy::Full),
            Wire::Restricted {
                expected_revision,
                rules,
                legacy_grants,
            } => (
                expected_revision,
                TransferPolicy::Restricted {
                    rules,
                    legacy_grants,
                },
            ),
        };
        Ok(Self {
            expected_revision,
            policy,
        })
    }
}
