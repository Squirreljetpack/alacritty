use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::types::Program;

const SCRAPE_TIMEOUT: Duration = Duration::from_secs(3);

/// Configuration for scraping environment variables from a shell command.
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct EnvScrapeConfig {
    /// Command whose `KEY=VALUE` stdout lines are scraped for environment variables.
    pub command: Program,
    /// Environment variable names to extract from the scrape command's output.
    pub vars: Vec<String>,
}

impl Default for EnvScrapeConfig {
    fn default() -> Self {
        Self { command: default_scrape_command(), vars: vec!["PATH".into()] }
    }
}

pub fn default_scrape_command() -> Program {
    #[cfg(target_os = "macos")]
    {
        Program::WithArgs {
            program: PathBuf::from("zsh"),
            args: vec!["-lc".into(), "env".into()],
        }
    }
    #[cfg(target_os = "windows")]
    {
        Program::WithArgs {
            program: PathBuf::from("cmd"),
            args: vec!["/C".into(), "set".into()],
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "sh".into());
        Program::WithArgs {
            program: PathBuf::from(shell),
            args: vec!["-lc".into(), "env".into()],
        }
    }
}

fn is_valid_env_key(key: &str) -> bool {
    !key.is_empty() && !key.contains('=') && !key.contains('\0')
}

fn is_valid_env_value(value: &str) -> bool {
    !value.contains('\0')
}

fn env_key_eq(a: &str, b: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(target_os = "windows"))]
    {
        a == b
    }
}

fn get_override<'a>(overrides: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    #[cfg(target_os = "windows")]
    {
        overrides.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
    }
    #[cfg(not(target_os = "windows"))]
    {
        overrides.get(key).map(|v| v.as_str())
    }
}

/// Resolve environment variable overrides by running the scrape command for requested variables
/// not already present in `overrides`, then overlaying concrete `overrides` on top.
pub fn resolve_env(
    overrides: &HashMap<String, String>,
    scrape: &EnvScrapeConfig,
) -> HashMap<String, String> {
    let mut resolved = HashMap::new();

    let needed: HashSet<&str> = scrape
        .vars
        .iter()
        .map(|s| s.trim())
        .filter(|s| is_valid_env_key(s) && get_override(overrides, s).is_none())
        .collect();

    if !needed.is_empty() {
        if let Some(output) = run_scrape_command(&scrape.command) {
            parse_env_output(&output, &needed, &mut resolved);
        }
    }

    for (key, value) in overrides {
        let key = key.trim();
        if !is_valid_env_key(key) || !is_valid_env_value(value) {
            log::warn!(
                target: crate::LOG_TARGET_CONFIG,
                "Skipping invalid environment override {key:?}"
            );
            continue;
        }
        resolved.insert(key.to_owned(), value.clone());
    }

    resolved
}

/// Resolve the effective `PATH` value using concrete overrides, else scraped `PATH`,
/// else the current process `PATH`.
pub fn resolve_path(
    overrides: &HashMap<String, String>,
    scrape: &EnvScrapeConfig,
) -> Option<OsString> {
    if let Some(path) = get_override(overrides, "PATH") {
        if is_valid_env_value(path) {
            return Some(OsString::from(path));
        }
    }

    if scrape.vars.iter().any(|v| env_key_eq(v.trim(), "PATH")) {
        let mut needed = HashSet::new();
        needed.insert("PATH");
        if let Some(output) = run_scrape_command(&scrape.command) {
            let mut scraped = HashMap::new();
            parse_env_output(&output, &needed, &mut scraped);
            if let Some(path) = scraped.remove("PATH") {
                return Some(OsString::from(path));
            }
        }
    }

    std::env::var_os("PATH")
}

fn parse_env_output(output: &str, needed: &HashSet<&str>, out: &mut HashMap<String, String>) {
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        if !is_valid_env_value(value) {
            continue;
        }
        #[cfg(target_os = "windows")]
        let matched = needed.iter().find(|k| k.eq_ignore_ascii_case(key)).copied();
        #[cfg(not(target_os = "windows"))]
        let matched = needed.get(key).copied();

        if let Some(target_key) = matched {
            out.insert(target_key.to_owned(), value.to_owned());
        }
    }
}

fn run_scrape_command(program: &Program) -> Option<String> {
    let mut cmd = Command::new(program.program());
    cmd.args(program.args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            log::warn!(
                target: crate::LOG_TARGET_CONFIG,
                "Failed to spawn env scrape command {:?}: {err}",
                program.program()
            );
            return None;
        },
    };

    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout.read_to_end(&mut buf).map(|_| buf);
        let _ = tx.send(res);
    });

    let bytes = match rx.recv_timeout(SCRAPE_TIMEOUT) {
        Ok(Ok(buf)) => {
            let _ = child.wait();
            let _ = reader.join();
            buf
        },
        Ok(Err(err)) => {
            log::warn!(
                target: crate::LOG_TARGET_CONFIG,
                "Failed reading env scrape command output: {err}"
            );
            let _ = child.kill();
            let _ = child.wait();
            return None;
        },
        Err(_) => {
            log::warn!(
                target: crate::LOG_TARGET_CONFIG,
                "Env scrape command {:?} timed out after {:?}",
                program.program(),
                SCRAPE_TIMEOUT
            );
            let _ = child.kill();
            let _ = child.wait();
            return None;
        },
    };

    Some(String::from_utf8_lossy(&bytes).into_owned())
}
