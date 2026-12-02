//! `vrcage ps`: the processes in a sandbox with their host and sandbox PIDs.

use anyhow::Result;

use crate::sessions;

pub fn run(pid: Option<i32>, json: bool) -> Result<()> {
    if json {
        let list = sessions::supervisors()?
            .into_iter()
            .map(|(supervisor, session)| session_json(supervisor, session))
            .collect::<Result<Vec<_>>>()?;
        println!("{}", serde_json::Value::Array(list));
        return Ok(());
    }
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

/// `--json`: a session and every process its supervisor owns; `pids` is the NSpid chain,
/// host first, so a tool can match PIDs the game reports from inside (such as X's
/// `_NET_WM_PID`).
fn session_json(supervisor: i32, session: sessions::Session) -> Result<serde_json::Value> {
    let processes: Vec<_> = sessions::descendants(supervisor)?
        .iter()
        .map(|p| {
            serde_json::json!({
                "pids": p.status().ok().and_then(|s| s.nspid).unwrap_or_else(|| vec![p.pid]),
                "command": p.cmdline().unwrap_or_default(),
            })
        })
        .collect();
    Ok(serde_json::json!({
        "supervisor": supervisor,
        "session": session,
        "processes": processes,
    }))
}
