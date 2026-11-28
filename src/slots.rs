use crate::state::Tree;
use anyhow::{Result, bail};
use std::collections::{BTreeMap, HashSet};
use std::net::TcpListener;
use std::path::Path;

pub const MAX_SLOT: u16 = 99;

pub fn ports_for(
    base: &BTreeMap<String, u16>,
    step: u16,
    slot: u16,
) -> Option<BTreeMap<String, u16>> {
    base.iter()
        .map(|(name, port)| {
            let p = *port as u32 + step as u32 * slot as u32;
            u16::try_from(p).ok().map(|p| (name.clone(), p))
        })
        .collect()
}

pub fn port_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Picks the lowest slot that no other worktree of this repo holds and whose
/// ports clash with nothing spurline handed out (in any repo) or anything
/// already listening.
pub fn pick(
    trees: &[Tree],
    repo: &Path,
    me: &Path,
    base: &BTreeMap<String, u16>,
    step: u16,
    is_free: &dyn Fn(u16) -> bool,
) -> Result<(u16, BTreeMap<String, u16>)> {
    let taken_slots: HashSet<u16> = trees
        .iter()
        .filter(|t| t.repo == repo && t.path != me)
        .map(|t| t.slot)
        .collect();
    let taken_ports: HashSet<u16> = trees
        .iter()
        .filter(|t| t.path != me)
        .flat_map(|t| t.ports.values().copied())
        .collect();
    for slot in 1..=MAX_SLOT {
        if taken_slots.contains(&slot) {
            continue;
        }
        let Some(ports) = ports_for(base, step, slot) else {
            break;
        };
        if ports
            .values()
            .all(|p| !taken_ports.contains(p) && is_free(*p))
        {
            return Ok((slot, ports));
        }
    }
    bail!("no free slot left; run `spurline gc` to release worktrees that are gone")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tree(repo: &str, path: &str, slot: u16, ports: &[(&str, u16)]) -> Tree {
        Tree {
            repo: PathBuf::from(repo),
            repo_name: "r".into(),
            path: PathBuf::from(path),
            branch: None,
            slug: "x".into(),
            slot,
            ports: ports.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            resources: vec![],
            env: Default::default(),
            created: 0,
        }
    }

    fn base() -> BTreeMap<String, u16> {
        [("PORT".to_string(), 3000)].into_iter().collect()
    }

    #[test]
    fn first_free_slot() {
        let trees = vec![tree("/r", "/r/a", 1, &[("PORT", 3100)])];
        let (slot, ports) = pick(
            &trees,
            Path::new("/r"),
            Path::new("/r/b"),
            &base(),
            100,
            &|_| true,
        )
        .unwrap();
        assert_eq!(slot, 2);
        assert_eq!(ports["PORT"], 3200);
    }

    #[test]
    fn skips_ports_used_by_other_repos() {
        let trees = vec![tree("/other", "/other/a", 1, &[("WEB", 3100)])];
        let (slot, _) = pick(
            &trees,
            Path::new("/r"),
            Path::new("/r/b"),
            &base(),
            100,
            &|_| true,
        )
        .unwrap();
        assert_eq!(slot, 2);
    }

    #[test]
    fn skips_busy_ports() {
        let (slot, _) = pick(
            &[],
            Path::new("/r"),
            Path::new("/r/b"),
            &base(),
            100,
            &|p| p != 3100,
        )
        .unwrap();
        assert_eq!(slot, 2);
    }

    #[test]
    fn overflow_stops() {
        let base: BTreeMap<String, u16> = [("P".to_string(), 65500)].into_iter().collect();
        assert!(
            pick(&[], Path::new("/r"), Path::new("/r/b"), &base, 100, &|_| {
                true
            })
            .is_err()
        );
    }
}
