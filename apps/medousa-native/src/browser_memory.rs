//! What the browser remembers on this device: the tabs you had open, the
//! pages you visited and the tabs you closed. Kept in Medousa's own config
//! folder, never sent anywhere, and cleared from the new tab page.
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, mpsc};

/// An open tab, as it is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub url: String,
    pub title: String,
}
/// A page visited, with how often and when last, in seconds since 1970.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Visit {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Memory {
    pub tabs: Vec<Kept>,
    pub active: usize,
    /// Newest last.
    pub history: Vec<Visit>,
    /// Closed pages with the place each tab had, newest last.
    pub closed: Vec<(String, usize)>,
}
/// Visits beyond this many, oldest first, are let go.
const KEEP: usize = 1000;

impl Memory {
    /// `url` was visited now. A page visited again moves to the end.
    pub fn visit(&mut self, url: &str, title: &str, now: i64) {
        let mut v = match self.history.iter().position(|v| v.url == url) {
            Some(i) => self.history.remove(i),
            None => Visit {
                url: url.to_owned(),
                ..Default::default()
            },
        };
        v.visits += 1;
        v.last = now;
        if !title.is_empty() {
            v.title = title.to_owned();
        }
        self.history.push(v);
        if self.history.len() > KEEP {
            self.history.remove(0);
        }
    }
    /// A title that arrived after the page did.
    pub fn retitle(&mut self, url: &str, title: &str) {
        if title.is_empty() {
            return;
        }
        if let Some(v) = self.history.iter_mut().rev().find(|v| v.url == url) {
            v.title = title.to_owned();
        }
    }
    /// The pages you go back to most, one per site, most visited first.
    pub fn most_visited(&self, n: usize) -> Vec<&Visit> {
        let mut by_site: Vec<&Visit> = Vec::new();
        let mut all: Vec<&Visit> = self.history.iter().collect();
        all.sort_by(|a, b| b.visits.cmp(&a.visits).then(b.last.cmp(&a.last)));
        for v in all {
            if by_site.len() == n {
                break;
            }
            if !by_site
                .iter()
                .any(|k| super::site_name(&k.url) == super::site_name(&v.url))
            {
                by_site.push(v);
            }
        }
        by_site
    }
    /// Pages whose address or title holds every word of `typed`, best first:
    /// a site that starts with what you typed, then how often and how lately
    /// you went there.
    pub fn matching(&self, typed: &str, n: usize) -> Vec<&Visit> {
        let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let first = &words[0];
        let mut found: Vec<(&Visit, bool)> = self
            .history
            .iter()
            .filter(|v| {
                let hay = format!("{} {}", v.url, v.title).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|v| (v, super::site_name(&v.url).starts_with(first.as_str())))
            .collect();
        found.sort_by(|(a, a_site), (b, b_site)| {
            b_site
                .cmp(a_site)
                .then(b.visits.cmp(&a.visits))
                .then(b.last.cmp(&a.last))
        });
        found.into_iter().take(n).map(|(v, _)| v).collect()
    }
}

struct Store {
    save: mpsc::Sender<Memory>,
    updates: Mutex<mpsc::Receiver<Result<Option<Memory>, String>>>,
}
/// Disk work runs off the render thread; a file that can't be read is
/// reported and never overwritten.
fn store(path: std::path::PathBuf) -> Store {
    let (save, requests) = mpsc::channel::<Memory>();
    let (out, updates) = mpsc::channel();
    std::thread::spawn(move || {
        let loaded = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Memory>(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Memory::default()),
            Err(e) => Err(e.to_string()),
        };
        let readable = loaded.is_ok();
        let _ = out.send(loaded.map(Some));
        while let Ok(mut memory) = requests.recv() {
            while let Ok(newer) = requests.try_recv() {
                memory = newer;
            }
            if !readable {
                continue;
            }
            let result = (|| -> Result<(), String> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let bytes = serde_json::to_vec(&memory).map_err(|e| e.to_string())?;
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

/// The browser's memory and where it is kept.
#[derive(Default)]
pub(super) struct Remembered {
    pub memory: Memory,
    store: Option<Store>,
    saved: Memory,
    /// The file has been read, or there is none to read.
    pub ready: bool,
    pub error: Option<String>,
}
impl Remembered {
    pub fn start(&mut self) {
        // Tests never read or write a principal's real browsing.
        if self.store.is_none() && !cfg!(test) {
            self.store = Some(store(
                medousa_desktop_host::paths::medousa_config_dir().join("native-browser.json"),
            ));
        } else if cfg!(test) {
            self.ready = true;
        }
    }
    /// What the disk said, once: the memory to restore from.
    pub fn poll(&mut self) -> Option<Memory> {
        let store = self.store.as_ref()?;
        let updates: Vec<_> = store.updates.lock().unwrap().try_iter().collect();
        let mut loaded = None;
        for update in updates {
            match update {
                Ok(Some(memory)) => {
                    // Anything visited before the file arrived is newer.
                    let mut merged = memory.clone();
                    for v in std::mem::take(&mut self.memory.history) {
                        merged.visit(&v.url, &v.title, v.last);
                    }
                    self.memory.history = merged.history;
                    if self.memory.closed.is_empty() {
                        self.memory.closed = merged.closed;
                    }
                    self.saved = memory.clone();
                    self.ready = true;
                    loaded = Some(memory);
                }
                Ok(None) => {}
                Err(e) => {
                    self.error = Some(format!("Could not keep your browsing: {e}"));
                    self.ready = true;
                }
            }
        }
        loaded
    }
    /// Writes what changed, after the file has been read.
    pub fn save(&mut self) {
        if !self.ready || self.memory == self.saved {
            return;
        }
        self.saved = self.memory.clone();
        if let Some(store) = &self.store {
            let _ = store.save.send(self.memory.clone());
        }
    }
}
