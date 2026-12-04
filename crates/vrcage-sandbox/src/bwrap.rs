//! bubblewrap arguments: the sandbox's whole view of the system.

use std::ffi::OsString;
use std::path::Path;

use crate::{Facts, SECCOMP_FD, gpu};

/// Arguments for `bwrap`, up to (not including) `--` and the command.
pub fn args(f: &Facts) -> Vec<OsString> {
    let mut a = Args::default();
    let rt = &f.runtime_dir;

    if f.steam_client {
        // Everything but the PID namespace: the Steam client tracks the game by PID.
        a.raw([
            "--unshare-user",
            "--unshare-ipc",
            "--unshare-uts",
            "--unshare-cgroup-try",
        ]);
    } else {
        a.raw(["--unshare-all", "--share-net"]); // the network namespace is pasta's
    }
    a.raw(["--die-with-parent", "--new-session", "--clearenv"]);
    a.pair("--seccomp", SECCOMP_FD.to_string());
    for (k, v) in &f.env {
        a.raw(["--setenv"]);
        a.raw([k.as_str(), v.as_str()]);
    }

    // Base system, read-only; everything personal is an empty tmpfs.
    a.same("--ro-bind", "/usr");
    a.same("--ro-bind", "/etc");
    for (link, target) in [
        ("/bin", "usr/bin"),
        ("/sbin", "usr/bin"),
        ("/lib", "usr/lib"),
        ("/lib64", "usr/lib"),
    ] {
        a.raw(["--symlink", target, link]);
    }
    a.pair("--proc", "/proc");
    a.pair("--dir", "/sys");
    a.pair("--dev", "/dev");
    a.same("--dev-bind", "/dev/dri");
    // Proton syncs Wine threads through ntsync; without it Unity's GC crashes.
    a.same("--dev-bind-try", "/dev/ntsync");
    a.pair("--tmpfs", "/tmp");
    a.pair("--tmpfs", "/home");
    a.path("--dir", &f.home);
    a.pair("--tmpfs", "/run");
    a.path("--dir", rt);
    a.raw(["--chmod", "0700"]);
    a.path_arg(rt);
    a.args
        .extend(gpu::sysfs_args(&f.gpu).into_iter().map(OsString::from));

    // Private servers, mounted where clients look for them.
    a.bind("--ro-bind", &f.pulse_socket, &rt.join("pulse/native"));
    let x_target = format!("/tmp/.X11-unix/X{}", f.x_display);
    a.bind("--ro-bind", &f.x_socket, Path::new(&x_target));

    // VR: runtime sockets as single files, so the game can't swap in its own.
    for p in &f.vr.ro {
        a.same_path("--ro-bind-try", p);
    }
    for s in &f.vr.sockets {
        a.same_path("--ro-bind", s);
    }
    if f.vr.share_dev_shm {
        a.same("--dev-bind", "/dev/shm");
    }

    if f.steam_client {
        // The Steam client library, its pipe and pid files, and the shared memory its
        // IPC runs over.
        for p in ["linux32", "linux64"] {
            a.same_path("--ro-bind-try", &f.steam.root.join(p));
        }
        for p in ["steam.pipe", "steam.pid", "registry.vdf"] {
            a.same_path("--ro-bind-try", &f.home.join(".steam").join(p));
        }
        if !f.vr.share_dev_shm {
            a.same("--dev-bind", "/dev/shm");
        }
    }

    // Steam: links recreated, runtime parts read-only, the Steam client only on request.
    for (target, link) in &f.steam_links {
        a.bind("--symlink", target, link);
    }
    for p in &f.steam.runtime_parts {
        a.same_path("--ro-bind-try", p);
    }
    if let Some(p) = &f.proton {
        a.same_path("--ro-bind", p);
    }
    // Steam runs the runtime unsandboxed for other games, and writes to the game files
    // would persist into later launches: both get a throwaway layer.
    a.overlay(&f.runtime);
    a.overlay(&f.steam.game);
    // Steam downloads Workshop items; the game only reads them.
    a.same_path("--ro-bind-try", &f.steam.workshop);
    a.same_path("--bind", &f.steam.compat);
    a.bind("--bind", &f.shader_cache, &f.steam.shader_cache);
    a.same_path("--ro-bind", &f.exe);
    for (src, dst) in &f.shares {
        a.bind("--bind", src, dst);
    }
    a.args
}

#[derive(Default)]
struct Args {
    args: Vec<OsString>,
}

impl Args {
    fn raw<const N: usize>(&mut self, items: [&str; N]) {
        self.args.extend(items.map(OsString::from));
    }
    fn pair(&mut self, flag: &str, v: impl Into<OsString>) {
        self.args.extend([flag.into(), v.into()]);
    }
    fn path_arg(&mut self, p: &Path) {
        self.args.push(p.into());
    }
    fn path(&mut self, flag: &str, p: &Path) {
        self.args.extend([flag.into(), p.into()]);
    }
    fn same(&mut self, flag: &str, p: &str) {
        self.raw([flag, p, p]);
    }
    fn same_path(&mut self, flag: &str, p: &Path) {
        self.bind(flag, p, p);
    }
    fn bind(&mut self, flag: &str, src: &Path, dst: &Path) {
        self.args.extend([flag.into(), src.into(), dst.into()]);
    }
    fn overlay(&mut self, p: &Path) {
        self.args.extend([
            "--overlay-src".into(),
            p.into(),
            "--tmp-overlay".into(),
            p.into(),
        ]);
    }
}

#[cfg(test)]
fn facts() -> Facts {
    use crate::{paths::SteamPaths, vr::VrMounts};
    let s = |p: &str| std::path::PathBuf::from(p);
    Facts {
        home: s("/home/u"),
        runtime_dir: s("/run/user/1000"),
        steam: SteamPaths {
            root: s("/home/u/.local/share/Steam"),
            compat: s("/home/u/.local/share/Steam/steamapps/compatdata/438100"),
            game: s("/home/u/.local/share/Steam/steamapps/common/VRChat"),
            shader_cache: s("/home/u/.local/share/Steam/steamapps/shadercache/438100"),
            workshop: s("/home/u/.local/share/Steam/steamapps/workshop/content/438100"),
            runtime_parts: vec![s("/home/u/.local/share/Steam/steamrt64")],
        },
        runtime: s("/home/u/.local/share/Steam/steamapps/common/SteamLinuxRuntime_4"),
        proton: Some(s("/usr/share/steam/compatibilitytools.d/proton")),
        exe: s("/home/u/.cargo/bin/vrcage"),
        steam_links: vec![(s("/home/u/.local/share/Steam"), s("/home/u/.steam/root"))],
        gpu: vec![],
        vr: VrMounts {
            sockets: vec![s("/run/user/1000/wivrn/comp_ipc")],
            ..Default::default()
        },
        pulse_socket: s("/run/user/1000/vrcage-pulse-1.sock"),
        x_socket: s("/tmp/.X11-unix/X3"),
        x_display: 0,
        shader_cache: s("/home/u/.local/share/vrcage/shadercache"),
        shares: vec![],
        env: vec![("HOME".into(), "/home/u".into())],
        steam_client: false,
    }
}

#[test]
fn security_invariants() {
    let args: Vec<String> = args(&facts())
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let has = |s: &str| args.iter().any(|a| a == s);
    for flag in [
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--seccomp",
    ] {
        assert!(has(flag), "missing {flag}");
    }
    let steam = "/home/u/.local/share/Steam";
    for forbidden in [
        "linux32",
        "linux64",
        "config",
        "userdata",
        "registry.vdf",
        "steam.pipe",
        "GameOverlayRenderer64.dll",
    ] {
        assert!(!has(&format!("{steam}/{forbidden}")), "{forbidden} mounted");
        assert!(
            !has(&format!("/home/u/.steam/{forbidden}")),
            "{forbidden} mounted"
        );
    }
    // Never the session's runtime dir, display servers or pulse server.
    let mounted = |p: &str| args.windows(2).any(|w| w[0].contains("bind") && w[1] == p);
    assert!(!mounted("/run/user/1000"));
    assert!(!mounted("/run/user/1000/pulse/native"));
    assert!(!mounted("/tmp/.X11-unix/X0") && !mounted("/tmp/.X11-unix"));
    assert!(!args.iter().any(|a| a.contains("wayland")));
    // The VR socket is a file bind, not its directory.
    assert!(mounted("/run/user/1000/wivrn/comp_ipc") && !mounted("/run/user/1000/wivrn"));
    // Workshop items are read-only.
    let workshop = "/home/u/.local/share/Steam/steamapps/workshop/content/438100";
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--ro-bind-try" && w[1] == workshop)
    );
    assert!(
        !args
            .windows(2)
            .any(|w| w[0] == "--bind" && w[1] == workshop)
    );
    // The runtime and game folders are overlays, never writable binds.
    assert!(
        !args
            .windows(2)
            .any(|w| w[0] == "--bind" && w[1].ends_with("SteamLinuxRuntime_4"))
    );
    assert!(
        !args
            .windows(2)
            .any(|w| w[0] == "--bind" && w[1].ends_with("common/VRChat"))
    );
}

#[test]
fn steam_client_mode_shares_only_what_the_client_needs() {
    let mut f = facts();
    f.steam_client = true;
    let args: Vec<String> = args(&f)
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let has = |s: &str| args.iter().any(|a| a == s);
    assert!(!has("--unshare-all") && !has("--unshare-pid"));
    assert!(has("--unshare-user") && has("--clearenv") && has("--seccomp"));
    assert!(has("/home/u/.local/share/Steam/linux64") && has("/home/u/.steam/steam.pipe"));
    assert!(has("/dev/shm"));
    // Still never the Steam client's config, login or user data.
    for forbidden in ["config", "userdata", "steam.token"] {
        assert!(
            !args.iter().any(|a| a.ends_with(forbidden)),
            "{forbidden} mounted"
        );
    }
}
