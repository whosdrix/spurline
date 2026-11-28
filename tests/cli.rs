use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Env {
    _tmp: TempDir,
    home: PathBuf,
    main: PathBuf,
    base: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn bin_dir() -> PathBuf {
    let bin = assert_cmd::cargo::cargo_bin("spurline");
    bin.parent().unwrap().to_path_buf()
}

impl Env {
    fn new(files: &[(&str, &str)]) -> Env {
        let tmp = TempDir::new().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let main = base.join("app");
        let home = base.join("state");
        fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        for (path, text) in files {
            let p = main.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init", "--allow-empty"]);
        Env {
            _tmp: tmp,
            home,
            main,
            base,
        }
    }

    fn cmd(&self, dir: &Path) -> Command {
        let mut c = Command::cargo_bin("spurline").unwrap();
        c.current_dir(dir)
            .env("SPURLINE_HOME", &self.home)
            .env("NO_COLOR", "1");
        c
    }

    fn worktree(&self, name: &str) -> PathBuf {
        let path = self.base.join(name);
        git(
            &self.main,
            &["worktree", "add", "-q", "-b", name, path.to_str().unwrap()],
        );
        path
    }

    fn write_untracked(&self, rel: &str, text: &str) {
        fs::write(self.main.join(rel), text).unwrap();
    }
}

const PORTS: &str = "[ports]\nstep = 10\nPORT = 41000\nAPI_PORT = 41500\n";

#[test]
fn worktrees_get_their_own_ports() {
    let e = Env::new(&[("spurline.toml", PORTS), (".gitignore", ".env\n")]);
    e.cmd(&e.main)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("slot 0"));
    let a = e.worktree("feat-a");
    let b = e.worktree("feat-b");
    e.cmd(&a)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("slot 1"));
    e.cmd(&b)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("PORT 41020"));

    let env = fs::read_to_string(b.join(".env")).unwrap();
    assert!(env.contains("PORT=41020\n"));
    assert!(env.contains("API_PORT=41520\n"));

    e.cmd(&a)
        .args(["port", "API_PORT"])
        .assert()
        .success()
        .stdout("41510\n");
    e.cmd(&a).arg("port").assert().success().stdout("41010\n");
    e.cmd(&a)
        .args(["env", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"PORT\": \"41010\""));
    e.cmd(&e.main)
        .arg("ls")
        .assert()
        .success()
        .stdout(predicate::str::contains("feat-a").and(predicate::str::contains("41020")));

    // Running up again keeps the slot.
    e.cmd(&a)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("slot 1"));
}

#[test]
fn down_puts_the_env_file_back() {
    let e = Env::new(&[("spurline.toml", PORTS), (".gitignore", ".env\n")]);
    let a = e.worktree("feat-a");
    let original = "# mine\nPORT=1\nSECRET=x\n";
    fs::write(a.join(".env"), original).unwrap();
    e.cmd(&a).arg("up").assert().success();
    let during = fs::read_to_string(a.join(".env")).unwrap();
    assert!(during.contains("#spurline# PORT=1"));
    assert!(during.contains("SECRET=x"));
    e.cmd(&a).arg("down").assert().success();
    assert_eq!(fs::read_to_string(a.join(".env")).unwrap(), original);
    e.cmd(&a)
        .arg("env")
        .assert()
        .failure()
        .stderr(predicate::str::contains("isn't set up"));
}

#[test]
fn copies_env_files_from_main_and_templates_vars() {
    let cfg = format!(
        "[ports]\nstep = 10\nPORT = 42000\n\n[env]\nfiles = [\".env.local\"]\ncopy = [\".env\"]\n\n[env.vars]\nAPP_URL = \"http://localhost:{{PORT}}/{{slug}}\"\nKEY = \"{{env.SECRET}}-{{slot}}\"\n"
    );
    let e = Env::new(&[
        ("spurline.toml", &cfg),
        (".gitignore", ".env\n.env.local\n"),
    ]);
    e.write_untracked(".env", "SECRET=hunter2\n");
    let a = e.worktree("feat/login");
    e.cmd(&a)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("copied"));
    assert_eq!(
        fs::read_to_string(a.join(".env")).unwrap(),
        "SECRET=hunter2\n"
    );
    let local = fs::read_to_string(a.join(".env.local")).unwrap();
    assert!(
        local.contains("APP_URL=http://localhost:42010/feat-login"),
        "{local}"
    );
    assert!(local.contains("KEY=hunter2-1"));
    e.cmd(&a).arg("down").assert().success();
    assert!(!a.join(".env.local").exists());
}

#[test]
fn gc_frees_removed_worktrees() {
    let e = Env::new(&[("spurline.toml", PORTS), (".gitignore", ".env\n")]);
    let a = e.worktree("gone");
    e.cmd(&a).arg("up").assert().success();
    git(
        &e.main,
        &["worktree", "remove", "--force", a.to_str().unwrap()],
    );
    e.cmd(&e.main)
        .args(["gc", "--dry-run"])
        .assert()
        .success()
        .stderr(predicate::str::contains("would free gone"));
    e.cmd(&e.main)
        .arg("gc")
        .assert()
        .success()
        .stderr(predicate::str::contains("freeing gone"));
    e.cmd(&e.main)
        .arg("gc")
        .assert()
        .success()
        .stderr(predicate::str::contains("nothing to clean up"));
    let b = e.worktree("next");
    e.cmd(&b)
        .arg("up")
        .assert()
        .success()
        .stderr(predicate::str::contains("slot 1"));
}

#[test]
fn refuses_to_write_into_a_tracked_file() {
    let e = Env::new(&[("spurline.toml", PORTS), (".env", "PORT=1\n")]);
    let a = e.worktree("feat-a");
    e.cmd(&a)
        .arg("up")
        .assert()
        .failure()
        .stderr(predicate::str::contains("tracked by git"));
}

#[test]
fn run_passes_env_and_exit_code() {
    let e = Env::new(&[
        ("spurline.toml", "[ports]\nstep = 10\nPORT = 43000\n"),
        (".gitignore", ".env\n"),
    ]);
    let a = e.worktree("feat-a");
    e.cmd(&a)
        .args(["run", "--", "sh", "-c", "echo $PORT; exit 3"])
        .assert()
        .code(3)
        .stdout("43010\n");
}

#[test]
fn sqlite_is_copied_and_removed() {
    let cfg = format!("{PORTS}\n[db.dev]\nkind = \"sqlite\"\npath = \"db/dev.sqlite3\"\n");
    let e = Env::new(&[
        ("spurline.toml", &cfg),
        (".gitignore", ".env\ndb/*.sqlite3\n"),
        ("db/.keep", ""),
    ]);
    e.write_untracked("db/dev.sqlite3", "data");
    let a = e.worktree("feat-a");
    e.cmd(&a).arg("up").assert().success();
    assert_eq!(
        fs::read_to_string(a.join("db/dev.sqlite3")).unwrap(),
        "data"
    );
    e.cmd(&a).arg("down").assert().success();
    assert!(!a.join("db/dev.sqlite3").exists());
    assert!(e.main.join("db/dev.sqlite3").exists());
}

#[test]
fn git_hook_sets_up_new_worktrees() {
    let e = Env::new(&[
        ("spurline.toml", "[ports]\nstep = 10\nPORT = 44000\n"),
        (".gitignore", ".env\n"),
    ]);
    e.cmd(&e.main).args(["hook", "git"]).assert().success();
    e.cmd(&e.main)
        .args(["hook", "git"])
        .assert()
        .success()
        .stderr(predicate::str::contains("already"));
    let path = e.base.join("hooked");
    let path_var = format!("{}:{}", bin_dir().display(), std::env::var("PATH").unwrap());
    let out = std::process::Command::new("git")
        .args([
            "worktree",
            "add",
            "-q",
            "-b",
            "hooked",
            path.to_str().unwrap(),
        ])
        .current_dir(&e.main)
        .env("PATH", path_var)
        .env("SPURLINE_HOME", &e.home)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        fs::read_to_string(path.join(".env"))
            .unwrap()
            .contains("PORT=44010")
    );
    e.cmd(&e.main)
        .args(["hook", "git", "--remove"])
        .assert()
        .success();
    assert!(!e.main.join(".git/hooks/post-checkout").exists());
}

#[test]
fn claude_hooks_create_and_remove() {
    let e = Env::new(&[
        ("spurline.toml", "[ports]\nstep = 10\nPORT = 45000\n"),
        (".gitignore", ".env\n.claude/worktrees/\n"),
    ]);
    e.cmd(&e.main).args(["hook", "claude"]).assert().success();
    let settings = fs::read_to_string(e.main.join(".claude/settings.json")).unwrap();
    assert!(settings.contains("spurline hook claude-create"));

    let input = format!(
        "{{\"name\":\"quick-fox\",\"cwd\":\"{}\"}}",
        e.main.display()
    );
    let out = e
        .cmd(&e.main)
        .args(["hook", "claude-create"])
        .write_stdin(input)
        .assert()
        .success();
    let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
    let path = PathBuf::from(stdout.trim());
    assert_eq!(path, e.main.join(".claude/worktrees/quick-fox"));
    assert!(
        fs::read_to_string(path.join(".env"))
            .unwrap()
            .contains("PORT=45010")
    );

    let input = format!("{{\"worktree_path\":\"{}\"}}", path.display());
    e.cmd(&e.main)
        .args(["hook", "claude-remove"])
        .write_stdin(input)
        .assert()
        .success();
    assert!(!path.exists());
}

#[test]
fn init_reads_the_project() {
    let e = Env::new(&[
        (
            "package.json",
            r#"{"scripts":{"dev":"next dev"},"dependencies":{"next":"15.0.0"}}"#,
        ),
        (".gitignore", ".env\n"),
    ]);
    e.write_untracked(".env", "DATABASE_URL=postgres://me@localhost:5432/shop_dev\nREDIS_URL=redis://localhost:6379\nSTRIPE_URL=https://api.stripe.com\n");
    e.cmd(&e.main)
        .arg("init")
        .assert()
        .success()
        .stderr(predicate::str::contains("added .env.local to .gitignore"));
    let cfg = fs::read_to_string(e.main.join("spurline.toml")).unwrap();
    assert!(cfg.contains("PORT = 3000"));
    assert!(cfg.contains("[db.main]\n") || cfg.contains("[db.main]  #"));
    assert!(cfg.contains("url = \"{env.DATABASE_URL}\""));
    assert!(cfg.contains("kind = \"redis\""));
    assert!(cfg.contains("copy = [\".env\"]"));
    assert!(!cfg.contains("stripe"));
    e.cmd(&e.main)
        .arg("init")
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
}

#[test]
fn init_patches_compose() {
    let compose = "services:\n  web:\n    build: .\n    ports:\n      - \"8080:80\"\n  db:\n    image: postgres:16\n    ports:\n      - 5433:5432\n";
    let e = Env::new(&[("compose.yaml", compose)]);
    e.cmd(&e.main)
        .args(["init", "--patch-compose"])
        .assert()
        .success();
    let cfg = fs::read_to_string(e.main.join("spurline.toml")).unwrap();
    assert!(cfg.contains("WEB_PORT = 8080"));
    assert!(cfg.contains("[compose]"));
    let patched = fs::read_to_string(e.main.join("compose.yaml")).unwrap();
    assert!(patched.contains("\"${WEB_PORT:-8080}:80\""));
    assert!(patched.contains("\"${DB_PORT:-5433}:5432\""));
}

#[test]
fn needs_a_config() {
    let e = Env::new(&[]);
    e.cmd(&e.main)
        .arg("up")
        .assert()
        .failure()
        .stderr(predicate::str::contains("spurline init"));
}

/// Database tests run when the matching server is reachable, e.g.
/// SPURLINE_TEST_POSTGRES=postgres://postgres@localhost:5432/postgres
mod servers {
    use super::*;

    fn cfg(kind: &str, url: &str) -> String {
        format!(
            "{PORTS}\n[env.vars]\nDATABASE_URL = \"{{db.main.url}}\"\n\n[db.main]\nkind = \"{kind}\"\nurl = \"{url}\"\n"
        )
    }

    fn unique(prefix: &str) -> String {
        format!("{prefix}_{}", std::process::id())
    }

    #[test]
    fn postgres_clone() {
        let Ok(admin) = std::env::var("SPURLINE_TEST_POSTGRES") else {
            return;
        };
        let mut c = postgres::Client::connect(&admin, postgres::NoTls).unwrap();
        let src = unique("sl_pg");
        for sql in [
            format!("DROP DATABASE IF EXISTS {src}_feat_a WITH (FORCE)"),
            format!("DROP DATABASE IF EXISTS {src}"),
            format!("CREATE DATABASE {src}"),
        ] {
            c.batch_execute(&sql).unwrap();
        }
        let url = admin.rsplit_once('/').unwrap().0.to_string() + "/" + &src;
        let mut s = postgres::Client::connect(&url, postgres::NoTls).unwrap();
        s.batch_execute("CREATE TABLE t (id int); INSERT INTO t VALUES (1), (2)")
            .unwrap();
        drop(s);

        let e = Env::new(&[
            ("spurline.toml", &cfg("postgres", &url)),
            (".gitignore", ".env\n"),
        ]);
        let a = e.worktree("feat-a");
        e.cmd(&a)
            .arg("up")
            .assert()
            .success()
            .stderr(predicate::str::contains(format!("{src}_feat_a")));
        let target = url.replace(&src, &format!("{src}_feat_a"));
        let mut t = postgres::Client::connect(&target, postgres::NoTls).unwrap();
        let n: i64 = t.query_one("SELECT count(*) FROM t", &[]).unwrap().get(0);
        assert_eq!(n, 2);
        drop(t);
        assert!(
            fs::read_to_string(a.join(".env"))
                .unwrap()
                .contains(&format!("/{src}_feat_a"))
        );

        e.cmd(&a).args(["up", "--fresh"]).assert().success();
        e.cmd(&a).arg("down").assert().success();
        let gone = c
            .query_opt(
                "SELECT 1 FROM pg_database WHERE datname = $1",
                &[&format!("{src}_feat_a")],
            )
            .unwrap();
        assert!(gone.is_none());
        let kept = c
            .query_opt("SELECT 1 FROM pg_database WHERE datname = $1", &[&src])
            .unwrap();
        assert!(kept.is_some());
        c.batch_execute(&format!("DROP DATABASE {src}")).unwrap();
    }

    #[test]
    fn mysql_copy() {
        use mysql::prelude::Queryable;
        let Ok(admin) = std::env::var("SPURLINE_TEST_MYSQL") else {
            return;
        };
        let mut c = mysql::Conn::new(mysql::Opts::from_url(&admin).unwrap()).unwrap();
        let src = unique("sl_my");
        c.query_drop(format!("DROP DATABASE IF EXISTS {src}_feat_a"))
            .unwrap();
        c.query_drop(format!("DROP DATABASE IF EXISTS {src}"))
            .unwrap();
        c.query_drop(format!("CREATE DATABASE {src}")).unwrap();
        c.query_drop(format!(
            "CREATE TABLE {src}.a (id int primary key); CREATE TABLE {src}.b (id int, a_id int, x int GENERATED ALWAYS AS (id * 2) STORED, FOREIGN KEY (a_id) REFERENCES {src}.a(id)); INSERT INTO {src}.a VALUES (1); INSERT INTO {src}.b (id, a_id) VALUES (5, 1); CREATE VIEW {src}.v AS SELECT x FROM {src}.b"
        ))
        .unwrap();
        let url = admin.rsplit_once('/').unwrap().0.to_string() + "/" + &src;
        let e = Env::new(&[
            ("spurline.toml", &cfg("mysql", &url)),
            (".gitignore", ".env\n"),
        ]);
        let a = e.worktree("feat-a");
        e.cmd(&a).arg("up").assert().success();
        let x: Option<i64> = c
            .query_first(format!("SELECT x FROM {src}_feat_a.v"))
            .unwrap();
        assert_eq!(x, Some(10));
        e.cmd(&a).arg("down").assert().success();
        let left: Option<String> = c
            .query_first(format!("SHOW DATABASES LIKE '{src}_feat_a'"))
            .unwrap();
        assert!(left.is_none());
        c.query_drop(format!("DROP DATABASE {src}")).unwrap();
    }

    #[test]
    fn redis_prefix_and_db() {
        let Ok(url) = std::env::var("SPURLINE_TEST_REDIS") else {
            return;
        };
        let cfg = format!(
            "{PORTS}\n[env.vars]\nREDIS_URL = \"{{db.a.url}}\"\nPREFIX = \"{{db.b.prefix}}\"\n\n[db.a]\nkind = \"redis\"\nurl = \"{url}\"\n\n[db.b]\nkind = \"redis\"\nurl = \"{url}\"\nmode = \"prefix\"\nprefix = \"sltest-{{slug}}:\"\n"
        );
        let e = Env::new(&[("spurline.toml", &cfg), (".gitignore", ".env\n")]);
        let a = e.worktree("feat-a");
        e.cmd(&a).arg("up").assert().success();
        let env = fs::read_to_string(a.join(".env")).unwrap();
        assert!(env.contains("REDIS_URL=redis://"));
        assert!(env.contains("/1\n"), "{env}");
        assert!(env.contains("PREFIX=sltest-feat-a:"));
        e.cmd(&a)
            .arg("down")
            .assert()
            .success()
            .stderr(predicate::str::contains("flushed"));
    }
}
