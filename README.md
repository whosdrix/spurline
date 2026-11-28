<h1 align="center">spurline</h1>

<p align="center">
  Give every git worktree its own ports, databases and <code>.env</code>.
</p>

<p align="center">
  <a href="https://github.com/whosdrix/spurline/actions/workflows/ci.yml"><img src="https://github.com/whosdrix/spurline/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://crates.io/crates/spurline"><img src="https://img.shields.io/crates/v/spurline.svg" alt="crates.io"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT"></a>
</p>

<p align="center">
  <img src=".github/assets/demo.gif" alt="spurline: three worktrees created with git worktree add, each one gets its own port, Postgres database and Redis database, then spurline ls shows them side by side" width="760">
</p>

Worktrees split your files, not your running app. Start a second coding agent in a second worktree and its dev server fights the first one for port 3000, both branches run migrations against the same local Postgres, and their Redis keys get mixed up. spurline fixes the boring part: each worktree gets a slot, and the slot decides its ports, its database and its env.

```sh
spurline init        # reads package.json, .env and compose.yaml, writes spurline.toml
spurline hook git    # from now on, `git worktree add` sets the new tree up by itself
```

That's it. Make worktrees however you like: by hand, with `claude --worktree`, Claude Squad, Conductor, orca, or anything else that calls `git worktree add`.

<p align="center">
  <img src=".github/assets/ports.png" width="49%" alt="Port 3000, 3100, 3200: every worktree gets its own block of ports">
  <img src=".github/assets/databases.png" width="49%" alt="A real copy of your dev database per worktree">
  <img src=".github/assets/env.png" width="49%" alt="A managed block in .env, removed again on spurline down">
  <img src=".github/assets/gc.png" width="49%" alt="spurline gc drops what deleted worktrees left behind">
</p>

## What a worktree gets

```
$ git worktree add ../shop-checkout -b feat/checkout
spurline feat-checkout  slot 1

  ports     PORT 3100
  copied    .env from the main worktree
  redis     redis/1  database 1
  postgres  shop_dev_feat_checkout  copy of shop_dev
  env       3 vars in .env.local
```

- **Ports.** Worktree N adds N × 100 to every port you list. The main checkout keeps 3000, the next tree gets 3100, then 3200. Before handing out a slot, spurline checks that nothing is listening on those ports and that no other repo using spurline already holds them.
- **Its own database.** Postgres databases are cloned with `CREATE DATABASE ... TEMPLATE`, a file-level copy that is much faster than a dump and restore. If the source is busy (your main dev server is connected), spurline falls back to `pg_dump | psql`. MySQL and MariaDB get a table by table copy on the same server, with keys, foreign keys, generated columns and views. SQLite files are copied. Redis gets its own logical database (`/1`, `/2`, ...) or a key prefix.
- **An env file that says all of this.** spurline writes a managed block at the end of `.env.local` (or whichever files you choose) with the new ports and URLs. Lines it overrides are commented out, not deleted, and `spurline down` puts them back.
- **Its own Compose project.** If your app runs in Docker Compose, each worktree gets its own `COMPOSE_PROJECT_NAME`, so containers and volumes stay apart. `spurline init --patch-compose` rewrites `"3000:3000"` to `"${WEB_PORT:-3000}:3000"` for you.

And when a worktree is gone:

```
$ git worktree remove ../shop-checkout
$ spurline gc
freeing feat-checkout  slot 1  ~/code/shop-checkout
  redis     redis/1  flushed
  postgres  shop_dev_feat_checkout  dropped
```

spurline only ever drops what it created. It keeps a record of every database it made, and the main worktree's database is never on that list.

## Install

```sh
brew install whosdrix/tap/spurline
```

```sh
cargo install spurline
```

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/whosdrix/spurline/releases/latest/download/spurline-installer.sh | sh
```

Prebuilt binaries for macOS, Linux and Windows are on the [releases page](https://github.com/whosdrix/spurline/releases). One static binary, no runtime. It talks to Postgres, MySQL and Redis itself, so you don't need `psql` or `redis-cli` installed. `pg_dump` and `psql` are only used for the busy-database fallback.

## Using it

```sh
spurline init            # write spurline.toml from what's in the repo
spurline up              # set up this worktree (idempotent)
spurline up --fresh      # throw away this worktree's databases and clone them again
spurline ls              # every worktree of this repo, with slots, ports and databases
spurline env --shell     # export lines: eval "$(spurline env --shell)"
spurline port            # print the port, for scripts: --port $(spurline port)
spurline run -- npm run dev   # run with this worktree's env, setting it up first if needed
spurline down            # drop this worktree's databases and give the slot back
spurline gc              # same, for every worktree that no longer exists
```

```
$ spurline ls
   SLOT  BRANCH          PORT  DATA                              PATH
   0     main            3000  -                                 ~/code/shop
●  1     feat/checkout   3100  shop_dev_feat_checkout, redis/1   ~/code/shop-checkout
   2     fix/cart-total  3200  shop_dev_fix_cart_total, redis/2  ~/code/shop-cart
   -     spike/search    -     not set up                        ~/code/shop-search
```

### Making it automatic

`spurline hook git` adds a few lines to the repo's `post-checkout` hook. Git runs that hook on `git worktree add`, so every tool that makes worktrees through git is covered. If you already have a `post-checkout` hook, spurline appends to it. `spurline hook git --remove` takes it out.

For Claude Code, `spurline hook claude` adds `WorktreeCreate` and `WorktreeRemove` hooks to `.claude/settings.json`. `claude --worktree` then gets a slot when it starts and gives the slot back (databases and all) when you remove the worktree at the end of the session. It keeps Claude Code's own layout (`.claude/worktrees/<name>`, branch `worktree-<name>`) and copies the plain paths listed in `.worktreeinclude`, which Claude Code skips when a create hook is set.

### Telling your app about the port

Next.js, Nuxt, Remix, Rails and most Node servers read `PORT` on their own. Vite and Astro don't, so either read it in the config:

```js
// vite.config.js
export default { server: { port: Number(process.env.PORT) || 5173 } }
```

or pass it through: `spurline run -- sh -c 'vite --port $PORT'`. `spurline init` tells you which case you're in.

## Config

`spurline init` writes this file. Commit it, so every worktree reads the same rules.

```toml
[ports]
step = 100           # worktree N adds N * step
PORT = 3000
STORYBOOK_PORT = 6006

[env]
files = [".env.local"]   # spurline writes its block here
copy = [".env"]          # copied from the main worktree into new ones

[env.vars]
DATABASE_URL = "{db.main.url}"
REDIS_URL = "{db.cache.url}"
APP_URL = "http://localhost:{PORT}"

[db.main]
kind = "postgres"
url = "{env.DATABASE_URL}"   # read from the main worktree's .env, so no credentials in git
# name = "{source}_{slug}"   # name of each worktree's copy
# clone = "auto"             # auto, template, dump or empty

[db.cache]
kind = "redis"
url = "{env.REDIS_URL}"
# mode = "db"                # "db": one redis database per worktree. "prefix": shared, keys namespaced
# prefix = "{slug}:"

[db.local]
kind = "sqlite"
path = "storage/development.sqlite3"

[compose]
project = "{repo}-{slug}"    # becomes COMPOSE_PROJECT_NAME
```

Placeholders work in every value: `{slot}`, `{slug}` (the branch name, cleaned up), `{branch}`, `{repo}`, `{path}`, any port name like `{PORT}`, `{env.NAME}` for values in the main worktree's env files, and `{db.NAME.url}`, `{db.NAME.name}`, `{db.NAME.prefix}`, `{db.NAME.path}`, `{compose.project}`.

If a database URL contains a port placeholder, like `postgres://localhost:{DB_PORT}/app`, spurline assumes each worktree runs its own database server (usually through Compose) and only fills in the URL instead of cloning.

## Good to know

- **Where state lives.** Slots and the list of what spurline created are kept in one file per machine: `~/.local/state/spurline/state.json` on Linux, `~/Library/Application Support/spurline` on macOS. Set `SPURLINE_HOME` to move it. It is locked while in use, so four agents starting at once still get four different slots.
- **Tracked env files are off limits.** If a file in `env.files` is tracked by git, `spurline up` stops instead of writing into it, so an agent can't commit your ports. `init` adds the env file to `.gitignore` if it isn't there.
- **MySQL copies skip triggers and stored routines.** Tables, data, indexes, foreign keys and views come across.
- **Postgres connections use no TLS.** spurline is for local dev databases. Remote URLs are left alone by `init`.

## Contributing

`cargo test` runs everything that doesn't need a server. To include the database tests, point them at throwaway servers:

```sh
SPURLINE_TEST_POSTGRES=postgres://postgres@localhost:5432/postgres \
SPURLINE_TEST_MYSQL=mysql://root:root@127.0.0.1:3306/mysql \
SPURLINE_TEST_REDIS=redis://localhost:6379 \
cargo test
```

CI runs them against Postgres 17, MySQL 8.4 and Redis 7.

## License

MIT
