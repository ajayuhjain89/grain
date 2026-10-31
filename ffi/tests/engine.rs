//! Rust-side tests of the exported engine API. Run with the `test-hooks`
//! feature: `cargo test -p grain-ffi --features test-hooks`.

use grain_core::testkit::Fixture;
use grain_ffi::{Engine, EngineConfig, FfiError, NodeRef};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A fixture tree under the target's temp dir: the system temp dir is under
/// `/private/var/folders`, which has a "Temporary files" folder rule.
fn fixture() -> Fixture {
    let mut f = Fixture::new_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    f.file("Media/clip.mov", 400_000)
        .file("Media/still.png", 120_000)
        .file("Docs/report.pdf", 90_000)
        .file("Docs/notes/plan.pdf", 30_000)
        .file("Music/song.m4a", 60_000)
        .file("Archives/old.zip", 50_000)
        .file("Code/app/Cargo.toml", 1_000)
        .file("Code/app/src/main.rs", 4_000)
        .file("Code/app/target/debug/app", 200_000)
        .file("Library.photoslibrary/originals/a.heic", 80_000)
        .file("Plain/readme.txt", 10_000);
    f
}

/// An engine in fixture mode over `f`, with its own data dir.
fn engine_for(f: &Fixture, data: &Path) -> Arc<Engine> {
    Engine::new(EngineConfig {
        data_dir: Some(data.to_string_lossy().into_owned()),
        fixture_root: Some(f.root().to_string_lossy().into_owned()),
    })
    .expect("engine")
}

/// Where fixture mode keeps its snapshot.
fn fixture_snapshot(data: &Path) -> PathBuf {
    data.join("snapshots/fixture.bin")
}

/// Save a real snapshot of `f` where fixture mode looks for one.
fn save_fixture_snapshot(f: &Fixture, data: &Path) {
    let result = grain_core::scan::scan(
        &grain_core::scan::ScanOptions::new(f.root()),
        &grain_core::scan::NoProgress,
        &grain_core::scan::CancelToken::new(),
    )
    .unwrap();
    grain_core::index::snapshot::save(&result.index, 7, &fixture_snapshot(data)).unwrap();
}

#[test]
fn load_snapshot_is_none_without_a_snapshot() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    // Nothing is loaded, so there is nothing to describe yet.
    assert!(engine.debug_generation().unwrap() == 0);
}

#[test]
fn a_saved_snapshot_loads_with_a_new_generation() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let info = engine.load_snapshot().unwrap().expect("a snapshot");
    assert_eq!(info.generation, 1);
    assert!(info.nodes > 10);
    let disk = info.disk;
    // Fixture mode: a synthetic container twice the scan, half free.
    let scanned = disk.capacity / 2;
    assert!(scanned > 1_000_000, "scanned {scanned}");
    assert_eq!(disk.free, scanned);
    assert_eq!(disk.used, disk.capacity - disk.free);
    assert_eq!(disk.category_bytes.len(), 17);
    assert_eq!(disk.category_bytes.iter().sum::<u64>(), disk.used);
    assert_eq!(disk.files, 11);
    assert_eq!(engine.disk().unwrap(), disk);
    // A second load replaces the first.
    assert_eq!(engine.load_snapshot().unwrap().unwrap().generation, 2);
}

#[test]
fn version_1_snapshot_is_none_and_rescans() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let path = fixture_snapshot(data.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut old = b"GRNS".to_vec();
    old.extend_from_slice(&1u16.to_le_bytes());
    old.extend_from_slice(b"an old body");
    std::fs::write(&path, &old).unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    // A valid file of another version is kept: the next save replaces it.
    assert_eq!(std::fs::read(&path).unwrap(), old);
}

#[test]
fn corrupt_snapshot_is_deleted() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let path = fixture_snapshot(data.path());
    let mut bytes = std::fs::read(&path).unwrap();
    let mid = bytes.len() / 2;
    bytes.truncate(mid);
    std::fs::write(&path, &bytes).unwrap();
    let engine = engine_for(&f, data.path());
    assert!(engine.load_snapshot().unwrap().is_none());
    assert!(!path.exists(), "the corrupt snapshot is deleted (spec §4)");
}

#[test]
fn stale_generation_ref_is_refused() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let g = engine.load_snapshot().unwrap().unwrap().generation;
    assert_eq!(
        engine
            .debug_resolve(NodeRef {
                generation: g,
                id: 1
            })
            .unwrap(),
        1
    );
    for generation in [g + 1, g - 1, 0] {
        let err = engine
            .debug_resolve(NodeRef { generation, id: 1 })
            .unwrap_err();
        assert!(
            matches!(err, FfiError::Changed { ref path } if path.is_empty()),
            "{err:?}"
        );
    }
}

#[test]
fn out_of_range_ref_is_refused_not_panicking() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    save_fixture_snapshot(&f, data.path());
    let engine = engine_for(&f, data.path());
    let g = engine.load_snapshot().unwrap().unwrap().generation;
    for id in [u32::MAX, u32::MAX - 1, 1_000_000] {
        let err = engine
            .debug_resolve(NodeRef { generation: g, id })
            .unwrap_err();
        assert!(matches!(err, FfiError::NotFound { .. }), "{err:?}");
    }
    // With nothing loaded, every ref is stale.
    let empty = engine_for(&f, tempfile::tempdir().unwrap().path());
    let err = empty
        .debug_resolve(NodeRef {
            generation: 1,
            id: 1,
        })
        .unwrap_err();
    assert!(matches!(err, FfiError::Changed { .. }), "{err:?}");
}

#[test]
fn panics_become_internal_errors() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let engine = engine_for(&f, data.path());
    match engine.debug_panic() {
        Err(FfiError::Io { path, message }) => {
            assert_eq!(path, "");
            assert!(message.starts_with("internal error"), "{message}");
            assert!(message.contains("debug_panic"), "{message}");
        }
        other => panic!("expected Io, got {other:?}"),
    }
    // The engine still answers afterwards.
    assert!(engine.load_snapshot().unwrap().is_none());
}

#[test]
fn a_missing_fixture_root_is_not_found() {
    let data = tempfile::tempdir().unwrap();
    let err = Engine::new(EngineConfig {
        data_dir: Some(data.path().to_string_lossy().into_owned()),
        fixture_root: Some(data.path().join("nope").to_string_lossy().into_owned()),
    })
    .err()
    .expect("an error");
    assert!(matches!(err, FfiError::NotFound { .. }), "{err:?}");
}
