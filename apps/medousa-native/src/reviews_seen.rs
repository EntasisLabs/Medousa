//! What you last read of each review, on this device: its revision, when it
//! had last moved, and each file's shape then. A later revision is compared
//! against it to show what changed since you looked. View state only: it never
//! decides anything and is never sent anywhere.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, mpsc};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Look {
    pub revision: String,
    /// When the review had last moved, as its source said, while you read it.
    pub updated_at: String,
    /// When you read it.
    pub at: String,
    /// Path → a file's shape: its status and line counts.
    pub files: BTreeMap<String, String>,
    /// Files you marked viewed, with their shape then. A file edited since
    /// is no longer viewed.
    pub viewed: BTreeMap<String, String>,
}
pub(super) type Looks = HashMap<String, Look>;
/// The newest this many are kept; older reviews are long settled.
const KEEP: usize = 400;

struct Store {
    save: mpsc::Sender<Looks>,
    updates: Mutex<mpsc::Receiver<Result<Option<Looks>, String>>>,
}
/// Disk work runs off the render thread; a file that can't be read is
/// reported and never overwritten.
fn store(path: std::path::PathBuf) -> Store {
    let (save, requests) = mpsc::channel::<Looks>();
    let (out, updates) = mpsc::channel();
    std::thread::spawn(move || {
        let loaded = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Looks>(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Looks::new()),
            Err(e) => Err(e.to_string()),
        };
        let readable = loaded.is_ok();
        let _ = out.send(loaded.map(Some));
        while let Ok(mut looks) = requests.recv() {
            while let Ok(newer) = requests.try_recv() {
                looks = newer;
            }
            if !readable {
                continue;
            }
            let result = (|| -> Result<(), String> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let bytes = serde_json::to_vec(&looks).map_err(|e| e.to_string())?;
                let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
                std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
                std::fs::rename(temporary, &path).map_err(|e| e.to_string())
            })();
            let _ = out.send(result.map(|_| None));
        }
    });
    Store {
        save,
        updates: Mutex::new(updates),
    }
}

#[derive(Default)]
pub(super) struct Seen {
    pub looks: Looks,
    store: Option<Store>,
    /// The open review as you last read it, before this time.
    pub since: Option<(String, Look)>,
    pub error: Option<String>,
}
impl Seen {
    pub fn start(&mut self) {
        // Tests never read or write a principal's real preferences.
        if self.store.is_none() && !cfg!(test) {
            self.store = Some(store(
                medousa_desktop_host::paths::medousa_config_dir().join("native-review-looks.json"),
            ));
        }
    }
    /// Takes in what the disk said. Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        let updates: Vec<_> = store.updates.lock().unwrap().try_iter().collect();
        let mut changed = false;
        for update in updates {
            match update {
                Ok(Some(mut loaded)) => {
                    // Anything read before the file arrived is newer.
                    loaded.extend(std::mem::take(&mut self.looks));
                    self.looks = loaded;
                    changed = true;
                }
                Ok(None) => {}
                Err(e) => {
                    self.error = Some(format!("Could not keep what you've read: {e}"));
                    changed = true;
                }
            }
        }
        changed
    }
    fn save(&self) {
        if let Some(store) = &self.store {
            let _ = store.save.send(self.looks.clone());
        }
    }
    /// A review opens: what you read of it last time is kept for this visit.
    pub fn opened(&mut self, key: &str) {
        self.since = self.looks.get(key).cloned().map(|l| (key.to_owned(), l));
    }
    /// You are reading `revision` of `key` now.
    pub fn record(
        &mut self,
        key: &str,
        revision: &str,
        updated_at: &str,
        files: impl IntoIterator<Item = (String, String)>,
    ) {
        let files: BTreeMap<String, String> = files.into_iter().collect();
        // Viewed marks hold only while the file is as it was.
        let viewed = self.looks.get(key).map_or_else(BTreeMap::new, |l| {
            l.viewed
                .iter()
                .filter(|(p, shape)| files.get(*p) == Some(*shape))
                .map(|(p, shape)| (p.clone(), shape.clone()))
                .collect()
        });
        let look = Look {
            revision: revision.to_owned(),
            updated_at: updated_at.to_owned(),
            at: chrono::Utc::now().to_rfc3339(),
            files,
            viewed,
        };
        let same = self.looks.get(key).is_some_and(|l| {
            l.revision == look.revision
                && l.updated_at == look.updated_at
                && l.files == look.files
                && l.viewed == look.viewed
        });
        if same {
            return;
        }
        self.looks.insert(key.to_owned(), look);
        if self.looks.len() > KEEP {
            let mut ages: Vec<_> = self
                .looks
                .iter()
                .map(|(k, l)| (l.at.clone(), k.clone()))
                .collect();
            ages.sort();
            for (_, k) in ages.into_iter().take(self.looks.len() - KEEP) {
                self.looks.remove(&k);
            }
        }
        self.save();
    }
    /// The review you're reading moved (a comment, your own answer): that is
    /// not news when you come back.
    pub fn touch(&mut self, key: &str, updated_at: &str) {
        if let Some(look) = self.looks.get_mut(key)
            && look.updated_at != updated_at
            && !updated_at.is_empty()
        {
            look.updated_at = updated_at.to_owned();
            self.save();
        }
    }
    /// Whether you marked this file viewed, as it is now.
    pub fn is_viewed(&self, key: &str, path: &str, shape: &str) -> bool {
        self.looks
            .get(key)
            .is_some_and(|l| l.viewed.get(path).is_some_and(|s| s == shape))
    }
    /// Marks the file viewed, or not. Returns whether it now is.
    pub fn toggle_viewed(&mut self, key: &str, path: &str, shape: &str) -> bool {
        let look = self.looks.entry(key.to_owned()).or_default();
        if look.at.is_empty() {
            look.at = chrono::Utc::now().to_rfc3339();
        }
        let now = if look.viewed.get(path).is_some_and(|s| s == shape) {
            look.viewed.remove(path);
            false
        } else {
            look.viewed.insert(path.to_owned(), shape.to_owned());
            true
        };
        self.save();
        now
    }
    /// Whether a review you have read has moved since.
    pub fn updated(&self, key: &str, updated_at: &str) -> bool {
        let Some(look) = self.looks.get(key) else {
            return false;
        };
        match (
            chrono::DateTime::parse_from_rfc3339(&look.updated_at),
            chrono::DateTime::parse_from_rfc3339(updated_at),
        ) {
            (Ok(then), Ok(now)) => now > then,
            _ => false,
        }
    }
    /// The earlier look at the open review, if it was of another revision.
    fn earlier(&self, key: &str, revision: &str) -> Option<&Look> {
        self.since
            .as_ref()
            .filter(|(k, l)| k == key && !l.revision.is_empty() && l.revision != revision)
            .map(|(_, l)| l)
    }
    /// "New" or "Changed" for a file that differs from your last read.
    pub fn mark(&self, key: &str, revision: &str, path: &str, shape: &str) -> Option<&'static str> {
        let look = self.earlier(key, revision)?;
        match look.files.get(path) {
            None => Some("new"),
            Some(then) if then != shape => Some("changed"),
            Some(_) => None,
        }
    }
    /// One line for the top of the review, when it moved since you read it.
    pub fn summary(&self, key: &str, revision: &str, files: &[(String, String)]) -> Option<String> {
        let look = self.earlier(key, revision)?;
        let new = files
            .iter()
            .filter(|(p, _)| !look.files.contains_key(p))
            .count();
        let changed = files
            .iter()
            .filter(|(p, shape)| look.files.get(p).is_some_and(|then| then != shape))
            .count();
        let gone = look
            .files
            .keys()
            .filter(|p| !files.iter().any(|(f, _)| f == *p))
            .count();
        let day = match crate::native_style::relative_day_str(&look.at) {
            d if d == "Today" || d == "Yesterday" => d.to_lowercase(),
            d if d.is_empty() || d.ends_with("ago") => d,
            d => format!("on {d}"),
        };
        let mut parts = Vec::new();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        if changed > 0 {
            parts.push(plural(changed, "file changed", "files changed"));
        }
        if new > 0 {
            parts.push(plural(new, "new file", "new files"));
        }
        if gone > 0 {
            parts.push(plural(
                gone,
                "file no longer changed",
                "files no longer changed",
            ));
        }
        let what = if parts.is_empty() {
            "a new revision; the files look the same".to_owned()
        } else {
            parts.join(", ")
        };
        Some(if day.is_empty() {
            format!("Updated since you looked: {what}")
        } else {
            format!("Updated since you looked {day}: {what}")
        })
    }
}
/// A Forge review's key.
pub(super) fn forge(work: &str) -> String {
    format!("forge:{work}")
}
/// A file's shape: what differs when the file is edited again.
pub(super) fn shape(status: &str, added: u64, removed: u64) -> String {
    format!("{status}:{added}:{removed}")
}
