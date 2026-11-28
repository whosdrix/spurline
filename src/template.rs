use anyhow::{Result, bail};
use std::collections::BTreeMap;

pub type Vars = BTreeMap<String, String>;

/// Expands `{name}` placeholders. `{{` and `}}` produce literal braces.
pub fn render(input: &str, vars: &Vars) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(ch) => name.push(ch),
                        None => bail!("unclosed `{{` in \"{input}\""),
                    }
                }
                let name = name.trim();
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => {
                        let known: Vec<&str> = vars.keys().map(|k| k.as_str()).collect();
                        bail!(
                            "unknown placeholder {{{name}}} in \"{input}\"\n  available: {}",
                            known.join(", ")
                        );
                    }
                }
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Vars {
        let mut v = Vars::new();
        v.insert("slug".into(), "feat-x".into());
        v.insert("PORT".into(), "3100".into());
        v
    }

    #[test]
    fn renders() {
        assert_eq!(
            render("http://localhost:{PORT}/{slug}", &vars()).unwrap(),
            "http://localhost:3100/feat-x"
        );
        assert_eq!(render("{{literal}}", &vars()).unwrap(), "{literal}");
        assert_eq!(render("{ slug }", &vars()).unwrap(), "feat-x");
    }

    #[test]
    fn unknown_fails() {
        let err = render("{nope}", &vars()).unwrap_err().to_string();
        assert!(err.contains("unknown placeholder {nope}"));
        assert!(render("{open", &vars()).is_err());
    }
}
