//! Process ownership (macOS and Linux): each attempt runs in its own process group. The child becomes the leader of a
//! new group before it executes the program, so every process it starts is in that group unless it leaves on purpose
//! (`setsid`). Ending the job sends SIGKILL to the whole group, and dropping the job does the same (kill-on-close).
//! On Linux the child also gets SIGKILL when this process dies (`PR_SET_PDEATHSIG`).
//!
//! The API mirrors `win.rs`, so callers use [`crate::job`] on every platform. The suspended start is a gate: the child
//! first executes `/bin/sh` with [`GATE_SCRIPT`], which waits on a pipe until [`resume_child_in_job`] releases it, and
//! only then replaces itself (same pid, same group) with the program. The wait happens after `exec`, never inside
//! `pre_exec`: `Command::spawn` blocks until the child has executed, so a gate inside `pre_exec` that is released only
//! after `spawn` returns would deadlock both processes.

#![cfg(unix)]

use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::detect::{apply_env, EnvChange};

/// Windows creation flag kept for the shared API. Unix children have no console window, so it is unused.
pub const CREATE_NO_WINDOW: u32 = 0;
/// Largest number of processes one attempt may create on Windows. Unix has no per-group limit; kept for the shared API.
pub const ACTIVE_PROCESS_LIMIT: u32 = 256;

/// The process group of one attempt.
pub struct JobObject {
    /// The group id: the pid of the leader. `None` until a process is assigned.
    pgid: std::sync::Mutex<Option<libc::pid_t>>,
    /// Write end of the gate that keeps the child in [`GATE_SCRIPT`] until [`resume_child_in_job`] releases it.
    gate: std::sync::Mutex<Option<io::PipeWriter>>,
}

impl JobObject {
    pub fn create() -> io::Result<Self> {
        Ok(JobObject { pgid: std::sync::Mutex::new(None), gate: std::sync::Mutex::new(None) })
    }

    /// [`JobObject::create`]. The memory cap is applied at spawn time (see [`spawn_suspended_in_limited_job`]).
    pub fn create_limited(_process_memory_limit: Option<usize>) -> io::Result<Self> {
        Self::create()
    }

    /// Unix cannot tell a failed allocation under `RLIMIT_AS` from other failures after the fact: always false.
    pub fn memory_limit_reported(&self) -> bool {
        false
    }

    fn group(&self) -> Option<libc::pid_t> {
        *self.pgid.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Records `pid` as the leader of this job's group. The process must have been started in its own group.
    pub fn assign(&self, pid: u32) -> io::Result<()> {
        let pid = pid as libc::pid_t;
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pgid != pid {
            return Err(io::Error::other(format!("process {pid} is not the leader of its own process group")));
        }
        *self.pgid.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(pgid);
        Ok(())
    }

    /// Ends every process in the group and clears the recorded PGID so subsequent drops never signal a recycled PGID.
    pub fn terminate(&self, _exit_code: u32) -> io::Result<()> {
        let Some(pgid) = self.pgid.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() else {
            return Ok(());
        };
        if unsafe { libc::killpg(pgid, libc::SIGKILL) } != 0 {
            let err = io::Error::last_os_error();
            // ESRCH: no process is left in the group.
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(err);
            }
        }
        Ok(())
    }

    /// Largest resident memory, in bytes, of any child this process has waited for. Unix keeps no per-group peak.
    pub fn peak_process_memory(&self) -> io::Result<usize> {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // ru_maxrss is in kilobytes on Linux and in bytes on macOS.
        let raw = usage.ru_maxrss.max(0) as usize;
        Ok(if cfg!(target_os = "macos") { raw } else { raw * 1024 })
    }

    /// Process ids currently in the group.
    pub fn process_ids(&self) -> io::Result<Vec<u32>> {
        match self.group() {
            Some(pgid) => group_members(pgid),
            None => Ok(Vec::new()),
        }
    }

    /// True when `pid` belongs to this job's process group or descends from it (catching `setsid`/`setpgid` escapes).
    pub fn contains_pid(&self, pid: u32) -> io::Result<bool> {
        let Some(pgid) = self.group() else {
            return Ok(false);
        };
        let members = group_members(pgid)?;
        if members.contains(&pid) {
            return Ok(true);
        }
        let leader = pgid as u32;
        let mut current = pid;
        for _ in 0..64 {
            let Some(ppid) = parent_pid(current) else {
                break;
            };
            if ppid <= 1 || ppid == current {
                break;
            }
            if ppid == leader || members.contains(&ppid) {
                return Ok(true);
            }
            current = ppid;
        }
        Ok(false)
    }

    /// Terminates surviving grandchildren after the leader was already reaped, refusing to signal if the PGID was recycled.
    fn terminate_orphans_after_reap(&self) {
        let Some(pgid) = self.pgid.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() else {
            return;
        };
        let leader = pgid as u32;
        // If `leader` exists again in `group_members`, the kernel already recycled this PGID for an unrelated process.
        if let Ok(members) = group_members(pgid) {
            if !members.is_empty() && !members.contains(&leader) {
                let _ = unsafe { libc::killpg(pgid, libc::SIGKILL) };
            }
        }
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // Closing an unreleased gate makes a waiting child exit before its program runs.
        drop(self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
        // Kill-on-close, as the Windows job object does.
        let _ = self.terminate(1);
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn group_members(pgid: libc::pid_t) -> io::Result<Vec<u32>> {
    let mut ids = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        // Fields after the command name: state (3), ppid (4), pgrp (5).
        let pgrp = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(2))
            .and_then(|field| field.parse::<libc::pid_t>().ok());
        if pgrp == Some(pgid) {
            ids.push(pid);
        }
    }
    Ok(ids)
}

#[cfg(target_os = "macos")]
fn group_members(pgid: libc::pid_t) -> io::Result<Vec<u32>> {
    // <libproc.h>: PROC_PGRP_ONLY lists the processes of one process group.
    const PROC_PGRP_ONLY: u32 = 2;
    let mut buffer = vec![0 as libc::pid_t; 1024];
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_PGRP_ONLY,
            pgid as u32,
            buffer.as_mut_ptr() as *mut libc::c_void,
            (buffer.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if bytes < 0 {
        return Err(io::Error::last_os_error());
    }
    let count = bytes as usize / std::mem::size_of::<libc::pid_t>();
    Ok(buffer[..count.min(buffer.len())].iter().filter(|&&pid| pid > 0).map(|&pid| pid as u32).collect())
}

/// Starts `program` as the leader of a new process group and records the group in a new job. The program waits at the
/// gate until [`resume_child_in_job`]. On any failure the child is killed before the error is returned.
pub fn spawn_suspended_in_job(program: &Path, args: &[String], cwd: &Path) -> io::Result<(Child, JobObject)> {
    spawn_grouped(program, args, cwd, None, &[])
}

/// [`spawn_suspended_in_job`] with environment changes for the child (see [`crate::detect::RuntimeInfo::env`]).
pub fn spawn_suspended_in_job_with_env(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[EnvChange],
) -> io::Result<(Child, JobObject)> {
    spawn_grouped(program, args, cwd, None, env)
}

/// [`spawn_suspended_in_job`] whose child gets at most `process_memory_limit` bytes of address space (`RLIMIT_AS`).
pub fn spawn_suspended_in_limited_job(
    program: &Path,
    args: &[String],
    cwd: &Path,
    process_memory_limit: Option<usize>,
) -> io::Result<(Child, JobObject)> {
    spawn_grouped(program, args, cwd, process_memory_limit, &[])
}

/// Puts the processes `command` starts into a new process group led by the child, and, on Linux, ends the child when
/// this process dies.
pub fn own_process_group(command: &mut Command) {
    command.process_group(0);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
}

/// The gate the child runs before its program: `sh -c GATE_SCRIPT sh <fd> <program> <args>...`. It waits for one line on
/// descriptor `<fd>`, closes it, and executes the program in its place (same pid, same process group). End of file
/// without that line (the parent gave up or died) ends the child with status 125 before the program runs.
const GATE_SCRIPT: &str = r#"IFS= read -r gate <&"$1" || exit 125; eval "exec $1<&-"; shift; exec "$@""#;
const GATE_SHELL: &str = "/bin/sh";
/// The descriptor the child sees the gate on. dash (`/bin/sh` on Debian and Ubuntu) accepts only one-digit
/// descriptors in redirections, so the read end, which can be any number in this process, is moved to 3.
const GATE_FD: libc::c_int = 3;

fn spawn_grouped(
    program: &Path,
    args: &[String],
    cwd: &Path,
    process_memory_limit: Option<usize>,
    env: &[EnvChange],
) -> io::Result<(Child, JobObject)> {
    // Both ends are close-on-exec in this process, so no other child inherits them; the child clears the flag on its
    // own copy of the read end below.
    let (gate_read, gate_write) = io::pipe()?;
    let read_fd = gate_read.as_raw_fd();
    let mut command = Command::new(GATE_SHELL);
    command.arg("-c").arg(GATE_SCRIPT).arg("sh").arg(GATE_FD.to_string()).arg(program).args(args);
    command.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    apply_env(&mut command, env);
    own_process_group(&mut command);
    if let Some(limit) = process_memory_limit {
        let limit = limit as libc::rlim_t;
        unsafe {
            command.pre_exec(move || {
                let cap = libc::rlimit { rlim_cur: limit, rlim_max: limit };
                // macOS does not enforce RLIMIT_AS; a refusal there is not an error.
                let _ = libc::setrlimit(libc::RLIMIT_AS, &cap);
                Ok(())
            });
        }
    }
    unsafe {
        // Runs after the standard streams are set up. Only the child's copy of the read end, moved to GATE_FD, survives
        // `exec`; the original descriptor and the write end stay close-on-exec.
        command.pre_exec(move || {
            if read_fd == GATE_FD {
                if libc::fcntl(read_fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
            } else if libc::dup2(read_fd, GATE_FD) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = command.spawn();
    drop(gate_read);
    let mut child = spawned?;
    let job = JobObject::create()?;
    if let Err(e) = job.assign(child.id()) {
        // `gate_write` drops unreleased, so the gate shell exits without running the program.
        drop(gate_write);
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    *job.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(gate_write);
    Ok((child, job))
}

/// Releases the gate of `child` (paired with [`spawn_suspended_in_job`]): from this call on, its program runs. A child
/// that already ended (the pipe has no reader) is not an error here; waiting on it reports how it ended.
pub fn resume_child_in_job(_child: &Child, job: &JobObject) -> io::Result<()> {
    if let Some(mut gate) = job.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
        match gate.write_all(b"\n") {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Kept for compatibility; callers with a [`JobObject`] should call [`resume_child_in_job`].
pub fn resume_child(_child: &Child) -> io::Result<()> {
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after ')': state (3), ppid (4).
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse::<u32>().ok()
}

#[cfg(target_os = "macos")]
fn parent_pid(pid: u32) -> Option<u32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut libc::proc_bsdinfo as *mut libc::c_void,
            size,
        )
    };
    (n == size && info.pbi_ppid > 0).then_some(info.pbi_ppid)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn is_zombie(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    matches!(stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()), Some("Z" | "X"))
}

#[cfg(target_os = "macos")]
fn is_zombie(pid: u32) -> bool {
    const SZOMB: u32 = 5;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut libc::proc_bsdinfo as *mut libc::c_void,
            size,
        )
    };
    n == size && info.pbi_status == SZOMB
}

/// Checks whether `child` has exited; if so, terminates any remaining processes in `job` BEFORE reaping the leader so
/// the PGID cannot be recycled before `killpg` runs.
pub fn try_wait_and_cleanup(child: &mut Child, job: &JobObject) -> io::Result<Option<std::process::ExitStatus>> {
    if is_zombie(child.id()) {
        // The leader is still an unreaped zombie, so its PGID is pinned by the kernel and cannot be recycled.
        let _ = job.terminate(0);
    }
    let status = child.try_wait()?;
    if status.is_some() {
        job.terminate_orphans_after_reap();
    }
    Ok(status)
}

/// Starts `program` in a new job (see [`spawn_suspended_in_job`]) and releases its pre-`exec` gate.
pub fn spawn_in_job(program: &Path, args: &[String], cwd: &Path) -> io::Result<(Child, JobObject)> {
    let (mut child, job) = spawn_suspended_in_job(program, args, cwd)?;
    if let Err(e) = resume_child_in_job(&child, &job) {
        let _ = job.terminate(1);
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok((child, job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_new_job_has_no_processes() {
        let job = JobObject::create().expect("job");
        assert!(job.process_ids().expect("query").is_empty());
    }

    #[test]
    fn a_job_child_receives_the_environment_changes() {
        use std::io::Read;
        let args = ["-c".to_string(), "env".to_string()];
        let env: Vec<EnvChange> = vec![("CODEX_MANAGED_BY_NPM", Some("1".into())), ("CODEX_MANAGED_BY_PNPM", None)];
        let (mut child, job) =
            spawn_suspended_in_job_with_env(Path::new("/bin/sh"), &args, Path::new("/"), &env).expect("spawn");
        drop(child.stdin.take());
        resume_child_in_job(&child, &job).expect("resume");
        let mut out = String::new();
        child.stdout.take().expect("stdout").read_to_string(&mut out).expect("read");
        assert!(child.wait().expect("wait").success(), "{out}");
        assert!(out.contains("CODEX_MANAGED_BY_NPM=1"), "{out}");
        assert!(!out.contains("CODEX_MANAGED_BY_PNPM="), "{out}");
    }

    /// The program runs only after the gate is released, and `spawn` itself returns while the gate is still closed (a
    /// gate inside `pre_exec` deadlocked `spawn` here).
    #[test]
    fn the_program_starts_only_after_the_gate_is_released() {
        let marker = std::env::temp_dir().join(format!("designllm-gate-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_file(&marker);
        let args = ["-c".to_string(), format!("touch '{}'", marker.display())];
        let (mut child, job) = spawn_suspended_in_job(Path::new("/bin/sh"), &args, Path::new("/")).expect("spawn");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!marker.exists(), "the program ran before the gate was released");
        resume_child_in_job(&child, &job).expect("resume");
        assert!(child.wait().expect("wait").success());
        assert!(marker.exists(), "the program did not run after the gate was released");
        let _ = std::fs::remove_file(&marker);
    }

    /// A job dropped before its gate is released never runs its program.
    #[test]
    fn an_unreleased_gate_never_runs_the_program() {
        let marker = std::env::temp_dir().join(format!("designllm-gate-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_file(&marker);
        let args = ["-c".to_string(), format!("touch '{}'", marker.display())];
        let (mut child, job) = spawn_suspended_in_job(Path::new("/bin/sh"), &args, Path::new("/")).expect("spawn");
        drop(job.gate.lock().unwrap().take());
        let status = child.wait().expect("wait");
        assert_eq!(status.code(), Some(125), "{status:?}");
        assert!(!marker.exists());
        drop(job);
    }

    /// The gate works when the pipe gets a two-digit descriptor in this process (dash rejects `<&12` with status 2).
    #[test]
    fn the_gate_works_when_its_pipe_has_a_high_descriptor() {
        let held: Vec<std::fs::File> = (0..16).map(|_| std::fs::File::open("/dev/null").expect("open")).collect();
        let marker = std::env::temp_dir().join(format!("designllm-gate-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_file(&marker);
        let args = ["-c".to_string(), format!("touch '{}'", marker.display())];
        let (mut child, job) = spawn_suspended_in_job(Path::new("/bin/sh"), &args, Path::new("/")).expect("spawn");
        resume_child_in_job(&child, &job).expect("resume");
        let status = child.wait().expect("wait");
        assert!(status.success(), "{status:?}");
        assert!(marker.exists(), "the program did not run after the gate was released");
        let _ = std::fs::remove_file(&marker);
        drop(held);
    }

    #[test]
    fn terminating_the_job_ends_the_grandchildren_too() {
        let args = ["-c".to_string(), "sleep 30 & sleep 30; wait".to_string()];
        let (mut child, job) = spawn_in_job(Path::new("/bin/sh"), &args, Path::new("/")).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(5);
        while job.process_ids().unwrap().len() < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(job.process_ids().unwrap().len() >= 2, "{:?}", job.process_ids());
        job.terminate(1).unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !job.process_ids().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(job.process_ids().unwrap().is_empty(), "{:?}", job.process_ids());
    }
}
