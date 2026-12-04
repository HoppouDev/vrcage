//! Landlock for `steam_client`: keeps signals and abstract unix sockets inside the sandbox.

use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

use nix::libc::{
    PR_SET_NO_NEW_PRIVS, SYS_landlock_create_ruleset, SYS_landlock_restrict_self, prctl, syscall,
};
use tracing::warn;

/// A ruleset that only scopes signals and abstract unix sockets. Being in any Landlock
/// domain already denies ptrace access, including the reads behind
/// `/proc/<pid>/{root,cwd,environ,fd,maps,mem}`, to every process outside it.
pub fn ruleset() -> Option<OwnedFd> {
    #[repr(C)]
    struct Attr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }
    const VERSION: u32 = 1;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1;
    const SCOPE_SIGNAL: u64 = 2;
    // SAFETY: the version query takes no attribute; the ruleset call reads `attr` only.
    let abi = unsafe { syscall(SYS_landlock_create_ruleset, 0usize, 0usize, VERSION) };
    if abi < 6 {
        warn!(
            "Landlock ABI 6 or newer is unavailable: the game can read other processes through /proc"
        );
        return None;
    }
    let attr = Attr {
        handled_access_fs: 0,
        handled_access_net: 0,
        scoped: SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL,
    };
    let fd = unsafe {
        syscall(
            SYS_landlock_create_ruleset,
            &attr as *const Attr,
            size_of::<Attr>(),
            0u32,
        )
    };
    if fd < 0 {
        warn!(
            "creating the Landlock ruleset failed ({}): the game can read other processes through /proc",
            io::Error::last_os_error()
        );
        return None;
    }
    // SAFETY: a fresh fd the kernel just returned.
    Some(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Enters the ruleset's domain. Async-signal-safe, for `pre_exec`.
pub fn restrict_self(ruleset: RawFd) -> io::Result<()> {
    // SAFETY: plain syscalls; the caller keeps `ruleset` open.
    if unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } < 0
        || unsafe { syscall(SYS_landlock_restrict_self, ruleset, 0) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
