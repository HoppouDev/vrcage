//! The sandbox environment: an allowlist of host variables plus fixed settings.

use std::path::Path;

/// Host variables passed through, by exact name or `PREFIX*`.
const ALLOW: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "SHELL",
    "TERM",
    "LANG",
    "LANGUAGE",
    "LC_*",
    "TZ",
    "XDG_RUNTIME_DIR",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_DIRS",
    "XDG_CONFIG_DIRS",
    "STEAM_COMPAT_*",
    "STEAM_RUNTIME*",
    "PRESSURE_VESSEL_*",
    "SRT_*",
    "PROTON_*",
    "WINE*",
    "DXVK_*",
    "VKD3D_*",
    "VK_*",
    "MESA_*",
    "RADV_*",
    "AMD_*",
    "__GL*",
    "LIBGL_*",
    "SDL_*",
    "XRIZER_*",
    "XR_*",
    "OXR_*",
    "LSFGVK_*",
    "MANGOHUD*",
    "ENABLE_VKBASALT",
];

/// Without `steam_client`, Wine must not load its Steam client bridge: the Steam client
/// is unreachable from the sandbox (its IPC breaks across the PID namespace and aborts
/// the game).
const NO_STEAM_CLIENT: &str = "steamclient64,steamclient,lsteamclient=d";

fn allowed(name: &str, extra: &[String]) -> bool {
    let extra = extra.iter().map(String::as_str);
    ALLOW
        .iter()
        .copied()
        .chain(extra)
        .any(|a| match a.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => name == a,
        })
}

/// Builds the complete sandbox environment from the host's; `allow` adds names and
/// `PREFIX*` patterns to the allowlist.
pub fn sandbox_env(
    host: impl IntoIterator<Item = (String, String)>,
    allow: &[String],
    app_id: &str,
    runtime_dir: &Path,
    display: &str,
    steam_client: bool,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = host
        .into_iter()
        .filter(|(k, _)| allowed(k, allow))
        .collect();
    if steam_client {
        env.push(("SteamAppId".into(), app_id.to_owned()));
    } else {
        // The last one is the config's when it sets one.
        let overrides = env
            .iter()
            .rfind(|(k, _)| k == "WINEDLLOVERRIDES")
            .map(|(_, v)| format!("{v};{NO_STEAM_CLIENT}"))
            .unwrap_or_else(|| NO_STEAM_CLIENT.into());
        env.retain(|(k, _)| k != "WINEDLLOVERRIDES");
        env.push(("WINEDLLOVERRIDES".into(), overrides));
    }
    env.extend(
        [
            // Proton only sets up OpenVR when this is set.
            ("SteamGameId", app_id.to_owned()),
            ("DISPLAY", display.to_owned()),
            (
                "PULSE_SERVER",
                format!("unix:{}/pulse/native", runtime_dir.display()),
            ),
            ("IPC_IGNORE_VERSION", "1".into()),
        ]
        .map(|(k, v)| (k.to_owned(), v)),
    );
    env
}

#[test]
fn only_allowlisted_variables_and_fixed_settings_get_in() {
    let host = [
        ("HOME", "/home/u"),
        ("LC_ALL", "C"),
        ("STEAM_COMPAT_DATA_PATH", "/x"),
        ("WINEDLLOVERRIDES", "d3d11=n"),
        ("GITHUB_TOKEN", "secret"),
        ("SSH_AUTH_SOCK", "/run/ssh"),
        ("LD_PRELOAD", "/lib/overlay.so"),
        ("DISPLAY", ":1"),
        ("WAYLAND_DISPLAY", "wayland-1"),
        ("SteamAppId", "438100"),
        ("OBS_VKCAPTURE", "1"),
        ("WINEDLLOVERRIDES", "dinput8=n"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    let allow = ["OBS_*".to_owned()];
    let env = sandbox_env(
        host,
        &allow,
        "438100",
        Path::new("/run/user/1000"),
        ":0",
        false,
    );
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("HOME"), Some("/home/u"));
    assert_eq!(get("LC_ALL"), Some("C"));
    assert_eq!(get("STEAM_COMPAT_DATA_PATH"), Some("/x"));
    assert_eq!(get("OBS_VKCAPTURE"), Some("1"));
    for secret in [
        "GITHUB_TOKEN",
        "SSH_AUTH_SOCK",
        "LD_PRELOAD",
        "SteamAppId",
        "WAYLAND_DISPLAY",
    ] {
        assert_eq!(get(secret), None, "{secret} leaked");
    }
    assert_eq!(get("DISPLAY"), Some(":0"));
    assert_eq!(
        get("WINEDLLOVERRIDES"),
        Some("dinput8=n;steamclient64,steamclient,lsteamclient=d")
    );
    assert_eq!(get("SteamGameId"), Some("438100"));
    assert_eq!(
        get("PULSE_SERVER"),
        Some("unix:/run/user/1000/pulse/native")
    );
}
