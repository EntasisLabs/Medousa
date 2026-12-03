//! Durable plain-folder grants; deliberately independent of vault configuration.

use std::path::{Path, PathBuf};

use medousa_types::folders::FolderRoot;
use serde::{Deserialize, Serialize};

use crate::store_root::{StoreMetadata, StorePath, StoreRoot};

const REGISTRY_NAME: &str = "plain-folders-v1.json";
const MAX_REGISTRY_BYTES: u64 = 4 * 1024 * 1024;
pub(super) const MAX_ROOTS: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) root: FolderRoot,
    // A deleted and replaced folder must be explicitly registered again.
    device: u64,
    inode: u64,
}

impl Grant {
    pub(super) fn new(root: FolderRoot, metadata: StoreMetadata) -> Self {
        Self {
            root,
            device: metadata.device,
            inode: metadata.inode,
        }
    }

    pub(super) fn matches(&self, metadata: StoreMetadata) -> bool {
        self.device == metadata.device && self.inode == metadata.inode
    }

    pub(super) fn path(&self) -> &Path {
        Path::new(&self.root.path)
    }
}

pub(super) struct Registry {
    directory: PathBuf,
}

impl Registry {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    // All modifications are serialized by the owning folder service, not by
    // the registry. Separate daemon processes must not share a registry.
    pub(super) fn load(&self) -> anyhow::Result<Vec<Grant>> {
        let canonical = match self.directory.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let directory = match StoreRoot::open_nofollow(&canonical) {
            Ok(value) => value,
            Err(error) if error.is_not_found() => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let path = StorePath::parse(REGISTRY_NAME)?;
        // Reject special files before any potentially blocking read.
        let file = match directory.open_regular_read_file(&path) {
            Ok(value) => value,
            Err(error) if error.is_not_found() => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        use std::io::Read as _;
        let mut bytes = Vec::new();
        file.take(MAX_REGISTRY_BYTES + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() as u64 <= MAX_REGISTRY_BYTES, "folder registry is oversized");
        let grants: Vec<Grant> = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(grants.len() <= MAX_ROOTS, "folder registry contains too many roots");
        Ok(grants)
    }

    pub(super) fn save(&self, grants: &[Grant]) -> anyhow::Result<()> {
        anyhow::ensure!(grants.len() <= MAX_ROOTS, "folder registry contains too many roots");
        let bytes = serde_json::to_vec(grants)?;
        anyhow::ensure!(bytes.len() as u64 <= MAX_REGISTRY_BYTES, "folder registry is oversized");
        let directory = StoreRoot::open_nofollow(&self.directory.canonicalize()?)?;
        directory.atomic_write(&StorePath::parse(REGISTRY_NAME)?, &bytes)?;
        Ok(())
    }
}

// Read only the fields needed to protect other local engines. Do not run the
// desktop migration, which could mutate the workshop registry.
pub(super) fn other_local_workshop_paths(directory: &Path) -> anyhow::Result<Vec<PathBuf>> {
    use std::io::Read as _;
    #[derive(Deserialize)]
    struct WorkshopRegistry { workshops: Vec<Workshop> }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Workshop { kind: String, data_dir: Option<String> }

    let directory = match directory.canonicalize() {
        Ok(directory) => directory,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let held = StoreRoot::open_nofollow(&directory)?;
    let source = StorePath::parse("workshops.json")?;
    let file = match held.open_regular_read_file(&source) {
        Ok(file) => file,
        Err(error) if error.is_not_found() => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut buffer = Vec::new();
    file.take(MAX_REGISTRY_BYTES + 1).read_to_end(&mut buffer)?;
    anyhow::ensure!(buffer.len() as u64 <= MAX_REGISTRY_BYTES, "workshop registry is oversized");
    let bindings: WorkshopRegistry = serde_json::from_slice(&buffer)?;
    anyhow::ensure!(bindings.workshops.len() <= 256, "workshop registry contains too many entries");
    Ok(bindings.workshops.into_iter()
        .filter(|binding| binding.kind == "local")
        .filter_map(|binding| binding.data_dir)
        .map(|path| PathBuf::from(path.trim()))
        .filter(|path| !path.as_os_str().is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_preserves_identity_without_touching_neighbors() {
        let fixtures = tempfile::tempdir().unwrap();
        let directory = fixtures.path().canonicalize().unwrap();
        let root = directory.join("test");
        std::fs::create_dir(&root).unwrap();
        let metadata = StoreRoot::open_nofollow(&root).unwrap().root_metadata().unwrap();
        let registry = Registry::new(directory.clone());
        assert!(registry.load().unwrap().is_empty());
        let grant = Grant::new(FolderRoot {
            id: "test".into(),
            label: "Test".into(),
            path: root.to_str().unwrap().into(),
            git: false,
        }, metadata);
        registry.save(&[grant]).unwrap();
        let loaded = Registry::new(directory.clone()).load().unwrap();
        assert_eq!(loaded[0].root.id, "test");
        assert!(loaded[0].matches(metadata));
        assert_eq!(loaded[0].path(), root);
        assert!(!directory.join("forge").exists());
        assert!(!directory.join("vault").exists());
    }
}
