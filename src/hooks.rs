use crate::{commands, git};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

const BEGIN: &str = "# >>> spurline >>>";
const END: &str = "# <<< spurline <<<";
const BODY: &str = r#"# A null old ref means a fresh checkout, e.g. `git worktree add`.
case "$1" in
  *[!0]*) ;;
  *) if [ -z "$SPURLINE_SKIP_HOOK" ] && command -v spurline >/dev/null 2>&1; then
       spurline up --from-hook || true
     fi ;;
esac"#;

fn hooks_dir(root: &Path) -> Result<PathBuf> {
    let p = git::run(root, &["rev-parse", "--git-path", "hooks"])?;
    let p = PathBuf::from(p);
    Ok(if p.is_absolute() { p } else { root.join(p) })
}

pub fn install_git(dir: &Path, remove: bool) -> Result<()> {
    let here = git::here(dir)?;
    let hooks = hooks_dir(&here.root)?;
    let file = hooks.join("post-checkout");
    let current = std::fs::read_to_string(&file).unwrap_or_default();
    let block = format!("{BEGIN}\n{BODY}\n{END}\n");
    let has = current.contains(BEGIN);

    if remove {
        if !has {
            eprintln!("no spurline hook in {}", file.display());
            return Ok(());
        }
        let rest = strip_block(&current);
        if rest
            .trim()
            .lines()
            .all(|l| l.starts_with("#!") || l.trim().is_empty())
        {
            std::fs::remove_file(&file)?;
        } else {
            std::fs::write(&file, rest)?;
        }
        eprintln!("removed the spurline hook from {}", file.display());
        return Ok(());
    }

    if has {
        eprintln!("the hook is already in {}", file.display());
        return Ok(());
    }
    std::fs::create_dir_all(&hooks)?;
    let text = if current.trim().is_empty() {
        format!("#!/bin/sh\n{block}")
    } else {
        let first = current.lines().next().unwrap_or("");
        if !(first.contains("sh") && first.starts_with("#!")) {
            bail!(
                "{} already exists and isn't a shell script. Add this to it by hand:\n\n{block}",
                file.display()
            );
        }
        format!("{}\n{block}", current.trim_end())
    };
    std::fs::write(&file, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    eprintln!("installed {}", file.display());
    eprintln!(
        "new worktrees from `git worktree add` (and tools that use it) now run `spurline up` on their own"
    );
    Ok(())
}

fn strip_block(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line == BEGIN {
            inside = true;
        } else if line == END {
            inside = false;
        } else if !inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

const CREATE: &str = "spurline hook claude-create";
const REMOVE: &str = "spurline hook claude-remove";

pub fn install_claude(dir: &Path, local: bool, remove: bool) -> Result<()> {
    let here = git::here(dir)?;
    let file = here.root.join(".claude").join(if local {
        "settings.local.json"
    } else {
        "settings.json"
    });
    let mut settings: Value = match std::fs::read_to_string(&file) {
        Ok(t) => serde_json::from_str(&t)
            .with_context(|| format!("{} isn't valid JSON", file.display()))?,
        Err(_) => json!({}),
    };
    let obj = settings
        .as_object_mut()
        .context("settings must be a JSON object")?;
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("`hooks` must be an object")?;
    for (event, cmd) in [("WorktreeCreate", CREATE), ("WorktreeRemove", REMOVE)] {
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        let arr = list
            .as_array_mut()
            .with_context(|| format!("hooks.{event} must be an array"))?;
        arr.retain(|g| !g.to_string().contains(cmd));
        if !remove {
            arr.push(json!({ "hooks": [{ "type": "command", "command": cmd }] }));
        }
        if arr.is_empty() {
            hooks.remove(event);
        }
    }
    if hooks.is_empty() {
        obj.remove("hooks");
    }
    std::fs::create_dir_all(file.parent().expect("has parent"))?;
    std::fs::write(&file, serde_json::to_string_pretty(&settings)? + "\n")?;
    if remove {
        eprintln!("removed the spurline hooks from {}", file.display());
    } else {
        eprintln!(
            "added WorktreeCreate and WorktreeRemove hooks to {}",
            file.display()
        );
        eprintln!(
            "`claude --worktree` now gets its own slot, and gives it back when the worktree is removed"
        );
    }
    Ok(())
}

fn stdin_json() -> Value {
    let mut buf = String::new();
    let _ = std::io::stdin().read_to_string(&mut buf);
    serde_json::from_str(&buf).unwrap_or(Value::Null)
}

fn ref_exists(root: &Path, r: &str) -> bool {
    git::run(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{r}^{{commit}}"),
        ],
    )
    .is_ok()
}

/// Claude Code's WorktreeCreate hook replaces its own `git worktree add`, so
/// this does the same thing (same folder and branch names), then runs `up`.
/// stdout must be the path and nothing else.
pub fn claude_create() -> Result<()> {
    let input = stdin_json();
    let cwd = input["cwd"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    let repo = git::repo(&cwd)?;
    let name = input["name"]
        .as_str()
        .map(crate::util::slugify)
        .unwrap_or_else(|| {
            format!(
                "tree-{}",
                crate::util::short_hash(&crate::util::now().to_string())
            )
        });
    let path = repo.main_root.join(".claude").join("worktrees").join(&name);
    let branch = format!("worktree-{name}");

    if !path.exists() {
        let root = &repo.main_root;
        let mut cmd = Command::new("git");
        cmd.current_dir(root)
            .env("SPURLINE_SKIP_HOOK", "1")
            .args(["worktree", "add"]);
        if ref_exists(root, &format!("refs/heads/{branch}")) {
            cmd.arg(&path).arg(&branch);
        } else {
            let base = if ref_exists(root, "origin/HEAD") {
                "origin/HEAD"
            } else {
                "HEAD"
            };
            cmd.args(["-b", &branch]).arg(&path).arg(base);
        }
        let out = cmd.output().context("could not run git worktree add")?;
        if !out.status.success() {
            bail!(
                "git worktree add failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        copy_worktreeinclude(root, &path);
    }
    let path = git::canon(&path);
    if let Err(e) = commands::up(&path, &commands::UpOpts::default()) {
        eprintln!("spurline: {e:#}");
    }
    println!("{}", path.display());
    Ok(())
}

/// Claude Code skips `.worktreeinclude` when a WorktreeCreate hook is set, so
/// copy plain paths listed there ourselves. Glob patterns are left to `env.copy`.
fn copy_worktreeinclude(main: &Path, tree: &Path) {
    let Ok(text) = std::fs::read_to_string(main.join(".worktreeinclude")) else {
        return;
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.contains(['*', '?', '[', '!']) {
            continue;
        }
        let rel = line.trim_start_matches('/');
        let src = main.join(rel);
        let dst = tree.join(rel);
        if src.is_file() && !dst.exists() && git::is_ignored(main, rel) {
            if let Some(p) = dst.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

pub fn claude_remove() -> Result<()> {
    let input = stdin_json();
    let path = ["worktree_path", "worktreePath", "path"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .or(input["cwd"].as_str())
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?);
    if !path.exists() {
        return Ok(());
    }
    let repo = git::repo(&path)?;
    if let Err(e) = commands::down(&path, false, false) {
        eprintln!("spurline: {e:#}");
    }
    git::run(
        &repo.main_root,
        &["worktree", "remove", "--force", &path.display().to_string()],
    )?;
    Ok(())
}
