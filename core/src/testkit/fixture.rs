//! Test fixture builder.
//!
//! Compiled under `cfg(test)` or the `testkit` feature. This is test support,
//! not engine API: builder methods panic on I/O failure with a message that
//! names the offending path.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

/// A temporary directory tree built with a chainable API.
///
/// Dropping the fixture restores permissions on every directory made with
/// [`Fixture::unreadable_dir`] and then deletes the tree.
pub struct Fixture {
    root: PathBuf,
    locked: Vec<PathBuf>,
    // Declared last on purpose: the explicit `Drop` impl restores permissions
    // first, then fields drop and `TempDir` removes the tree.
    _tmp: TempDir,
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Fixture {
    /// Create an empty fixture in a fresh temporary directory.
    pub fn new() -> Fixture {
        let tmp = tempfile::tempdir().expect("create fixture temp dir");
        Self::from_tempdir(tmp)
    }

    /// Create an empty fixture in a fresh temporary directory inside `dir`,
    /// creating `dir` first if needed. Use this when the system temp dir must
    /// not be part of the tree under test.
    pub fn new_in(dir: &Path) -> Fixture {
        fs::create_dir_all(dir).unwrap_or_else(|e| panic!("create dir {}: {e}", dir.display()));
        let tmp = tempfile::Builder::new()
            .prefix("grain-fixture-")
            .tempdir_in(dir)
            .unwrap_or_else(|e| panic!("create fixture temp dir in {}: {e}", dir.display()));
        Self::from_tempdir(tmp)
    }

    fn from_tempdir(tmp: TempDir) -> Fixture {
        Fixture {
            root: tmp.path().to_path_buf(),
            locked: Vec::new(),
            _tmp: tmp,
        }
    }

    /// Absolute path of the fixture root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Write a file of `bytes` bytes of `0xA5` (real data, not sparse).
    pub fn file(&mut self, rel: &str, bytes: u64) -> &mut Self {
        let p = self.path(rel);
        make_parent(&p);
        write_pattern(&p, bytes);
        self
    }

    /// Create a directory (and any missing parents).
    pub fn dir(&mut self, rel: &str) -> &mut Self {
        let p = self.path(rel);
        fs::create_dir_all(&p).unwrap_or_else(|e| panic!("create dir {}: {e}", p.display()));
        self
    }

    /// Hard link `dst_rel` to the existing file `src_rel`.
    pub fn hardlink(&mut self, src_rel: &str, dst_rel: &str) -> &mut Self {
        let (src, dst) = (self.path(src_rel), self.path(dst_rel));
        make_parent(&dst);
        fs::hard_link(&src, &dst)
            .unwrap_or_else(|e| panic!("hard link {} -> {}: {e}", dst.display(), src.display()));
        self
    }

    /// Create a symlink at `link_rel` pointing at `target`.
    ///
    /// A relative `target` is resolved against the fixture root (the link
    /// stores `root.join(target)`), so `symlink("a/big.bin", "c/link")` yields
    /// a link that resolves regardless of where `link_rel` lives. An absolute
    /// `target` is used as given.
    pub fn symlink(&mut self, target: &str, link_rel: &str) -> &mut Self {
        let link = self.path(link_rel);
        make_parent(&link);
        let target = self.root.join(target);
        std::os::unix::fs::symlink(&target, &link)
            .unwrap_or_else(|e| panic!("symlink {} -> {}: {e}", link.display(), target.display()));
        self
    }

    /// Copy-on-write clone `dst_rel` of `src_rel`.
    ///
    /// On macOS this is a real APFS `clonefile(2)`. Elsewhere it falls back to
    /// a plain copy, which shares no blocks.
    pub fn clone_file(&mut self, src_rel: &str, dst_rel: &str) -> &mut Self {
        let (src, dst) = (self.path(src_rel), self.path(dst_rel));
        make_parent(&dst);
        clone_impl(&src, &dst)
            .unwrap_or_else(|e| panic!("clone {} -> {}: {e}", src.display(), dst.display()));
        self
    }

    /// Create a directory with mode 000. Permissions are restored on drop so
    /// the tree can be deleted.
    pub fn unreadable_dir(&mut self, rel: &str) -> &mut Self {
        let p = self.path(rel);
        fs::create_dir_all(&p).unwrap_or_else(|e| panic!("create dir {}: {e}", p.display()));
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000))
            .unwrap_or_else(|e| panic!("chmod 000 {}: {e}", p.display()));
        self.locked.push(p);
        self
    }

    /// Create a project folder `rel` with `marker` in it (`.git` becomes a
    /// folder, any other marker a small file such as `package.json`), and
    /// return the project's path.
    pub fn project(&self, rel: &str, marker: &str) -> PathBuf {
        let root = self.path(rel);
        let m = root.join(marker);
        if marker == ".git" {
            fs::create_dir_all(&m).unwrap_or_else(|e| panic!("create dir {}: {e}", m.display()));
        } else {
            make_parent(&m);
            write_pattern(&m, 16);
        }
        root
    }

    /// Write a file of `bytes` bytes whose modification time is `days_old`
    /// days ago, and return its path.
    pub fn file_aged(&self, rel: &str, bytes: u64, days_old: u32) -> PathBuf {
        let p = self.path(rel);
        make_parent(&p);
        write_pattern(&p, bytes);
        let when = std::time::SystemTime::now()
            - std::time::Duration::from_secs(u64::from(days_old) * 86_400);
        File::options()
            .write(true)
            .open(&p)
            .and_then(|f| f.set_modified(when))
            .unwrap_or_else(|e| panic!("set mtime {}: {e}", p.display()));
        p
    }

    /// Create `count` files named `f000000`, `f000001`, ... in `rel_dir`, each
    /// holding `bytes_each` bytes of `0xA5`.
    pub fn many_files(&mut self, rel_dir: &str, count: usize, bytes_each: u64) -> &mut Self {
        let dir = self.path(rel_dir);
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("create dir {}: {e}", dir.display()));
        for i in 0..count {
            write_pattern(&dir.join(format!("f{i:06}")), bytes_each);
        }
        self
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for p in &self.locked {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
        }
    }
}

fn make_parent(p: &Path) {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|e| panic!("create dir {}: {e}", parent.display()));
    }
}

fn write_pattern(p: &Path, bytes: u64) {
    let mut f = File::create(p).unwrap_or_else(|e| panic!("create file {}: {e}", p.display()));
    let chunk = [0xA5u8; 64 * 1024];
    let mut left = bytes;
    while left > 0 {
        let n = left.min(chunk.len() as u64) as usize;
        f.write_all(&chunk[..n])
            .unwrap_or_else(|e| panic!("write file {}: {e}", p.display()));
        left -= n as u64;
    }
}

#[cfg(target_os = "macos")]
fn clone_impl(src: &Path, dst: &Path) -> std::io::Result<()> {
    crate::scan::attrs::clonefile(src, dst)
}

#[cfg(not(target_os = "macos"))]
fn clone_impl(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::copy(src, dst).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_creates_links_and_clones() {
        let mut f = Fixture::new();
        f.file("a/big.bin", 1_000_000)
            .hardlink("a/big.bin", "b/big-link.bin")
            .symlink("a/big.bin", "c/link")
            .clone_file("a/big.bin", "d/clone.bin");
        let m = std::fs::metadata(f.root().join("b/big-link.bin")).unwrap();
        assert_eq!(std::os::unix::fs::MetadataExt::nlink(&m), 2);
        assert!(std::fs::symlink_metadata(f.root().join("c/link"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::metadata(f.root().join("d/clone.bin"))
                .unwrap()
                .len(),
            1_000_000
        );
    }

    #[test]
    fn unreadable_dir_is_unreadable_and_cleaned_up() {
        let mut f = Fixture::new();
        f.unreadable_dir("locked");
        let root = f.root().to_path_buf();
        let err = std::fs::read_dir(root.join("locked")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        drop(f);
        assert!(!root.exists());
    }
}
