use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Repo {
    /// The shared `.git` directory. It identifies the repository across all of its worktrees.
    pub common_dir: PathBuf,
    pub main_root: PathBuf,
    pub name: String,
    pub worktrees: Vec<WorktreeInfo>,
}

#[derive(Debug, Clone)]
pub struct Here {
    pub repo: Repo,
    pub root: PathBuf,
    pub branch: Option<String>,
}

impl Here {
    pub fn is_main(&self) -> bool {
        self.root == self.repo.main_root
    }
}

pub fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .context("could not run git; is it installed?")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("git {} failed: {}", args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub fn here(dir: &Path) -> Result<Here> {
    let root = run(dir, &["rev-parse", "--show-toplevel"])
        .map_err(|_| anyhow::anyhow!("not inside a git repository"))?;
    let root = canon(Path::new(&root));
    let repo = repo(&root)?;
    let branch = repo
        .worktrees
        .iter()
        .find(|w| w.path == root)
        .and_then(|w| w.branch.clone());
    Ok(Here { repo, root, branch })
}

pub fn repo(dir: &Path) -> Result<Repo> {
    let common = run(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common_dir = canon(Path::new(&common));
    let list = run(dir, &["worktree", "list", "--porcelain"])?;
    let worktrees = parse_worktrees(&list);
    let main_root = worktrees
        .first()
        .map(|w| w.path.clone())
        .unwrap_or_else(|| common_dir.parent().unwrap_or(&common_dir).to_path_buf());
    let name = main_root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".into());
    Ok(Repo {
        common_dir,
        main_root,
        name,
        worktrees,
    })
}

fn parse_worktrees(porcelain: &str) -> Vec<WorktreeInfo> {
    let mut out = Vec::new();
    let mut current: Option<WorktreeInfo> = None;
    for line in porcelain.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(w) = current.take() {
                out.push(w);
            }
            current = Some(WorktreeInfo {
                path: canon(Path::new(path)),
                branch: None,
            });
        } else if let Some(b) = line.strip_prefix("branch ")
            && let Some(w) = current.as_mut()
        {
            w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        }
    }
    if let Some(w) = current {
        out.push(w);
    }
    out
}

pub fn is_tracked(root: &Path, rel: &str) -> bool {
    Command::new("git")
        .args(["ls-files", "--error-unmatch", "--", rel])
        .current_dir(root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_ignored(root: &Path, rel: &str) -> bool {
    Command::new("git")
        .args(["check-ignore", "-q", "--", rel])
        .current_dir(root)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain() {
        let text = "worktree /tmp/a\nHEAD 123\nbranch refs/heads/main\n\nworktree /tmp/b\nHEAD 456\ndetached\n";
        let w = parse_worktrees(text);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert_eq!(w[1].branch, None);
    }
}
