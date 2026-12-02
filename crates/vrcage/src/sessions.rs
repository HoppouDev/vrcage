//! Running sandboxes, found through `/proc` (each default-mode sandbox has one `vrcage inner`
//! process) and through their supervisors' session files.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail};
use procfs::process::{Process, all_processes};
use serde::{Deserialize, Serialize};

/// The supervisor's description of its session, in its session directory.
pub const SESSION_FILE: &str = "session.json";

#[derive(Serialize, Deserialize)]
pub struct Session {
    pub app_id: String,
    /// gamescope's X display as the host sees it (where the game's window is).
    pub display: String,
    pub steam_client: bool,
}

/// The host PID of a running sandbox's `vrcage inner` process.
pub fn find(pid: Option<i32>) -> Result<i32> {
    let inners = all()?;
    match (pid, inners.as_slice()) {
        (Some(p), list) if list.contains(&p) => Ok(p),
        (Some(p), _) => bail!("{p} is not a running sandbox"),
        (None, [one]) => Ok(*one),
        (None, []) => bail!("no sandbox is running"),
        (None, many) => bail!("several sandboxes are running, pick one with --pid: {many:?}"),
    }
}

/// The host PIDs of every running sandbox's `vrcage inner` process.
pub fn all() -> Result<Vec<i32>> {
    let exe = std::env::current_exe()?;
    Ok(all_processes()?
        .flatten()
        .filter(|p| p.exe().is_ok_and(|e| e == exe))
        .filter(|p| {
            p.cmdline()
                .is_ok_and(|c| c.get(1).is_some_and(|a| a == "inner"))
        })
        .map(|p| p.pid)
        .collect())
}

/// Every process in the sandbox: the descendants of its init (the inner process's parent).
pub fn members(inner: i32) -> Result<Vec<Process>> {
    descendants(Process::new(inner)?.stat()?.ppid)
}

/// `root` and every process below it.
pub fn descendants(root: i32) -> Result<Vec<Process>> {
    let all: Vec<Process> = all_processes()?.flatten().collect();
    let ppid: HashMap<i32, i32> = all
        .iter()
        .filter_map(|p| Some((p.pid, p.stat().ok()?.ppid)))
        .collect();
    let mut tree = HashSet::from([root]);
    loop {
        let before = tree.len();
        tree.extend(
            ppid.iter()
                .filter(|(_, pp)| tree.contains(pp))
                .map(|(p, _)| *p)
                .collect::<Vec<_>>(),
        );
        if tree.len() == before {
            break;
        }
    }
    Ok(all.into_iter().filter(|p| tree.contains(&p.pid)).collect())
}

/// Every running session's supervisor PID and session file, from the session directories
/// (`--steam-client` sessions have no `vrcage inner`).
pub fn supervisors() -> Result<Vec<(i32, Session)>> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    let mut list = vec![];
    for e in std::fs::read_dir(runtime_dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("vrcage-").and_then(|p| p.parse().ok()) else {
            continue;
        };
        // Leftovers of killed sessions stay until the next session starts.
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        if let Ok(bytes) = std::fs::read(e.path().join(SESSION_FILE)) {
            list.push((pid, serde_json::from_slice(&bytes)?));
        }
    }
    Ok(list)
}
