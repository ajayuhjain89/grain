//! Demo mode (`EngineConfig::demo`): the made-up 494 GB Mac the DEBUG app's
//! screenshots show, loaded as the snapshot, with a temp data dir.

use grain_ffi::{Engine, EngineConfig, ScanListener, ScanProgressInfo, ScanRequest, ScanSummary};
use std::sync::Arc;

const GB: f64 = 1e9;

fn demo(data: &std::path::Path) -> Arc<Engine> {
    Engine::new(EngineConfig {
        data_dir: Some(data.to_string_lossy().into_owned()),
        demo: true,
        ..Default::default()
    })
    .expect("engine")
}

#[test]
fn demo_mode_loads_the_made_up_disk_and_never_scans() {
    let data = tempfile::tempdir().unwrap();
    let engine = demo(data.path());
    let info = engine.load_snapshot().unwrap().expect("the demo disk");
    let disk = info.disk;
    assert_eq!(disk.name, "Macintosh HD");
    assert!((494.0..495.0).contains(&(disk.capacity as f64 / GB)));
    let free = disk.free as f64 / GB;
    assert!((70.0..75.0).contains(&free), "free {free}");
    assert!((24.0..28.0).contains(&(disk.macos as f64 / GB)));
    assert!((35.0..41.0).contains(&(disk.system_data as f64 / GB)));
    assert_eq!(engine.disk().unwrap(), disk);
    // No snapshot is written for it.
    assert!(!data.path().join("snapshots").exists());

    struct Ignore;
    impl ScanListener for Ignore {
        fn on_progress(&self, _: ScanProgressInfo) {}
        fn on_finished(&self, _: ScanSummary) {}
        fn on_failed(&self, _: grain_ffi::FfiError) {}
    }
    assert!(engine
        .start_scan(ScanRequest::default(), Arc::new(Ignore))
        .is_err());
}

#[test]
#[ignore = "prints what the engine finds on the demo disk"]
fn print_demo_pages() {
    let data = tempfile::tempdir().unwrap();
    let engine = demo(data.path());
    let info = engine.load_snapshot().unwrap().unwrap();
    println!("{:#?}", info.disk);
    std::thread::sleep(std::time::Duration::from_secs(2));
    println!("{:#?}", engine.system_data());
    println!("{:#?}", engine.macos_items());
    println!("{:#?}", engine.suggestions());
    println!("{:#?}", engine.junk_findings());
}
