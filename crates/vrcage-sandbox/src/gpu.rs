//! GPU device nodes and the few sysfs entries Mesa/libdrm need to find them.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct GpuNode {
    /// Node name, e.g. `renderD128`.
    pub name: String,
    /// `major:minor`, e.g. `226:128`.
    pub devnum: String,
    /// Target of `/sys/dev/char/<devnum>`, relative (`../../devices/.../drm/renderD128`).
    pub char_link: PathBuf,
    /// The PCI device directory the node belongs to.
    pub device_dir: PathBuf,
}

/// Reads `/dev/dri` and sysfs.
pub fn discover() -> Vec<GpuNode> {
    let Ok(dir) = Path::new("/dev/dri").read_dir() else {
        return Vec::new();
    };
    let mut nodes: Vec<_> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("card") || name.starts_with("renderD")) {
                return None;
            }
            let rdev = e.metadata().ok()?.rdev();
            let devnum = format!(
                "{}:{}",
                nix::sys::stat::major(rdev),
                nix::sys::stat::minor(rdev)
            );
            let link = Path::new("/sys/dev/char").join(&devnum);
            Some(GpuNode {
                char_link: link.read_link().ok()?,
                device_dir: link.join("device").canonicalize().ok()?,
                devnum,
                name,
            })
        })
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes
}

/// bwrap arguments: each device directory read-only, plus the `/sys/dev/char` and
/// `/sys/class/drm` links pointing into it.
pub fn sysfs_args(nodes: &[GpuNode]) -> Vec<String> {
    let mut args = Vec::new();
    for n in nodes {
        let dev = n.device_dir.display().to_string();
        let target = n.char_link.display().to_string();
        let class_target = format!("../../{}", target.trim_start_matches("../../"));
        args.extend([
            "--ro-bind".into(),
            dev.clone(),
            dev,
            "--symlink".into(),
            target,
            format!("/sys/dev/char/{}", n.devnum),
            "--symlink".into(),
            class_target,
            format!("/sys/class/drm/{}", n.name),
        ]);
    }
    args
}

#[test]
fn sysfs_links_point_into_the_bound_device() {
    let node = GpuNode {
        name: "renderD128".into(),
        devnum: "226:128".into(),
        char_link: "../../devices/pci0000:00/0000:01:00.0/drm/renderD128".into(),
        device_dir: "/sys/devices/pci0000:00/0000:01:00.0".into(),
    };
    let args = sysfs_args(&[node]);
    assert_eq!(args[1], "/sys/devices/pci0000:00/0000:01:00.0");
    assert_eq!(
        args[4],
        "../../devices/pci0000:00/0000:01:00.0/drm/renderD128"
    );
    assert_eq!(args[5], "/sys/dev/char/226:128");
    assert_eq!(
        args[7],
        "../../devices/pci0000:00/0000:01:00.0/drm/renderD128"
    );
    assert_eq!(args[8], "/sys/class/drm/renderD128");
}
