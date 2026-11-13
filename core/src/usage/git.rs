//! When a project was last worked on, from its git folder (spec §3.4).
//!
//! The newest of three signals: the timestamp on the last line of
//! `.git/logs/HEAD` (the last commit, checkout, reset...), the modification
//! time of `.git/index` (staging, and most commands that touch the work tree)
//! and that of `.git/FETCH_HEAD` (the last fetch or pull). No git process is
//! run. A `.git` file (a worktree or submodule: `gitdir: <path>`) is followed.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How much of the end of `logs/HEAD` is read to find its last line.
const TAIL_BYTES: u64 = 8 * 1024;

/// The newest of the `logs/HEAD` last-line timestamp, the `index` mtime and
/// the `FETCH_HEAD` mtime of the project at `root`, in Unix seconds. `None`
/// when `root` has no git folder or none of the three can be read.
pub fn last_active(root: &Path) -> Option<i64> {
    let git = git_dir(root)?;
    [
        head_log_time(&git.join("logs/HEAD")),
        mtime(&git.join("index")),
        mtime(&git.join("FETCH_HEAD")),
    ]
    .into_iter()
    .flatten()
    .max()
}

/// The newest modification time of the three files [`last_active`] reads,
/// `None` when there is no git folder. Changes whenever [`last_active`]
/// can, so [`super::Usage`] uses it as the cache key.
pub(crate) fn stamp(root: &Path) -> Option<i64> {
    let git = git_dir(root)?;
    ["logs/HEAD", "index", "FETCH_HEAD"]
        .iter()
        .filter_map(|f| mtime(&git.join(f)))
        .max()
}

/// `root/.git` when it is a folder, or the folder a `.git` file points to.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    let meta = fs::symlink_metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let text = fs::read_to_string(&dot).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let dir = root.join(target);
    dir.is_dir().then_some(dir)
}

fn mtime(path: &Path) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|s| -s),
    }
}

/// The timestamp on the last non-empty line of a reflog. A line reads
/// `<old> <new> <name> <<email>> <seconds> <tz>\t<message>`.
fn head_log_time(path: &Path) -> Option<i64> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut tail).ok()?;
    let line = tail
        .split(|&b| b == b'\n')
        .rev()
        .find(|l| !l.iter().all(u8::is_ascii_whitespace))?;
    let head = line.split(|&b| b == b'\t').next()?;
    let head = std::str::from_utf8(head).ok()?;
    let mut words = head.split_ascii_whitespace().rev();
    let tz = words.next()?;
    if !tz.starts_with(['+', '-']) {
        return None;
    }
    words.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn set_mtime(path: &Path, secs: u64) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    fn repo(dir: &Path) -> PathBuf {
        let git = dir.join(".git");
        fs::create_dir_all(git.join("logs")).unwrap();
        fs::write(
            git.join("logs/HEAD"),
            "0000 1111 A U Thor <a@example.com> 1600000000 +0000\tclone: from x\n\
             1111 2222 A U Thor <a@example.com> 1700000000 +0100\tcommit: x\n",
        )
        .unwrap();
        // The log's own mtime is now; pin it old so only its content counts.
        set_mtime(&git.join("logs/HEAD"), 1_500_000_000);
        fs::write(git.join("index"), b"DIRC").unwrap();
        set_mtime(&git.join("index"), 1_650_000_000);
        git
    }

    #[test]
    fn git_last_active_reads_the_head_log_index_and_fetch_head() {
        let tmp = tempfile::tempdir().unwrap();
        let git = repo(tmp.path());
        assert_eq!(last_active(tmp.path()), Some(1_700_000_000));

        // A newer index wins.
        set_mtime(&git.join("index"), 1_750_000_000);
        assert_eq!(last_active(tmp.path()), Some(1_750_000_000));

        // So does a newer FETCH_HEAD.
        fs::write(git.join("FETCH_HEAD"), b"x").unwrap();
        set_mtime(&git.join("FETCH_HEAD"), 1_760_000_000);
        assert_eq!(last_active(tmp.path()), Some(1_760_000_000));
        assert_eq!(stamp(tmp.path()), Some(1_760_000_000));
    }

    #[test]
    fn git_last_active_is_none_without_a_git_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(last_active(tmp.path()), None);
        // An empty .git folder has nothing to read.
        fs::create_dir(tmp.path().join(".git")).unwrap();
        assert_eq!(last_active(tmp.path()), None);
    }

    #[test]
    fn a_git_file_is_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("store");
        fs::create_dir(&real).unwrap();
        repo(&real);
        let wt = tmp.path().join("worktree");
        fs::create_dir(&wt).unwrap();
        fs::write(wt.join(".git"), "gitdir: ../store/.git\n").unwrap();
        assert_eq!(last_active(&wt), Some(1_700_000_000));
    }

    #[test]
    fn a_bad_last_line_falls_back_to_the_mtimes() {
        let tmp = tempfile::tempdir().unwrap();
        let git = repo(tmp.path());
        fs::write(git.join("logs/HEAD"), "garbage\n\n").unwrap();
        set_mtime(&git.join("logs/HEAD"), 1_500_000_000);
        assert_eq!(last_active(tmp.path()), Some(1_650_000_000));
    }
}
