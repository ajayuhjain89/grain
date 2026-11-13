//! Running the external tools command rules list their items with
//! (`docker`, `xcrun`), behind a trait so tests use fakes (spec §3.3).
//!
//! [`SystemTools`] looks the tool up on `PATH` itself, passes the arguments
//! as an array (never through a shell) and kills the tool, and anything it
//! started, when it runs past the timeout.

use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a tool may take to list what a rule would remove.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// What a tool printed, when it exited with status 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub stdout: String,
    pub status: i32,
}

/// Why a tool gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    /// Not found on `PATH`.
    Missing,
    /// It exited with this status (-1 when a signal ended it) and printed
    /// this on stderr.
    Failed(i32, String),
    /// It was still running at the timeout, and was killed.
    TimedOut,
}

/// Runs a tool. `args` are passed as they are, never through a shell.
pub trait ToolRunner {
    fn run(&self, tool: &str, args: &[&str], timeout: Duration) -> Result<ToolOutput, ToolError>;
}

/// The real tools, found on `PATH`.
#[derive(Debug, Clone, Default)]
pub struct SystemTools {
    /// The search path; `None` reads `PATH` at each run.
    path: Option<OsString>,
}

impl SystemTools {
    /// Tools found on `path` (a `PATH`-style list), not the process's own
    /// `PATH`: for tests that put a fake tool first.
    pub fn with_path(path: impl Into<OsString>) -> SystemTools {
        SystemTools {
            path: Some(path.into()),
        }
    }

    /// The executable file named `tool` in the first `PATH` folder that has
    /// one: what [`ToolRunner::run`] runs, and the path a command plan shows.
    pub fn find(&self, tool: &str) -> Option<PathBuf> {
        if tool.is_empty() || tool.contains('/') {
            return None;
        }
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"))?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(tool))
            .find(|p| is_executable(p))
    }
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Read all of `r` on a thread of its own, so a tool that fills one pipe
/// never blocks on it while the other is read.
fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
}

impl ToolRunner for SystemTools {
    fn run(&self, tool: &str, args: &[&str], timeout: Duration) -> Result<ToolOutput, ToolError> {
        let exe = self.find(tool).ok_or(ToolError::Missing)?;
        let mut cmd = Command::new(&exe);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own process group, so a timeout kills what it started too
            // (a script's `sleep` would otherwise hold the pipes open).
            .process_group(0);
        if let Some(path) = &self.path {
            cmd.env("PATH", path);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(-1, format!("couldn't start {tool}: {e}")))?;
        let out = child.stdout.take().map(drain);
        let err = child.stderr.take().map(drain);
        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    // The group id is the child's pid (`process_group(0)`).
                    let _ = killpg(Pid::from_raw(child.id() as i32), Signal::SIGKILL);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ToolError::TimedOut);
                }
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(ToolError::Failed(-1, e.to_string())),
            }
        };
        let text = |h: Option<thread::JoinHandle<Vec<u8>>>| {
            h.and_then(|h| h.join().ok())
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        };
        let stdout = text(out);
        let stderr = text(err);
        let code = status.code().unwrap_or(-1);
        if code == 0 {
            Ok(ToolOutput {
                stdout,
                status: code,
            })
        } else {
            Err(ToolError::Failed(code, stderr.trim().to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A folder holding an executable `name` script with `body`.
    fn fake_tool(name: &str, body: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    /// The fake folder first, then the system folders a script needs.
    fn path_with(dir: &Path) -> OsString {
        format!("{}:/usr/bin:/bin", dir.display()).into()
    }

    #[test]
    fn system_tools_runs_a_tool_with_its_arguments() {
        let dir = fake_tool("docker", "echo \"$1|$2\"");
        let tools = SystemTools::with_path(path_with(dir.path()));
        let out = tools
            .run("docker", &["image", "{{json .}}"], LIST_TIMEOUT)
            .unwrap();
        assert_eq!(out.stdout, "image|{{json .}}\n");
        assert_eq!(out.status, 0);
    }

    #[test]
    fn system_tools_reports_a_failure_with_stderr() {
        let dir = fake_tool(
            "docker",
            "echo 'Cannot connect to the Docker daemon' >&2; exit 1",
        );
        let tools = SystemTools::with_path(path_with(dir.path()));
        assert_eq!(
            tools.run("docker", &["ps"], LIST_TIMEOUT),
            Err(ToolError::Failed(
                1,
                "Cannot connect to the Docker daemon".into()
            ))
        );
    }

    #[test]
    fn system_tools_reports_a_missing_tool() {
        let dir = tempfile::tempdir().unwrap();
        // Not executable: not a tool.
        fs::write(dir.path().join("docker"), "#!/bin/sh\n").unwrap();
        let tools = SystemTools::with_path(OsString::from(dir.path()));
        assert_eq!(
            tools.run("docker", &[], LIST_TIMEOUT),
            Err(ToolError::Missing)
        );
        assert_eq!(
            tools.run("../docker", &[], LIST_TIMEOUT),
            Err(ToolError::Missing)
        );
    }

    #[test]
    fn system_tools_kills_a_hung_tool() {
        let dir = fake_tool("docker", "sleep 30");
        let tools = SystemTools::with_path(path_with(dir.path()));
        let start = Instant::now();
        assert_eq!(
            tools.run("docker", &["ps"], LIST_TIMEOUT),
            Err(ToolError::TimedOut)
        );
        assert!(
            start.elapsed() < Duration::from_secs(11),
            "{:?}",
            start.elapsed()
        );
    }
}
