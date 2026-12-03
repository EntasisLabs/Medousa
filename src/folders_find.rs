//! Read-only bounded folder traversal for Quick Open and find in files.
use super::*;

const FILE_CAP: usize = 200_000;
const VISIT_CAP: usize = 400_000;
const BYTE_CAP: usize = 128 * 1024 * 1024;
const RESULT_CAP: usize = 500;

impl Folder<'_> {
    fn find_walk(&self, mut file: impl FnMut(&Rel, u64) -> bool) -> Result<bool> {
        let mut remaining = VISIT_CAP;
        let mut dirs = vec![Rel(Vec::new())];
        let mut truncated = false;
        let mut ignores = HashMap::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while let Some(relative) = dirs.pop() {
            if remaining == 0 || std::time::Instant::now() >= deadline {
                return Ok(true);
            }
            let (entries, visited, capped) = if relative.0.is_empty() {
                self.held.list_root_utf8_bounded(remaining)?
            } else {
                match self
                    .directory(&relative)
                    .and_then(|dir| Ok(dir.list_root_utf8_bounded(remaining)?))
                {
                    Ok(value) => value,
                    Err(_) => {
                        truncated = true;
                        continue;
                    }
                }
            };
            remaining = remaining.saturating_sub(visited.max(1));
            truncated |= capped;
            let rules = self.ignore_layers(&relative, &mut ignores);
            for entry in entries {
                if std::time::Instant::now() >= deadline {
                    return Ok(true);
                }
                if entry.name == ".git"
                    || !matches!(entry.kind, StoreEntryKind::Directory | StoreEntryKind::File)
                {
                    continue;
                }
                let mut child = relative.clone();
                child.0.push(entry.name);
                let is_dir = entry.kind == StoreEntryKind::Directory;
                let path = child.append_to(self.path);
                if rules
                    .iter()
                    .rev()
                    .find_map(|rules| {
                        let m = rules.matched_path_or_any_parents(&path, is_dir);
                        (!m.is_none()).then(|| m.is_ignore())
                    })
                    .unwrap_or(false)
                {
                    continue;
                }
                if Rel::parse(&child.wire(), false).is_err()
                    || self.verify_existing(&child, false).is_err()
                {
                    continue;
                }
                if is_dir {
                    if child.0.len() < MAX_IGNORE_LAYERS {
                        dirs.push(child);
                    } else {
                        truncated = true;
                    }
                } else if !file(&child, entry.size) {
                    return Ok(true);
                }
            }
        }
        Ok(truncated)
    }

    pub(in super::super) fn index(&self) -> Result<FolderIndexResponse> {
        let mut paths = Vec::new();
        let mut bytes = 0;
        let truncated = self.find_walk(|rel, _| {
            let path = rel.wire();
            bytes += path.len();
            if paths.len() == FILE_CAP || bytes > 16 * 1024 * 1024 {
                return false;
            }
            paths.push(path);
            true
        })?;
        paths.sort_unstable();
        Ok(FolderIndexResponse { paths, truncated })
    }

    pub(in super::super) fn find_text(
        &self,
        q: &str,
        glob: Option<&str>,
        case: bool,
        regex: bool,
    ) -> Result<FolderSearchResponse> {
        if q.is_empty() || q.len() > 1024 || glob.is_some_and(|g| g.len() > 1024) {
            return Err(invalid_path());
        }
        let expression = if regex {
            q.to_owned()
        } else {
            regex::escape(q)
        };
        let matcher = regex::RegexBuilder::new(&expression)
            .case_insensitive(!case)
            .size_limit(512 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()
            .map_err(|_| {
                FolderError::new(
                    Status::BAD_REQUEST,
                    "invalid or excessive search expression",
                )
            })?;
        let glob = glob
            .filter(|g| !g.is_empty())
            .map(|g| {
                let mut builder = ignore::gitignore::GitignoreBuilder::new(self.path);
                builder
                    .add_line(None, g)
                    .and_then(|b| b.build())
                    .map_err(|_| FolderError::new(Status::BAD_REQUEST, "invalid search glob"))
            })
            .transpose()?;
        let mut matches = Vec::new();
        let mut remaining = BYTE_CAP;
        let mut incomplete = false;
        let truncated = self.find_walk(|rel, size| {
            if glob
                .as_ref()
                .is_some_and(|g| !g.matched(rel.append_to(self.path), false).is_ignore())
            {
                return true;
            }
            if size > MAX_BYTES as u64 {
                return true;
            }
            // Charge the maximum amount this open may read if the file grows.
            let limit = remaining.min(size as usize + 1);
            if limit <= size as usize {
                return false;
            }
            let Ok(file) = self.held.open_regular_read_file(rel) else {
                incomplete = true;
                return true;
            };
            let mut bytes = Vec::new();
            if file.take(limit as u64).read_to_end(&mut bytes).is_err() {
                incomplete = true;
                return true;
            }
            remaining = remaining.saturating_sub(bytes.len());
            if bytes.len() == limit {
                incomplete = true;
                return true;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return true;
            };
            if text.contains('\0') {
                return true;
            }
            for (line, text) in text.lines().enumerate() {
                if let Some(hit) = matcher.find(text) {
                    if matches.len() == RESULT_CAP {
                        return false;
                    }
                    let start = text[hit.start()..]
                        .floor_char_boundary((text.len() - hit.start()).min(600));
                    matches.push(FolderSearchMatch {
                        path: rel.wire(),
                        line: line + 1,
                        column: text[..hit.start()].chars().count() + 1,
                        preview: text[hit.start()..hit.start() + start].to_owned(),
                    });
                }
            }
            true
        })?;
        Ok(FolderSearchResponse {
            matches,
            truncated: truncated || incomplete,
        })
    }
}
