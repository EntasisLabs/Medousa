//! Handle-relative access to a directory grant. Ambient paths are used only for
//! admission and protection checks; file operations use a held parent.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode as Status;
use medousa_types::folders::*;

use crate::store_root::{
    AtomicWriteError, StoreEntryKind, StorePath, StoreRoot, StoreRootError, StoreRootPath,
};

use super::folders_registry::Grant;
use super::folders_text::{self as text, MAX_BYTES, TextError};

pub(super) const MAX_PATH: usize = 4096;
const MAX_ENTRIES: usize = 1000;
const MAX_DEPTH: usize = 4;
const MAX_IGNORE_BYTES: u64 = 64 * 1024;
const MAX_SEGMENTS: usize = 64;

#[derive(Debug)]
pub(super) struct FolderError {
    pub(super) status: Status,
    pub(super) message: &'static str,
    pub(super) current_digest: Option<String>,
}

pub(super) type Result<T> = std::result::Result<T, FolderError>;

impl FolderError {
    pub(super) fn new(status: Status, message: &'static str) -> Self {
        Self {
            status,
            message,
            current_digest: None,
        }
    }

    pub(super) fn registry(error: anyhow::Error) -> Self {
        tracing::warn!(%error, "folder registry operation failed");
        Self::new(
            Status::INTERNAL_SERVER_ERROR,
            "folder registry operation failed",
        )
    }

    fn conflict(digest: String) -> Self {
        Self {
            status: Status::CONFLICT,
            message: "file changed on disk",
            current_digest: Some(digest),
        }
    }
}

impl From<io::Error> for FolderError {
    fn from(error: io::Error) -> Self {
        use io::ErrorKind::*;
        let (status, message) = match error.kind() {
            NotFound => (Status::NOT_FOUND, "path not found"),
            AlreadyExists => (Status::CONFLICT, "destination already exists"),
            PermissionDenied | ReadOnlyFilesystem => {
                (Status::FORBIDDEN, "filesystem denied access")
            }
            InvalidInput | NotADirectory | IsADirectory | CrossesDevices => {
                (Status::BAD_REQUEST, "operation is not valid for this path")
            }
            Unsupported => (
                Status::NOT_IMPLEMENTED,
                "operation is not available on this filesystem",
            ),
            _ => {
                tracing::warn!(%error, "plain-folder filesystem operation failed");
                (
                    Status::INTERNAL_SERVER_ERROR,
                    "folder filesystem operation failed",
                )
            }
        };
        Self::new(status, message)
    }
}

impl From<StoreRootError> for FolderError {
    fn from(error: StoreRootError) -> Self {
        match error {
            StoreRootError::InvalidPath(_) => invalid_path(),
            StoreRootError::Limit { .. } => Self::from(TextError::TooLarge),
            StoreRootError::Confinement { .. } => forbidden(),
            StoreRootError::Io { source, .. } => source.into(),
        }
    }
}

impl From<TextError> for FolderError {
    fn from(error: TextError) -> Self {
        match error {
            TextError::Binary => Self::new(
                Status::UNSUPPORTED_MEDIA_TYPE,
                "not a supported UTF-8 text file",
            ),
            TextError::TooLarge => {
                Self::new(Status::PAYLOAD_TOO_LARGE, "text exceeds the 8 MiB limit")
            }
        }
    }
}

fn invalid_path() -> FolderError {
    FolderError::new(Status::BAD_REQUEST, "invalid folder path")
}

fn forbidden() -> FolderError {
    FolderError::new(
        Status::FORBIDDEN,
        "protected path or unsafe filesystem entry",
    )
}

fn reserved(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == ".git"
        || name == ".medousa"
        || name == "embedded-daemon"
        || name.starts_with(".medousa-worktree-")
        || name.starts_with(".medousa-tmp-")
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Rel(Vec<String>);

impl StoreRootPath for Rel {
    fn segments(&self) -> &[String] {
        &self.0
    }
}

impl Rel {
    fn parse(path: &str, allow_empty: bool) -> Result<Self> {
        if path.is_empty() && allow_empty {
            return Ok(Self(Vec::new()));
        }
        if path.len() > MAX_PATH || path.contains('\\') {
            return Err(invalid_path());
        }
        let segments: Vec<_> = path.split('/').collect();
        if segments.len() > MAX_SEGMENTS {
            return Err(invalid_path());
        }
        for name in &segments {
            if reserved(name) {
                return Err(forbidden());
            }
            // Use the store's portable component grammar, but not its ASCII-
            // only rule: ordinary Unicode filenames are legitimate here.
            let portable: String = name
                .chars()
                .map(|c| {
                    if !c.is_ascii() && !c.is_control() {
                        'x'
                    } else {
                        c
                    }
                })
                .collect();
            if name.len() > 255 || StorePath::parse(&portable).is_err() {
                return Err(invalid_path());
            }
        }
        Ok(Self(segments.into_iter().map(String::from).collect()))
    }

    fn append_to(&self, root: &Path) -> PathBuf {
        let mut current = root.to_owned();
        current.extend(self.0.iter());
        current
    }

    fn wire(&self) -> String {
        self.0.join("/")
    }
}

pub(super) fn validate_file_path(path: &str) -> Result<()> {
    Rel::parse(path, false).map(|_| ())
}

pub(super) struct Protection {
    paths: Vec<PathBuf>,
    #[cfg(unix)]
    identities: std::collections::HashSet<(u64, u64)>,
}

fn absolute(path: &Path) -> io::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_owned())
    } else {
        Ok(std::env::current_dir()?.join(path))
    }
}

impl Protection {
    pub(super) fn new(paths: impl IntoIterator<Item = PathBuf>) -> Result<Self> {
        let mut protected = Vec::new();
        for path in paths {
            let path = absolute(&path)?;
            // Capture the canonical spelling even if the leaf doesn't exist:
            // e.g. a configured data directory beneath a system symlink.
            let mut suffix = Vec::new();
            let mut cursor = path.as_path();
            let canonical = loop {
                match cursor.canonicalize() {
                    Ok(mut found) => {
                        found.extend(suffix.iter().rev());
                        break found;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        suffix.push(cursor.file_name().ok_or_else(invalid_path)?.to_owned());
                        cursor = cursor.parent().ok_or_else(invalid_path)?;
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            protected.push(path);
            protected.push(canonical);
        }
        #[cfg(unix)]
        let identities = {
            use std::os::unix::fs::MetadataExt as _;
            protected
                .iter()
                .filter_map(|path| std::fs::metadata(path).ok())
                .map(|metadata| (metadata.dev(), metadata.ino()))
                .collect()
        };
        Ok(Self {
            paths: protected,
            #[cfg(unix)]
            identities,
        })
    }

    fn check(&self, path: &Path, moving_directory: bool) -> Result<()> {
        if path
            .components()
            .any(|c| matches!(c, Component::Normal(name) if name.to_str().is_some_and(reserved)))
            || self
                .paths
                .iter()
                .any(|root| under(path, root) || (moving_directory && under(root, path)))
        {
            return Err(forbidden());
        }
        // Canonical paths alone do not resolve bind aliases. Also check
        // the identities of reachable directory ancestors on Unix.
        #[cfg(unix)]
        if !self.identities.is_empty() {
            use std::os::unix::fs::MetadataExt as _;
            if path.ancestors().any(|ancestor| {
                std::fs::metadata(ancestor).is_ok_and(|metadata| {
                    metadata.is_dir() && self.identities.contains(&(metadata.dev(), metadata.ino()))
                })
            }) {
                return Err(forbidden());
            }
        }
        Ok(())
    }

    fn canonical_directory(&self, path: &str) -> Result<(PathBuf, StoreRoot)> {
        let path = Path::new(path);
        if !path.is_absolute()
            || path.as_os_str().len() > MAX_PATH
            || path.components().any(|c| c == Component::ParentDir)
        {
            return Err(invalid_path());
        }
        self.check(path, false)?;
        let canonical = path.canonicalize()?;
        self.check(&canonical, false)?;
        let root = StoreRoot::open_nofollow(&canonical)?;
        Ok((canonical, root))
    }

    pub(super) fn admit(&self, path: &str, label: Option<String>) -> Result<Grant> {
        let (path, held) = self.canonical_directory(path)?;
        let label = label.unwrap_or_else(|| {
            path.file_name()
                .and_then(|x| x.to_str())
                .unwrap_or("Folder")
                .to_owned()
        });
        if label.trim().is_empty() || label.len() > 256 || label.chars().any(char::is_control) {
            return Err(FolderError::new(
                Status::BAD_REQUEST,
                "invalid folder label",
            ));
        }
        let git = path.ancestors().take(64).any(|dir| {
            dir.join(".git")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() || m.is_dir())
        });
        let root = FolderRoot {
            id: uuid::Uuid::new_v4().simple().to_string(),
            path: wire_abs(&path)?,
            label,
            git,
        };
        Ok(Grant::new(root, held.root_metadata()?))
    }

    pub(super) fn open<'a>(&'a self, grant: &'a Grant) -> Result<Folder<'a>> {
        let path = grant.path();
        self.check(path, false)?;
        let held = StoreRoot::open_nofollow(path)?;
        if !grant.matches(held.root_metadata()?) {
            return Err(forbidden());
        }
        if path.canonicalize()? != path {
            return Err(forbidden());
        }
        Ok(Folder {
            protection: self,
            path,
            held,
        })
    }

    pub(super) fn browse(&self, path: &str) -> Result<FolderBrowseResponse> {
        let (path, held) = self.canonical_directory(path)?;
        let folder = Folder {
            protection: self,
            path: &path,
            held,
        };
        let tree = folder.list("", 1, true)?;
        Ok(FolderBrowseResponse {
            path: wire_abs(&path)?,
            parent: path
                .parent()
                .filter(|p| self.check(p, false).is_ok())
                .map(wire_abs)
                .transpose()?,
            entries: tree.entries,
            truncated: tree.truncated,
        })
    }
}

fn under(path: &Path, root: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        path.starts_with(root)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let path = path.to_string_lossy().to_lowercase();
        let root = root.to_string_lossy().to_lowercase();
        Path::new(&path).starts_with(root)
    }
}

fn wire_abs(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(invalid_path)
}

pub(super) struct Folder<'a> {
    protection: &'a Protection,
    path: &'a Path,
    held: StoreRoot,
}

impl Folder<'_> {
    fn verify_existing(&self, relative: &Rel, moving_directory: bool) -> Result<()> {
        let path = relative.append_to(self.path);
        self.protection.check(&path, moving_directory)?;
        let canonical = path.canonicalize()?;
        // Reject aliases, including symlink traversals and alternate path
        // spellings. Capability-relative opens independently reject links.
        self.protection.check(&canonical, moving_directory)?;
        if canonical != path {
            return Err(forbidden());
        }
        Ok(())
    }

    fn directory(&self, relative: &Rel) -> Result<StoreRoot> {
        self.verify_existing(relative, false)?;
        if relative.0.is_empty() {
            // For an empty path, callers use held directly; don't reopen it.
            return Err(invalid_path());
        }
        Ok(self.held.open_subroot(relative)?)
    }

    fn parent(&self, relative: &Rel) -> Result<(Option<StoreRoot>, Rel)> {
        let (leaf, rest) = relative.0.split_last().ok_or_else(invalid_path)?;
        self.protection
            .check(&relative.append_to(self.path), false)?;
        let parent = if rest.is_empty() {
            None
        } else {
            Some(self.directory(&Rel(rest.to_vec()))?)
        };
        Ok((parent, Rel(vec![leaf.clone()])))
    }

    pub(super) fn list(
        &self,
        path: &str,
        depth: usize,
        browse: bool,
    ) -> Result<FolderTreeResponse> {
        if !(1..=MAX_DEPTH).contains(&depth) {
            return Err(FolderError::new(
                Status::BAD_REQUEST,
                "listing depth must be 1–4",
            ));
        }
        let relative = Rel::parse(path, true)?;
        let mut walk = Walk {
            remaining: MAX_ENTRIES,
            entries: Vec::new(),
            truncated: false,
            ignores: HashMap::new(),
        };
        self.walk(&relative, depth, browse, &mut walk)?;
        walk.entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(FolderTreeResponse {
            entries: walk.entries,
            truncated: walk.truncated,
        })
    }

    fn walk(&self, relative: &Rel, depth: usize, browse: bool, walk: &mut Walk) -> Result<()> {
        let owned = if relative.0.is_empty() {
            None
        } else {
            Some(self.directory(relative)?)
        };
        let dir = owned.as_ref().unwrap_or(&self.held);
        let (entries, visited, truncated) = dir.list_root_utf8_bounded(walk.remaining)?;
        walk.truncated |= truncated;
        // Charge the full directory if the raw enumeration was truncated (it
        // may include omitted, non-UTF-8 names).
        walk.remaining = if truncated {
            0
        } else {
            walk.remaining.saturating_sub(visited.max(1))
        };
        let ignores = if browse {
            Vec::new()
        } else {
            self.ignore_layers(relative, &mut walk.ignores)
        };
        for entry in entries {
            let mut child = relative.clone();
            child.0.push(entry.name.clone());
            let wire = child.wire();
            let path = child.append_to(self.path);
            if Rel::parse(&wire, false).is_err() || self.protection.check(&path, false).is_err() {
                continue;
            }
            let kind = match entry.kind {
                StoreEntryKind::Link => FolderEntryKind::Symlink,
                StoreEntryKind::Directory => FolderEntryKind::Directory,
                StoreEntryKind::File => FolderEntryKind::File,
                StoreEntryKind::Other => FolderEntryKind::Other,
            };
            // Do not expose metadata about a protected canonical alias.
            if kind != FolderEntryKind::Symlink && self.verify_existing(&child, false).is_err() {
                continue;
            }
            let is_dir = kind == FolderEntryKind::Directory;
            let ignored = is_ignored(&ignores, &path, is_dir);
            walk.entries.push(FolderEntry {
                path: if browse { wire_abs(&path)? } else { wire },
                name: entry.name,
                kind,
                size: (kind == FolderEntryKind::File).then_some(entry.size),
                modified: entry
                    .modified
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339()),
                ignored,
            });
            if is_dir && depth > 1 {
                if walk.remaining == 0 {
                    walk.truncated = true;
                } else if let Err(error) = self.walk(&child, depth - 1, browse, walk)
                    && !matches!(error.status, Status::NOT_FOUND | Status::FORBIDDEN)
                {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn ignore_layers(
        &self,
        relative: &Rel,
        cache: &mut IgnoreCache,
    ) -> Vec<std::sync::Arc<ignore::gitignore::Gitignore>> {
        (0..=relative.0.len())
            .filter_map(|depth| {
                let rel = Rel(relative.0[..depth].to_vec());
                cache
                    .entry(rel.clone())
                    .or_insert_with(|| self.ignore_layer(&rel).map(std::sync::Arc::new))
                    .clone()
            })
            .collect()
    }

    fn ignore_layer(&self, rel: &Rel) -> Option<ignore::gitignore::Gitignore> {
        let owned = if rel.0.is_empty() {
            None
        } else {
            Some(self.directory(rel).ok()?)
        };
        self.ignore_rules(owned.as_ref().unwrap_or(&self.held), rel)
    }

    fn ignore_rules(&self, dir: &StoreRoot, rel: &Rel) -> Option<ignore::gitignore::Gitignore> {
        let name = StorePath::parse(".gitignore").expect("static name");
        let file = dir.open_regular_read_file(&name).ok()?;
        let mut data = String::new();
        file.take(MAX_IGNORE_BYTES + 1)
            .read_to_string(&mut data)
            .ok()?;
        if data.len() as u64 > MAX_IGNORE_BYTES {
            return None;
        }
        let mut rules = ignore::gitignore::GitignoreBuilder::new(rel.append_to(self.path));
        for line in data.lines() {
            let _ = rules.add_line(None, line);
        }
        rules.build().ok()
    }

    pub(super) fn language_document(&self, path: &str) -> Result<(PathBuf, PathBuf)> {
        let rel = Rel::parse(path, false)?;
        self.verify_existing(&rel, false)?;
        let _file = self.held.open_regular_read_file(&rel)?;
        Ok((self.path.to_owned(), rel.append_to(self.path)))
    }

    pub(super) fn watch_root(&self) -> &Path {
        self.path
    }

    // For removals, authorize the lexical name against the current protected
    // roots and validate the surviving parent; never trust a watcher path.
    pub(super) fn event_path(&self, path: &Path) -> Option<String> {
        let wire = path
            .strip_prefix(self.path)
            .ok()?
            .to_str()?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let rel = Rel::parse(&wire, false).ok()?;
        if rel.append_to(self.path) != path {
            return None;
        }
        match self.verify_existing(&rel, false) {
            Ok(()) => Some(wire),
            Err(e) if e.status == Status::NOT_FOUND => {
                self.parent(&rel).ok()?;
                Some(wire)
            }
            Err(_) => None,
        }
    }

    pub(super) fn exists(&self, path: &str) -> bool {
        Rel::parse(path, false).is_ok_and(|rel| self.held.metadata(&rel).is_ok())
    }

    pub(super) fn event_digest(&self, path: &str) -> Option<String> {
        let rel = Rel::parse(path, false).ok()?;
        let file = self.held.open_regular_read_file(&rel).ok()?;
        // Large-file changes still invalidate the path. Cap the total amount
        // hashed per notification batch independently of the editor's limit.
        let meta = file.metadata().ok()?;
        if meta.len() > 256 * 1024 {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(256 * 1024 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= 256 * 1024).then(|| text::digest(&bytes))
    }

    pub(super) fn read(&self, path: &str, can_write: bool) -> Result<FolderFileResponse> {
        let relative = Rel::parse(path, false)?;
        self.verify_existing(&relative, false)?;
        let file = self.held.open_regular_read_file(&relative)?;
        let meta = file.metadata()?;
        let bytes = match read_bounded(file, &meta) {
            Ok(bytes) => bytes,
            Err(err) if err.status == Status::PAYLOAD_TOO_LARGE => {
                return Ok(FolderFileResponse::TooLarge { too_large: true });
            }
            Err(err) => return Err(err),
        };
        let decoded = match text::decode(&bytes) {
            Ok(decoded) => decoded,
            Err(TextError::Binary) => return Ok(FolderFileResponse::Binary { binary: true }),
            Err(err) => return Err(err.into()),
        };
        Ok(FolderFileResponse::Text {
            content: decoded.content.to_owned(),
            digest: text::digest(&bytes),
            encoding: decoded.encoding,
            line_ending: decoded.line_ending,
            readonly: !can_write || meta.permissions().readonly(),
        })
    }

    pub(super) fn write(&self, req: FolderWriteRequest) -> Result<FolderWriteResponse> {
        let relative = Rel::parse(&req.path, false)?;
        validate_digest(&req.expected_digest)?;
        self.verify_existing(&relative, false)?;
        let (parent, leaf) = self.parent(&relative)?;
        let parent = parent.as_ref().unwrap_or(&self.held);
        let (bytes, meta) = read_current(parent, &leaf, &req.expected_digest)?;
        if meta.permissions().readonly() {
            return Err(forbidden());
        }
        let old = text::decode(&bytes)?;
        let new = text::encode(&req.content, old.encoding, old.line_ending)?;
        let digest = text::digest(&new);
        if bytes != new {
            let permissions = replacement_permissions(meta.permissions());
            parent
                .atomic_replace_with_permissions(&leaf, &new, &meta, permissions, || {
                    self.verify_existing(&relative, false)?;
                    let (current_parent, _) = self.parent(&relative)?;
                    let current_parent = current_parent.as_ref().unwrap_or(&self.held);
                    let (held, current) =
                        (parent.root_metadata()?, current_parent.root_metadata()?);
                    if (held.device, held.inode) != (current.device, current.inode) {
                        return Err(forbidden());
                    }
                    let (_, current) = read_current(parent, &leaf, &req.expected_digest)?;
                    if !same_save_metadata(&current, &meta) {
                        return Err(forbidden());
                    }
                    Ok(())
                })
                .map_err(|e| match e {
                    AtomicWriteError::Stage(error) => error,
                    AtomicWriteError::Store(error) => error.into(),
                })?;
        }
        Ok(FolderWriteResponse { digest })
    }

    pub(super) fn create(&self, req: FolderCreateRequest) -> Result<FolderPathResponse> {
        let relative = Rel::parse(&req.path, false)?;
        let (parent, leaf) = self.parent(&relative)?;
        let parent = parent.as_ref().unwrap_or(&self.held);
        assert_missing(parent, &leaf)?;
        match req.kind {
            FolderCreateKind::Directory => {
                if req.content.is_some() {
                    return Err(FolderError::new(
                        Status::BAD_REQUEST,
                        "a directory cannot have content",
                    ));
                }
                parent.create_directory(&leaf)?;
            }
            FolderCreateKind::File => {
                let content = text::encode(
                    req.content.as_deref().unwrap_or(""),
                    FolderEncoding::Utf8,
                    FolderLineEnding::None,
                )?;
                parent.atomic_create(&leaf, &content)?;
            }
        }
        Ok(FolderPathResponse { path: req.path })
    }

    pub(super) fn move_entry(&self, req: FolderMoveRequest) -> Result<FolderPathResponse> {
        let from = Rel::parse(&req.path, false)?;
        let to = Rel::parse(&req.destination, false)?;
        self.verify_existing(&from, false)?;
        self.movable(&from)?;
        let (source, source_leaf) = self.parent(&from)?;
        let (target, target_leaf) = self.parent(&to)?;
        let source = source.as_ref().unwrap_or(&self.held);
        let target = target.as_ref().unwrap_or(&self.held);
        assert_missing(target, &target_leaf)?;
        source.move_create_only(&source_leaf, target, &target_leaf)?;
        Ok(FolderPathResponse {
            path: req.destination,
        })
    }

    /// A folder that holds workshop storage or a Forge worktree stays put.
    fn movable(&self, relative: &Rel) -> Result<()> {
        fn holds_protected(dir: &StoreRoot, depth: usize) -> Result<bool> {
            let (entries, _, _) = dir.list_root_utf8_bounded(MAX_ENTRIES)?;
            for entry in entries {
                if entry.name != ".git" && reserved(&entry.name) {
                    return Ok(true);
                }
                if depth > 1
                    && entry.kind == StoreEntryKind::Directory
                    && let Ok(child) = dir.open_subroot(&Rel(vec![entry.name]))
                    && holds_protected(&child, depth - 1)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        self.verify_existing(relative, true)?;
        if relative.append_to(self.path).is_dir() && holds_protected(&self.directory(relative)?, 3)?
        {
            return Err(forbidden());
        }
        Ok(())
    }

    pub(super) fn trash(&self, path: &str, expected_digest: Option<&str>) -> Result<()> {
        let relative = Rel::parse(path, false)?;
        if let Some(digest) = expected_digest {
            validate_digest(digest)?;
        }
        self.movable(&relative)?;
        let (parent, leaf) = self.parent(&relative)?;
        let parent = parent.as_ref().unwrap_or(&self.held);
        if let Some(digest) = expected_digest {
            read_current(parent, &leaf, digest)?;
        }
        super::folders_trash::trash(parent, &leaf.0[0], &relative.append_to(self.path))
    }
}

type IgnoreRules = std::sync::Arc<ignore::gitignore::Gitignore>;
type IgnoreCache = HashMap<Rel, Option<IgnoreRules>>;

/// Deeper `.gitignore` files win, as in Git.
fn is_ignored(rules: &[IgnoreRules], path: &Path, is_dir: bool) -> bool {
    rules
        .iter()
        .rev()
        .find_map(|rules| {
            let matched = rules.matched_path_or_any_parents(path, is_dir);
            (!matched.is_none()).then(|| matched.is_ignore())
        })
        .unwrap_or(false)
}

/// Watch events under an ignored directory (build output, dependencies) are
/// dropped before they reach the bounded queue, so a build cannot force resets.
/// Ignored files in a visible directory still report: one may be open.
pub(super) struct Noise {
    root: PathBuf,
    ignored: HashMap<PathBuf, bool>,
    rules: HashMap<PathBuf, Option<ignore::gitignore::Gitignore>>,
}

impl Noise {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            ignored: HashMap::new(),
            rules: HashMap::new(),
        }
    }

    pub(super) fn drops(&mut self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return true;
        };
        let names: Vec<_> = relative.iter().map(|name| name.to_owned()).collect();
        if names.iter().any(|name| name.to_str().is_none_or(reserved)) {
            return true;
        }
        let Some((leaf, parents)) = names.split_last() else {
            return false;
        };
        if leaf == ".gitignore" || self.ignored.len() > 4096 {
            self.ignored.clear();
            self.rules.clear();
        }
        let mut dir = self.root.clone();
        for name in parents {
            dir.push(name);
            if let Some(ignored) = self.ignored.get(&dir) {
                if *ignored {
                    return true;
                }
                continue;
            }
            let ignored = self.directory_ignored(&dir);
            self.ignored.insert(dir.clone(), ignored);
            if ignored {
                return true;
            }
        }
        false
    }

    fn directory_ignored(&mut self, dir: &Path) -> bool {
        let root = self.root.clone();
        for base in dir.ancestors().skip(1).take_while(|d| d.starts_with(&root)) {
            let rules = self.rules.entry(base.to_owned()).or_insert_with(|| {
                let file = base.join(".gitignore");
                // Only a hint for filtering, so a plain bounded read is enough.
                let meta = std::fs::symlink_metadata(&file).ok()?;
                if !meta.is_file() || meta.len() > MAX_IGNORE_BYTES {
                    return None;
                }
                let mut builder = ignore::gitignore::GitignoreBuilder::new(base);
                for line in std::fs::read_to_string(&file).ok()?.lines() {
                    let _ = builder.add_line(None, line);
                }
                builder.build().ok()
            });
            if let Some(rules) = rules {
                let matched = rules.matched(dir, true);
                if !matched.is_none() {
                    return matched.is_ignore();
                }
            }
        }
        false
    }
}

struct Walk {
    remaining: usize,
    entries: Vec<FolderEntry>,
    truncated: bool,
    ignores: IgnoreCache,
}

fn assert_missing(parent: &StoreRoot, leaf: &Rel) -> Result<()> {
    match parent.metadata(leaf) {
        Err(error) if error.is_not_found() => Ok(()),
        Ok(_) | Err(StoreRootError::Confinement { .. }) => Err(FolderError::new(
            Status::CONFLICT,
            "destination already exists",
        )),
        Err(error) => Err(error.into()),
    }
}

fn validate_digest(digest: &str) -> Result<()> {
    if digest.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Ok(());
    }
    Err(FolderError::new(
        Status::BAD_REQUEST,
        "expected_digest must be a SHA-256 digest",
    ))
}

fn read_bounded(file: File, metadata: &Metadata) -> Result<Vec<u8>> {
    if metadata.len() > MAX_BYTES as u64 {
        return Err(TextError::TooLarge.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(TextError::TooLarge.into());
    }
    Ok(bytes)
}

fn read_current(parent: &StoreRoot, leaf: &Rel, expected: &str) -> Result<(Vec<u8>, Metadata)> {
    let file = parent.open_regular_read_file(leaf)?;
    let metadata = file.metadata()?;
    let bytes = read_bounded(file, &metadata)?;
    let current = text::digest(&bytes);
    if current != expected {
        return Err(FolderError::conflict(current));
    }
    Ok((bytes, metadata))
}

fn replacement_permissions(permissions: std::fs::Permissions) -> std::fs::Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Never copy elevation bits onto edited content.
        std::fs::Permissions::from_mode(permissions.mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        permissions
    }
}

fn same_save_metadata(current: &Metadata, original: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (
            current.dev(),
            current.ino(),
            current.uid(),
            current.gid(),
            current.mode(),
        ) != (
            original.dev(),
            original.ino(),
            original.uid(),
            original.gid(),
            original.mode(),
        ) {
            return false;
        }
    }
    current.permissions() == original.permissions()
}

#[path = "folders_find.rs"]
mod find;
