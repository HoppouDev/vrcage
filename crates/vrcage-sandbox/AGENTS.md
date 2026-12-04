# vrcage-sandbox

What the sandbox sees.
Each module owns its config section type and its validation (`paths::Steam`, `net::Network`, `vr::Sockets`).
Discovery reads the filesystem; everything else turns a `Facts` struct into bubblewrap and pasta arguments without side effects, so the security invariants are unit-testable.
The crate is synchronous.

## Modules

- `lib.rs`: `Facts`, the app id and the fixed fd numbers for the relay socket and the seccomp program.
- `paths.rs`: Steam root, prefix, game and shader cache locations; the Steam runtime parts the sandbox may see; share checks; `~/.steam` symlinks.
- `bwrap.rs`: the bwrap argument list.
- `env.rs`: the sandbox environment (allowlist plus fixed settings).
- `gpu.rs`: GPU device nodes and the sysfs entries Mesa needs.
- `net.rs`: pasta arguments, default-route interfaces and the local-network blackhole plan.
- `vr.rs`: OpenXR and OpenVR runtime discovery, API layers and runtime sockets.
- `seccomp.rs`: the hand-written deny-list BPF program (x86_64 and i386).

## Invariants

- bwrap always gets `--die-with-parent`, `--new-session`, `--clearenv` and `--seccomp`, and `--unshare-all` unless `Facts::steam_client` (which keeps the host's PID and network namespaces).
- Mount the Steam client (`linux32`, `linux64`, its pipe and pid files, `registry.vdf`) and the host's `/dev/shm` only with `Facts::steam_client`; never `config.vdf`, `userdata` or the overlay.
- Never mount the session's runtime directory, Wayland or X server, or pulse server; the game only gets gamescope's X server.
- The Steam Linux Runtime and game directories sit behind throwaway overlays; the game's Workshop downloads are read-only.
- VR runtime sockets are single-file binds of unix sockets named `*comp_ipc`.
- Shares never overlap kernel interfaces, the runtime directory, X sockets or Steam client data; runtime parts are never Steam client or user data.

## Testing

`cargo test -p vrcage-sandbox` runs the unit tests, including `bwrap::security_invariants`.
`cargo test -p vrcage-sandbox -- --ignored` also checks the seccomp program against the kernel (needs bubblewrap and python3).
