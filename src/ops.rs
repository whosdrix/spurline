use crate::db;
use crate::plan::Action;
use crate::state::Resource;
use anyhow::{Context, Result};
use std::path::Path;
use std::process::{Command, Stdio};

pub struct Done {
    pub resource: Resource,
    pub note: String,
}

pub fn setup(action: &Action) -> Result<Done> {
    Ok(match action {
        Action::Postgres {
            name,
            source_url,
            target,
            clone,
        } => {
            let note = db::postgres::create(source_url, target, *clone)
                .with_context(|| format!("db.{name}"))?;
            Done {
                resource: Resource::Postgres {
                    name: name.clone(),
                    url: db::with_db(source_url, target),
                },
                note,
            }
        }
        Action::Mysql {
            name,
            source_url,
            target,
            clone,
        } => {
            let note = db::mysql::create(source_url, target, *clone)
                .with_context(|| format!("db.{name}"))?;
            Done {
                resource: Resource::Mysql {
                    name: name.clone(),
                    url: db::with_db(source_url, target),
                },
                note,
            }
        }
        Action::Sqlite {
            name,
            source,
            target,
        } => {
            let note = if target.exists() {
                "already there".to_string()
            } else if source.exists() {
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                for suffix in ["", "-wal", "-shm"] {
                    let src = with_suffix(source, suffix);
                    if src.exists() {
                        std::fs::copy(&src, with_suffix(target, suffix)).with_context(|| {
                            format!("db.{name}: could not copy {}", src.display())
                        })?;
                    }
                }
                "copied from the main worktree".to_string()
            } else {
                "nothing to copy yet".to_string()
            };
            Done {
                resource: Resource::Sqlite {
                    name: name.clone(),
                    path: target.clone(),
                },
                note,
            }
        }
        Action::Redis {
            name,
            url,
            prefix,
            db,
        } => {
            db::redis::ping(url).with_context(|| format!("db.{name}"))?;
            let note = match (db, prefix) {
                (Some(n), _) => format!("database {n}"),
                (None, Some(p)) => format!("keys prefixed {p}"),
                _ => String::new(),
            };
            Done {
                resource: Resource::Redis {
                    name: name.clone(),
                    url: url.clone(),
                    prefix: prefix.clone(),
                    db: *db,
                },
                note,
            }
        }
    })
}

pub fn teardown(r: &Resource) -> Result<String> {
    Ok(match r {
        Resource::Postgres { url, .. } => {
            db::postgres::drop(url)?;
            "dropped".into()
        }
        Resource::Mysql { url, .. } => {
            db::mysql::drop(url)?;
            "dropped".into()
        }
        Resource::Sqlite { path, .. } => {
            let mut any = false;
            for suffix in ["", "-wal", "-shm"] {
                let p = with_suffix(path, suffix);
                if p.exists() {
                    std::fs::remove_file(&p)?;
                    any = true;
                }
            }
            if any {
                "deleted".into()
            } else {
                "already gone".into()
            }
        }
        Resource::Redis {
            url, prefix, db, ..
        } => {
            if db.is_some() {
                db::redis::flush_db(url)?;
                "flushed".into()
            } else if let Some(p) = prefix {
                let n = db::redis::delete_prefix(url, p)?;
                format!("deleted {n} keys")
            } else {
                String::new()
            }
        }
        Resource::Compose { project } => compose_down(project)?,
    })
}

fn compose_down(project: &str) -> Result<String> {
    if !crate::util::which("docker") {
        return Ok("docker not found, skipped".into());
    }
    let out = Command::new("docker")
        .args([
            "compose",
            "-p",
            project,
            "down",
            "--volumes",
            "--remove-orphans",
        ])
        .stdin(Stdio::null())
        .output()
        .context("could not run docker compose")?;
    if out.status.success() {
        Ok("containers and volumes removed".into())
    } else {
        anyhow::bail!(
            "docker compose down failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }
}

fn with_suffix(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    s.into()
}
