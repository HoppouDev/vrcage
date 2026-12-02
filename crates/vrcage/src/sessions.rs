//! Running sandboxes, found through `/proc`: each has one `vrcage inner` process.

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
    let parent = |p: &Process| p.stat().map(|s| s.ppid).unwrap_or(0);
    let mut tree = vec![init];
    let mut i = 0;
    while i < tree.len() {
        let pid = tree[i];
        tree.extend(all.iter().filter(|p| parent(p) == pid).map(|p| p.pid));
        i += 1;
    }
    Ok(all.into_iter().filter(|p| tree.contains(&p.pid)).collect())
}
