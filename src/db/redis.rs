//! Just enough RESP to select a database, scan by prefix and delete keys.

use anyhow::{Context, Result, anyhow, bail};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

#[derive(Debug)]
enum Reply {
    Ok,
    Int(i64),
    Bulk(Option<Vec<u8>>),
    Array(Vec<Reply>),
}

struct Conn {
    r: BufReader<TcpStream>,
    w: TcpStream,
}

struct Target {
    host: String,
    port: u16,
    user: Option<String>,
    pass: Option<String>,
    db: u8,
}

fn parse(url: &str) -> Result<Target> {
    let rest = url.strip_prefix("redis://").ok_or_else(|| {
        anyhow!(
            "only redis:// urls are supported, got {}",
            super::redact(url)
        )
    })?;
    let (auth, hostpart) = match rest.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, rest),
    };
    let (hostport, path) = hostpart.split_once('/').unwrap_or((hostpart, ""));
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().context("bad redis port")?),
        None => (hostport.to_string(), 6379),
    };
    let (user, pass) = match auth {
        Some(a) => match a.split_once(':') {
            Some((u, p)) => ((!u.is_empty()).then(|| u.to_string()), Some(p.to_string())),
            None => (None, Some(a.to_string())),
        },
        None => (None, None),
    };
    let db = path.split('?').next().unwrap_or("");
    let db = if db.is_empty() {
        0
    } else {
        db.parse().context("bad redis db index")?
    };
    Ok(Target {
        host: if host.is_empty() {
            "localhost".into()
        } else {
            host
        },
        port,
        user,
        pass,
        db,
    })
}

impl Conn {
    fn open(url: &str) -> Result<Conn> {
        let t = parse(url)?;
        let w = TcpStream::connect((t.host.as_str(), t.port))
            .with_context(|| format!("could not connect to redis at {}:{}", t.host, t.port))?;
        w.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut c = Conn {
            r: BufReader::new(w.try_clone()?),
            w,
        };
        if let Some(pass) = &t.pass {
            match &t.user {
                Some(u) => c.cmd(&["AUTH", u, pass])?,
                None => c.cmd(&["AUTH", pass])?,
            };
        }
        c.cmd(&["SELECT", &t.db.to_string()])?;
        Ok(c)
    }

    fn cmd(&mut self, args: &[&str]) -> Result<Reply> {
        let mut buf = format!("*{}\r\n", args.len()).into_bytes();
        for a in args {
            buf.extend_from_slice(format!("${}\r\n", a.len()).as_bytes());
            buf.extend_from_slice(a.as_bytes());
            buf.extend_from_slice(b"\r\n");
        }
        self.w.write_all(&buf)?;
        self.read()
    }

    fn read(&mut self) -> Result<Reply> {
        let mut line = String::new();
        self.r.read_line(&mut line)?;
        let line = line.trim_end_matches("\r\n");
        let (kind, body) = line.split_at(line.len().min(1));
        Ok(match kind {
            "+" => Reply::Ok,
            "-" => bail!("redis: {body}"),
            ":" => Reply::Int(body.parse()?),
            "$" => {
                let n: i64 = body.parse()?;
                if n < 0 {
                    Reply::Bulk(None)
                } else {
                    let mut data = vec![0; n as usize + 2];
                    self.r.read_exact(&mut data)?;
                    data.truncate(n as usize);
                    Reply::Bulk(Some(data))
                }
            }
            "*" => {
                let n: i64 = body.parse()?;
                let mut items = Vec::new();
                for _ in 0..n.max(0) {
                    items.push(self.read()?);
                }
                Reply::Array(items)
            }
            _ => bail!("unexpected reply from redis: {line}"),
        })
    }
}

pub fn ping(url: &str) -> Result<()> {
    let mut c = Conn::open(url)?;
    c.cmd(&["PING"])?;
    Ok(())
}

fn glob_escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if "*?[]\\".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Deletes every key starting with `prefix`. Returns how many went.
pub fn delete_prefix(url: &str, prefix: &str) -> Result<u64> {
    if prefix.is_empty() {
        bail!("refusing to delete keys with an empty prefix");
    }
    let mut c = Conn::open(url)?;
    let pattern = format!("{}*", glob_escape(prefix));
    let mut cursor = "0".to_string();
    let mut deleted = 0;
    loop {
        let Reply::Array(parts) = c.cmd(&["SCAN", &cursor, "MATCH", &pattern, "COUNT", "500"])?
        else {
            bail!("unexpected SCAN reply");
        };
        let mut it = parts.into_iter();
        cursor = match it.next() {
            Some(Reply::Bulk(Some(b))) => String::from_utf8_lossy(&b).to_string(),
            _ => bail!("unexpected SCAN cursor"),
        };
        if let Some(Reply::Array(keys)) = it.next() {
            let keys: Vec<String> = keys
                .into_iter()
                .filter_map(|k| match k {
                    Reply::Bulk(Some(b)) => Some(String::from_utf8_lossy(&b).to_string()),
                    _ => None,
                })
                .collect();
            if !keys.is_empty() {
                let mut args = vec!["DEL"];
                args.extend(keys.iter().map(|k| k.as_str()));
                if let Reply::Int(n) = c.cmd(&args)? {
                    deleted += n as u64;
                }
            }
        }
        if cursor == "0" {
            break;
        }
    }
    Ok(deleted)
}

pub fn flush_db(url: &str) -> Result<()> {
    let t = parse(url)?;
    if t.db == 0 {
        bail!("refusing to flush redis database 0");
    }
    let mut c = Conn::open(url)?;
    match c.cmd(&["FLUSHDB"])? {
        Reply::Ok => Ok(()),
        other => bail!("unexpected FLUSHDB reply: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let t = parse("redis://:secret@cache:6380/4").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.db), ("cache", 6380, 4));
        assert_eq!(t.pass.as_deref(), Some("secret"));
        assert!(t.user.is_none());
        let t = parse("redis://localhost").unwrap();
        assert_eq!((t.port, t.db), (6379, 0));
        assert!(parse("rediss://x").is_err());
    }

    #[test]
    fn escapes() {
        assert_eq!(glob_escape("a*b?"), "a\\*b\\?");
    }
}
