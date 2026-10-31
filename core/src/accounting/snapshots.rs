//! Local Time Machine / APFS snapshots, via `tmutil listlocalsnapshots /`.

use std::process::Command;
use std::time::Duration;

use super::run_with_timeout;

const TMUTIL: &str = "/usr/bin/tmutil";

/// How long `tmutil listlocalsnapshots` may take before it is killed.
const TMUTIL_TIMEOUT: Duration = Duration::from_secs(10);

/// Parses `tmutil listlocalsnapshots` output: a `Snapshots for disk /:` header
/// followed by one snapshot name per line.
pub fn parse(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Snapshots for"))
        .map(str::to_owned)
        .collect()
}

/// Names of the local snapshots on `/`. Empty if there are none or `tmutil`
/// fails or doesn't finish within [`TMUTIL_TIMEOUT`].
pub fn local_snapshots() -> Vec<String> {
    match run_with_timeout(
        Command::new(TMUTIL).args(["listlocalsnapshots", "/"]),
        TMUTIL_TIMEOUT,
    ) {
        Ok(out) => parse(&String::from_utf8_lossy(&out.stdout)),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tmutil_output() {
        assert_eq!(
            parse("Snapshots for disk /:\ncom.apple.TimeMachine.2026-10-30-091200.local\n"),
            vec!["com.apple.TimeMachine.2026-10-30-091200.local"]
        );
    }

    #[test]
    fn parses_tmutil_no_snapshots() {
        assert!(parse("Snapshots for disk /:\n").is_empty());
    }

    #[test]
    fn trims_names_and_skips_blank_lines() {
        assert_eq!(
            parse("Snapshots for disk /:\n\n  a.local \r\n\nb.local\n"),
            vec!["a.local", "b.local"]
        );
    }
}
