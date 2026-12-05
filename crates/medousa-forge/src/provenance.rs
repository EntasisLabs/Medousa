//! "Why this change?" — per-hunk edit provenance.
//!
//! Executors that edit files through a governed tool stage a small,
//! lease-fenced [`EditProvenanceRecord`] per edit (append-only JSONL in the
//! attempt's evidence directory) plus content-addressed before/after
//! snapshots. At seal Forge replays those records from the environment's
//! baseline to the sealed head and attributes every changed line to the edit
//! that last produced it — or to `unknown` when no record explains it (human
//! edits, formatters, shells, executors without capture). The result is
//! written next to the rest of the sealed evidence and bound into the
//! manifest digest, so it is as immutable as the patch it explains.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use similar::{Algorithm, DiffOp, capture_diff_slices};

/// JSONL file (per attempt evidence dir) holding staged edit records.
pub const EDIT_PROVENANCE_LOG: &str = "edits.jsonl";
/// Sealed per-line attribution (per attempt evidence dir).
pub const SEALED_PROVENANCE_FILE: &str = "provenance.json";
/// Item-level, content-addressed snapshot store shared by attempts that use
/// the same undertaking workspace.
pub const PROVENANCE_OBJECTS_DIR: &str = "provenance-objects";

pub const EDIT_PROVENANCE_SCHEMA_VERSION: u32 = 1;
/// Records beyond this many per attempt log are dropped (append refuses).
pub const MAX_EDIT_LOG_BYTES: u64 = 2 * 1024 * 1024;
/// Records considered at seal across all attempts in one environment.
pub const MAX_SEAL_RECORDS: usize = 4096;
/// Files larger than this are recorded by digest only (no snapshot, no ranges).
pub const MAX_SNAPSHOT_BYTES: usize = 512 * 1024;
/// Total snapshot budget per work item.
pub const MAX_SNAPSHOT_STORE_BYTES: u64 = 64 * 1024 * 1024;
/// Changed ranges kept per record.
pub const MAX_RANGES_PER_RECORD: usize = 256;
const MAX_ID_CHARS: usize = 200;

/// 1-based, inclusive line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

impl LineRange {
    pub fn contains(&self, line: u32) -> bool {
        self.start <= line && line <= self.end
    }
}

/// Who made an edit. Identifiers are opaque to Forge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditAuthor {
    pub session_id: String,
    pub turn_id: String,
    pub tool_call_id: String,
    pub tool: String,
}

/// One staged edit. Written by Forge (never by the executor directly) so
/// hashes and ranges are computed from the bytes Forge was handed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditProvenanceRecord {
    pub kind: String,
    pub schema_version: u32,
    pub work_id: String,
    pub attempt_id: String,
    #[serde(flatten)]
    pub author: EditAuthor,
    /// Normalized repository-relative path.
    pub path: String,
    /// `sha256:<hex>` of the file before the edit; `None` when it did not exist.
    #[serde(default)]
    pub before_sha256: Option<String>,
    /// `sha256:<hex>` of the file after the edit; `None` when it was deleted.
    #[serde(default)]
    pub after_sha256: Option<String>,
    /// Lines of the resulting file this edit inserted or replaced.
    #[serde(default)]
    pub changed_ranges: Vec<LineRange>,
    /// Whether both snapshots were retained in the object store.
    #[serde(default)]
    pub snapshots: bool,
    pub recorded_at: DateTime<Utc>,
}

pub const EDIT_PROVENANCE_RECORD_KIND: &str = "medousa_edit_provenance";

/// How a sealed file's attribution was derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionMethod {
    /// Exact replay of content snapshots from baseline to sealed head.
    Replay,
    /// A snapshot was missing (budget/size); lines were matched to the last
    /// record whose recorded range covers them. Approximate.
    RangeOverlap,
    /// No usable text (binary, oversize, unreadable): everything is unknown.
    None,
}

/// A run of lines attributed to one source (`None` = unknown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineAttribution {
    pub start: u32,
    pub end: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HunkAttributionStatus {
    /// Every changed line traces to a recorded edit.
    Attributed,
    /// Some lines trace to recorded edits, some are unknown.
    Partial,
    /// No recorded edit explains this hunk.
    Unknown,
}

/// Attribution of one hunk (or any set of changed lines).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkAttribution {
    pub status: HunkAttributionStatus,
    /// The last recorded edit (in edit order) that touched these lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<u32>,
    /// Every distinct recorded edit that touched these lines, in edit order.
    #[serde(default)]
    pub contributors: Vec<u32>,
    pub unknown_lines: u32,
    pub method: AttributionMethod,
}

/// Seal-time hunk (zero-context) with its attribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedHunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub attribution: HunkAttribution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProvenance {
    pub path: String,
    pub method: AttributionMethod,
    /// Lines of the sealed file not inherited from the baseline.
    pub added: Vec<LineAttribution>,
    /// Baseline lines removed by the sealed change.
    pub deleted: Vec<LineAttribution>,
    pub hunks: Vec<SealedHunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvenanceSource {
    #[serde(flatten)]
    pub author: EditAuthor,
    pub attempt_id: String,
    pub recorded_at: DateTime<Utc>,
}

/// Immutable sealed provenance for one evidence bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedProvenance {
    pub schema_version: u32,
    pub sources: Vec<ProvenanceSource>,
    pub files: Vec<FileProvenance>,
    /// Records that were malformed or over budget.
    pub rejected_records: u64,
    pub truncated: bool,
}

impl SealedProvenance {
    pub fn file(&self, path: &str) -> Option<&FileProvenance> {
        self.files.iter().find(|file| file.path == path)
    }

    pub fn source(&self, index: u32) -> Option<&ProvenanceSource> {
        self.sources.get(index as usize)
    }

    /// Attribute an arbitrary set of changed lines (e.g. a context-bearing
    /// review hunk) using the sealed per-line map.
    pub fn attribute_lines(
        &self,
        path: &str,
        added_lines: &[u32],
        deleted_lines: &[u32],
    ) -> HunkAttribution {
        let Some(file) = self.file(path) else {
            return unknown_attribution(
                (added_lines.len() + deleted_lines.len()) as u32,
                AttributionMethod::None,
            );
        };
        let mut origins = Vec::with_capacity(added_lines.len() + deleted_lines.len());
        for line in added_lines {
            origins.push(lookup(&file.added, *line));
        }
        for line in deleted_lines {
            origins.push(lookup(&file.deleted, *line));
        }
        summarize(&origins, file.method)
    }
}

fn lookup(runs: &[LineAttribution], line: u32) -> Option<u32> {
    let index = runs.partition_point(|run| run.end < line);
    runs.get(index)
        .filter(|run| run.start <= line)
        .and_then(|run| run.source)
}

fn unknown_attribution(lines: u32, method: AttributionMethod) -> HunkAttribution {
    HunkAttribution {
        status: HunkAttributionStatus::Unknown,
        source: None,
        contributors: Vec::new(),
        unknown_lines: lines,
        method,
    }
}

fn summarize(origins: &[Option<u32>], method: AttributionMethod) -> HunkAttribution {
    let contributors: BTreeSet<u32> = origins.iter().flatten().copied().collect();
    let unknown_lines = origins.iter().filter(|origin| origin.is_none()).count() as u32;
    let status = match (contributors.is_empty(), unknown_lines) {
        (true, _) => HunkAttributionStatus::Unknown,
        (false, 0) => HunkAttributionStatus::Attributed,
        (false, _) => HunkAttributionStatus::Partial,
    };
    HunkAttribution {
        status,
        source: contributors.iter().next_back().copied(),
        contributors: contributors.into_iter().collect(),
        unknown_lines,
        method,
    }
}

pub fn sha256_label(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn object_hex(label: &str) -> Option<&str> {
    let hex = label.strip_prefix("sha256:")?;
    (hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(hex)
}

pub(crate) fn bounded_id(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= MAX_ID_CHARS).then(|| value.to_owned())
}

/// Split text into lines, keeping terminators so "no newline at EOF" differs.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Ranges of `after` that differ from `before` (inserted or replaced lines).
pub fn changed_ranges(before: Option<&str>, after: Option<&str>) -> Vec<LineRange> {
    let old = before.map(lines).unwrap_or_default();
    let new = after.map(lines).unwrap_or_default();
    let mut ranges: Vec<LineRange> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        let (new_index, new_len) = match op {
            DiffOp::Insert {
                new_index, new_len, ..
            }
            | DiffOp::Replace {
                new_index, new_len, ..
            } => (new_index, new_len),
            _ => continue,
        };
        if new_len == 0 {
            continue;
        }
        let range = LineRange {
            start: new_index as u32 + 1,
            end: (new_index + new_len) as u32,
        };
        match ranges.last_mut() {
            Some(last) if last.end + 1 >= range.start => last.end = last.end.max(range.end),
            _ => ranges.push(range),
        }
    }
    ranges.truncate(MAX_RANGES_PER_RECORD);
    ranges
}

/// Content-addressed snapshot store. Writes are idempotent and budgeted.
pub(crate) struct SnapshotStore {
    dir: PathBuf,
}

impl SnapshotStore {
    pub(crate) fn new(item_dir: &Path) -> Self {
        Self {
            dir: item_dir.join(PROVENANCE_OBJECTS_DIR),
        }
    }

    fn path_for(&self, label: &str) -> Option<PathBuf> {
        object_hex(label).map(|hex| self.dir.join(hex))
    }

    fn used_bytes(&self) -> u64 {
        std::fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.metadata().ok())
                    .map(|meta| meta.len())
                    .sum()
            })
            .unwrap_or(0)
    }

    /// Persist `bytes` under its digest. Returns false when over budget.
    pub(crate) fn put(&self, label: &str, bytes: &[u8]) -> std::io::Result<bool> {
        let Some(path) = self.path_for(label) else {
            return Ok(false);
        };
        if path.exists() {
            return Ok(true);
        }
        if bytes.len() > MAX_SNAPSHOT_BYTES
            || self.used_bytes().saturating_add(bytes.len() as u64) > MAX_SNAPSHOT_STORE_BYTES
        {
            return Ok(false);
        }
        std::fs::create_dir_all(&self.dir)?;
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(true)
    }

    fn get(&self, label: &str) -> Option<String> {
        let bytes = std::fs::read(self.path_for(label)?).ok()?;
        (sha256_label(&bytes) == label)
            .then(|| String::from_utf8(bytes).ok())
            .flatten()
    }
}

/// Parse staged records from JSONL, rejecting malformed or foreign lines.
pub(crate) fn parse_records(
    raw: &[u8],
    work_id: &str,
    attempt_id: &str,
) -> (Vec<EditProvenanceRecord>, u64) {
    let mut records = Vec::new();
    let mut rejected = 0u64;
    for line in String::from_utf8_lossy(raw).lines() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<EditProvenanceRecord>(line) {
            Ok(record)
                if record.kind == EDIT_PROVENANCE_RECORD_KIND
                    && record.schema_version == EDIT_PROVENANCE_SCHEMA_VERSION
                    && record.work_id == work_id
                    && record.attempt_id == attempt_id =>
            {
                records.push(record)
            }
            _ => rejected = rejected.saturating_add(1),
        }
    }
    (records, rejected)
}

/// Where a line of the evolving file came from during replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Baseline(u32),
    Source(u32),
    Unknown,
}

struct Replay {
    text: String,
    origins: Vec<Origin>,
    /// Baseline line index (0-based) → who deleted it (`None` = unknown).
    deleted: BTreeMap<u32, Option<u32>>,
}

impl Replay {
    fn new(baseline: &str) -> Self {
        let count = lines(baseline).len();
        Self {
            text: baseline.to_owned(),
            origins: (0..count as u32).map(Origin::Baseline).collect(),
            deleted: BTreeMap::new(),
        }
    }

    /// Move to `next`, attributing every inserted/replaced line to `source`.
    fn advance(&mut self, next: &str, source: Option<u32>) {
        self.advance_with(next, |_| source);
    }

    /// Like [`advance`], but the attribution of each new line (1-based line
    /// number in `next`) is chosen by `pick`.
    fn advance_with(&mut self, next: &str, pick: impl Fn(u32) -> Option<u32>) {
        let old = lines(&self.text);
        let new = lines(next);
        let mut origins = Vec::with_capacity(new.len());
        for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
            match op {
                DiffOp::Equal { old_index, len, .. } => {
                    origins.extend_from_slice(&self.origins[old_index..old_index + len]);
                }
                DiffOp::Delete {
                    old_index, old_len, ..
                } => self.record_deleted(old_index, old_len, &pick, None),
                DiffOp::Insert {
                    new_index, new_len, ..
                } => push_new(&mut origins, new_index, new_len, &pick),
                DiffOp::Replace {
                    old_index,
                    old_len,
                    new_index,
                    new_len,
                } => {
                    self.record_deleted(old_index, old_len, &pick, Some(new_index as u32 + 1));
                    push_new(&mut origins, new_index, new_len, &pick);
                }
            }
        }
        self.text = next.to_owned();
        self.origins = origins;
    }

    fn record_deleted(
        &mut self,
        old_index: usize,
        old_len: usize,
        pick: &impl Fn(u32) -> Option<u32>,
        replaced_at: Option<u32>,
    ) {
        for origin in &self.origins[old_index..old_index + old_len] {
            if let Origin::Baseline(line) = origin {
                // A pure deletion leaves no line in `next`; attribute it to
                // whoever owns the replacing line, or the deletion point.
                let source = pick(replaced_at.unwrap_or(0));
                self.deleted.insert(*line, source);
            }
        }
    }
}

fn push_new(
    origins: &mut Vec<Origin>,
    new_index: usize,
    new_len: usize,
    pick: &impl Fn(u32) -> Option<u32>,
) {
    for offset in 0..new_len {
        let line = (new_index + offset) as u32 + 1;
        origins.push(match pick(line) {
            Some(source) => Origin::Source(source),
            None => Origin::Unknown,
        });
    }
}

fn compress(entries: impl IntoIterator<Item = (u32, Option<u32>)>) -> Vec<LineAttribution> {
    let mut runs: Vec<LineAttribution> = Vec::new();
    for (line, source) in entries {
        match runs.last_mut() {
            Some(run) if run.end + 1 == line && run.source == source => run.end = line,
            _ => runs.push(LineAttribution {
                start: line,
                end: line,
                source,
            }),
        }
    }
    runs
}

/// One record placed in the seal-wide source table.
pub(crate) struct OrderedRecord {
    pub record: EditProvenanceRecord,
    pub source: u32,
}

/// Inputs Forge supplies for one changed file at seal.
pub(crate) struct SealFile<'a> {
    pub path: &'a str,
    /// Baseline text (`None` = absent or not text).
    pub baseline: Option<String>,
    /// Sealed text (`None` = absent, e.g. deleted).
    pub sealed: Option<String>,
    /// Either side was binary or over the text limit.
    pub opaque: bool,
}

pub(crate) fn attribute_file(
    file: SealFile<'_>,
    records: &[&OrderedRecord],
    snapshots: &SnapshotStore,
) -> FileProvenance {
    let path = file.path.to_owned();
    if file.opaque {
        return FileProvenance {
            path,
            method: AttributionMethod::None,
            added: Vec::new(),
            deleted: Vec::new(),
            hunks: Vec::new(),
        };
    }
    let baseline = file.baseline.unwrap_or_default();
    let sealed = file.sealed.unwrap_or_default();
    let mut replay = Replay::new(&baseline);
    let mut method = AttributionMethod::Replay;
    for ordered in records {
        let record = &ordered.record;
        let source = ordered.source;
        let after = match record.after_sha256.as_deref() {
            None => Some(String::new()),
            Some(label) => snapshots.get(label),
        };
        let Some(after) = after else {
            // Without the resulting content we cannot follow the chain.
            // Fall back to recorded ranges against the sealed file.
            method = AttributionMethod::RangeOverlap;
            break;
        };
        let current = sha256_label(replay.text.as_bytes());
        let before_matches = match record.before_sha256.as_deref() {
            None => replay.text.is_empty(),
            Some(label) => label == current,
        };
        if before_matches {
            replay.advance(&after, Some(source));
            continue;
        }
        // Something unrecorded changed the file between edits.
        match record
            .before_sha256
            .as_deref()
            .map(|label| snapshots.get(label))
        {
            Some(Some(before)) => {
                replay.advance(&before, None);
                replay.advance(&after, Some(source));
            }
            None => {
                replay.advance("", None);
                replay.advance(&after, Some(source));
            }
            Some(None) => {
                // The gap and the edit are indistinguishable; trust only the
                // ranges the edit itself recorded.
                let ranges = record.changed_ranges.clone();
                replay.advance_with(&after, |line| {
                    ranges
                        .iter()
                        .any(|range| range.contains(line))
                        .then_some(source)
                });
            }
        }
    }
    if method == AttributionMethod::Replay {
        if replay.text != sealed {
            replay.advance(&sealed, None);
        }
    } else {
        replay = range_overlap(&baseline, &sealed, records);
    }
    finish(path, method, &baseline, &sealed, replay)
}

fn range_overlap(baseline: &str, sealed: &str, records: &[&OrderedRecord]) -> Replay {
    let mut replay = Replay::new(baseline);
    replay.advance_with(sealed, |line| {
        records
            .iter()
            .rev()
            .find(|ordered| {
                ordered
                    .record
                    .changed_ranges
                    .iter()
                    .any(|range| range.contains(line))
            })
            .map(|ordered| ordered.source)
    });
    // Deletions cannot be placed without snapshots.
    for source in replay.deleted.values_mut() {
        *source = None;
    }
    replay
}

fn finish(
    path: String,
    method: AttributionMethod,
    baseline: &str,
    sealed: &str,
    replay: Replay,
) -> FileProvenance {
    let origin_of = |origin: Origin| match origin {
        Origin::Source(source) => Some(source),
        _ => None,
    };
    let added = compress(
        replay
            .origins
            .iter()
            .enumerate()
            .filter(|(_, origin)| !matches!(origin, Origin::Baseline(_)))
            .map(|(index, origin)| (index as u32 + 1, origin_of(*origin))),
    );
    let deleted = compress(
        replay
            .deleted
            .iter()
            .map(|(line, source)| (line + 1, *source)),
    );
    let old = lines(baseline);
    let new = lines(sealed);
    let mut hunks = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        let (old_index, old_len, new_index, new_len) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index, old_len, new_index, 0),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index, 0, new_index, new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (old_index, old_len, new_index, new_len),
        };
        let mut origins = Vec::with_capacity(old_len + new_len);
        for index in new_index..new_index + new_len {
            origins.push(replay.origins.get(index).copied().and_then(origin_of));
        }
        for index in old_index..old_index + old_len {
            origins.push(replay.deleted.get(&(index as u32)).copied().flatten());
        }
        hunks.push(SealedHunk {
            old_start: old_index as u32 + 1,
            old_count: old_len as u32,
            new_start: new_index as u32 + 1,
            new_count: new_len as u32,
            attribution: summarize(&origins, method),
        });
    }
    FileProvenance {
        path,
        method,
        added,
        deleted,
        hunks,
    }
}

/// Build the seal-wide source table: records from every contributing attempt,
/// ordered by time (attempt seq and log order break ties).
pub(crate) fn order_records(
    per_attempt: Vec<(u32, Vec<EditProvenanceRecord>)>,
) -> (Vec<ProvenanceSource>, Vec<OrderedRecord>, bool) {
    let mut flat: Vec<(DateTime<Utc>, u32, usize, EditProvenanceRecord)> = per_attempt
        .into_iter()
        .flat_map(|(seq, records)| {
            records
                .into_iter()
                .enumerate()
                .map(move |(index, record)| (record.recorded_at, seq, index, record))
        })
        .collect();
    flat.sort_by_key(|entry| (entry.0, entry.1, entry.2));
    let truncated = flat.len() > MAX_SEAL_RECORDS;
    if truncated {
        // Keep the most recent edits: they explain the sealed content.
        flat.drain(..flat.len() - MAX_SEAL_RECORDS);
    }
    let mut sources = Vec::with_capacity(flat.len());
    let mut ordered = Vec::with_capacity(flat.len());
    for (index, (_, _, _, record)) in flat.into_iter().enumerate() {
        sources.push(ProvenanceSource {
            author: record.author.clone(),
            attempt_id: record.attempt_id.clone(),
            recorded_at: record.recorded_at,
        });
        ordered.push(OrderedRecord {
            record,
            source: index as u32,
        });
    }
    (sources, ordered, truncated)
}

/// Group ordered records by the paths of a changed file.
pub(crate) fn records_for<'a>(
    ordered: &'a [OrderedRecord],
    path: &str,
    old_path: Option<&str>,
) -> Vec<&'a OrderedRecord> {
    ordered
        .iter()
        .filter(|ordered| {
            ordered.record.path == path || old_path.is_some_and(|old| ordered.record.path == old)
        })
        .collect()
}

/// Drop sources no file references, renumbering compactly.
pub(crate) fn prune_sources(provenance: &mut SealedProvenance) {
    let mut used = BTreeSet::new();
    for file in &provenance.files {
        for run in file.added.iter().chain(&file.deleted) {
            used.extend(run.source);
        }
        for hunk in &file.hunks {
            used.extend(hunk.attribution.contributors.iter().copied());
        }
    }
    let remap: HashMap<u32, u32> = used
        .iter()
        .enumerate()
        .map(|(new, old)| (*old, new as u32))
        .collect();
    let sources = std::mem::take(&mut provenance.sources);
    provenance.sources = sources
        .into_iter()
        .enumerate()
        .filter(|(index, _)| used.contains(&(*index as u32)))
        .map(|(_, source)| source)
        .collect();
    let map = |value: &mut Option<u32>| {
        if let Some(inner) = value {
            *inner = remap[inner];
        }
    };
    for file in &mut provenance.files {
        for run in file.added.iter_mut().chain(file.deleted.iter_mut()) {
            map(&mut run.source);
        }
        for hunk in &mut file.hunks {
            map(&mut hunk.attribution.source);
            for contributor in &mut hunk.attribution.contributors {
                *contributor = remap[contributor];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(source: u32, path: &str, before: &str, after: &str) -> OrderedRecord {
        OrderedRecord {
            record: EditProvenanceRecord {
                kind: EDIT_PROVENANCE_RECORD_KIND.into(),
                schema_version: 1,
                work_id: "w".into(),
                attempt_id: "a".into(),
                author: EditAuthor {
                    session_id: "s".into(),
                    turn_id: source.to_string(),
                    tool_call_id: format!("call-{source}"),
                    tool: "t".into(),
                },
                path: path.into(),
                before_sha256: Some(sha256_label(before.as_bytes())),
                after_sha256: Some(sha256_label(after.as_bytes())),
                changed_ranges: changed_ranges(Some(before), Some(after)),
                snapshots: true,
                recorded_at: Utc::now(),
            },
            source,
        }
    }

    #[test]
    fn replay_separates_recorded_edits_from_gaps() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = SnapshotStore::new(dir.path());
        let b = "a\nb\nc\nd\ne\n";
        let s1 = "A\nb\nc\nd\ne\n";
        let human = "A\nb\nC\nd\ne\n";
        let s2 = "A\nb\nC\nd\nE\n";
        for text in [b, s1, human, s2] {
            store
                .put(&sha256_label(text.as_bytes()), text.as_bytes())
                .unwrap();
        }
        let r0 = record(0, "f", b, s1);
        let r1 = record(1, "f", human, s2);
        let file = attribute_file(
            SealFile {
                path: "f",
                baseline: Some(b.into()),
                sealed: Some(s2.into()),
                opaque: false,
            },
            &[&r0, &r1],
            &store,
        );
        assert_eq!(file.method, AttributionMethod::Replay);
        let by_line: Vec<_> = file
            .hunks
            .iter()
            .map(|h| {
                (
                    h.new_start,
                    h.attribution.status.clone(),
                    h.attribution.source,
                )
            })
            .collect();
        assert_eq!(
            by_line,
            vec![
                (1, HunkAttributionStatus::Attributed, Some(0)),
                (3, HunkAttributionStatus::Unknown, None),
                (5, HunkAttributionStatus::Attributed, Some(1)),
            ]
        );
    }

    #[test]
    fn lookup_and_summarize_report_partial_hunks() {
        let provenance = SealedProvenance {
            schema_version: 1,
            sources: Vec::new(),
            files: vec![FileProvenance {
                path: "f".into(),
                method: AttributionMethod::Replay,
                added: vec![
                    LineAttribution {
                        start: 1,
                        end: 2,
                        source: Some(3),
                    },
                    LineAttribution {
                        start: 3,
                        end: 3,
                        source: None,
                    },
                ],
                deleted: Vec::new(),
                hunks: Vec::new(),
            }],
            rejected_records: 0,
            truncated: false,
        };
        let partial = provenance.attribute_lines("f", &[1, 3], &[]);
        assert_eq!(partial.status, HunkAttributionStatus::Partial);
        assert_eq!(partial.source, Some(3));
        assert_eq!(partial.unknown_lines, 1);
        assert_eq!(
            provenance.attribute_lines("missing", &[1], &[]).status,
            HunkAttributionStatus::Unknown
        );
    }
}
