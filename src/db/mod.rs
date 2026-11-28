pub mod mysql;
pub mod postgres;
pub mod redis;

/// Splits `scheme://authority/path?query` into its parts.
fn split(url: &str) -> Option<(&str, &str, &str)> {
    let scheme_end = url.find("://")? + 3;
    let rest = &url[scheme_end..];
    let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let head = &url[..scheme_end + auth_end];
    let tail = &rest[auth_end..];
    let (path, query) = match tail.find('?') {
        Some(i) => (&tail[..i], &tail[i..]),
        None => (tail, ""),
    };
    Some((head, path, query))
}

pub fn url_db(url: &str) -> Option<String> {
    let (_, path, _) = split(url)?;
    let db = path.trim_start_matches('/');
    (!db.is_empty()).then(|| db.to_string())
}

pub fn with_db(url: &str, db: &str) -> String {
    match split(url) {
        Some((head, _, query)) => format!("{head}/{db}{query}"),
        None => url.to_string(),
    }
}

/// Scheme and authority, used to tell whether two URLs point at the same server.
pub fn server(url: &str) -> String {
    split(url)
        .map(|(h, _, _)| h.to_string())
        .unwrap_or_default()
}

/// Hides the password when a URL is printed.
pub fn redact(url: &str) -> String {
    let Some((head, path, query)) = split(url) else {
        return url.to_string();
    };
    let scheme_end = head.find("://").map(|i| i + 3).unwrap_or(0);
    let auth = &head[scheme_end..];
    let Some(at) = auth.rfind('@') else {
        return url.to_string();
    };
    let creds = &auth[..at];
    let creds = match creds.split_once(':') {
        Some((user, _)) => format!("{user}:***"),
        None => creds.to_string(),
    };
    format!(
        "{}{}@{}{}{}",
        &head[..scheme_end],
        creds,
        &auth[at + 1..],
        path,
        query
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = "postgres://me:pw@localhost:5432/app_dev?sslmode=disable";
        assert_eq!(url_db(u).as_deref(), Some("app_dev"));
        assert_eq!(
            with_db(u, "app_feat"),
            "postgres://me:pw@localhost:5432/app_feat?sslmode=disable"
        );
        assert_eq!(server(u), "postgres://me:pw@localhost:5432");
        assert_eq!(url_db("redis://localhost:6379"), None);
        assert_eq!(
            with_db("redis://localhost:6379", "3"),
            "redis://localhost:6379/3"
        );
        assert_eq!(
            redact(u),
            "postgres://me:***@localhost:5432/app_dev?sslmode=disable"
        );
        assert_eq!(redact("redis://localhost"), "redis://localhost");
    }
}
