mod commands;
mod config;
mod db;
mod envfile;
mod git;
mod hooks;
mod init;
mod ops;
mod plan;
mod slots;
mod state;
mod template;
mod util;

use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::process::ExitCode;

/// Give every git worktree its own ports, databases and .env.
#[derive(Parser)]
#[command(name = "spurline", version, about, long_about = None)]
struct Cli {
    /// Run as if started in this directory
    #[arg(short = 'C', global = true, value_name = "DIR")]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a spurline.toml from what's in the repo (package.json, .env, compose)
    Init {
        /// Replace an existing spurline.toml
        #[arg(long)]
        force: bool,
        /// Print the config instead of writing it
        #[arg(long)]
        print: bool,
        /// Rewrite fixed host ports in the compose file to read from the env
        #[arg(long)]
        patch_compose: bool,
    },
    /// Give this worktree a slot: ports, databases, env file
    Up {
        /// Drop and re-clone this worktree's databases
        #[arg(long)]
        fresh: bool,
        /// Print nothing on success
        #[arg(short, long)]
        quiet: bool,
        #[arg(long, hide = true)]
        from_hook: bool,
    },
    /// Drop this worktree's databases, free its slot and clean the env file
    Down {
        /// Keep databases and volumes, only free the slot
        #[arg(long)]
        keep_data: bool,
    },
    /// List worktrees with their slots, ports and databases
    #[command(alias = "list")]
    Ls {
        /// Every repo, not just this one
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print this worktree's environment
    Env {
        #[arg(long, value_enum, default_value_t = Format::Dotenv)]
        format: Format,
        /// Same as --format shell, for `eval "$(spurline env --shell)"`
        #[arg(long)]
        shell: bool,
        /// Same as --format json
        #[arg(long)]
        json: bool,
    },
    /// Print one port, e.g. `spurline port PORT`
    Port { name: Option<String> },
    /// Run a command with this worktree's environment (sets it up first if needed)
    Run {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        cmd: Vec<String>,
    },
    /// Free the slots and data of worktrees that no longer exist
    Gc {
        /// Every repo, not just this one
        #[arg(long)]
        all: bool,
        /// Show what would go without removing anything
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Set up `spurline up` to run on its own when a worktree is created
    Hook {
        #[command(subcommand)]
        kind: HookKind,
    },
}

#[derive(Subcommand)]
enum HookKind {
    /// Git post-checkout hook: fires on `git worktree add`, so it works with any tool
    Git {
        #[arg(long)]
        remove: bool,
    },
    /// Claude Code WorktreeCreate/WorktreeRemove hooks in .claude/settings.json
    Claude {
        /// Write to .claude/settings.local.json instead
        #[arg(long)]
        local: bool,
        #[arg(long)]
        remove: bool,
    },
    #[command(hide = true)]
    ClaudeCreate,
    #[command(hide = true)]
    ClaudeRemove,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Dotenv,
    Shell,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let dir = match cli
        .dir
        .clone()
        .map(Ok)
        .unwrap_or_else(std::env::current_dir)
    {
        Ok(d) => d,
        Err(e) => {
            eprintln!("spurline: {e}");
            return ExitCode::FAILURE;
        }
    };
    let from_hook = matches!(
        cli.cmd,
        Cmd::Up {
            from_hook: true,
            ..
        }
    );
    let result = match cli.cmd {
        Cmd::Init {
            force,
            print,
            patch_compose,
        } => init::run(&dir, force, print, patch_compose),
        Cmd::Up {
            fresh,
            quiet,
            from_hook,
        } => {
            if from_hook {
                let Ok(here) = git::here(&dir) else {
                    return ExitCode::SUCCESS;
                };
                if config::find(&here.root, &here.repo.main_root).is_none() || here.is_main() {
                    return ExitCode::SUCCESS;
                }
            }
            commands::up(&dir, &commands::UpOpts { fresh, quiet }).map(|_| ())
        }
        Cmd::Down { keep_data } => commands::down(&dir, keep_data, false),
        Cmd::Ls { all, json } => commands::ls(&dir, all, json),
        Cmd::Env {
            format,
            shell,
            json,
        } => {
            let f = match (shell, json, format) {
                (_, true, _) | (_, _, Format::Json) => commands::EnvFormat::Json,
                (true, _, _) | (_, _, Format::Shell) => commands::EnvFormat::Shell,
                _ => commands::EnvFormat::Dotenv,
            };
            commands::env(&dir, f)
        }
        Cmd::Port { name } => commands::port(&dir, name.as_deref()),
        Cmd::Run { cmd } => match commands::run(&dir, &cmd) {
            Ok(code) => return ExitCode::from(code.clamp(0, 255) as u8),
            Err(e) => Err(e),
        },
        Cmd::Gc { all, dry_run } => commands::gc(&dir, all, dry_run),
        Cmd::Hook { kind } => match kind {
            HookKind::Git { remove } => hooks::install_git(&dir, remove),
            HookKind::Claude { local, remove } => hooks::install_claude(&dir, local, remove),
            HookKind::ClaudeCreate => hooks::claude_create(),
            HookKind::ClaudeRemove => hooks::claude_remove(),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("spurline: {e:#}");
            if from_hook {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
