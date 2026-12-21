//! Process-isolated effect controls for the decision and CLI.

use super::*;
use std::{os::unix::process::ExitStatusExt, time::SystemTime};

const CHILD: &str = "ci_select::merge_gate::tests::effects::offline_effects_child";
const MODE: &str = "OFFLINE_MERGE_GATE_ORACLE";

thread_local! {
    static EFFECT: Cell<Option<fn()>> = const { Cell::new(None) };
}

/// Supply a benign command for the process-creation controls.
fn command() -> Command {
    Command::new("/missing")
}

const CONTROLS: &[(&str, fn())] = &[
    ("open", || {
        let _ = fs::File::open("facts.json");
    }),
    ("path", || {
        let _ = fs::read(Path::new("facts.json"));
    }),
    ("environ", || {
        let _ = std::hint::black_box(std::env::vars_os());
    }),
    ("getenv", || {
        let _ = std::hint::black_box(std::env::var_os("MERGE_GATE_TEST"));
    }),
    ("time", || {
        std::hint::black_box(SystemTime::now());
    }),
    ("datetime", || unsafe {
        let mut time = std::mem::zeroed::<libc::timespec>();
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut time);
    }),
    ("date", || unsafe {
        let mut time = std::mem::zeroed::<libc::timeval>();
        libc::gettimeofday(&mut time, std::ptr::null_mut());
    }),
    ("spawn", || {
        let _ = command().spawn();
    }),
    ("status", || {
        let _ = command().status();
    }),
    ("output", || {
        let _ = command().output();
    }),
    ("shell-output", || {
        let _ = Command::new("/bin/sh").args(["-c", ":"]).output();
    }),
    ("system", || unsafe {
        libc::system(c":".as_ptr());
    }),
    ("popen", || unsafe {
        let stream = libc::popen(c":".as_ptr(), c"r".as_ptr());
        if !stream.is_null() {
            libc::pclose(stream);
        }
    }),
    ("socket", || unsafe {
        libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
    }),
    ("connect", || {
        let _ = std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, 9));
    }),
    ("server", || {
        let _ = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0));
    }),
    ("urlopen", || {
        let _ = ureq::get("http://127.0.0.1:9/").call();
    }),
    ("cli-write", || {
        let _ = fs::read("facts.json").and_then(|data| fs::write("facts.json", data));
    }),
];

/// Run the negative control from a seat dependency in the actual decision.
fn effectful_coverage(
    writers: &[&str],
    seats: &[&str],
    need: usize,
    sensitive: bool,
) -> Vec<String> {
    EFFECT.get().unwrap()();
    offline_seat::coverage(writers, seats, need, sensitive)
}

/// Test the decision guard, including effects injected inside seat coverage.
#[test]
fn offline_gate_guards_effects_inside_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let pure = child(dir.path(), CHILD, MODE, "pure");
    assert_eq!(pure.status.code(), Some(0), "{pure:?}");
    for &(mode, _) in CONTROLS.iter().filter(|(mode, _)| *mode != "cli-write") {
        let output = child(dir.path(), CHILD, MODE, mode);
        let signal = match mode {
            "environ" | "getenv" => Some(libc::SIGSEGV),
            "time" | "datetime" | "date" if output.status.signal() == Some(libc::SIGSEGV) => {
                Some(libc::SIGSEGV)
            }
            _ => Some(libc::SIGSYS),
        };
        assert_eq!(output.status.signal(), signal, "{mode}: {output:?}");
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// Run both CLI outcomes behind the read-only filter, with a same-byte write control.
#[test]
fn offline_gate_cli_is_read_only_under_write_guard() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("facts.json");
    for (red, expected, exit) in [
        (false, format!("GO {SHA}"), 0),
        (
            true,
            "REFUSE preflight_missing preflight record absent".into(),
            1,
        ),
    ] {
        let mut facts = evidence();
        facts["preflight_present"] = json!(!red);
        let bytes = serde_json::to_vec(&facts).unwrap();
        fs::write(&file, &bytes).unwrap();
        assert_cli_output(
            child(dir.path(), CHILD, MODE, "cli-read-only"),
            &expected,
            exit,
            "read-only",
        );
        let blocked = child(dir.path(), CHILD, MODE, "cli-write");
        assert_eq!(blocked.status.signal(), Some(libc::SIGSYS), "{blocked:?}");
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

/// Install the guard in a subprocess before entering the actual core or CLI.
#[test]
fn offline_effects_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let facts = evidence();
    let policy = Policy::release(&facts["changed_paths"]);
    let cli_mode = mode.starts_with("cli-");
    let args = ["merge-gate".into(), "facts.json".into()];
    if let Some((_, effect)) = CONTROLS.iter().find(|(name, _)| *name == mode) {
        EFFECT.set(Some(*effect));
        COVERAGE_OVERRIDE.set(Some(effectful_coverage));
    } else {
        assert!(matches!(mode.as_str(), "pure" | "cli-read-only"));
    }
    let core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &core) }, 0);
    // Report the original memory fault without Rust's stack-overflow signal handler.
    assert_ne!(
        unsafe { libc::signal(libc::SIGSEGV, libc::SIG_DFL) },
        libc::SIG_ERR
    );

    if matches!(mode.as_str(), "pure" | "environ" | "getenv") {
        forbid_environment_reads();
    }
    if matches!(mode.as_str(), "pure" | "time" | "datetime" | "date") {
        forbid_vdso_reads();
    }
    forbid_effect_syscalls(cli_mode);
    let status = if cli_mode {
        crate::ci_select::run(&args)
    } else {
        i32::from(decide(&facts, policy.as_ref()) != Decision::Go(SHA))
    };
    // Exit on the filtered test thread before libtest emits its summary.
    unsafe { libc::_exit(status) };
}

/// Point libc at an inaccessible environment array, in the isolated child only.
fn forbid_environment_reads() {
    unsafe extern "C" {
        static mut environ: *mut *mut libc::c_char;
    }
    unsafe {
        let trapped = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_NONE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        assert_ne!(trapped, libc::MAP_FAILED);
        environ = trapped.cast();
    }
}

/// Protect the kernel's userspace clock implementation as well as trapping clock syscalls.
fn forbid_vdso_reads() {
    let maps = fs::read_to_string("/proc/self/maps").unwrap();
    let range = maps.lines().find(|line| line.ends_with("[vdso]")).unwrap();
    let (start, end) = range
        .split_whitespace()
        .next()
        .unwrap()
        .split_once('-')
        .unwrap();
    let start = usize::from_str_radix(start, 16).unwrap();
    let end = usize::from_str_radix(end, 16).unwrap();
    assert_eq!(
        unsafe { libc::mprotect(start as *mut _, end - start, libc::PROT_NONE) },
        0
    );
}

/// Permit allocator and exit operations. The CLI additionally needs a read-only input and stdout.
fn forbid_effect_syscalls(cli: bool) {
    use libc::{sock_filter, sock_fprog};
    const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    const EQ: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    const SET: u32 = libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K;
    const RETURN: u32 = libc::BPF_RET | libc::BPF_K;
    const ARG0: u32 = 16 + if cfg!(target_endian = "big") { 4 } else { 0 };
    const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
    const DENY: u32 = libc::SECCOMP_RET_KILL_PROCESS;

    let ins = |code: u32, jt, jf, k| sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    let mut filters = vec![ins(LOAD, 0, 0, 0)];
    let base = [
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_rt_sigreturn,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    let read_only = [
        libc::SYS_read,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_lseek,
        libc::SYS_getrandom,
    ];
    for syscall in base.iter().chain(if cli { &read_only[..] } else { &[] }) {
        filters.push(ins(EQ, 0, 1, *syscall as u32));
        filters.push(ins(RETURN, 0, 0, ALLOW));
    }
    if cli {
        let write_flags = libc::O_ACCMODE
            | libc::O_APPEND
            | libc::O_CREAT
            | libc::O_TRUNC
            | (libc::O_TMPFILE & !libc::O_DIRECTORY);
        filters.extend([
            ins(EQ, 0, 4, libc::SYS_openat as u32),
            ins(LOAD, 0, 0, ARG0 + 16),
            ins(SET, 1, 0, write_flags as u32),
            ins(RETURN, 0, 0, ALLOW),
            ins(RETURN, 0, 0, DENY),
            ins(EQ, 0, 4, libc::SYS_write as u32),
            ins(LOAD, 0, 0, ARG0),
            ins(EQ, 0, 1, libc::STDOUT_FILENO as u32),
            ins(RETURN, 0, 0, ALLOW),
            ins(RETURN, 0, 0, DENY),
        ]);
    }
    filters.push(ins(RETURN, 0, 0, DENY));
    let program = sock_fprog {
        len: filters.len() as u16,
        filter: filters.as_mut_ptr(),
    };
    // The kernel copies the filter before this function returns.
    unsafe {
        assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
        assert_eq!(
            libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program),
            0
        );
    }
}
