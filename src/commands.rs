use crate::config;
use crate::git::{self, Here};
use crate::plan::{self, Input};
use crate::state::{Resource, Store, Tree};
use crate::util::{self, Style, pad, tilde};
use crate::{envfile, ops, slots};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct UpOpts {
    pub fresh: bool,
    pub quiet: bool,
}

fn unique_slug(store: &Store, here: &Here, slot: u16, want: &str) -> String {
    let clash = store
        .state
        .trees
        .iter()
        .any(|t| t.repo == here.repo.common_dir && t.path != here.root && t.slug == want);
    if clash {
        format!("{want}-{slot}")
    } else {
        want.to_string()
    }
}

pub fn up(dir: &Path, opts: &UpOpts) -> Result<Tree> {
    let here = git::here(dir)?;
    let (cfg, _) = config::load(&here.root, &here.repo.main_root)?;
    let mut store = Store::open()?;
    let existing = store.find(&here.root).cloned();

    let (slot, ports) = match (&existing, here.is_main()) {
        (_, true) => (
            0,
            slots::ports_for(&cfg.ports.base, cfg.ports.step, 0).unwrap_or_default(),
        ),
        (Some(t), false) => {
            let ports = slots::ports_for(&cfg.ports.base, cfg.ports.step, t.slot)
                .context("a port went past 65535; lower ports.step or the base ports")?;
            (t.slot, ports)
        }
        (None, false) => slots::pick(
            &store.state.trees,
            &here.repo.common_dir,
            &here.root,
            &cfg.ports.base,
            cfg.ports.step,
            &slots::port_free,
        )?,
    };
    let branch = here.branch.clone().unwrap_or_else(|| {
        here.root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    });
    let slug = match &existing {
        Some(t) => t.slug.clone(),
        None => unique_slug(&store, &here, slot, &util::slugify(&branch)),
    };
    let plan = plan::build(&Input {
        here: &here,
        cfg: &cfg,
        slot,
        slug: &slug,
        branch: &branch,
        ports: &ports,
    })?;

    for f in &cfg.env.files {
        if git::is_tracked(&here.root, f) {
            bail!(
                "{f} is tracked by git, so spurline won't write into it. Point env.files at an ignored file such as .env.local"
            );
        }
    }

    let mut tree = Tree {
        repo: here.repo.common_dir.clone(),
        repo_name: here.repo.name.clone(),
        path: here.root.clone(),
        branch: here.branch.clone(),
        slug: slug.clone(),
        slot,
        ports: ports.clone(),
        resources: existing
            .as_ref()
            .map(|t| t.resources.clone())
            .unwrap_or_default(),
        env: plan.env.iter().cloned().collect(),
        created: existing
            .as_ref()
            .map(|t| t.created)
            .unwrap_or_else(util::now),
    };
    store.upsert(tree.clone());
    store.save()?;

    let s = Style::stderr();
    let mut lines: Vec<(String, String)> = Vec::new();

    if !here.is_main() {
        for f in &cfg.env.copy {
            let src = here.repo.main_root.join(f);
            let dst = here.root.join(f);
            if dst.exists() || !src.is_file() {
                continue;
            }
            if let Some(p) = dst.parent() {
                std::fs::create_dir_all(p)?;
            }
            match std::fs::read_to_string(&src) {
                Ok(text) => std::fs::write(&dst, envfile::strip(&text))?,
                Err(_) => {
                    std::fs::copy(&src, &dst)?;
                }
            }
            lines.push(("copied".into(), format!("{f} from the main worktree")));
        }
    }

    for action in &plan.actions {
        let label = action_name(action);
        let recorded = tree
            .resources
            .iter()
            .position(|r| resource_name(r) == Some(label));
        if opts.fresh
            && let Some(i) = recorded
        {
            ops::teardown(&tree.resources[i])?;
            tree.resources.remove(i);
        }
        let done = ops::setup(action)?;
        let kind = action_kind(action);
        lines.push((
            kind.into(),
            format!("{}  {}", done.resource.label(), s.dim(&done.note)),
        ));
        tree.resources.retain(|r| resource_name(r) != Some(label));
        tree.resources.push(done.resource);
        store.upsert(tree.clone());
        store.save()?;
    }
    if let Some(p) = &plan.compose_project {
        let r = Resource::Compose { project: p.clone() };
        if slot != 0 && !tree.resources.contains(&r) {
            tree.resources
                .retain(|r| !matches!(r, Resource::Compose { .. }));
            tree.resources.push(r);
            store.upsert(tree.clone());
            store.save()?;
        }
        lines.push(("compose".into(), format!("project {p}")));
    }

    let mut unignored = Vec::new();
    for f in &cfg.env.files {
        let path = here.root.join(f);
        envfile::write(&path, &plan.env)?;
        if !git::is_ignored(&here.root, f) {
            unignored.push(f.clone());
        }
    }
    let stale = store
        .state
        .trees
        .iter()
        .filter(|t| t.repo == here.repo.common_dir && !t.path.exists())
        .count();
    drop(store);

    if !opts.quiet {
        let head = format!(
            "{} {}  slot {}{}",
            s.bold("spurline"),
            s.cyan(&slug),
            slot,
            if here.is_main() {
                s.dim("  (main worktree, base ports)")
            } else {
                String::new()
            }
        );
        eprintln!("{head}");
        eprintln!();
        if !ports.is_empty() {
            let p: Vec<String> = ports
                .iter()
                .map(|(k, v)| format!("{k} {}", s.bold(&v.to_string())))
                .collect();
            lines.insert(0, ("ports".into(), p.join("   ")));
        }
        lines.push((
            "env".into(),
            format!("{} vars in {}", plan.env.len(), cfg.env.files.join(", ")),
        ));
        for (k, v) in &lines {
            eprintln!("  {}  {v}", s.dim(&pad(k, 8)));
        }
        if !unignored.is_empty() {
            eprintln!();
            eprintln!(
                "  {} {} isn't in .gitignore, so an agent could commit it",
                s.yellow("!"),
                unignored.join(", ")
            );
        }
        if stale > 0 {
            eprintln!();
            eprintln!(
                "  {} {stale} worktree{} of this repo no longer exist; `spurline gc` frees their slots",
                s.dim("·"),
                if stale == 1 { "" } else { "s" }
            );
        }
    }
    Ok(tree)
}

fn action_name(a: &plan::Action) -> &str {
    match a {
        plan::Action::Postgres { name, .. }
        | plan::Action::Mysql { name, .. }
        | plan::Action::Sqlite { name, .. }
        | plan::Action::Redis { name, .. } => name,
    }
}

fn action_kind(a: &plan::Action) -> &'static str {
    match a {
        plan::Action::Postgres { .. } => "postgres",
        plan::Action::Mysql { .. } => "mysql",
        plan::Action::Sqlite { .. } => "sqlite",
        plan::Action::Redis { .. } => "redis",
    }
}

fn resource_name(r: &Resource) -> Option<&str> {
    match r {
        Resource::Postgres { name, .. }
        | Resource::Mysql { name, .. }
        | Resource::Sqlite { name, .. }
        | Resource::Redis { name, .. } => Some(name),
        Resource::Compose { .. } => None,
    }
}

fn kind_of(r: &Resource) -> &'static str {
    match r {
        Resource::Postgres { .. } => "postgres",
        Resource::Mysql { .. } => "mysql",
        Resource::Sqlite { .. } => "sqlite",
        Resource::Redis { .. } => "redis",
        Resource::Compose { .. } => "compose",
    }
}

/// Removes everything spurline made for a tree. Keeps going past failures so
/// one dead server doesn't strand the rest; returns the failures.
fn release(tree: &Tree, keep_data: bool, quiet: bool) -> Vec<String> {
    let s = Style::stderr();
    let mut failed = Vec::new();
    if keep_data {
        return failed;
    }
    for r in &tree.resources {
        match ops::teardown(r) {
            Ok(note) => {
                if !quiet {
                    eprintln!(
                        "  {}  {}  {}",
                        s.dim(&pad(kind_of(r), 8)),
                        r.label(),
                        s.dim(&note)
                    );
                }
            }
            Err(e) => {
                if !quiet {
                    eprintln!(
                        "  {}  {}  {}",
                        s.dim(&pad(kind_of(r), 8)),
                        r.label(),
                        s.red(&format!("{e:#}"))
                    );
                }
                failed.push(format!("{}: {e:#}", r.label()));
            }
        }
    }
    failed
}

pub fn down(dir: &Path, keep_data: bool, quiet: bool) -> Result<()> {
    let here = git::here(dir)?;
    let mut store = Store::open()?;
    let s = Style::stderr();
    let tree = store.find(&here.root).cloned();
    if !quiet {
        match &tree {
            Some(t) => eprintln!(
                "{} {}  slot {}",
                s.bold("spurline down"),
                s.cyan(&t.slug),
                t.slot
            ),
            None => eprintln!("{} this worktree isn't set up", s.bold("spurline down")),
        }
    }
    let mut failed = Vec::new();
    if let Some(t) = &tree {
        failed = release(t, keep_data, quiet);
        if failed.is_empty() {
            store.remove(&here.root);
            store.save()?;
        }
    }
    drop(store);
    let files = match config::load(&here.root, &here.repo.main_root) {
        Ok((cfg, _)) => cfg.env.files,
        Err(_) => vec![".env".into(), ".env.local".into()],
    };
    for f in files {
        if envfile::remove(&here.root.join(&f))? && !quiet {
            eprintln!("  {}  removed the block from {f}", s.dim(&pad("env", 8)));
        }
    }
    if !failed.is_empty() {
        bail!(
            "some things could not be removed, so the slot is kept. Fix it and run `spurline down` again"
        );
    }
    Ok(())
}

pub fn gc(dir: &Path, all: bool, dry_run: bool) -> Result<()> {
    let s = Style::stderr();
    let repo = if all { None } else { Some(git::repo(dir)?) };
    let mut store = Store::open()?;
    let stale: Vec<Tree> = store
        .state
        .trees
        .iter()
        .filter(|t| match &repo {
            Some(r) => {
                t.repo == r.common_dir
                    && (!t.path.exists() || !r.worktrees.iter().any(|w| w.path == t.path))
            }
            None => !t.path.exists() || !t.repo.exists(),
        })
        .cloned()
        .collect();
    if stale.is_empty() {
        eprintln!("{} nothing to clean up", s.bold("spurline gc"));
        return Ok(());
    }
    for t in &stale {
        eprintln!(
            "{} {}  slot {}  {}",
            if dry_run {
                s.dim("would free")
            } else {
                s.bold("freeing")
            },
            s.cyan(&t.slug),
            t.slot,
            s.dim(&tilde(&t.path))
        );
        if dry_run {
            for r in &t.resources {
                eprintln!("  {}  {}", s.dim(&pad(kind_of(r), 8)), r.label());
            }
            continue;
        }
        if release(t, false, false).is_empty() {
            store.remove(&t.path);
            store.save()?;
        }
    }
    Ok(())
}

pub fn current(dir: &Path) -> Result<Tree> {
    let here = git::here(dir)?;
    let store = Store::open()?;
    store
        .find(&here.root)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("this worktree isn't set up yet; run `spurline up`"))
}

pub fn ensure(dir: &Path) -> Result<Tree> {
    match current(dir) {
        Ok(t) => Ok(t),
        Err(_) => up(
            dir,
            &UpOpts {
                quiet: true,
                ..Default::default()
            },
        ),
    }
}

pub enum EnvFormat {
    Dotenv,
    Shell,
    Json,
}

pub fn env(dir: &Path, format: EnvFormat) -> Result<()> {
    let tree = current(dir)?;
    match format {
        EnvFormat::Json => println!("{}", serde_json::to_string_pretty(&tree.env)?),
        EnvFormat::Dotenv => {
            for (k, v) in &tree.env {
                println!("{k}={v}");
            }
        }
        EnvFormat::Shell => {
            for (k, v) in &tree.env {
                println!("export {k}='{}'", v.replace('\'', "'\\''"));
            }
        }
    }
    Ok(())
}

pub fn port(dir: &Path, name: Option<&str>) -> Result<()> {
    let tree = current(dir)?;
    let name = match name {
        Some(n) => n.to_string(),
        None if tree.ports.len() == 1 => tree.ports.keys().next().cloned().unwrap_or_default(),
        None if tree.ports.contains_key("PORT") => "PORT".into(),
        None => bail!(
            "which port? this worktree has {}",
            tree.ports.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
    };
    match tree.ports.get(&name) {
        Some(p) => {
            println!("{p}");
            Ok(())
        }
        None => bail!(
            "no port called {name}; known: {}",
            tree.ports.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}

pub fn run(dir: &Path, cmd: &[String]) -> Result<i32> {
    let tree = ensure(dir)?;
    let (prog, args) = cmd.split_first().context("nothing to run")?;
    let mut c = std::process::Command::new(prog);
    c.args(args).envs(&tree.env);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = c.exec();
        Err(err).with_context(|| format!("could not run {prog}"))
    }
    #[cfg(not(unix))]
    {
        let status = c
            .status()
            .with_context(|| format!("could not run {prog}"))?;
        Ok(status.code().unwrap_or(1))
    }
}

pub fn ls(dir: &Path, all: bool, json: bool) -> Result<()> {
    let repo = if all { None } else { Some(git::repo(dir)?) };
    let here_root = git::here(dir).ok().map(|h| h.root);
    let store = Store::open()?;
    let mut trees: Vec<Tree> = store
        .state
        .trees
        .iter()
        .filter(|t| repo.as_ref().is_none_or(|r| t.repo == r.common_dir))
        .cloned()
        .collect();
    drop(store);
    trees.sort_by(|a, b| a.repo_name.cmp(&b.repo_name).then(a.slot.cmp(&b.slot)));

    if json {
        println!("{}", serde_json::to_string_pretty(&trees)?);
        return Ok(());
    }

    let s = Style::stdout();
    let mut pending: Vec<PathBuf> = Vec::new();
    if let Some(r) = &repo {
        pending = r
            .worktrees
            .iter()
            .filter(|w| !trees.iter().any(|t| t.path == w.path))
            .map(|w| w.path.clone())
            .collect();
    }
    if let Some(r) = &repo
        && pending.contains(&r.main_root)
        && let Ok((cfg, _)) = config::load(&r.main_root, &r.main_root)
    {
        pending.retain(|p| p != &r.main_root);
        trees.push(Tree {
            repo: r.common_dir.clone(),
            repo_name: r.name.clone(),
            path: r.main_root.clone(),
            branch: r.worktrees.first().and_then(|w| w.branch.clone()),
            slug: String::new(),
            slot: 0,
            ports: crate::slots::ports_for(&cfg.ports.base, cfg.ports.step, 0).unwrap_or_default(),
            resources: Vec::new(),
            env: Default::default(),
            created: 0,
        });
        trees.sort_by_key(|t| t.slot);
    }
    if trees.is_empty() && pending.is_empty() {
        eprintln!("no worktrees set up yet; run `spurline up` in one");
        return Ok(());
    }

    let mut port_names: Vec<String> = Vec::new();
    for t in &trees {
        for k in t.ports.keys() {
            if !port_names.contains(k) {
                port_names.push(k.clone());
            }
        }
    }
    let many_ports = all || port_names.len() > 4;

    let mut header: Vec<String> = vec!["".into(), "SLOT".into()];
    if all {
        header.push("REPO".into());
    }
    header.push("BRANCH".into());
    if many_ports {
        header.push("PORTS".into());
    } else {
        header.extend(port_names.iter().cloned());
    }
    header.push("DATA".into());
    header.push("PATH".into());

    let mut rows: Vec<Vec<String>> = Vec::new();
    for t in &trees {
        let gone = !t.path.exists();
        let mark = if Some(&t.path) == here_root.as_ref() {
            s.green("●")
        } else {
            " ".into()
        };
        let mut row = vec![mark, t.slot.to_string()];
        if all {
            row.push(t.repo_name.clone());
        }
        row.push(t.branch.clone().unwrap_or_else(|| s.dim("(detached)")));
        if many_ports {
            row.push(
                t.ports
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        } else {
            for k in &port_names {
                row.push(
                    t.ports
                        .get(k)
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| s.dim("-")),
                );
            }
        }
        let mut res: Vec<&Resource> = t
            .resources
            .iter()
            .filter(|r| !matches!(r, Resource::Compose { .. }))
            .collect();
        res.sort_by_key(|r| matches!(r, Resource::Redis { .. }));
        let data: Vec<String> = res.iter().map(|r| r.label()).collect();
        row.push(if data.is_empty() {
            s.dim("-")
        } else {
            data.join(", ")
        });
        row.push(if gone {
            format!("{} {}", s.dim(&tilde(&t.path)), s.red("gone"))
        } else {
            tilde(&t.path)
        });
        rows.push(row);
    }
    for p in &pending {
        let mark = if Some(p) == here_root.as_ref() {
            s.green("●")
        } else {
            " ".into()
        };
        let mut row = vec![mark, s.dim("-")];
        let branch = repo
            .as_ref()
            .and_then(|r| r.worktrees.iter().find(|w| &w.path == p))
            .and_then(|w| w.branch.clone())
            .unwrap_or_default();
        row.push(s.dim(&branch));
        let cols = if many_ports { 1 } else { port_names.len() };
        row.extend(std::iter::repeat_n(s.dim("-"), cols));
        row.push(s.dim("not set up"));
        row.push(s.dim(&tilde(p)));
        rows.push(row);
    }

    let mut widths: Vec<usize> = header.iter().map(|h| util::visible_len(h)).collect();
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(util::visible_len(c));
        }
    }
    let print = |cells: &[String], dim: bool| {
        let line: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i + 1 == cells.len() {
                    c.clone()
                } else {
                    pad(c, widths[i])
                }
            })
            .collect();
        let line = line.join("  ");
        println!(
            "{}",
            if dim {
                s.dim(line.trim_end())
            } else {
                line.trim_end().to_string()
            }
        );
    };
    print(&header, true);
    for r in &rows {
        print(r, false);
    }
    if trees.iter().any(|t| !t.path.exists()) {
        eprintln!();
        eprintln!(
            "{}",
            s.dim("run `spurline gc` to free the slots of worktrees that are gone")
        );
    }
    Ok(())
}
