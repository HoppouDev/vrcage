# VRCage

VRCage is a sandbox for running VRChat on Linux with minimum possible exposure to your system.

## Usage

```sh
vrcage launch [-- --no-vr]           # without Steam
vrcage steam %command%               # as a game's Steam launch option (VRChat or any other)
vrcage probe                         # check that nothing escapes
vrcage ps | vrcage enter [--game]    # inspect a running sandbox
vrcage config [APP_ID]               # print the merged configuration
```

## Configuration

Settings live in `$XDG_CONFIG_HOME/vrcage/*.hcl` (default `~/.config/vrcage`), merged in name order over the built-in [`default.hcl`](crates/vrcage/src/config/default.hcl), which lists every key.
Blocks merge key by key; any other value set later replaces the earlier one, lists included.
A game gets `defaults` with its `game "<app id>"` block merged over; the supervisor logs the app id.
Values can use `home`, `runtime_dir` and `env` (the host environment).

```hcl
game "620" {
  steam_client = true
  share        = ["${home}/Videos"]
  env          = { DXVK_HUD = "fps" }
}
```

Steam hides VRCage's errors: check edits with `vrcage config`.
Settings that would break an invariant are refused: shares overlapping kernel interfaces, the runtime directory or Steam client data, Steam client directories as runtime parts, VR sockets not named `*comp_ipc`.

## Crates

- [`crates/vrcage`](crates/vrcage/AGENTS.md): the CLI, the session supervisor, host services and diagnostics.
- [`crates/vrcage-sandbox`](crates/vrcage-sandbox/AGENTS.md): what the sandbox sees, as pure bubblewrap and pasta arguments.
- [`crates/vrcage-relay`](crates/vrcage-relay/AGENTS.md): the OSCQuery and OSC bridge between the sandbox and the host.

## How a session works

The supervisor (`vrcage launch`, or `vrcage steam` running under Steam's reaper) owns every process of a session: a private audio server, gamescope as a private X server, the relay's host half and pasta. pasta gives the sandbox its own network namespace and runs `vrcage netns-setup`, which blackholes the local network, hands bwrap the relay connection and a seccomp filter as file descriptors, and execs bwrap.
Inside, `vrcage inner` runs the relay's inner half and the Steam Linux Runtime, Proton and VRChat.
When the game exits or its window closes, the supervisor stops everything, so nothing outlives a session and Steam returns to PLAY.

## Invariants

- Never load or reach the Steam client inside the sandbox: its IPC breaks across the PID namespace and aborts the game.
  Wine's Steam client DLLs are disabled and VRChat logs in with its cached session.
- Never mount the session's runtime directory, Wayland or X server, pulse server or D-Bus.
  The sandbox gets private servers instead.
- Mount runtime sockets as single files, never their directories.
- Never trust the relay's inner half.
- Nothing a session starts may outlive the supervisor.
- Docs and comments describe VRCage on its own terms and use named constants rather than literal port numbers.

## Dependencies

Arch Linux packages:

```sh
sudo pacman -S --needed bubblewrap passt gamescope pipewire pipewire-pulse steam
```

| Package | Purpose |
| --- | --- |
| `bubblewrap` | The sandbox; 0.11 or newer for `--overlay-src` and `--tmp-overlay`. |
| `passt` | `pasta`: the sandbox's own network namespace with NAT only, outbound traffic bound to the default-route interfaces. |
| `gamescope` | Private X server for Wine at the monitor's resolution and refresh rate, so the game never sees the session's X server. |
| `pipewire`, `pipewire-pulse` | Private pulse server per session with module loading disabled. |
| `steam` | Installs VRChat, its Proton prefix, a Proton build and Steam Linux Runtime 4 (`SteamLinuxRuntime_4`, downloaded through Steam). |

The kernel must provide `/dev/ntsync` (`linux` 6.14 or newer): without it Unity's garbage collector crashes under Proton 11.
`iproute2` (`ip`, for the local-network blackholes) and `util-linux` (`nsenter`, for `vrcage enter`) come with every Arch install.
`gamemode` is optional: `gamemoderun` may wrap the launch.

### Desktop independence

VRCage works on any Wayland compositor.
The monitor's resolution and refresh rate come from the compositor's `wl_output` protocol (the highest-refresh current mode), falling back to 1920x1080 at 60 Hz.
No desktop-specific tools.

### Proton

In Steam mode VRCage uses the Proton Steam selected and remembers it (`$XDG_STATE_HOME/vrcage/steam.json`); standalone launches reuse it, or the config's `proton`.
Proton is mounted read-only and must be 11 or newer for ntsync.

### VR runtimes

VRCage reads the active runtimes and passes in only what they need:

- OpenXR: `~/.config/openxr/1/active_runtime.json` (or `/etc/xdg/openxr/1/active_runtime.json`).
- OpenVR: `~/.config/openvr/openvrpaths.vrpath`, which Proton's `vrclient` bridge loads.
- User OpenXR API layers (`~/.local/share/openxr/1/api_layers`, `~/.config/openxr/1/api_layers`), manifests and libraries read-only.

| Setup | What the sandbox gets |
| --- | --- |
| WiVRn | `$XDG_RUNTIME_DIR/wivrn/comp_ipc` as a read-only file, the OpenVR translation layer read-only. |
| Monado | `$XDG_RUNTIME_DIR/monado_comp_ipc` as a read-only file, the OpenVR translation layer read-only. |
| SteamVR | Its install read-only; with `steamvr_ipc` also the host's `/dev/shm` (experimental, untested on hardware). |

VR sessions are games with `vr = true`, VRChat by default; other games get no VR runtime at all.
Without a configured runtime VRChat runs in desktop mode; a configured runtime that isn't running produces a warning.
Proton only sets up OpenVR when `SteamGameId` is set, so it is set inside the sandbox.

## Other Steam games

`vrcage steam %command%` works for any game Steam runs through the Steam Linux Runtime (Proton games and native games using a runtime).
The app id comes from Steam (`SteamAppId`, or the reaper's `AppId=`), the install directory from `STEAM_COMPAT_INSTALL_PATH`.
Each game gets its own prefix lock, overlay, private shader cache and read-only Workshop downloads; non-VRChat games start gamescope fullscreen.
VR runtimes (and the OpenXR runtime import into the Steam Linux Runtime) go only to VRChat, or to other games with `vr = true`: in a non-VR game DXVK would also request the runtime's Vulkan extensions and can fail to create its device.
`vrcage launch` and `vrcage probe` stay VRChat-specific.

Games that need the Steam client (Steam DRM, `SteamAPI_Init` checks) only start with `steam_client` (below).
Native games that Steam starts without the Steam Linux Runtime are refused rather than run unsandboxed.

## Steam client (`steam_client`)

Opt-in, for Steam login, achievements, overlay-free Steam API use and Steam DRM: `steam_client = true` in the game's block.
The Steam client tracks games by PID, so this mode gives up isolation:

- The sandbox shares the host's PID namespace and `/proc`: the game can list your processes and their command lines.
  A Landlock domain (Landlock ABI 6, Linux 6.12 or newer) denies it everything else there (`root`, `cwd`, `environ`, `fd` links, `maps`, `mem`), signals to outside processes and abstract unix sockets outside the sandbox; without Landlock a warning says so.
- It shares the host's `/dev/shm` and network namespace (pasta always adds a PID namespace, so it is skipped), with no local-network blackholes or OSC relay; VRChat reaches OSC apps directly.
- The Steam client library, its pipe and pid files and `registry.vdf` are mounted read-only; Steam's config, login and user data still are not.
- The private X server gets a display number no host X server uses: the host's abstract X sockets are in reach but denied by Landlock, and X clients only fall back to the mounted socket file when no abstract socket answers.

Everything else stays: the filesystem view, seccomp, the environment allowlist, the private audio and X servers and the throwaway overlays.
`vrcage probe` checks the default mode only.

## Known limits

- The sandbox can create nested user namespaces (pressure-vessel needs them); with the GPU driver and ntsync that is the kernel surface left open.
  A seccomp filter removes the most exploited interfaces.
- Local-network isolation keeps the default gateway reachable, since it is usually also the DNS server.
- A host DNS resolver on loopback (such as systemd-resolved's stub) is unreachable from the sandbox.
- `vrchat_osc` binds proxies on all interfaces, as VRChat itself does.
