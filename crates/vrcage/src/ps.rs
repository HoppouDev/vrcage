//! `vrcage ps`: the processes in a sandbox with their host and sandbox PIDs.

use anyhow::Result;

use crate::sessions;

pub fn run(pid: Option<i32>) -> Result<()> {
    let inner = sessions::find(pid)?;
    println!("{:>8}  {:<14}  COMMAND", "HOST PID", "SANDBOX PIDS");
    for p in sessions::members(inner)? {
        let nspid = p
            .status()
            .ok()
            .and_then(|s| s.nspid)
            .map(|ids| {
                ids.iter()
                    .skip(1)
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let cmd = p.cmdline().map(|c| c.join(" ")).unwrap_or_default();
        println!(
            "{:>8}  {:<14}  {}",
            p.pid,
            nspid,
            cmd.chars().take(100).collect::<String>()
        );
    }
    Ok(())
}
