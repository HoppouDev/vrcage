//! Running sandboxes, found through `/proc`: each has one `vrcage inner` process.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use procfs::process::{Process, all_processes};

/// The host PID of a running sandbox's `vrcage inner` process.
pub fn find(pid: Option<i32>) -> Result<i32> {
    let exe = std::env::current_exe()?;
    let inners: Vec<i32> = all_processes()?
        .flatten()
        .filter(|p| p.exe().is_ok_and(|e| e == exe))
        .filter(|p| {
            p.cmdline()
                .is_ok_and(|c| c.get(1).is_some_and(|a| a == "inner"))
        })
        .map(|p| p.pid)
        .collect();
    match (pid, inners.as_slice()) {
        (Some(p), list) if list.contains(&p) => Ok(p),
        (Some(p), _) => bail!("{p} is not a running sandbox"),
        (None, [one]) => Ok(*one),
        (None, []) => bail!("no sandbox is running"),
        (None, many) => bail!("several sandboxes are running, pick one with --pid: {many:?}"),
    }
}

/// Every process in the sandbox: the descendants of its init (the inner process's parent).
pub fn members(inner: i32) -> Result<Vec<Process>> {
    let init = Process::new(inner)?.stat()?.ppid;
    let all: Vec<Process> = all_processes()?.flatten().collect();
    let ppid: HashMap<i32, i32> = all
        .iter()
        .filter_map(|p| Some((p.pid, p.stat().ok()?.ppid)))
        .collect();
    let mut tree = HashSet::from([init]);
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
