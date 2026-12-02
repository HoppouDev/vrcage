# vrcage

The CLI binary: starts sessions, supervises them and inspects running sandboxes.

## Modules

- `main.rs`: tracing setup (`RUST_LOG`, default `info`, to stderr) and dispatch.
- `cli.rs`: clap commands.
  `launch`, `steam`, `enter`, `ps`, `probe`, plus the hidden `inner` and `netns-setup`.
- `command.rs`: Steam's `%command%` split at the Steam Linux Runtime entry point, the game part of the command, the Steam root, the no-EAC swap, standalone command assembly and the remembered VRChat Steam launch.
- `session.rs`: the supervisor.
  Takes the prefix lock, creates the private session directory (with `session.json`: app id, host-side X display, mode), starts the services concurrently, spawns pasta, accepts the single relay connection, and stops everything when the game exits, the window closes or a signal arrives.
- `services.rs`: the private pulse server (embedded config, module loading off), gamescope as the private X server, and the monitor mode from `wl_output`.
  Child output goes to `tracing` at debug.
- `netns.rs`: `netns-setup`, pasta's command.
  Blackholes local networks, connects to the relay, places the relay and seccomp fds, execs bwrap.
- `inner.rs`: `inner`, the sandbox's first process.
  Runs the relay's inner half and the game.
- `sessions.rs`: finds running sandboxes through `/proc` and through the supervisors' `session.json` files, and lists their processes.
- `enter.rs`, `ps.rs`: `enter` (via `nsenter`) and `ps` (`--json` for external tools).
- `probe.rs`: `probe`.
  Runs a real sandbox with escape checks in place of the game, then verifies on the host that writes made inside never landed.

## Invariants

- Steam mode re-runs itself under Steam's launch wrapper and reaper, so the supervisor and all its children sit below the reaper.
- The relay socket file is never mounted into the sandbox and is removed as soon as the inner half connects.
- Every child is killed when the supervisor stops; nothing may outlive it.
- `--steam-client` puts bwrap in a Landlock domain scoping signals and abstract unix sockets, which also denies ptrace access (and the `/proc` reads it guards) to host processes.

## Testing

`cargo test -p vrcage` covers command handling.
`vrcage probe` checks the real sandbox and must report all checks passed.
