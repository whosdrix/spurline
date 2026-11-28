//! Turns the config plus a slot into concrete ports, database names and env values.

use crate::config::{Config, DbConfig, MyClone, PgClone, RedisMode};
use crate::git::Here;
use crate::template::{Vars, render};
use crate::{db, envfile, slots, util};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum Action {
    Postgres {
        name: String,
        source_url: String,
        target: String,
        clone: PgClone,
    },
    Mysql {
        name: String,
        source_url: String,
        target: String,
        clone: MyClone,
    },
    Sqlite {
        name: String,
        source: PathBuf,
        target: PathBuf,
    },
    Redis {
        name: String,
        url: String,
        prefix: Option<String>,
        db: Option<u8>,
    },
}

#[derive(Debug)]
pub struct Plan {
    pub env: Vec<(String, String)>,
    pub actions: Vec<Action>,
    pub compose_project: Option<String>,
}

pub struct Input<'a> {
    pub here: &'a Here,
    pub cfg: &'a Config,
    pub slot: u16,
    pub slug: &'a str,
    pub branch: &'a str,
    pub ports: &'a BTreeMap<String, u16>,
}

/// Values from the main worktree's own env files, before spurline touched them.
pub fn main_env(cfg: &Config, main_root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut seen = Vec::new();
    for f in cfg.env.copy.iter().chain(cfg.env.files.iter()) {
        if seen.contains(f) {
            continue;
        }
        seen.push(f.clone());
        if let Ok(text) = std::fs::read_to_string(main_root.join(f)) {
            for (k, v) in envfile::parse(&envfile::strip(&text)) {
                out.insert(k, v);
            }
        }
    }
    out
}

fn base_vars(
    inp: &Input,
    ports: &BTreeMap<String, u16>,
    slot: u16,
    env: &BTreeMap<String, String>,
) -> Vars {
    let mut v = Vars::new();
    v.insert("slot".into(), slot.to_string());
    v.insert("slug".into(), inp.slug.to_string());
    v.insert("branch".into(), inp.branch.to_string());
    v.insert("repo".into(), util::slugify(&inp.here.repo.name));
    v.insert("path".into(), inp.here.root.display().to_string());
    for (k, p) in ports {
        v.insert(k.clone(), p.to_string());
    }
    for (k, val) in env {
        v.insert(format!("env.{k}"), val.clone());
    }
    v
}

pub fn build(inp: &Input) -> Result<Plan> {
    let cfg = inp.cfg;
    let main = main_env(cfg, &inp.here.repo.main_root);
    let mut vars = base_vars(inp, inp.ports, inp.slot, &main);
    let main_ports = slots::ports_for(&cfg.ports.base, cfg.ports.step, 0).unwrap_or_default();
    let main_vars = base_vars(inp, &main_ports, 0, &main);
    let mut actions = Vec::new();

    for (name, dbc) in &cfg.db {
        let ctx = || format!("db.{name}");
        match dbc {
            DbConfig::Postgres {
                url,
                name: tpl,
                clone,
            } => {
                let (u, target) = sql_target(name, url, tpl.as_deref(), inp, &vars, &main_vars)
                    .with_context(ctx)?;
                if let Some(target) = target {
                    actions.push(Action::Postgres {
                        name: name.clone(),
                        source_url: u.clone(),
                        target: target.clone(),
                        clone: *clone,
                    });
                    set_db_vars(&mut vars, name, &db::with_db(&u, &target), &target);
                } else {
                    set_db_vars(&mut vars, name, &u, &db::url_db(&u).unwrap_or_default());
                }
            }
            DbConfig::Mysql {
                url,
                name: tpl,
                clone,
            } => {
                let (u, target) = sql_target(name, url, tpl.as_deref(), inp, &vars, &main_vars)
                    .with_context(ctx)?;
                if let Some(target) = target {
                    actions.push(Action::Mysql {
                        name: name.clone(),
                        source_url: u.clone(),
                        target: target.clone(),
                        clone: *clone,
                    });
                    set_db_vars(&mut vars, name, &db::with_db(&u, &target), &target);
                } else {
                    set_db_vars(&mut vars, name, &u, &db::url_db(&u).unwrap_or_default());
                }
            }
            DbConfig::Sqlite { path, copy } => {
                let rel = PathBuf::from(render(path, &vars).with_context(ctx)?);
                let (source, target) = if rel.is_absolute() {
                    let target = if inp.slot == 0 {
                        rel.clone()
                    } else {
                        sibling(&rel, inp.slug)
                    };
                    (rel, target)
                } else {
                    (inp.here.repo.main_root.join(&rel), inp.here.root.join(&rel))
                };
                if *copy && source != target {
                    actions.push(Action::Sqlite {
                        name: name.clone(),
                        source,
                        target: target.clone(),
                    });
                }
                vars.insert(format!("db.{name}.path"), target.display().to_string());
                vars.insert(
                    format!("db.{name}.url"),
                    format!("sqlite://{}", target.display()),
                );
            }
            DbConfig::Redis { url, mode, prefix } => {
                let u = render(url, &vars).with_context(ctx)?;
                let p = render(prefix.as_deref().unwrap_or("{slug}:"), &vars).with_context(ctx)?;
                vars.insert(format!("db.{name}.prefix"), p.clone());
                match mode {
                    RedisMode::Db => {
                        if inp.slot == 0 {
                            vars.insert(format!("db.{name}.url"), u);
                        } else {
                            let index = u8::try_from(inp.slot).ok().filter(|n| *n <= 15).ok_or_else(|| {
                                anyhow!("db.{name}: slot {} is past redis database 15; use mode = \"prefix\"", inp.slot)
                            })?;
                            let target = db::with_db(&u, &index.to_string());
                            actions.push(Action::Redis {
                                name: name.clone(),
                                url: target.clone(),
                                prefix: None,
                                db: Some(index),
                            });
                            vars.insert(format!("db.{name}.url"), target);
                        }
                    }
                    RedisMode::Prefix => {
                        if inp.slot != 0 {
                            actions.push(Action::Redis {
                                name: name.clone(),
                                url: u.clone(),
                                prefix: Some(p),
                                db: None,
                            });
                        }
                        vars.insert(format!("db.{name}.url"), u);
                    }
                }
            }
        }
    }

    let compose_project = match &cfg.compose {
        Some(c) => {
            let p = compose_name(&render(&c.project, &vars).context("compose.project")?);
            vars.insert("compose.project".into(), p.clone());
            Some(p)
        }
        None => None,
    };

    let mut env: BTreeMap<String, String> = inp
        .ports
        .iter()
        .map(|(k, v)| (k.clone(), v.to_string()))
        .collect();
    if let Some(p) = &compose_project {
        env.insert("COMPOSE_PROJECT_NAME".into(), p.clone());
    }
    for (k, tpl) in &cfg.env.vars {
        env.insert(
            k.clone(),
            render(tpl, &vars).with_context(|| format!("env.vars.{k}"))?,
        );
    }
    Ok(Plan {
        env: env.into_iter().collect(),
        actions,
        compose_project,
    })
}

/// Works out which database a SQL entry should use. `None` means "use the URL
/// as is": the main worktree, or a worktree whose URL points at its own server.
fn sql_target(
    name: &str,
    url: &str,
    tpl: Option<&str>,
    inp: &Input,
    vars: &Vars,
    main_vars: &Vars,
) -> Result<(String, Option<String>)> {
    let u = render(url, vars)?;
    let source =
        db::url_db(&u).ok_or_else(|| anyhow!("the url needs a database name, like .../app_dev"))?;
    if inp.slot == 0 {
        return Ok((u, None));
    }
    let main_url = render(url, main_vars)?;
    if db::server(&main_url) != db::server(&u) {
        return Ok((u, None));
    }
    let mut v = vars.clone();
    v.insert("source".into(), source.clone());
    let target = util::db_identifier(&render(tpl.unwrap_or("{source}_{slug}"), &v)?);
    if target == source {
        bail!(
            "db.{name}: the name template gives the same database as the main worktree ({source})"
        );
    }
    Ok((u, Some(target)))
}

fn set_db_vars(vars: &mut Vars, name: &str, url: &str, db: &str) {
    vars.insert(format!("db.{name}.url"), url.to_string());
    vars.insert(format!("db.{name}.name"), db.to_string());
}

fn sibling(path: &Path, slug: &str) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let file = match path.extension() {
        Some(ext) => format!("{stem}.{slug}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{slug}"),
    };
    path.with_file_name(file)
}

fn compose_name(raw: &str) -> String {
    let s: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches('-').to_string()
}
