//! Seccomp deny list handed to bwrap (`--seccomp`): kernel interfaces a game never
//! needs but kernel exploits often start from. Everything else is allowed.
//!
//! Hand-written classic BPF so both x86_64 and i386 (Wine's 32-bit side) syscalls are
//! filtered and other architectures pass untouched.

const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const AUDIT_ARCH_I386: u32 = 0x4000_0003;
const X32_BIT: u32 = 0x4000_0000;
const RET_ALLOW: u32 = 0x7fff_0000;
const RET_EPERM: u32 = 0x0005_0000 | 1;

/// bpf, perf_event_open, userfaultfd, io_uring_{setup,enter,register}, add_key,
/// request_key, keyctl, kexec_load, kexec_file_load, init_module, finit_module,
/// delete_module, open_by_handle_at.
const DENY_X86_64: &[u32] = &[
    321, 298, 323, 425, 426, 427, 248, 249, 250, 246, 320, 175, 313, 176, 304,
];
/// The same set on i386 (no kexec_file_load there).
const DENY_I386: &[u32] = &[
    357, 336, 374, 425, 426, 427, 286, 287, 288, 283, 128, 350, 129, 342,
];

// Classic BPF opcodes.
const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const RET_K: u16 = 0x06;

#[derive(Clone, Copy)]
struct Insn(u16, u8, u8, u32);

/// One architecture's block: load the syscall number, deny listed ones, allow the rest.
fn block(deny: &[u32], deny_x32: bool) -> Vec<Insn> {
    let mut b = vec![Insn(LD_W_ABS, 0, 0, 0)];
    if deny_x32 {
        b.extend([Insn(JGE_K, 0, 1, X32_BIT), Insn(RET_K, 0, 0, RET_EPERM)]);
    }
    for &nr in deny {
        b.extend([Insn(JEQ_K, 0, 1, nr), Insn(RET_K, 0, 0, RET_EPERM)]);
    }
    b.push(Insn(RET_K, 0, 0, RET_ALLOW));
    b
}

fn program() -> Vec<Insn> {
    let x86 = block(DENY_X86_64, true);
    let i386 = block(DENY_I386, false);
    let mut p = vec![
        Insn(LD_W_ABS, 0, 0, 4),
        Insn(JEQ_K, 0, x86.len() as u8, AUDIT_ARCH_X86_64),
    ];
    p.extend(x86);
    p.push(Insn(JEQ_K, 0, i386.len() as u8, AUDIT_ARCH_I386));
    p.extend(i386);
    p.push(Insn(RET_K, 0, 0, RET_ALLOW));
    p
}

/// The program as the `struct sock_filter` array bwrap reads from its `--seccomp` fd.
pub fn bpf_bytes() -> Vec<u8> {
    program()
        .iter()
        .flat_map(|i| {
            let mut b = Vec::with_capacity(8);
            b.extend(i.0.to_ne_bytes());
            b.extend([i.1, i.2]);
            b.extend(i.3.to_ne_bytes());
            b
        })
        .collect()
}

#[test]
fn jumps_land_on_the_next_architecture_check() {
    let p = program();
    // The x86_64 check skips exactly its block and lands on the i386 check.
    let skip = p[1].2 as usize;
    assert_eq!(p[2 + skip].0, JEQ_K);
    assert_eq!(p[2 + skip].3, AUDIT_ARCH_I386);
    // The i386 check skips its block and lands on the final allow.
    let skip2 = p[2 + skip].2 as usize;
    assert_eq!(p[3 + skip + skip2].3, RET_ALLOW);
    assert_eq!(p.len(), 3 + skip + skip2 + 1);
    assert_eq!(bpf_bytes().len(), p.len() * 8);
    // The kernel caps classic BPF programs far above this, and jumps fit in u8.
    assert!(p.len() < 255);
}

/// Needs bubblewrap and python3: `cargo test -p vrcage-sandbox -- --ignored`.
#[test]
#[ignore]
fn kernel_denies_listed_syscalls_and_allows_others() {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(&bpf_bytes()).unwrap();
    drop(writer);
    nix::fcntl::fcntl(
        &reader,
        nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
    )
    .unwrap();
    let fd = reader.as_raw_fd().to_string();
    let out = std::process::Command::new("bwrap")
		.args(["--dev-bind", "/", "/", "--seccomp", &fd, "--", "python3", "-c"])
		.arg("import ctypes,os;l=ctypes.CDLL(None,use_errno=True);r=l.syscall(321,0,0,0);print(r,ctypes.get_errno(),os.getpid()>0)")
		.output()
		.unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "-1 1 True",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
