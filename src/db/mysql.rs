use crate::config::MyClone;
use anyhow::{Context, Result, anyhow};
use mysql::prelude::Queryable;
use mysql::{Conn, Opts, OptsBuilder};

fn admin(url: &str) -> Result<Conn> {
    let opts = Opts::from_url(url).with_context(|| format!("bad url {}", super::redact(url)))?;
    let opts = OptsBuilder::from_opts(opts).db_name(None::<String>);
    Conn::new(opts).with_context(|| format!("could not connect to {}", super::redact(url)))
}

fn ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn exists(c: &mut Conn, name: &str) -> Result<bool> {
    let row: Option<String> = c.exec_first(
        "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
        (name,),
    )?;
    Ok(row.is_some())
}

/// MySQL has no template databases, so tables are recreated from
/// SHOW CREATE TABLE and filled with INSERT ... SELECT on the same server.
pub fn create(source_url: &str, target: &str, clone: MyClone) -> Result<String> {
    let source = super::url_db(source_url)
        .ok_or_else(|| anyhow!("{} has no database name", super::redact(source_url)))?;
    let mut c = admin(source_url)?;
    if exists(&mut c, target)? {
        return Ok("already there".into());
    }
    if !exists(&mut c, &source)? {
        c.query_drop(format!("CREATE DATABASE {}", ident(target)))?;
        return Ok(format!("empty, {source} doesn't exist yet"));
    }
    let charset: Option<(String, String)> = c.exec_first(
        "SELECT DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
        (&source,),
    )?;
    let mut sql = format!("CREATE DATABASE {}", ident(target));
    if let Some((cs, co)) = charset {
        sql.push_str(&format!(" CHARACTER SET {cs} COLLATE {co}"));
    }
    c.query_drop(sql)?;
    if clone == MyClone::Empty {
        return Ok("empty".into());
    }
    if let Err(e) = copy_tables(&mut c, &source, target) {
        let _ = c.query_drop(format!("DROP DATABASE IF EXISTS {}", ident(target)));
        return Err(e);
    }
    Ok(format!("copy of {source}"))
}

fn copy_tables(c: &mut Conn, source: &str, target: &str) -> Result<()> {
    let tables: Vec<(String, String)> = c.exec(
        "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        (source,),
    )?;
    c.query_drop("SET SESSION FOREIGN_KEY_CHECKS = 0")?;
    c.query_drop(format!("USE {}", ident(target)))?;
    for (table, kind) in tables.iter().filter(|(_, k)| k == "BASE TABLE") {
        let _ = kind;
        let row: Option<(String, String)> = c.query_first(format!(
            "SHOW CREATE TABLE {}.{}",
            ident(source),
            ident(table)
        ))?;
        let (_, ddl) = row.ok_or_else(|| anyhow!("no definition for {table}"))?;
        c.query_drop(ddl)?;
        let cols: Vec<String> = c.exec(
            "SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND EXTRA NOT LIKE '%GENERATED%' ORDER BY ORDINAL_POSITION",
            (source, table),
        )?;
        let cols = cols.iter().map(|c| ident(c)).collect::<Vec<_>>().join(", ");
        c.query_drop(format!(
            "INSERT INTO {}.{t} ({cols}) SELECT {cols} FROM {}.{t}",
            ident(target),
            ident(source),
            t = ident(table)
        ))?;
    }
    for (view, _) in tables.iter().filter(|(_, k)| k == "VIEW") {
        let row: Option<(String, String, String, String)> = c.query_first(format!(
            "SHOW CREATE VIEW {}.{}",
            ident(source),
            ident(view)
        ))?;
        if let Some((_, ddl, _, _)) = row {
            let ddl = ddl.replace(
                &format!("{}.", ident(source)),
                &format!("{}.", ident(target)),
            );
            c.query_drop(ddl)?;
        }
    }
    c.query_drop("SET SESSION FOREIGN_KEY_CHECKS = 1")?;
    Ok(())
}

pub fn drop(url: &str) -> Result<()> {
    let name = super::url_db(url).ok_or_else(|| anyhow!("no database name in url"))?;
    let mut c = admin(url)?;
    c.query_drop(format!("DROP DATABASE IF EXISTS {}", ident(&name)))?;
    Ok(())
}
