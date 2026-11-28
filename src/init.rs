//! `spurline init`: reads the project and writes a first spurline.toml.

use crate::{db, envfile, git};
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use yaml_rust2::{Yaml, YamlLoader};

const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
const ENV_FILES: [&str; 5] = [
    ".env",
    ".env.local",
    ".env.development",
    ".env.development.local",
    ".env.example",
];
const INFRA: [&str; 22] = [
    "postgres",
    "postgis",
    "mysql",
    "mariadb",
    "redis",
    "valkey",
    "keydb",
    "mongo",
    "memcached",
    "rabbitmq",
    "elasticsearch",
    "opensearch",
    "minio",
    "mailhog",
    "mailpit",
    "localstack",
    "kafka",
    "zookeeper",
    "nats",
    "clickhouse",
    "meilisearch",
    "typesense",
];

#[derive(Default, Debug)]
pub struct Found {
    pub ports: Vec<(String, u16, String)>,
    pub dbs: Vec<DbFound>,
    pub vars: Vec<(String, String)>,
    pub files: Vec<String>,
    pub copy: Vec<String>,
    pub compose: Option<String>,
    pub compose_ports: Vec<ComposePort>,
    pub tips: Vec<String>,
}

#[derive(Debug)]
pub struct DbFound {
    pub name: String,
    pub kind: &'static str,
    pub value: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct ComposePort {
    pub service: String,
    pub var: String,
    pub published: u16,
    pub target: u16,
}

struct Service {
    name: String,
    image: String,
    infra: bool,
    ports: Vec<(Option<String>, u16, u16)>,
    env: BTreeMap<String, String>,
}

fn env_var_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn is_local(host: &str, services: &[Service]) -> bool {
    matches!(
        host,
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0" | "host.docker.internal"
    ) || services.iter().any(|s| s.name == host)
}

fn url_host(url: &str) -> Option<(String, Option<u16>)> {
    let server = db::server(url);
    let auth = server.split("://").nth(1)?;
    let host = auth.rsplit('@').next()?;
    match host.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || host.starts_with('[') => {
            Some((h.to_string(), p.parse().ok()))
        }
        _ => Some((host.to_string(), None)),
    }
}

fn compose_services(text: &str) -> Vec<Service> {
    let Ok(docs) = YamlLoader::load_from_str(text) else {
        return Vec::new();
    };
    let Some(doc) = docs.first() else {
        return Vec::new();
    };
    let Some(services) = doc["services"].as_hash() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, svc) in services {
        let Some(name) = name.as_str() else { continue };
        let image = svc["image"].as_str().unwrap_or("").to_string();
        let base = image
            .rsplit('/')
            .next()
            .unwrap_or("")
            .split([':', '@'])
            .next()
            .unwrap_or("")
            .to_string();
        let infra = svc["build"].is_badvalue() && INFRA.iter().any(|i| base.contains(i));
        let mut ports = Vec::new();
        if let Some(list) = svc["ports"].as_vec() {
            for p in list {
                if let Some(m) = parse_mapping(p) {
                    ports.push(m);
                }
            }
        }
        let mut env = BTreeMap::new();
        match &svc["environment"] {
            Yaml::Hash(h) => {
                for (k, v) in h {
                    if let Some(k) = k.as_str() {
                        let v = match v {
                            Yaml::String(s) => s.clone(),
                            Yaml::Integer(i) => i.to_string(),
                            _ => continue,
                        };
                        env.insert(k.to_string(), v);
                    }
                }
            }
            Yaml::Array(a) => {
                for item in a {
                    if let Some((k, v)) = item.as_str().and_then(|s| s.split_once('=')) {
                        env.insert(k.to_string(), v.to_string());
                    }
                }
            }
            _ => {}
        }
        out.push(Service {
            name: name.to_string(),
            image: base,
            infra,
            ports,
            env,
        });
    }
    out
}

/// Short syntax ("3000:3000", "127.0.0.1:5432:5432/tcp") or long syntax with `published`.
fn parse_mapping(p: &Yaml) -> Option<(Option<String>, u16, u16)> {
    match p {
        Yaml::String(s) => parse_short(s),
        Yaml::Hash(_) => {
            let target = p["target"].as_i64()? as u16;
            let published = match &p["published"] {
                Yaml::Integer(i) => *i as u16,
                Yaml::String(s) => s.parse().ok()?,
                _ => return None,
            };
            Some((
                p["host_ip"].as_str().map(|s| s.to_string()),
                published,
                target,
            ))
        }
        _ => None,
    }
}

fn parse_short(s: &str) -> Option<(Option<String>, u16, u16)> {
    if s.contains('$') || s.contains('-') {
        return None;
    }
    let s = s.split('/').next()?;
    let parts: Vec<&str> = s.rsplitn(3, ':').collect();
    match parts.as_slice() {
        [target, published] => Some((None, published.parse().ok()?, target.parse().ok()?)),
        [target, published, ip] => Some((
            Some(ip.to_string()),
            published.parse().ok()?,
            target.parse().ok()?,
        )),
        _ => None,
    }
}

pub fn detect(root: &Path) -> Found {
    let mut f = Found::default();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();

    let mut env: BTreeMap<String, (String, String)> = BTreeMap::new();
    for file in ENV_FILES {
        if let Some(text) = read(file) {
            for (k, v) in envfile::parse(&envfile::strip(&text)) {
                env.entry(k).or_insert((v, file.to_string()));
            }
        }
    }

    let compose_file = COMPOSE_FILES
        .iter()
        .find(|c| root.join(c).is_file())
        .map(|s| s.to_string());
    let services = compose_file
        .as_deref()
        .and_then(read)
        .map(|t| compose_services(&t))
        .unwrap_or_default();
    let app_in_compose = services.iter().any(|s| !s.infra && !s.ports.is_empty());

    let add_port = |f: &mut Found, name: String, port: u16, why: String| {
        if !f.ports.iter().any(|(n, p, _)| *n == name || *p == port) {
            f.ports.push((name, port, why));
        }
    };

    if app_in_compose {
        f.compose = compose_file.clone();
        for s in &services {
            for (i, (_, published, target)) in s.ports.iter().enumerate() {
                let mut var = format!("{}_PORT", env_var_name(&s.name));
                if i > 0 {
                    var = format!("{var}_{}", i + 1);
                }
                add_port(
                    &mut f,
                    var.clone(),
                    *published,
                    format!("{} in {}", s.name, compose_file.as_deref().unwrap_or("")),
                );
                f.compose_ports.push(ComposePort {
                    service: s.name.clone(),
                    var,
                    published: *published,
                    target: *target,
                });
            }
        }
    }

    for (k, (v, file)) in &env {
        if (k == "PORT" || k.ends_with("_PORT"))
            && let Ok(p) = v.parse::<u16>()
        {
            let infra_port = [5432, 3306, 6379, 27017, 11211].contains(&p);
            if infra_port && !app_in_compose {
                continue;
            }
            add_port(&mut f, k.clone(), p, file.clone());
        }
    }

    if let Some(pkg) =
        read("package.json").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        let has = |dep: &str| {
            ["dependencies", "devDependencies"]
                .iter()
                .any(|d| pkg[d].get(dep).is_some())
        };
        let dev = pkg["scripts"]["dev"]
            .as_str()
            .or(pkg["scripts"]["start"].as_str())
            .unwrap_or("");
        let explicit = flag_port(dev);
        let (framework, default, reads_port) = if has("next") {
            ("next", 3000, true)
        } else if has("astro") {
            ("astro", 4321, false)
        } else if has("nuxt") {
            ("nuxt", 3000, true)
        } else if has("@sveltejs/kit") || has("vite") {
            ("vite", 5173, false)
        } else if has("@remix-run/dev") {
            ("remix", 3000, true)
        } else if has("express") || has("fastify") || has("hono") || has("koa") {
            ("node server", 3000, true)
        } else {
            ("", 0, false)
        };
        if let Some(p) = explicit {
            add_port(&mut f, "PORT".into(), p, "package.json dev script".into());
            f.tips.push(format!(
                "Your dev script hard-codes --port {p}. Change it to read $PORT, e.g. \"{}\".",
                dev.replace(&p.to_string(), "${PORT:-PORTNUM}")
                    .replace("PORTNUM", &p.to_string())
            ));
        } else if default != 0 && !f.ports.iter().any(|(n, _, _)| n == "PORT") {
            add_port(
                &mut f,
                "PORT".into(),
                default,
                format!("{framework} default"),
            );
            if !reads_port {
                f.tips.push(format!(
                    "{framework} doesn't read $PORT on its own. Add `server: {{ port: Number(process.env.PORT) || {default} }}` to its config, or start it with `spurline run -- sh -c '{} --port $PORT'`.",
                    if framework == "astro" { "astro dev" } else { "vite" }
                ));
            }
        }
        if pkg["scripts"]["storybook"].is_string() {
            add_port(
                &mut f,
                "STORYBOOK_PORT".into(),
                6006,
                "storybook script".into(),
            );
        }
    }
    if root.join("Gemfile").is_file() && read("Gemfile").is_some_and(|g| g.contains("rails")) {
        add_port(&mut f, "PORT".into(), 3000, "rails".into());
    }
    if root.join("manage.py").is_file() {
        add_port(&mut f, "PORT".into(), 8000, "django".into());
        f.tips.push("Django ignores $PORT. Start it with `spurline run -- sh -c 'python manage.py runserver $PORT'`.".into());
    }

    let mut redis_seen = false;
    for (k, (v, file)) in &env {
        let lower = v.to_ascii_lowercase();
        let kind = if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            "postgres"
        } else if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
            "mysql"
        } else if lower.starts_with("redis://") {
            "redis"
        } else {
            continue;
        };
        if !(k.ends_with("_URL") || k.ends_with("_URI") || k == "DATABASE_URL") {
            continue;
        }
        let Some((host, port)) = url_host(v) else {
            continue;
        };
        if !is_local(&host, &services) {
            f.tips.push(format!(
                "{k} points at {host}, which isn't local, so spurline leaves it alone."
            ));
            continue;
        }
        if app_in_compose {
            if let Some(port) = port
                && let Some((var, _, _)) = f.ports.iter().find(|(_, p, _)| *p == port)
            {
                let tpl = v.replacen(&format!(":{port}"), &format!(":{{{var}}}"), 1);
                f.vars.push((k.clone(), tpl));
            }
            continue;
        }
        if kind == "redis" && redis_seen {
            continue;
        }
        let name = match (k.as_str(), kind) {
            ("DATABASE_URL", _) => "main".to_string(),
            ("REDIS_URL", _) => "cache".to_string(),
            _ => k
                .trim_end_matches("_URL")
                .trim_end_matches("_URI")
                .to_ascii_lowercase()
                .replace('_', "-"),
        };
        if kind != "redis" && db::url_db(v).is_none() {
            continue;
        }
        redis_seen |= kind == "redis";
        f.dbs.push(DbFound {
            name: name.clone(),
            kind,
            value: format!("{{env.{k}}}"),
            source: file.clone(),
        });
        f.vars.push((k.clone(), format!("{{db.{name}.url}}")));
    }

    if !app_in_compose && !f.dbs.iter().any(|d| d.kind == "postgres") {
        for s in services
            .iter()
            .filter(|s| s.image.contains("postgres") || s.image.contains("postgis"))
        {
            let Some((_, published, _)) = s.ports.first() else {
                continue;
            };
            let user = s
                .env
                .get("POSTGRES_USER")
                .cloned()
                .unwrap_or_else(|| "postgres".into());
            let pass = s.env.get("POSTGRES_PASSWORD").cloned().unwrap_or_default();
            let dbname = s
                .env
                .get("POSTGRES_DB")
                .cloned()
                .unwrap_or_else(|| user.clone());
            let auth = if pass.is_empty() || pass.contains('$') {
                user
            } else {
                format!("{user}:{pass}")
            };
            f.dbs.push(DbFound {
                name: "main".into(),
                kind: "postgres",
                value: format!("postgres://{auth}@localhost:{published}/{dbname}"),
                source: format!("{} service", s.name),
            });
            f.vars.push(("DATABASE_URL".into(), "{db.main.url}".into()));
            break;
        }
    }

    for dir in ["", "db", "prisma", "data", "storage", "var"] {
        let Ok(rd) = std::fs::read_dir(root.join(dir)) else {
            continue;
        };
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".sqlite") || n.ends_with(".sqlite3") || n.ends_with(".db"))
            .collect();
        names.sort();
        for n in names {
            let rel = if dir.is_empty() {
                n.clone()
            } else {
                format!("{dir}/{n}")
            };
            if git::is_tracked(root, &rel) {
                continue;
            }
            let stem = n
                .split('.')
                .next()
                .unwrap_or("data")
                .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            let name = if f.dbs.iter().any(|d| d.name == stem) {
                format!("{stem}-{}", f.dbs.len())
            } else {
                stem
            };
            f.dbs.push(DbFound {
                name,
                kind: "sqlite",
                value: rel,
                source: "file".into(),
            });
        }
    }

    for file in [".env", ".env.local", ".env.development.local"] {
        if root.join(file).is_file() && git::is_ignored(root, file) {
            f.copy.push(file.to_string());
        }
    }
    let tracked_env = root.join(".env").is_file() && git::is_tracked(root, ".env");
    if tracked_env
        || root.join(".env.local").is_file()
        || (f.compose.is_none() && is_frontend(root))
    {
        f.files.push(".env.local".into());
    }
    if !tracked_env && (f.files.is_empty() || f.compose.is_some()) {
        f.files.insert(0, ".env".into());
    }
    if tracked_env && f.compose.is_some() {
        f.tips.push(".env is tracked by git, so spurline writes to .env.local. Docker Compose only reads .env, so start it with `spurline run -- docker compose up`.".into());
    }
    if f.compose.is_some() && !f.compose_ports.is_empty() {
        f.tips.push(format!(
            "{} publishes fixed host ports. Run `spurline init --patch-compose` (or edit by hand) so each mapping reads its port from the env, like \"${{{}:-{}}}:{}\".",
            f.compose.as_deref().unwrap_or("compose.yaml"),
            f.compose_ports[0].var,
            f.compose_ports[0].published,
            f.compose_ports[0].target
        ));
    }
    f
}

fn is_frontend(root: &Path) -> bool {
    root.join("package.json").is_file()
}

fn flag_port(script: &str) -> Option<u16> {
    let words: Vec<&str> = script.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        if let Some(v) = w
            .strip_prefix("--port=")
            .or_else(|| w.strip_prefix("PORT="))
        {
            return v.parse().ok();
        }
        if (*w == "--port" || *w == "-p") && i + 1 < words.len() {
            return words[i + 1].parse().ok();
        }
    }
    None
}

pub fn render(f: &Found) -> String {
    let mut s = String::new();
    s.push_str("# spurline gives every git worktree its own ports, databases and env.\n");
    s.push_str("# Reference: https://github.com/whosdrix/spurline#config\n\n");
    s.push_str("[ports]\n");
    s.push_str("# The main worktree keeps these ports. Worktree N adds N * step to each.\n");
    s.push_str("step = 100\n");
    for (name, port, why) in &f.ports {
        let _ = writeln!(s, "{} # {why}", pad_to(&format!("{name} = {port}"), 24));
    }
    s.push_str("\n[env]\n");
    let _ = writeln!(
        s,
        "{} # spurline writes a managed block here",
        pad_to(&format!("files = {}", list(&f.files)), 32)
    );
    if !f.copy.is_empty() {
        let _ = writeln!(
            s,
            "{} # copied from the main worktree into new ones",
            pad_to(&format!("copy = {}", list(&f.copy)), 32)
        );
    }
    if !f.vars.is_empty() {
        s.push_str("\n[env.vars]\n");
        for (k, v) in &f.vars {
            let _ = writeln!(s, "{k} = {}", toml_str(v));
        }
    }
    for d in &f.dbs {
        let _ = writeln!(s, "\n[db.{}]  # from {}", d.name, d.source);
        let _ = writeln!(s, "kind = \"{}\"", d.kind);
        match d.kind {
            "sqlite" => {
                let _ = writeln!(s, "path = {}", toml_str(&d.value));
            }
            "redis" => {
                let _ = writeln!(s, "url = {}", toml_str(&d.value));
                s.push_str("# mode = \"db\"      # one redis database per worktree; \"prefix\" shares one and namespaces keys\n");
            }
            _ => {
                let _ = writeln!(s, "url = {}", toml_str(&d.value));
                s.push_str("# name = \"{source}_{slug}\"\n");
            }
        }
    }
    if f.compose.is_some() {
        s.push_str("\n[compose]\n# Each worktree gets its own compose project, so containers and volumes don't mix.\nproject = \"{repo}-{slug}\"\n");
    }
    s
}

fn pad_to(s: &str, w: usize) -> String {
    format!("{s:<w$}")
}

fn list(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|i| toml_str(i))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn toml_str(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Rewrites fixed host ports in a compose file to `${VAR:-port}`.
pub fn patch_compose(text: &str, ports: &[ComposePort]) -> (String, usize) {
    let mut out = String::new();
    let mut service: Option<String> = None;
    let mut in_services = false;
    let mut service_indent: Option<usize> = None;
    let mut changed = 0;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if indent == 0 && !trimmed.is_empty() && !trimmed.starts_with('#') {
            in_services = trimmed == "services:";
            service = None;
        } else if in_services
            && trimmed.ends_with(':')
            && !trimmed.starts_with('-')
            && !trimmed.starts_with('#')
        {
            let si = *service_indent.get_or_insert(indent);
            if indent == si {
                service = Some(
                    trimmed
                        .trim_end_matches(':')
                        .trim_matches(['"', '\''])
                        .to_string(),
                );
            }
        }
        let mut new_line = line.to_string();
        if let (Some(svc), Some(item)) = (&service, trimmed.strip_prefix("- ")) {
            let raw = item.trim().trim_matches(['"', '\'']);
            if let Some((ip, published, target)) = parse_short(raw)
                && let Some(p) = ports
                    .iter()
                    .find(|p| &p.service == svc && p.published == published && p.target == target)
            {
                let ip = ip.map(|i| format!("{i}:")).unwrap_or_default();
                let proto = raw
                    .split_once('/')
                    .map(|(_, p)| format!("/{p}"))
                    .unwrap_or_default();
                new_line = format!(
                    "{}- \"{ip}${{{}:-{}}}:{target}{proto}\"",
                    " ".repeat(indent),
                    p.var,
                    published
                );
                changed += 1;
            }
        }
        out.push_str(&new_line);
        out.push('\n');
    }
    (out, changed)
}

pub fn run(dir: &Path, force: bool, print: bool, patch: bool) -> Result<()> {
    let here = git::here(dir)?;
    let root = &here.root;
    let path = root.join(crate::config::FILE);
    let found = detect(root);
    let text = render(&found);
    crate::config::Config::parse(&text)
        .map_err(|e| anyhow::anyhow!("generated config didn't parse: {e:#}\n{text}"))?;
    if print {
        print!("{text}");
        return Ok(());
    }
    let s = crate::util::Style::stderr();
    if path.exists() && !force && !patch {
        bail!(
            "{} already exists; use --force to replace it or --print to see what init would write",
            crate::config::FILE
        );
    }
    if !path.exists() || force {
        std::fs::write(&path, &text)?;
        eprintln!("{} wrote {}", s.bold("spurline init"), crate::config::FILE);
        eprintln!();
        for (name, port, why) in &found.ports {
            eprintln!(
                "  {}  {name} {port}  {}",
                s.dim(&crate::util::pad("port", 8)),
                s.dim(why)
            );
        }
        for d in &found.dbs {
            eprintln!(
                "  {}  db.{}  {}",
                s.dim(&crate::util::pad(d.kind, 8)),
                d.name,
                s.dim(&format!("from {}", d.source))
            );
        }
        if found.compose.is_some() {
            eprintln!(
                "  {}  one project per worktree",
                s.dim(&crate::util::pad("compose", 8))
            );
        }
        let missing: Vec<&String> = found
            .files
            .iter()
            .filter(|f| !git::is_ignored(root, f))
            .collect();
        if !missing.is_empty() {
            let gi = root.join(".gitignore");
            let mut text = std::fs::read_to_string(&gi).unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            for f in &missing {
                text.push_str(f);
                text.push('\n');
            }
            std::fs::write(&gi, text)?;
            let names: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
            eprintln!(
                "  {}  added {} to .gitignore",
                s.dim(&crate::util::pad("ignore", 8)),
                names.join(", ")
            );
        }
        if found.ports.is_empty() && found.dbs.is_empty() {
            eprintln!(
                "  found no ports or databases; add them to {} by hand",
                crate::config::FILE
            );
        }
    }
    if patch {
        let Some(file) = &found.compose else {
            bail!("no compose file with app services that publish ports");
        };
        let p = root.join(file);
        let original = std::fs::read_to_string(&p)?;
        let (patched, n) = patch_compose(&original, &found.compose_ports);
        if n > 0 {
            std::fs::write(&p, patched)?;
        }
        eprintln!(
            "  {}  {n} port mapping{} in {file} now read from the env",
            s.dim(&crate::util::pad("patched", 8)),
            if n == 1 { "" } else { "s" }
        );
    }
    let tips: Vec<&String> = found
        .tips
        .iter()
        .filter(|t| !(patch && t.contains("--patch-compose")))
        .collect();
    if !tips.is_empty() {
        eprintln!();
        for t in tips {
            eprintln!("  {} {t}", s.yellow("!"));
        }
    }
    eprintln!();
    eprintln!("  {}", s.dim("next: `spurline up` here, then in each worktree (or `spurline hook git` to do it on `git worktree add`)"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_mappings() {
        assert_eq!(parse_short("3000:3000"), Some((None, 3000, 3000)));
        assert_eq!(
            parse_short("127.0.0.1:5432:5432/tcp"),
            Some((Some("127.0.0.1".into()), 5432, 5432))
        );
        assert_eq!(parse_short("${PORT:-3000}:3000"), None);
        assert_eq!(parse_short("3000"), None);
    }

    #[test]
    fn patches_compose() {
        let text = "services:\n  web:\n    build: .\n    ports:\n      - \"3000:3000\"\n  db:\n    image: postgres:16\n    ports:\n      - 127.0.0.1:5432:5432\n";
        let ports = vec![
            ComposePort {
                service: "web".into(),
                var: "WEB_PORT".into(),
                published: 3000,
                target: 3000,
            },
            ComposePort {
                service: "db".into(),
                var: "DB_PORT".into(),
                published: 5432,
                target: 5432,
            },
        ];
        let (out, n) = patch_compose(text, &ports);
        assert_eq!(n, 2);
        assert!(out.contains("- \"${WEB_PORT:-3000}:3000\""));
        assert!(out.contains("- \"127.0.0.1:${DB_PORT:-5432}:5432\""));
    }

    #[test]
    fn flags() {
        assert_eq!(flag_port("vite --port 5200"), Some(5200));
        assert_eq!(flag_port("next dev -p 3005"), Some(3005));
        assert_eq!(flag_port("next dev"), None);
    }
}
