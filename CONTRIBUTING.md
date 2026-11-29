# Contributing

Thanks for helping out. Bug reports, ideas and pull requests are all welcome. If you're adding support for a new database or tool, opening an issue first to talk it through saves time.

## Setup

```sh
git clone https://github.com/whosdrix/spurline
cd spurline
cargo test
```

The database tests run only when these are set, so point them at throwaway servers:

```sh
export SPURLINE_TEST_POSTGRES=postgres://postgres@localhost:5432/postgres
export SPURLINE_TEST_MYSQL=mysql://root:root@127.0.0.1:3306/mysql
export SPURLINE_TEST_REDIS=redis://localhost:6379
```

## Before opening a pull request

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## Guidelines

- Never touch a file that git tracks. spurline only writes to its own managed block in untracked env files.
- Keep `spurline.toml` backwards compatible. New keys need a default that behaves like today.
- Use conventional commit messages: `feat:`, `fix:`, `docs:`, `test:`, `chore:`.
