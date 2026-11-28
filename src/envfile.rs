//! Writes a managed block into dotenv files and takes it out again.
//!
//! Lines elsewhere in the file that set a key spurline manages are commented
//! out with a marker, because some loaders keep the first value they see.
//! `remove` puts them back.

use anyhow::{Context, Result};
use std::path::Path;

pub const BEGIN: &str = "# >>> spurline: managed block, `spurline down` removes it >>>";
pub const END: &str = "# <<< spurline <<<";
const OFF: &str = "#spurline# ";

pub fn apply(text: &str, vars: &[(String, String)]) -> String {
    let base = strip(text);
    let keys: Vec<&str> = vars.iter().map(|(k, _)| k.as_str()).collect();
    let mut out = String::new();
    for line in base.lines() {
        match key_of(line) {
            Some(k) if keys.contains(&k) => {
                out.push_str(OFF);
                out.push_str(line);
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(BEGIN);
    out.push('\n');
    for (k, v) in vars {
        out.push_str(&format!("{k}={}\n", quote(v)));
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// Returns the text without the managed block and with disabled lines restored.
pub fn strip(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line == BEGIN {
            inside = true;
            continue;
        }
        if line == END {
            inside = false;
            continue;
        }
        if inside {
            continue;
        }
        out.push_str(line.strip_prefix(OFF).unwrap_or(line));
        out.push('\n');
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    if out.trim().is_empty() {
        out.clear();
    }
    out
}

pub fn has_block(text: &str) -> bool {
    text.lines().any(|l| l == BEGIN)
}

pub fn write(path: &Path, vars: &[(String, String)]) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    std::fs::write(path, apply(&text, vars))
        .with_context(|| format!("could not write {}", path.display()))
}

/// Takes the block out. Deletes the file if spurline created it and nothing else is left.
pub fn remove(path: &Path) -> Result<bool> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(false);
    };
    if !has_block(&text) {
        return Ok(false);
    }
    let rest = strip(&text);
    if rest.is_empty() {
        std::fs::remove_file(path)?;
    } else {
        std::fs::write(path, rest)?;
    }
    Ok(true)
}

/// Reads simple `KEY=value` pairs, enough for `spurline init` to find ports and URLs.
pub fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let k = key_of(line)?;
            let v = line.split_once('=')?.1.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or_else(|| v.split(" #").next().unwrap_or(v).trim());
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with('#') {
        return None;
    }
    let t = t.strip_prefix("export ").unwrap_or(t);
    let (k, _) = t.split_once('=')?;
    let k = k.trim();
    crate::config::valid_env_name(k).then_some(k)
}

fn quote(v: &str) -> String {
    let plain = !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@%+,=?&~".contains(c));
    if plain {
        v.to_string()
    } else {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Vec<(String, String)> {
        vec![
            ("PORT".into(), "3100".into()),
            (
                "DATABASE_URL".into(),
                "postgres://localhost/app_feat".into(),
            ),
        ]
    }

    #[test]
    fn round_trip() {
        let original = "# app\nPORT=3000\nSECRET=abc\n";
        let applied = apply(original, &vars());
        assert!(applied.contains("#spurline# PORT=3000"));
        assert!(applied.contains("PORT=3100\n"));
        assert!(applied.contains("SECRET=abc"));
        assert_eq!(strip(&applied), original);
    }

    #[test]
    fn idempotent() {
        let once = apply("A=1\n", &vars());
        let twice = apply(&once, &vars());
        assert_eq!(once, twice);
    }

    #[test]
    fn empty_file() {
        let applied = apply("", &vars());
        assert!(applied.starts_with(BEGIN));
        assert_eq!(strip(&applied), "");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("plain"), "plain");
        assert_eq!(quote("has space"), "\"has space\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn parses() {
        let p = parse("export PORT=3000\nURL=\"x y\"\n# C=1\nD=2 # note\n");
        assert_eq!(p[0], ("PORT".into(), "3000".into()));
        assert_eq!(p[1].1, "x y");
        assert_eq!(p.len(), 3);
        assert_eq!(p[2].1, "2");
    }
}
