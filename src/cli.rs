//! Command line interface.
//!
//! roc accepts Go-style single-dash long flags (`-ai-host`, `-list`) as well as
//! the usual `--ai-host`. Everything after `--` is passed to the agent.

use clap::Parser;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::paths;
use crate::state::{MAX_WORKERS, State};
use crate::{provider, util};

const AFTER_HELP: &str = "\
EXAMPLES:
  roc -init                      # guided setup
  roc -list
  roc -write-dir ~/friends_of/planning -read-dir ~/work
  roc -ai-model qwen3.8-27b -qty 4 -binary opencode \\
      -write-dir \"~/friends_of/planning,~/friends_of/knowledge\" -read-dir \"~/work,~/statuses\"
  roc -provider ollama -ai-model qwen3:27b -qty 2
  roc -provider openai -ai-host https://api.openai.com/v1 -ai-model gpt-5 -qty 8
  roc -binary codex -worker 3 -- --search
  roc -agent-config -binary claudecode
  roc -stack frontend            # live docs, shadcn, Figma, browser testing
  roc -mcp add github,wails      # one server or many, from `roc -mcp catalog`
  roc -mcp add \"api=https://mcp.example.com/mcp\"
  roc -ps                        # what is running, by position
  roc -kill 2                    # stop the session on Q #2
  roc -doctor
  roc -cleanup

Flags may be written with one dash (-list) or two (--list).
Docs: https://github.com/playandprosper/roc";

/// roc — run open code: launch an AI coding agent (opencode, goose, Claude
/// Code, Codex) inside a disposable Docker container with 1:1 host path mounts.
#[derive(Parser, Debug, Clone, Default)]
#[command(name = "roc", version, about, after_help = AFTER_HELP)]
pub struct Args {
    /// Model server: lmstudio | ollama | openai | none (saved to state)
    #[arg(long, value_name = "KIND", env = "ROC_PROVIDER")]
    pub provider: Option<String>,

    /// OpenAI-compatible base URL, e.g. http://127.0.0.1:1234/v1 (saved to state)
    #[arg(long = "ai-host", value_name = "URL", env = "ROC_AI_HOST")]
    pub ai_host: Option<String>,

    /// API token for the model server (never saved; default: $ROC_AI_API_TOKEN)
    #[arg(long = "ai-api-token", value_name = "TOKEN", hide_env_values = true)]
    pub ai_api_token: Option<String>,

    /// Model id; LM Studio workers are <model>, <model>:2, … (saved to state)
    #[arg(long = "ai-model", value_name = "ID")]
    pub ai_model: Option<String>,

    /// Number of model workers in the pool (saved to state)
    #[arg(long, value_name = "N")]
    pub qty: Option<u32>,

    /// State file
    #[arg(long, value_name = "PATH", env = "ROC_STATE")]
    pub state: Option<String>,

    /// Agent: opencode | goose | claudecode | codex
    #[arg(long, value_name = "NAME")]
    pub binary: Option<String>,

    /// Read-write directories (CSV, repeatable), mounted 1:1
    #[arg(long = "write-dir", short = 'w', value_name = "CSV")]
    pub write_dir: Vec<String>,

    /// Read-only directories (CSV, repeatable), mounted 1:1
    #[arg(long = "read-dir", short = 'r', value_name = "CSV")]
    pub read_dir: Vec<String>,

    /// Working directory inside the container (default: current dir if mounted)
    #[arg(long, value_name = "PATH")]
    pub workdir: Option<String>,

    /// Agent image
    #[arg(long, value_name = "IMAGE", env = "ROC_IMAGE")]
    pub image: Option<String>,

    /// Use this worker number (default: lowest available)
    #[arg(long, value_name = "N")]
    pub worker: Option<u32>,

    /// Wait up to SECS for a worker to become available
    #[arg(long, value_name = "SECS", default_value_t = 0)]
    pub wait: u64,

    /// Publish agent container ports on host 127.0.0.1 (CSV: 5173,8080:80)
    #[arg(long, value_name = "CSV")]
    pub publish: Vec<String>,

    /// Extra env for the agent (CSV): NAME passes the host value, NAME=VALUE sets it
    #[arg(long, value_name = "CSV")]
    pub env: Vec<String>,

    /// Show worker status: `Q #N: running|available|offline`
    #[arg(long)]
    pub list: bool,

    /// With -list: machine readable JSON
    #[arg(long)]
    pub json: bool,

    /// Remove resources of dead sessions and orphaned roc containers
    #[arg(long)]
    pub cleanup: bool,

    /// Guided setup: asks questions and writes the state file and agent configs
    #[arg(long)]
    pub init: bool,

    /// With -init: accept every default without asking (also used when stdin is not a terminal)
    #[arg(long)]
    pub yes: bool,

    /// Show (and create) this config's agent files for -binary, and where they apply
    #[arg(long = "agent-config")]
    pub agent_config: bool,

    /// With -init: overwrite an existing state file (a backup is kept)
    #[arg(long)]
    pub force: bool,

    /// Print the state file
    #[arg(long = "show-state")]
    pub show_state: bool,

    /// Build the agent image from the Dockerfile embedded in roc
    #[arg(long = "build-image")]
    pub build_image: bool,

    /// With -build-image: include Playwright + Chromium for the playwright MCP
    #[arg(long = "with-playwright")]
    pub with_playwright: bool,

    /// Print what would run (docker command and generated configs) and exit
    #[arg(long = "dry-run")]
    pub dry_run: bool,

    /// Do not probe the model server; treat every free worker as available
    #[arg(long = "assume-available")]
    pub assume_available: bool,

    /// Keep images the agent built/pulled when the session ends
    #[arg(long = "keep-images")]
    pub keep_images: bool,

    /// Do not start the MCP gateway or configure MCP servers
    #[arg(long = "no-mcp")]
    pub no_mcp: bool,

    /// Also use these MCP servers this session (CSV; configured or from `roc -mcp catalog`)
    #[arg(long = "with-mcp", value_name = "CSV")]
    pub with_mcp: Vec<String>,

    /// Leave out these MCP servers this session (CSV)
    #[arg(long = "without-mcp", value_name = "CSV")]
    pub without_mcp: Vec<String>,

    /// Manage MCP servers: list | catalog | stacks | add NAME… | rm | enable | disable | info NAME | test [NAME…]
    #[arg(long, num_args = 0.., value_name = "ACTION")]
    pub mcp: Option<Vec<String>>,

    /// Enable MCP stacks (CSV): frontend, nextjs, wails, ios, data, dataviz, research, github
    #[arg(long, value_name = "CSV")]
    pub stack: Vec<String>,

    /// Stop sessions by their -list position (CSV): 2 | Q#2 | <session id> | all
    #[arg(long, value_name = "TARGET")]
    pub kill: Vec<String>,

    /// Show running sessions: position, worker, agent, uptime, workdir
    #[arg(long)]
    pub ps: bool,

    /// Check Docker, the image, the model server, MCP servers and secrets
    #[arg(long)]
    pub doctor: bool,

    /// Save -binary, -image, -read-dir, -write-dir and -publish as defaults
    #[arg(long)]
    pub save: bool,

    /// Arguments for the agent (after --)
    #[arg(last = true, value_name = "AGENT_ARGS")]
    pub agent_args: Vec<String>,
}

/// Long flags that take a value (so their values are never rewritten).
const VALUE_FLAGS: &[&str] = &[
    "provider",
    "ai-host",
    "ai-api-token",
    "ai-model",
    "qty",
    "state",
    "binary",
    "write-dir",
    "read-dir",
    "workdir",
    "image",
    "worker",
    "wait",
    "publish",
    "env",
    "with-mcp",
    "without-mcp",
    "stack",
    "kill",
];

/// Rewrites Go-style `-long-flag` into `--long-flag` (up to `--`).
pub fn normalize_args<I: IntoIterator<Item = OsString>>(args: I) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut it = args.into_iter();
    if let Some(prog) = it.next() {
        out.push(prog);
    }
    let mut expect_value = false;
    let mut passthrough = false;
    for a in it {
        if passthrough || expect_value {
            expect_value = false;
            out.push(a);
            continue;
        }
        let Some(s) = a.to_str() else {
            out.push(a);
            continue;
        };
        if s == "--" {
            passthrough = true;
            out.push(a);
            continue;
        }
        let rewritten =
            if s.len() > 2 && s.starts_with('-') && !s.starts_with("--") && s.as_bytes()[1].is_ascii_alphabetic() {
                format!("-{s}")
            } else {
                s.to_string()
            };
        if let Some(name) = rewritten.strip_prefix("--") {
            if !name.contains('=') && VALUE_FLAGS.contains(&name) {
                expect_value = true;
            }
        } else if rewritten == "-w" || rewritten == "-r" {
            expect_value = true;
        }
        out.push(rewritten.into());
    }
    out
}

/// Parses process arguments.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> std::result::Result<Args, clap::Error> {
    Args::try_parse_from(normalize_args(args))
}

/// Resolves the state file path.
pub fn state_path(args: &Args) -> Result<PathBuf> {
    let home = util::home_dir().ok_or("HOME is not set")?;
    Ok(match &args.state {
        Some(p) => paths::absolutize(p, &std::env::current_dir()?, &home),
        None => home.join(".local/roc/state.json"),
    })
}

/// True when any pool-defining flag was given.
pub fn has_ai_flags(args: &Args) -> bool {
    args.provider.is_some() || args.ai_host.is_some() || args.ai_model.is_some() || args.qty.is_some()
}

/// Applies `-provider`, `-ai-host`, `-ai-model`, `-qty` to the state. Returns true if changed.
pub fn apply_ai_flags(st: &mut State, args: &Args) -> Result<bool> {
    let ai = &mut st.config.ai;
    let before = ai.clone();
    if let Some(p) = &args.provider {
        ai.set_provider(p.parse()?);
    }
    if let Some(h) = &args.ai_host {
        provider::validate_host(h)?;
        ai.host = h.trim_end_matches('/').to_string();
    }
    if let Some(m) = &args.ai_model {
        let m = m.trim();
        if m.is_empty() || m.contains(char::is_whitespace) {
            return Err(Error(format!("invalid -ai-model {m:?}")));
        }
        ai.model = m.to_string();
    }
    if let Some(q) = args.qty {
        if q == 0 || q > MAX_WORKERS {
            return Err(Error(format!("-qty must be between 1 and {MAX_WORKERS}")));
        }
        ai.qty = q;
    }
    if args.ai_model.is_some() || args.qty.is_some() || ai.provider != before.provider {
        let existing = ai.models.clone();
        ai.models = ai.generate_models(&existing);
    }
    Ok(*ai != before)
}

/// Splits repeated CSV flag values into a flat list.
pub fn flatten_csv(values: &[String]) -> Vec<String> {
    values.iter().flat_map(|v| paths::split_csv(v)).collect()
}

/// Entry point used by `main`: returns the process exit code.
pub fn main_with_args<I: IntoIterator<Item = OsString>>(argv: I) -> i32 {
    let args = match parse(argv) {
        Ok(a) => a,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    crate::commands::dispatch(args).unwrap_or_else(|e| {
        eprintln!("roc: {e}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn norm(v: &[&str]) -> Vec<String> {
        normalize_args(os(v))
            .into_iter()
            .map(|s| s.into_string().unwrap())
            .collect()
    }

    #[test]
    fn go_style_flags_are_normalized() {
        assert_eq!(
            norm(&[
                "roc",
                "-list",
                "-ai-host",
                "http://x/v1",
                "-qty",
                "4",
                "-w",
                "-weird",
                "--",
                "-c",
                "-x"
            ]),
            vec![
                "roc",
                "--list",
                "--ai-host",
                "http://x/v1",
                "--qty",
                "4",
                "-w",
                "-weird",
                "--",
                "-c",
                "-x"
            ]
        );
        assert_eq!(norm(&["roc", "-ai-model=q"]), vec!["roc", "--ai-model=q"]);
        assert_eq!(
            norm(&["roc", "-ai-api-token", "-secret-starting-with-dash"])[2],
            "-secret-starting-with-dash"
        );
        assert_eq!(norm(&["roc", "-h"]), vec!["roc", "-h"]);
        assert_eq!(norm(&["roc", "-version"]), vec!["roc", "--version"]);
    }

    #[test]
    fn full_example_parses() {
        let a = parse(os(&[
            "roc",
            "-ai-host",
            "http://127.0.0.1:1234/v1",
            "-ai-api-token",
            "sk-lm-xyz",
            "-ai-model",
            "qwen3.8-27b",
            "-qty",
            "4",
            "-state",
            "/tmp/s.json",
            "-binary",
            "opencode",
            "-write-dir",
            "~/friends_of/planning,~/friends_of/knowledge",
            "-read-dir",
            "~/work,~/statuses",
            "--",
            "--continue",
        ]))
        .unwrap();
        assert_eq!(a.ai_host.as_deref(), Some("http://127.0.0.1:1234/v1"));
        assert_eq!(a.ai_api_token.as_deref(), Some("sk-lm-xyz"));
        assert_eq!(a.qty, Some(4));
        assert_eq!(
            flatten_csv(&a.write_dir),
            vec!["~/friends_of/planning", "~/friends_of/knowledge"]
        );
        assert_eq!(flatten_csv(&a.read_dir), vec!["~/work", "~/statuses"]);
        assert_eq!(a.agent_args, vec!["--continue"]);
    }

    #[test]
    fn repeated_dirs_and_short_flags() {
        let a = parse(os(&["roc", "-w", "/a", "-w", "/b,/c", "-r", "/d", "-list"])).unwrap();
        assert_eq!(flatten_csv(&a.write_dir), vec!["/a", "/b", "/c"]);
        assert_eq!(flatten_csv(&a.read_dir), vec!["/d"]);
        assert!(a.list);
    }

    #[test]
    fn unknown_flags_and_bad_values_fail() {
        assert!(parse(os(&["roc", "-nope"])).is_err());
        assert!(parse(os(&["roc", "-qty", "four"])).is_err());
        assert!(parse(os(&["roc", "stray"])).is_err(), "agent args require --");
    }

    #[test]
    fn ai_flags_regenerate_pool() {
        let mut st = State::default();
        let a = Args {
            ai_model: Some("llama".into()),
            qty: Some(2),
            ai_host: Some("http://127.0.0.1:8080/v1/".into()),
            ..Default::default()
        };
        assert!(apply_ai_flags(&mut st, &a).unwrap());
        assert_eq!(st.config.ai.host, "http://127.0.0.1:8080/v1");
        let ids: Vec<_> = st.config.ai.models.keys().cloned().collect();
        assert_eq!(ids, vec!["llama", "llama:2"]);
        assert!(!apply_ai_flags(&mut st, &a).unwrap(), "idempotent");
        let ollama = Args {
            provider: Some("ollama".into()),
            ai_model: Some("qwen3:27b".into()),
            ..Default::default()
        };
        assert!(apply_ai_flags(&mut st, &ollama).unwrap());
        assert_eq!(
            st.config.ai.host, "http://127.0.0.1:8080/v1",
            "explicitly set host is kept"
        );
        let keys: Vec<_> = st.config.ai.models.keys().cloned().collect();
        assert_eq!(keys, vec!["qwen3:27b", "qwen3:27b#2"]);
        let mut fresh = State::default();
        apply_ai_flags(
            &mut fresh,
            &Args {
                provider: Some("ollama".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            fresh.config.ai.host, "http://127.0.0.1:11434/v1",
            "default host follows the provider"
        );
        assert_eq!(fresh.config.ai.provider_name, "Ollama");
        let bogus = Args {
            provider: Some("bogus".into()),
            ..Default::default()
        };
        assert!(apply_ai_flags(&mut fresh, &bogus).is_err());
        let bad = Args {
            qty: Some(0),
            ..Default::default()
        };
        assert!(apply_ai_flags(&mut st, &bad).is_err());
        let bad = Args {
            ai_host: Some("localhost:1234".into()),
            ..Default::default()
        };
        assert!(apply_ai_flags(&mut st, &bad).is_err());
    }
}
