use crate::client::{ChatError, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Store(pub PathBuf);
impl Store {
    pub fn load<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T> {
        match fs::read(self.0.join(name)) {
            Ok(data) => serde_json::from_slice(&data).map_err(|_| ChatError::Storage),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(T::default()),
            Err(_) => Err(ChatError::Storage),
        }
    }
    pub fn save(&self, name: &str, data: &impl Serialize) -> Result<()> {
        let bytes = serde_json::to_vec(data).map_err(|_| ChatError::Storage)?;
        let write = |dir: &Path| -> std::io::Result<()> {
            fs::create_dir_all(dir)?;
            let staging = dir.join(format!("{name}.tmp"));
            fs::write(&staging, bytes)?;
            fs::rename(staging, dir.join(name))
        };
        write(&self.0).map_err(|_| ChatError::Storage)
    }
}
