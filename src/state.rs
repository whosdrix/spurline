use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct State {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub trees: Vec<Tree>,
}

fn version() -> u32 {
    1
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Tree {
    pub repo: PathBuf,
    pub repo_name: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub slug: String,
    pub slot: u16,
    pub ports: BTreeMap<String, u16>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub created: u64,
}

/// Something spurline made and is allowed to remove again.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Resource {
    Postgres {
        name: String,
        url: String,
    },
    Mysql {
        name: String,
        url: String,
    },
    Sqlite {
        name: String,
        path: PathBuf,
    },
    Redis {
        name: String,
        url: String,
        prefix: Option<String>,
        db: Option<u8>,
    },
    Compose {
        project: String,
    },
}

impl Resource {
    pub fn label(&self) -> String {
        match self {
            Resource::Postgres { url, .. } | Resource::Mysql { url, .. } => {
                crate::db::url_db(url).unwrap_or_default()
            }
            Resource::Sqlite { path, .. } => path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default(),
            Resource::Redis { prefix, db, .. } => match (db, prefix) {
                (Some(n), _) => format!("redis/{n}"),
                (None, Some(p)) => format!("redis {p}*"),
                _ => "redis".into(),
            },
            Resource::Compose { project } => format!("compose {project}"),
        }
    }
}

pub struct Store {
    path: PathBuf,
    _lock: File,
    pub state: State,
}

pub fn home() -> PathBuf {
    if let Some(p) = std::env::var_os("SPURLINE_HOME") {
        return PathBuf::from(p);
    }
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("spurline")
}

impl Store {
    /// Opens the shared state file and holds an exclusive lock until dropped,
    /// so two worktrees starting at once can't pick the same slot.
    pub fn open() -> Result<Store> {
        let dir = home();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("state.lock"))?;
        lock.lock().context("could not lock spurline state")?;
        let path = dir.join("state.json");
        let state = match std::fs::read_to_string(&path) {
            Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
                .with_context(|| format!("{} is corrupt", path.display()))?,
            _ => State::default(),
        };
        Ok(Store {
            path,
            _lock: lock,
            state,
        })
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&self.state)?;
        write_private(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn find(&self, path: &Path) -> Option<&Tree> {
        self.state.trees.iter().find(|t| t.path == path)
    }

    pub fn find_mut(&mut self, path: &Path) -> Option<&mut Tree> {
        self.state.trees.iter_mut().find(|t| t.path == path)
    }

    pub fn upsert(&mut self, tree: Tree) {
        match self.find_mut(&tree.path) {
            Some(t) => *t = tree,
            None => self.state.trees.push(tree),
        }
    }

    pub fn remove(&mut self, path: &Path) -> Option<Tree> {
        let i = self.state.trees.iter().position(|t| t.path == path)?;
        Some(self.state.trees.remove(i))
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = File::options();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
