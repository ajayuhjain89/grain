import Testing

/// Tests that draw views inside an offscreen window (`Offscreen.renderInWindow`):
/// a `Table`'s rows and a lazy grid's cards only exist in a window. Making
/// the process's first windows and building their content holds the main
/// thread for seconds in a loaded debug run, which starved the parallel
/// run's timing tests (launch polling, the scan tick). So `make test-swift`
/// skips this suite in the parallel run and then runs it alone, in the same
/// debug build. `.serialized`: one window at a time.
/// The tests are in extensions next to the code they draw.
@Suite(.serialized) struct WindowRenderTests {}
