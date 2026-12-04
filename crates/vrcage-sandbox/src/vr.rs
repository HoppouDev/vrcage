//! VR runtime discovery: what the sandbox needs from the user's OpenXR and OpenVR setup.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// The `vr` config section: where WiVRn and Monado put their IPC socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sockets {
    pub wivrn: PathBuf,
    pub monado: PathBuf,
}

impl Sockets {
    /// Only Monado-style IPC sockets, so no other session socket can be named here.
    pub fn validate(&self) -> Result<()> {
        for (key, p) in [("wivrn", &self.wivrn), ("monado", &self.monado)] {
            let ipc = p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with("comp_ipc"));
            if !p.is_absolute() || !ipc {
                bail!(
                    "vr.{key}: `{}` is not an absolute `*comp_ipc` path",
                    p.display()
                );
            }
        }
        Ok(())
    }
}

/// Read-only paths, runtime sockets and warnings for the configured VR runtimes.
#[derive(Debug, Clone, Default)]
pub struct VrMounts {
    /// Directories and files bound read-only at the same path.
    pub ro: Vec<PathBuf>,
    /// Runtime sockets, each bound read-only as a single file.
    pub sockets: Vec<PathBuf>,
    /// Share the host's `/dev/shm` (SteamVR's client IPC, opt-in).
    pub share_dev_shm: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    WiVRn,
    Monado,
    SteamVR,
    Other,
}

/// Classifies an OpenXR runtime library.
pub fn kind(library: &Path) -> Kind {
    let p = library.to_string_lossy().to_lowercase();
    if p.contains("wivrn") {
        Kind::WiVRn
    } else if p.contains("steamvr") {
        Kind::SteamVR
    } else if p.contains("monado") {
        Kind::Monado
    } else {
        Kind::Other
    }
}

#[derive(Deserialize)]
struct Manifest {
    runtime: Option<ManifestLib>,
    api_layer: Option<ManifestLib>,
}

#[derive(Deserialize)]
struct ManifestLib {
    library_path: PathBuf,
}

/// The library an OpenXR runtime or API layer manifest points at, resolved against
/// the manifest's directory.
pub fn manifest_library(json: &str, manifest_dir: &Path) -> Option<PathBuf> {
    let m: Manifest = serde_json::from_str(json).ok()?;
    let lib = m.runtime.or(m.api_layer)?.library_path;
    Some(if lib.is_absolute() {
        lib
    } else {
        manifest_dir.join(lib)
    })
}

#[derive(Deserialize)]
struct VrPaths {
    #[serde(default)]
    runtime: Vec<PathBuf>,
    #[serde(default)]
    config: Vec<PathBuf>,
}

/// OpenVR runtime and config directories from `openvrpaths.vrpath`.
pub fn vrpaths(json: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    match serde_json::from_str::<VrPaths>(json) {
        Ok(p) => (p.runtime.into_iter().next(), p.config.into_iter().next()),
        Err(_) => (None, None),
    }
}

/// Paths the host already mounts read-only into every sandbox.
fn visible_anyway(p: &Path) -> bool {
    p.starts_with("/usr") || p.starts_with("/etc")
}

impl VrMounts {
    fn ro(&mut self, p: &Path) {
        if p.exists() && !visible_anyway(p) && !self.ro.iter().any(|r| p.starts_with(r)) {
            self.ro.push(p.to_owned());
        }
    }

    /// Binds a manifest and its library's directory (libraries may load siblings).
    fn manifest(&mut self, manifest: &Path) -> Option<PathBuf> {
        let real = manifest.canonicalize().ok()?;
        let lib = manifest_library(&std::fs::read_to_string(&real).ok()?, real.parent()?)?;
        self.ro(&real);
        if let Some(dir) = lib
            .canonicalize()
            .ok()
            .and_then(|l| l.parent().map(Path::to_owned))
        {
            self.ro(&dir);
        }
        Some(lib)
    }
}

/// Reads the active OpenXR runtime, the OpenVR runtime, user OpenXR API layers and
/// Vulkan implicit layers.
pub fn discover(home: &Path, sockets: &Sockets, steamvr_ipc: bool) -> VrMounts {
    let mut m = VrMounts::default();
    let config = home.join(".config");

    // OpenXR runtime.
    let user = config.join("openxr/1/active_runtime.json");
    let system = Path::new("/etc/xdg/openxr/1/active_runtime.json");
    let active = if user.exists() {
        Some(user)
    } else {
        system.exists().then(|| system.to_owned())
    };
    let mut xr_kind = None;
    if let Some(active) = active {
        m.ro(&config.join("openxr"));
        if let Some(lib) = m.manifest(&active) {
            xr_kind = Some(kind(&lib));
        }
    }

    // OpenVR runtime (what Proton's vrclient bridge loads) and its config files.
    let vrpath = config.join("openvr/openvrpaths.vrpath");
    if let Ok(json) = std::fs::read_to_string(&vrpath) {
        m.ro(&config.join("openvr"));
        let (runtime, cfg) = vrpaths(&json);
        if let Some(r) = runtime.and_then(|r| r.canonicalize().ok()) {
            if xr_kind.is_none() {
                xr_kind = Some(kind(&r));
            }
            m.ro(&r);
        }
        if let Some(cfg) = cfg {
            for f in [
                "steamvr.vrsettings",
                "chaperone_info.vrchap",
                "vrchat_bindings",
                "steamapps.vrmanifest",
            ] {
                m.ro(&cfg.join(f));
            }
        }
    }

    // User OpenXR API layers (e.g. capture layers) and Vulkan implicit layers.
    for dir in [
        "openxr/1/api_layers/implicit.d",
        "openxr/1/api_layers/explicit.d",
    ] {
        for base in [home.join(".local/share"), config.clone()] {
            let Ok(entries) = base.join(dir).read_dir() else {
                continue;
            };
            m.ro(&base.join(dir));
            for e in entries.flatten() {
                m.manifest(&e.path());
            }
        }
    }
    m.ro(&home.join(".local/share/vulkan/implicit_layer.d"));

    match xr_kind {
		Some(Kind::WiVRn) => socket(&mut m, &sockets.wivrn, "WiVRn"),
		Some(Kind::Monado) => socket(&mut m, &sockets.monado, "Monado"),
		Some(Kind::SteamVR) if steamvr_ipc => m.share_dev_shm = true,
		Some(Kind::SteamVR) => m.warnings.push(
			"SteamVR is the active runtime; set steamvr_ipc = true to let VRChat reach it (shares the host's /dev/shm)"
				.into(),
		),
		_ => {}
	}
    m
}

fn socket(m: &mut VrMounts, path: &Path, name: &str) {
    use std::os::unix::fs::FileTypeExt;
    if std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        m.sockets.push(path.to_owned());
    } else {
        m.warnings.push(format!(
            "{name} is the active runtime but isn't running; start it before VRChat for VR"
        ));
    }
}

#[test]
fn parses_manifests_and_vrpaths() {
    let rt = r#"{"file_format_version":"1.0.0","runtime":{"name":"Monado","library_path":"/usr/lib64/wivrn/libopenxr_wivrn.so"}}"#;
    let lib = manifest_library(rt, Path::new("/usr/share/openxr/1")).unwrap();
    assert_eq!(kind(&lib), Kind::WiVRn);
    let layer = r#"{"file_format_version":"1.0.0","api_layer":{"name":"XR_APILAYER_x","library_path":"libx.so"}}"#;
    assert_eq!(
        manifest_library(layer, Path::new("/opt/x")).unwrap(),
        Path::new("/opt/x/libx.so")
    );
    let (runtime, config) =
        vrpaths(r#"{"config":["/s/config"],"runtime":["/opt/xrizer"],"version":1}"#);
    assert_eq!(runtime.unwrap(), Path::new("/opt/xrizer"));
    assert_eq!(config.unwrap(), Path::new("/s/config"));
    assert_eq!(
        kind(Path::new(
            "/s/steamapps/common/SteamVR/bin/linux64/vrclient.so"
        )),
        Kind::SteamVR
    );
}
