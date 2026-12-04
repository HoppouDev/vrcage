# vrcage

The CLI binary: starts sessions, supervises them and inspects running sandboxes.

## Modules

- `main.rs`: tracing setup (`RUST_LOG`, default `info`, to stderr) and dispatch.
- `cli.rs`: clap commands, including the hidden `inner` and `netns-setup`.
- `dirs.rs`: home, runtime, config and state directories, and Steam's install root.
- `config/`: `default.hcl`, the user's files, their merge (`load.rs`), `Config` and the per-game `Profile`.
  Section types live with the code that uses them (`Timeouts` and `Gamescope` in `session/`, the rest in the other crates).
- `game.rs`: Steam's `%command%` split at the Steam Linux Runtime entry point, the no-EAC swap, standalone command assembly and the remembered VRChat Steam launch.
- `cmd/`: one module per user command (`launch`, `steam`, `probe`, `config`, `enter`, `ps`).
  `running.rs` finds running sandboxes through `/proc`; `probe.rs` also holds the checks that run inside the sandbox.
- `session/`: the supervisor and the process chain it starts.
  - `mod.rs`: takes the prefix lock and the private session directory, starts the services and the sandbox, and stops everything when the game exits, the window closes or a signal arrives.
  - `services.rs`, `monitor.rs`: the private pulse server (module loading off) and gamescope as the private X server, at the monitor's mode from `wl_output`.
  - `sandbox.rs`, `landlock.rs`: pasta and the relay's host half, or bwrap alone in a Landlock domain for `steam_client`.
  - `netns.rs`: `netns-setup`, pasta's command: blackholes local networks, places the relay and seccomp fds, execs bwrap.
  - `inner.rs`: `inner`, the sandbox's first process: the relay's inner half and the game.

## Invariants

- Steam mode re-runs itself under Steam's launch wrapper and reaper, so the supervisor and all its children sit below the reaper.
- The relay socket file is never mounted into the sandbox and is removed as soon as the inner half connects.
- Every child is killed when the supervisor stops; nothing may outlive it.
- Config loads only on the host; `inner` and `netns-setup` get their sections as JSON arguments.
- `steam_client` puts bwrap in a Landlock domain scoping signals and abstract unix sockets, which also denies ptrace access (and the `/proc` reads it guards) to host processes.

## Testing

`cargo test -p vrcage` covers command handling and the configuration.
`vrcage probe` checks the real sandbox and must report all checks passed.
