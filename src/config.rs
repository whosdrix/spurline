use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "spurline.toml";

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub ports: Ports,
    #[serde(default)]
    pub env: EnvConfig,
    #[serde(default)]
    pub db: BTreeMap<String, DbConfig>,
    pub compose: Option<ComposeConfig>,
}

#[derive(Debug, Deserialize)]
pub struct Ports {
    #[serde(default = "default_step")]
    pub step: u16,
    #[serde(flatten)]
    pub base: BTreeMap<String, u16>,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            step: default_step(),
            base: BTreeMap::new(),
        }
    }
}

fn default_step() -> u16 {
    100
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvConfig {
    #[serde(default = "default_env_files")]
    pub files: Vec<String>,
    #[serde(default)]
    pub copy: Vec<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

impl Default for EnvConfig {
    fn default() -> Self {
        Self {
            files: default_env_files(),
            copy: Vec::new(),
            vars: BTreeMap::new(),
        }
    }
}

fn default_env_files() -> Vec<String> {
    vec![".env".into()]
}

#[derive(Debug, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DbConfig {
    Postgres {
        url: String,
        name: Option<String>,
        #[serde(default)]
        clone: PgClone,
    },
    Mysql {
        url: String,
        name: Option<String>,
        #[serde(default)]
        clone: MyClone,
    },
    Sqlite {
        path: String,
        #[serde(default = "yes")]
        copy: bool,
    },
    Redis {
        url: String,
        #[serde(default)]
        mode: RedisMode,
        prefix: Option<String>,
    },
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PgClone {
    /// Template copy, falling back to pg_dump when the source is busy.
    #[default]
    Auto,
    Template,
    Dump,
    Empty,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MyClone {
    #[default]
    Copy,
    Empty,
}

#[derive(Debug, Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RedisMode {
    /// One logical database (`/N`) per worktree.
    #[default]
    Db,
    /// Shared database, keys namespaced by a prefix the app reads from the env.
    Prefix,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComposeConfig {
    #[serde(default = "default_project")]
    pub project: String,
}

fn default_project() -> String {
    "{repo}-{slug}".into()
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        let cfg: Config = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if self.ports.step == 0 {
            bail!("ports.step must be at least 1");
        }
        for name in self.ports.base.keys().chain(self.env.vars.keys()) {
            if !valid_env_name(name) {
                bail!("`{name}` is not a valid environment variable name");
            }
        }
        for name in self.db.keys() {
            if !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                bail!("db.{name}: names may only use letters, digits, `_` and `-`");
            }
        }
        Ok(())
    }
}

pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Looks in the worktree first, then in the main worktree, so an uncommitted
/// config in the main checkout still applies to new trees.
pub fn find(root: &Path, main_root: &Path) -> Option<PathBuf> {
    [root, main_root]
        .iter()
        .map(|d| d.join(FILE))
        .find(|p| p.is_file())
}

pub fn load(root: &Path, main_root: &Path) -> Result<(Config, PathBuf)> {
    let Some(path) = find(root, main_root) else {
        bail!("no {FILE} here or in the main worktree; run `spurline init` first");
    };
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read {}", path.display()))?;
    let cfg = Config::parse(&text).with_context(|| format!("invalid {}", path.display()))?;
    Ok((cfg, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_config() {
        let cfg = Config::parse(
            r#"
[ports]
step = 10
PORT = 3000
API_PORT = 4000

[env]
files = [".env.local"]
copy = [".env"]

[env.vars]
APP_URL = "http://localhost:{PORT}"

[db.main]
kind = "postgres"
url = "postgres://localhost/app_dev"

[db.cache]
kind = "redis"
url = "redis://localhost:6379"
mode = "prefix"

[compose]
"#,
        )
        .unwrap();
        assert_eq!(cfg.ports.step, 10);
        assert_eq!(cfg.ports.base["API_PORT"], 4000);
        assert_eq!(cfg.db.len(), 2);
        assert_eq!(cfg.compose.unwrap().project, "{repo}-{slug}");
    }

    #[test]
    fn rejects_bad_names() {
        assert!(Config::parse("[ports]\n\"my-port\" = 3000\n").is_err());
        assert!(Config::parse("[nope]\n").is_err());
    }
}
