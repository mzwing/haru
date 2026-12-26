//! End-to-end tests that execute the compiled `haru` binary in an isolated state directory.

#![expect(
    clippy::tests_outside_test_module,
    reason = "integration test crate contains only tests"
)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

struct TestHarness {
    dir: TempDir,
}

impl TestHarness {
    fn new() -> Self {
        Self {
            dir: TempDir::new().expect("temp dir should be created"),
        }
    }

    fn state_file(&self) -> PathBuf {
        self.dir
            .path()
            .join("state")
            .join("haru")
            .join("state.json")
    }

    fn run(&self, envs: &[(&str, &str)], args: &[&str]) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_haru"));
        command
            .args(args)
            .env("HOME", self.dir.path())
            .env("XDG_STATE_HOME", self.dir.path().join("state"))
            .env_remove("HARU_LANG");
        for (key, value) in envs {
            command.env(key, value);
        }

        let output = command.output().expect("haru binary should run");
        assert!(
            output.status.success(),
            "haru failed with status {}: stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );

        String::from_utf8(output.stdout).expect("haru stdout should be valid UTF-8")
    }
}

#[test]
fn fresh_status_is_read_only() {
    let harness = TestHarness::new();

    let english = harness.run(&[("HARU_LANG", "en")], &["--status"]);
    assert!(
        english.contains("last seen: never"),
        "expected fresh English status to show never: {english}"
    );
    assert!(
        !harness.state_file().exists(),
        "English --status must not create state file"
    );

    let chinese = harness.run(&[], &["--lang", "zh", "--status"]);
    assert!(
        chinese.contains("上次见面：还没见过"),
        "expected fresh Chinese status to show never: {chinese}"
    );
    assert!(
        !harness.state_file().exists(),
        "Chinese --status must not create state file"
    );
}

#[test]
fn pat_and_feed_persist_and_update_status() {
    let harness = TestHarness::new();
    let en = &[("HARU_LANG", "en")];

    let first_pat = harness.run(en, &["--pat"]);
    assert!(
        first_pat.contains("you patted Haru 1 time today."),
        "expected singular pat count: {first_pat}"
    );

    let second_pat = harness.run(en, &["--pat"]);
    assert!(
        second_pat.contains("you patted Haru 2 times today."),
        "expected plural pat count: {second_pat}"
    );

    let first_feed = harness.run(en, &["--feed"]);
    assert!(
        first_feed.contains("you fed Haru 1 time today."),
        "expected singular feed count: {first_feed}"
    );

    let status = harness.run(en, &["--status"]);
    assert!(
        status.contains("mood: happy"),
        "expected happy mood after 3 interactions: {status}"
    );
    assert!(
        status.contains("pats today: 2   feeds today: 1"),
        "expected updated daily counts: {status}"
    );
    assert!(
        status.contains("total pats: 2  total feeds: 1"),
        "expected updated total counts: {status}"
    );
    let last_seen = status
        .lines()
        .find_map(|line| line.strip_prefix("last seen: "))
        .expect("status should include last seen line");
    assert_ne!(
        last_seen, "never",
        "expected recorded last seen date: {status}"
    );

    let saved = fs::read_to_string(harness.state_file()).expect("state file should exist");
    assert!(
        saved.contains(&format!(r#""last_seen": "{last_seen}""#)),
        "expected saved state to record last_seen={last_seen}: {saved}"
    );
    assert!(
        saved.contains(r#""pats_today": 2"#) && saved.contains(r#""total_pats": 2"#),
        "expected saved pat counts: {saved}"
    );
    assert!(
        saved.contains(r#""feeds_today": 1"#) && saved.contains(r#""total_feeds": 1"#),
        "expected saved feed counts: {saved}"
    );
}

#[test]
fn lang_selection_precedence_and_whitespace_fallback() {
    let harness = TestHarness::new();

    let override_out = harness.run(&[("HARU_LANG", "en")], &["--lang", "zh", "--status"]);
    assert!(
        override_out.contains("Haru 状态") && override_out.contains("心情："),
        "expected --lang zh to override HARU_LANG=en: {override_out}"
    );

    let env_out = harness.run(&[("HARU_LANG", "ja")], &["--status"]);
    assert!(
        env_out.contains("Haru のステータス") && env_out.contains("気分："),
        "expected HARU_LANG=ja to select Japanese: {env_out}"
    );

    let whitespace_out = harness.run(&[("HARU_LANG", "   ")], &["--status"]);
    assert!(
        !whitespace_out.trim().is_empty(),
        "expected whitespace HARU_LANG to fall back cleanly"
    );
}

#[test]
fn malformed_state_file_recovers_and_overwrites_valid_json() {
    let harness = TestHarness::new();
    let state_file = harness.state_file();
    fs::create_dir_all(state_file.parent().expect("state file should have parent"))
        .expect("state parent dir should be created");
    fs::write(&state_file, "{not valid json").expect("malformed state should be written");

    let pat = harness.run(&[("HARU_LANG", "en")], &["--pat"]);
    assert!(
        pat.contains("you patted Haru 1 time today."),
        "expected pat to recover from malformed state: {pat}"
    );

    let saved = fs::read_to_string(&state_file).expect("recovered state file should be readable");
    let trimmed = saved.trim();
    assert!(
        trimmed.starts_with('{') && trimmed.ends_with('}'),
        "expected recovered state to be JSON object: {saved}"
    );
    assert!(
        saved.contains(r#""pats_today": 1"#) && saved.contains(r#""total_pats": 1"#),
        "expected recovered state counts: {saved}"
    );
    assert!(
        !saved.contains("not valid json"),
        "expected malformed payload to be overwritten: {saved}"
    );
}
