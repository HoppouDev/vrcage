# VRCage

VRCage is a sandbox for running VRChat on Linux with minimum possible exposure to your system.

## Dependencies

Arch Linux packages:

```sh
sudo pacman -S --needed bubblewrap passt gamescope pipewire pipewire-pulse python iproute2 procps-ng steam
```

| Package | Purpose |
| --- | --- |
| `bubblewrap` | The sandbox; 0.11 or newer for `--overlay-src` and `--tmp-overlay`. |
| `passt` | `pasta`: the sandbox's own network namespace, OSC port forwards, `--outbound-if4`/`--outbound-if6`. |
| `gamescope` | Private X server for Wine at the monitor's resolution and refresh rate, so the game never sees the session's X server. |
| `pipewire`, `pipewire-pulse` | Private PipeWire-Pulse instance per launch with module loading disabled. |
| `python` | The OSCQuery relay (standard library only). |
| `iproute2` | `ip route` finds the default-route interface that pasta binds outbound traffic to. |
| `procps-ng` | `pgrep`/`pkill` for the launch watcher and stale-file cleanup. |
| `steam` | Installs VRChat, its Proton prefix, a Proton build and Steam Linux Runtime 4 (`SteamLinuxRuntime_4`, downloaded through Steam). |

The kernel must provide `/dev/ntsync` (`linux` 6.14 or newer): without it Unity's garbage collector crashes under Proton 11.
`bash`, `coreutils`, `gawk`, `sed` and `util-linux` (`nsenter`, for debugging) come with every Arch install.
`gamemode` is optional: `gamemoderun` may wrap the launch, but its library is kept out of the sandbox.

### Desktop independence

VRCage must work on any Wayland compositor (KDE Plasma, GNOME, Sway, Hyprland and others).
Do not depend on desktop-specific tools such as `kscreen-doctor`, `gnome-randr` or `wlr-randr`.
Read the monitor's resolution and refresh rate from the compositor's `wl_output` (and `xdg-output`) protocol through the session's Wayland socket, using the highest-refresh output; fall back to 1920x1080 at 60 Hz.

### Proton

Use whatever Proton the launch names: in Steam mode, the compatibility tool Steam selected; in standalone mode, a configurable path (any Steam-installed Proton or one under `compatibilitytools.d`).
Mount that Proton read-only.
Proton must be 11 or newer for ntsync.

### VR runtimes

VRCage must not depend on a specific VR runtime.
It reads the user's active runtimes and passes into the sandbox only what that runtime needs:

- OpenXR: the runtime named by `~/.config/openxr/1/active_runtime.json` (or `/etc/xdg/openxr/1/active_runtime.json`).
- OpenVR: the runtime listed in `~/.config/openvr/openvrpaths.vrpath`, which Proton's `vrclient` bridge loads.

Supported setups, none of them required:

| Setup | OpenVR runtime | OpenXR runtime | What the sandbox needs |
| --- | --- | --- | --- |
| SteamVR | SteamVR (`steamapps/common/SteamVR`) | SteamVR | SteamVR's install read-only and SteamVR's client IPC to `vrserver` on the host. |
| WiVRn | `xrizer` or OpenComposite | WiVRn | WiVRn's `$XDG_RUNTIME_DIR/wivrn/comp_ipc` socket, read-only, and the OpenVR translation layer read-only. |
| Monado | `xrizer` or OpenComposite | Monado | Monado's `$XDG_RUNTIME_DIR/monado_comp_ipc` socket, read-only, and the OpenVR translation layer read-only. |

Without a configured runtime VRChat runs in desktop mode.
Proton only sets up OpenVR when `SteamGameId` is set, so set it inside the sandbox even though the Steam client is never loaded there.
Mount runtime sockets as single files, never their directories, so the game cannot replace a socket that host VR apps also use.
SteamVR's IPC uses shared memory and process IDs across the sandbox boundary: verify which paths and namespaces it needs before sharing anything, and document any isolation it costs.
