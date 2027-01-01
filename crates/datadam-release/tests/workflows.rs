//! Runs the scripts in `.github/workflows` that decide about a release, as they
//! are there, with a `gh` that gives the answers of a test. Those are shaped
//! like the real ones for version 0.10.0. Needs `bash` and `jq`.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use serde_json::{Value, json};

#[path = "../src/testing.rs"]
mod testing;

use testing::TempDir;

const REPO: &str = "suard/datadam";
const SHA: &str = "58e956fc060f5ecf9d00aa9abbd5b45335cf28b6";
const NO_MAC: &str =
    "The job was not acquired by Runner of type hosted even after multiple attempts";

/// Gives the next answer for an address, and the last one again after that.
/// Without an answer it fails as `gh` does, with the error on stdout too.
const GH: &str = r#"#!/bin/bash
echo "$*" >> "$FAKE/calls"
[ "$1" = api ] || exit 2
[ "$2" = --method ] && exit 0
key=${2%%\?*}; dir="$FAKE/answers/${key//\//_}"
n=$(cat "$dir/next" 2>/dev/null || echo 0)
[ -e "$dir/$((n + 1))" ] && echo $((n + 1)) > "$dir/next"
if [ ! -s "$dir/$n" ]; then echo '{"message":"Server Error"}'; exit 1; fi
cat "$dir/$n"
"#;

/// Does not wait, and ends a script that would go on for ever.
const SLEEP: &str = r#"#!/bin/bash
echo x >> "$FAKE/sleeps"
[ "$(wc -l < "$FAKE/sleeps")" -lt 60 ]
"#;

fn workflow(file: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(root.join(".github/workflows").join(file)).unwrap()
}

/// The script of a step in `file`.
fn script(file: &str, step: &str) -> String {
    let text = workflow(file);
    let (_, step) = text.split_once(&format!("- name: {step}\n")).unwrap();
    let (_, script) = step.split_once("        run: |\n").unwrap();
    let indent = "          ";
    let lines = script
        .lines()
        .take_while(|line| line.is_empty() || line.starts_with(indent));
    lines
        .map(|line| line.strip_prefix(indent).unwrap_or(line).to_string() + "\n")
        .collect()
}

struct GitHub(TempDir);

struct Ended {
    good: bool,
    text: String,
    /// How often the run was started again.
    again: usize,
}

impl GitHub {
    fn new() -> Self {
        Self(TempDir::new())
    }

    /// The folder with `gh` and `sleep`. One for all tests: macOS looks at each
    /// new program before it starts, which takes longer than the test.
    fn programs() -> &'static Path {
        static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
            let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("workflows");
            std::fs::create_dir_all(&dir).unwrap();
            for (name, text) in [("gh", GH), ("sleep", SLEEP)] {
                let path = dir.join(name);
                std::fs::write(&path, text).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            dir
        });
        &DIR
    }

    /// `Null` is a request that fails.
    fn answers(self, path: &str, answers: &[Value]) -> Self {
        let key = format!("repos/{REPO}/{path}").replace('/', "_");
        let dir = self.0.path().join("answers").join(key);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, answer) in answers.iter().enumerate() {
            let text = match answer {
                Value::Null => String::new(),
                answer => answer.to_string(),
            };
            std::fs::write(dir.join(n.to_string()), text).unwrap();
        }
        self
    }

    fn run(&self, script: &str, env: &[(&str, &str)]) -> Ended {
        let path = std::env::var("PATH").unwrap();
        // As GitHub starts a step with `shell: bash`.
        let output = Command::new("bash")
            .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", script])
            .env("PATH", format!("{}:{path}", Self::programs().display()))
            .env("FAKE", self.0.path())
            .env("REPO", REPO)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let calls = std::fs::read_to_string(self.0.path().join("calls")).unwrap();
        let text = [output.stdout, output.stderr].concat();
        Ended {
            good: output.status.success(),
            text: String::from_utf8(text).unwrap(),
            again: calls.matches("rerun-failed-jobs").count(),
        }
    }
}

/// `base` with other values for some fields.
fn with(mut base: Value, changes: Value) -> Value {
    for (name, value) in changes.as_object().unwrap() {
        base[name] = value.clone();
    }
    base
}

fn mac_run(changes: Value) -> Value {
    let run = json!({
        "id": 7, "name": "macOS", "path": ".github/workflows/macos.yml",
        "head_sha": SHA, "head_branch": "main", "event": "push",
        "head_repository": { "full_name": REPO },
        "status": "completed", "conclusion": "success", "run_attempt": 1,
    });
    with(run, changes)
}

fn mac_job(changes: Value) -> Value {
    let step = |name: &str| json!({ "name": name, "status": "completed", "conclusion": "success" });
    let job = json!({
        "id": 70, "name": "test", "head_sha": SHA, "labels": ["macos-26"],
        "status": "completed", "conclusion": "success", "runner_id": 1_000_000_160,
        "steps": [step("Set up job"), step("Test"), step("Random walk"), step("Time limit"),
            step("Clippy")],
    });
    with(job, changes)
}

fn without_a_mac(name: &str) -> Value {
    mac_job(json!({ "name": name, "conclusion": "cancelled", "runner_id": 0, "steps": [] }))
}

fn runs(runs: &[Value]) -> Value {
    json!({ "total_count": runs.len(), "workflow_runs": runs })
}

fn jobs(jobs: &[Value]) -> Value {
    json!({ "total_count": jobs.len(), "jobs": jobs })
}

mod tested {
    use super::*;

    const RUNS: &str = "actions/workflows/macos.yml/runs";
    const JOBS: &str = "actions/runs/7/attempts/1/jobs";

    fn wait(github: &GitHub) -> Ended {
        let step = "The tests on a Mac have succeeded for this commit";
        let script = script("release.yml", step);
        github.run(&script, &[("SHA", SHA), ("TRIES", "40")])
    }

    fn passes(answers: &[Value], job: Value) -> Ended {
        wait(
            &GitHub::new()
                .answers(RUNS, answers)
                .answers(JOBS, &[jobs(&[job])]),
        )
    }

    fn refused(answers: &[Value], job: Value, why: &str) {
        let ended = passes(answers, job);
        assert!(!ended.good, "{answers:?}\n{}", ended.text);
        assert!(ended.text.contains(why), "{answers:?}\n{}", ended.text);
    }

    #[test]
    fn a_release_goes_on_after_the_tests_on_a_mac() {
        for run in [
            mac_run(json!({})),
            mac_run(json!({ "event": "workflow_dispatch" })),
        ] {
            let ended = passes(&[runs(&[run])], mac_job(json!({})));
            assert!(ended.good, "{}", ended.text);
        }
    }

    #[test]
    fn it_waits_for_a_run_that_is_late_or_not_done() {
        let answers = [
            runs(&[]),
            Value::Null,
            runs(&[mac_run(json!({ "status": "queued", "conclusion": null }))]),
            runs(&[mac_run(
                json!({ "status": "in_progress", "conclusion": null }),
            )]),
            runs(&[mac_run(json!({}))]),
        ];
        let ended = passes(&answers, mac_job(json!({})));
        assert!(ended.good, "{}", ended.text);
        assert!(ended.text.contains("There is no run"), "{}", ended.text);
        assert!(ended.text.contains("No answer"), "{}", ended.text);
        assert!(ended.text.contains("(queued/null)"), "{}", ended.text);
    }

    #[test]
    fn another_run_never_counts() {
        for change in [
            json!({ "head_sha": "01c25be0000000000000000000000000000000000" }),
            json!({ "head_branch": "factory/other" }),
            json!({ "event": "pull_request" }),
            json!({ "event": "schedule" }),
            json!({ "path": ".github/workflows/ci.yml" }),
            json!({ "head_repository": { "full_name": "someone/datadam" } }),
            json!({ "conclusion": "skipped" }),
        ] {
            let answers = [runs(&[mac_run(change)])];
            refused(&answers, mac_job(json!({})), "never started");
        }
        refused(&[runs(&[])], mac_job(json!({})), "never started");
    }

    #[test]
    fn a_run_without_the_tests_does_not_count() {
        let without = |skipped: &str| {
            let steps = ["Test", "Random walk", "Time limit", "Clippy"].map(|name| {
                let conclusion = if name == skipped {
                    "skipped"
                } else {
                    "success"
                };
                json!({ "name": name, "conclusion": conclusion })
            });
            json!({ "steps": steps })
        };
        for change in [
            json!({ "conclusion": "skipped" }),
            json!({ "name": "other" }),
            json!({ "labels": ["ubuntu-24.04-arm"] }),
            json!({ "head_sha": "01c25be0000000000000000000000000000000000" }),
            without("Test"),
            without("Random walk"),
            without("Time limit"),
            without("Clippy"),
            json!({ "steps": [] }),
        ] {
            let answers = [runs(&[mac_run(json!({}))])];
            refused(&answers, mac_job(change), "without testing");
        }
    }

    #[test]
    fn a_failure_stops_the_release() {
        let failed = mac_run(json!({ "conclusion": "failure" }));
        let job = mac_job(json!({ "conclusion": "failure" }));
        refused(
            &[runs(std::slice::from_ref(&failed))],
            job.clone(),
            "failed",
        );
        // The newest counts, in whatever order they come.
        let older = mac_run(json!({ "id": 6 }));
        refused(
            &[runs(&[older.clone(), failed.clone()])],
            job.clone(),
            "failed",
        );
        refused(&[runs(&[failed, older])], job, "failed");
        for conclusion in ["cancelled", "timed_out", "action_required"] {
            let run = mac_run(json!({ "conclusion": conclusion }));
            refused(&[runs(&[run])], mac_job(json!({})), "did not succeed");
        }
    }

    #[test]
    fn it_does_not_wait_for_ever() {
        let run = mac_run(json!({ "status": "in_progress", "conclusion": null }));
        refused(&[runs(&[run])], mac_job(json!({})), "in time");
        refused(&[Value::Null], mac_job(json!({})), "in time");
    }

    #[test]
    fn without_a_mac_it_waits_for_the_next_attempt() {
        let attempt = |n: u32, conclusion: &str| {
            runs(&[mac_run(
                json!({ "run_attempt": n, "conclusion": conclusion }),
            )])
        };
        let github = GitHub::new()
            .answers(RUNS, &[attempt(1, "failure"), attempt(2, "success")])
            .answers(JOBS, &[jobs(&[without_a_mac("test")])])
            .answers(
                "actions/runs/7/attempts/2/jobs",
                &[jobs(&[mac_job(json!({}))])],
            );
        let ended = wait(&github);
        assert!(ended.good, "{}", ended.text);

        // Nobody starts it again after the fourth.
        let github = GitHub::new()
            .answers(RUNS, &[attempt(4, "failure")])
            .answers(
                "actions/runs/7/attempts/4/jobs",
                &[jobs(&[without_a_mac("test")])],
            );
        let ended = wait(&github);
        assert!(!ended.good);
        assert!(ended.text.contains("failed"), "{}", ended.text);
    }
}

mod no_mac {
    use super::*;

    const RUN: &str = "actions/runs/9";
    const NOTES: &str = "check-runs/70/annotations";

    fn release_run(changes: Value) -> Value {
        let run = json!({
            "id": 9, "name": "Release", "path": ".github/workflows/release.yml",
            "head_sha": SHA, "head_branch": "v0.10.0", "event": "push",
            "head_repository": { "full_name": REPO },
            "status": "completed", "conclusion": "failure", "run_attempt": 1,
        });
        with(run, changes)
    }

    fn attempt(n: u32) -> Value {
        release_run(json!({ "run_attempt": n }))
    }

    fn skipped() -> Value {
        json!({ "id": 71, "name": "release", "conclusion": "skipped", "runner_id": null,
                "labels": ["ubuntu-24.04-arm"], "steps": [] })
    }

    fn note(message: &str) -> Value {
        // The real answer has this second one, also for jobs that went well.
        json!([{ "annotation_level": "failure", "message": message },
               { "annotation_level": "notice", "message": "Due to capacity constraints" }])
    }

    fn look(github: &GitHub, attempt: &str) -> Ended {
        let script = script("no-mac.yml", "Start again if there was no Mac");
        github.run(&script, &[("RUN_ID", "9"), ("ATTEMPT", attempt)])
    }

    /// A run of which every attempt ends with these jobs.
    fn github(answers: &[Value], ended: &[Value], message: &str) -> GitHub {
        (1..=5).fold(
            GitHub::new()
                .answers(RUN, answers)
                .answers(NOTES, &[note(message)]),
            |github, n| {
                github.answers(&format!("actions/runs/9/attempts/{n}/jobs"), &[jobs(ended)])
            },
        )
    }

    fn left_alone(answers: &[Value], ended: &[Value], message: &str) {
        let ended = look(&github(answers, ended, message), "1");
        assert!(ended.good, "{}", ended.text);
        assert_eq!(ended.again, 0, "{}", ended.text);
    }

    #[test]
    fn without_a_mac_it_starts_again_until_there_is_one() {
        for path in ["release.yml", "macos.yml"] {
            let path = format!(".github/workflows/{path}");
            let first = release_run(json!({ "path": path }));
            let next =
                |changes: Value| with(with(first.clone(), json!({"run_attempt": 2})), changes);
            let answers = [
                first.clone(),
                // GitHub can still show the attempt before it for a moment.
                first.clone(),
                next(json!({ "status": "queued", "conclusion": null })),
                next(json!({ "conclusion": "success" })),
            ];
            let ended = look(
                &github(&answers, &[without_a_mac("build"), skipped()], NO_MAC),
                "1",
            );
            assert!(ended.good, "{}", ended.text);
            assert_eq!(ended.again, 1, "{}", ended.text);
        }
    }

    #[test]
    fn it_stops_after_four_attempts() {
        let answers = [attempt(1), attempt(2), attempt(3), attempt(4)];
        let jobs = [without_a_mac("build"), skipped()];
        let ended = look(&github(&answers, &jobs, NO_MAC), "1");
        assert_eq!(ended.again, 3, "{}", ended.text);
        assert!(!ended.good, "a person has to see it");
        let ended = look(&github(&[attempt(4)], &jobs, NO_MAC), "4");
        assert_eq!(ended.again, 0, "{}", ended.text);
    }

    #[test]
    fn it_only_starts_again_what_got_no_mac() {
        let run = [attempt(1)];
        let failed = mac_job(json!({ "id": 72, "name": "other", "conclusion": "failure" }));
        // A failed test, alone and next to a job without a Mac.
        left_alone(&run, std::slice::from_ref(&failed), NO_MAC);
        left_alone(&run, &[without_a_mac("build"), failed], NO_MAC);
        // A refused approval: no runner and no steps either.
        let refused = json!({ "conclusion": "failure", "runner_id": 0, "steps": [] });
        left_alone(&run, &[mac_job(refused)], NO_MAC);
        // The job that signs is never started again by itself.
        let linux = with(
            without_a_mac("release"),
            json!({ "labels": ["ubuntu-24.04-arm"] }),
        );
        left_alone(&run, &[linux], NO_MAC);
        // A Mac that went away halfway is something else, whatever is left of it.
        for change in [json!({ "steps": [] }), json!({ "runner_id": 0 })] {
            let job = with(mac_job(json!({ "conclusion": "cancelled" })), change);
            left_alone(&run, &[job], NO_MAC);
        }
        left_alone(
            &run,
            &[mac_job(json!({ "conclusion": "cancelled" }))],
            NO_MAC,
        );
        left_alone(&run, &[skipped()], NO_MAC);
        // Cancelled by a person: another note, and mostly another end too.
        let jobs = [without_a_mac("build"), skipped()];
        left_alone(&run, &jobs, "The run was canceled by @someone.");
        left_alone(
            &[release_run(json!({ "conclusion": "cancelled" }))],
            &jobs,
            NO_MAC,
        );
    }

    #[test]
    fn it_leaves_other_runs_alone() {
        let jobs = [without_a_mac("build"), skipped()];
        for change in [
            json!({ "path": ".github/workflows/ci.yml" }),
            json!({ "event": "pull_request" }),
            json!({ "head_repository": { "full_name": "someone/datadam" } }),
            // A person was first.
            json!({ "run_attempt": 2 }),
        ] {
            left_alone(&[release_run(change)], &jobs, NO_MAC);
        }
    }

    #[test]
    fn it_stops_watching_when_a_person_has_to_approve() {
        let waiting =
            release_run(json!({ "run_attempt": 2, "status": "waiting", "conclusion": null }));
        let jobs = [without_a_mac("build"), skipped()];
        let ended = look(&github(&[attempt(1), waiting], &jobs, NO_MAC), "1");
        assert!(ended.good, "{}", ended.text);
        assert_eq!(ended.again, 1);
    }

    #[test]
    fn a_short_failure_at_github_does_not_matter_and_a_long_one_shows() {
        let jobs = [without_a_mac("build"), skipped()];
        let done = release_run(json!({ "run_attempt": 2, "conclusion": "success" }));
        let answers = [Value::Null, attempt(1), Value::Null, done];
        let ended = look(&github(&answers, &jobs, NO_MAC), "1");
        assert!(ended.good, "{}", ended.text);
        assert_eq!(ended.again, 1);

        let ended = look(&github(&[Value::Null], &jobs, NO_MAC), "1");
        assert!(!ended.good);
        assert_eq!(ended.again, 0);
    }
}

mod tag {
    use super::*;

    fn look(answer: Value) -> Ended {
        let script = script("release.yml", "The tag is still on this commit");
        GitHub::new()
            .answers("commits/refs/tags/v0.10.0", &[answer])
            .run(&script, &[("SHA", SHA), ("TAG", "v0.10.0")])
    }

    #[test]
    fn only_the_commit_of_the_tag_is_signed() {
        let ended = look(json!({ "sha": SHA }));
        assert!(ended.good, "{}", ended.text);
        // Moved, removed or no answer, and an answer that says nothing.
        let moved = json!({ "sha": "01c25be0000000000000000000000000000000000" });
        for answer in [moved, Value::Null, json!({})] {
            let ended = look(answer);
            assert!(!ended.good);
            assert!(ended.text.contains("::error::"), "{}", ended.text);
        }
    }

    #[test]
    fn it_is_looked_at_before_the_key_is_there() {
        let release = workflow("release.yml");
        let at = |text: &str| release.find(text).unwrap();
        assert!(at("- name: The tag is still on this commit\n") < at("secrets."));
        assert_eq!(release.matches("secrets.").count(), 1);
    }
}

/// The scripts know these names; nothing else would notice a change.
#[test]
fn the_workflows_know_each_other() {
    let mac = workflow("macos.yml");
    for line in [
        "name: macOS\n",
        "\n  test:\n",
        "\n    runs-on: macos-26\n",
        "- name: Test\n        run: cargo test --workspace --locked\n",
        "- name: Clippy\n        run: cargo clippy --workspace --all-targets --locked -- -D warnings\n",
        "- name: Random walk\n",
        "run: cargo test --workspace --locked --test random_walk\n",
        "- name: Time limit\n",
        "if cargo test --release -p datadam --locked --test budget -- --ignored --nocapture; then\n",
    ] {
        assert!(mac.contains(line), "{line}");
    }
    let release = workflow("release.yml");
    assert!(release.contains("\nname: Release\n"));
    assert!(release.contains("\n  build:\n    needs: [tested, crates]\n    runs-on: macos-26\n"));
    assert!(release.contains("\n  crates:\n    uses: ./.github/workflows/crates.yml\n"));
    assert!(workflow("crates.yml").contains("\n  workflow_call:\n"));
    assert!(release.contains("\n  release:\n    needs: build\n"));
    assert!(workflow("no-mac.yml").contains("workflows: [Release, macOS]\n"));
}

/// A test that skips itself without a server looks as if it passed. So each
/// program with such tests has to be in the script that starts the servers.
#[test]
fn all_tests_with_a_server_run_in_ci() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = std::fs::read_to_string(root.join("scripts/test-servers.sh")).unwrap();
    assert!(script.contains("DATADAM_TEST_NO_SKIP=1"));
    assert!(workflow("ci.yml").contains("run: scripts/test-servers.sh\n"));

    let mut programs = 0;
    for name in std::fs::read_dir(root.join("crates")).unwrap() {
        let Ok(tests) = std::fs::read_dir(name.unwrap().path().join("tests")) else {
            continue;
        };
        for test in tests.map(|test| test.unwrap().path()) {
            let Ok(text) = std::fs::read_to_string(&test) else {
                continue;
            };
            if text.contains("\nmod server;\n") {
                let line = format!("--test {}\n", test.file_stem().unwrap().to_str().unwrap());
                assert!(script.contains(&line), "{line}");
                programs += 1;
            }
        }
    }
    assert_eq!(script.matches("    --test ").count(), programs);
}
