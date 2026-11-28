use crate::config::PgClone;
use anyhow::{Context, Result, anyhow, bail};
use postgres::error::SqlState;
use postgres::{Client, NoTls};
use std::process::{Command, Stdio};

fn admin(url: &str) -> Result<Client> {
    let mut last = None;
    for db in ["postgres", "template1"] {
        match Client::connect(&super::with_db(url, db), NoTls) {
            Ok(c) => return Ok(c),
            Err(e) => last = Some(e),
        }
    }
    let e = last.expect("tried at least once");
    Err(anyhow!(e)).with_context(|| format!("could not connect to {}", super::redact(url)))
}

fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub fn exists(client: &mut Client, name: &str) -> Result<bool> {
    Ok(client
        .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&name])?
        .is_some())
}

/// Creates `target` on the same server as `source_url`. Returns a short note on how.
pub fn create(source_url: &str, target: &str, clone: PgClone) -> Result<String> {
    let source = super::url_db(source_url)
        .ok_or_else(|| anyhow!("{} has no database name", super::redact(source_url)))?;
    let mut c = admin(source_url)?;
    if exists(&mut c, target)? {
        return Ok("already there".into());
    }
    if clone == PgClone::Empty {
        c.batch_execute(&format!("CREATE DATABASE {}", ident(target)))?;
        return Ok("empty".into());
    }
    if !exists(&mut c, &source)? {
        c.batch_execute(&format!("CREATE DATABASE {}", ident(target)))?;
        return Ok(format!("empty, {source} doesn't exist yet"));
    }
    if clone != PgClone::Dump {
        let sql = format!(
            "CREATE DATABASE {} TEMPLATE {}",
            ident(target),
            ident(&source)
        );
        match c.batch_execute(&sql) {
            Ok(()) => return Ok(format!("copy of {source}")),
            Err(e) if e.code() == Some(&SqlState::OBJECT_IN_USE) => {
                if clone == PgClone::Template
                    || !(crate::util::which("pg_dump") && crate::util::which("psql"))
                {
                    bail!(
                        "{source} has open connections, so Postgres won't use it as a template.\n  \
                         Stop whatever is connected to it (usually the main dev server) and run `spurline up` again,\n  \
                         or install pg_dump and psql so spurline can copy it while it's in use."
                    );
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    c.batch_execute(&format!("CREATE DATABASE {}", ident(target)))?;
    let target_url = super::with_db(source_url, target);
    if let Err(e) = dump(source_url, &target_url) {
        let _ = c.batch_execute(&format!("DROP DATABASE IF EXISTS {}", ident(target)));
        return Err(e);
    }
    Ok(format!("pg_dump of {source}"))
}

fn dump(source_url: &str, target_url: &str) -> Result<()> {
    let mut dump = Command::new("pg_dump")
        .args(["--no-owner", "--no-privileges", "--dbname", source_url])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start pg_dump")?;
    let out = dump.stdout.take().expect("piped");
    let restore = Command::new("psql")
        .args(["-q", "-X", "-v", "ON_ERROR_STOP=1", "--dbname", target_url])
        .stdin(out)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("could not start psql")?;
    let dumped = dump.wait_with_output()?;
    if !dumped.status.success() {
        bail!(
            "pg_dump failed: {}",
            String::from_utf8_lossy(&dumped.stderr).trim()
        );
    }
    if !restore.status.success() {
        bail!(
            "psql failed: {}",
            String::from_utf8_lossy(&restore.stderr).trim()
        );
    }
    Ok(())
}

pub fn drop(url: &str) -> Result<()> {
    let name = super::url_db(url).ok_or_else(|| anyhow!("no database name in url"))?;
    let mut c = admin(url)?;
    let sql = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", ident(&name));
    match c.batch_execute(&sql) {
        Ok(()) => Ok(()),
        // Postgres before 13 has no WITH (FORCE).
        Err(e) if e.code() == Some(&SqlState::SYNTAX_ERROR) => {
            c.batch_execute(&format!("DROP DATABASE IF EXISTS {}", ident(&name)))?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}
