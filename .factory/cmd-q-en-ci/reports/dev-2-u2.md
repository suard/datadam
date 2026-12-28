# dev-2, U2: test every push on Linux

Head: `5de33fc11b5b0ce0c146f85d0f9761f1b4c92bc0` on `factory/cmd-q-en-ci/u2` (one commit on 43b4aea). Not pushed.

## Done

- `.github/workflows/ci.yml`: format, clippy with `-D warnings`, and `cargo test --workspace --locked` in one Linux job. `contents: read`, no secrets, 30 minutes at most, `actions/checkout` pinned to the same kind of commit pin as in `release.yml` (v7.0.1).
- `README.md`, "Testing": one sentence on what runs where.
- No Rust code changed: everything built and passed on Linux as it was.

## Decisions

- **Runner `ubuntu-24.04-arm`**: 2-core Arm costs $0.005 a minute in a private repo, 2-core x64 $0.006. `ubuntu-slim` ($0.002) is cheaper, but stops every job after 15 minutes, which conflicts with the limit of 30 in the spec.
- **No cache**: the three steps took 2m20s from an empty target directory on 2 CPUs.
- **Pushes and forks**: `push` on `**` (branches, not tags). `pull_request` starts for every pull request, but the job is skipped when it comes from this repo, so those show a skipped run.
- **Cancelling**: one group per branch. On `main` every run has its own group. Only turning off `cancel-in-progress` there is not enough: GitHub also drops an older run that is still waiting.
- **No debug info, no incremental build**: with debug info the build took almost 10 GB, and the runner has a 14 GB disk. Without it: 2.5 GB.

## Checks

| Where | fmt | clippy | tests |
|---|---|---|---|
| macOS, commit 5de33fc | clean | clean | 580 passed, 0 failed |
| Linux container, 2 CPUs, 8 GB, normal user, Rust 1.100.1 | clean | clean, 54 s | 544 passed, 0 failed, 85 s |

The container (Ubuntu 24.04, arm64) ran the commands taken from `ci.yml` on the source of 43b4aea; the commit adds only `ci.yml` and the README sentence. It had only `build-essential curl ca-certificates git` and Rust, so no other system packages are needed.

An earlier container run as root had one failure: `config_file::tests::a_file_that_cannot_be_set_aside_stops_the_save`. Root can write in the read-only folder that this test makes. GitHub's runner uses a normal user, and as a normal user it passes. The test is unchanged.

## Not run on Linux

These 36 tests are only compiled on macOS (580 - 544). They run at each release, in `release.yml`:

```
bundle::a_build_with_another_address_or_key_needs_test
bundle::a_failure_leaves_nothing_in_the_way_of_the_next_try
bundle::only_a_program_for_apple_silicon_is_accepted
bundle::the_app_is_signed_before_and_after_the_zip
bundle::what_is_already_there_is_never_replaced
datadam_updates_itself
mac_app::tests::a_failed_download_leaves_the_app_as_it_was
mac_app::tests::a_failed_update_leaves_what_another_datadam_staged
mac_app::tests::a_folder_that_another_datadam_made_anew_is_left_alone
mac_app::tests::a_folder_that_cannot_be_written_to_is_named
mac_app::tests::a_folder_that_is_a_link_is_refused
mac_app::tests::a_folder_that_is_removed_during_an_update_does_not_stop_the_next
mac_app::tests::a_folder_that_others_can_write_to_is_refused
mac_app::tests::a_lock_that_is_a_link_is_refused
mac_app::tests::a_panic_while_downloading_does_not_keep_the_lock
mac_app::tests::a_release_is_downloaded_checked_and_swapped_in
mac_app::tests::a_second_datadam_never_loses_the_last_version_that_worked
mac_app::tests::a_second_datadam_waits_its_turn
mac_app::tests::a_staged_app_in_a_folder_that_cannot_be_written_to_stays
mac_app::tests::a_staged_app_that_was_changed_is_not_installed
mac_app::tests::a_staged_version_waits_and_a_newer_one_replaces_it
mac_app::tests::a_version_for_a_newer_macos_or_that_cannot_start_is_refused
mac_app::tests::a_version_that_is_on_disk_already_is_not_downloaded_again
mac_app::tests::a_wrong_app_in_a_signed_zip_leaves_the_app_as_it_was
mac_app::tests::an_app_in_the_wrong_place_is_not_ready_and_stays_untouched
mac_app::tests::an_older_version_that_is_left_ready_is_never_swapped_back
mac_app::tests::cancelling_leaves_the_app_as_it_was
mac_app::tests::cleaning_up_spares_an_update_on_another_thread
mac_app::tests::leftovers_of_a_download_are_removed_at_the_next
mac_app::tests::many_that_begin_and_clean_up_at_once_only_find_each_other_busy
mac_app::tests::relaunching_starts_the_app_with_the_same_home
mac_app::tests::starting_an_app_that_is_gone_fails
mac_app::tests::the_bundle_is_found_from_the_program_in_it
mac_app::tests::the_folder_is_only_for_this_user
mac_app::tests::versions_of_macos_are_compared_by_number
platform::tests::only_a_program_inside_an_app_has_an_icon_of_its_own
```

Some tests count as passed on both systems but return at once without an environment variable, so CI does not really test these parts either:

- MySQL/MariaDB: `DATADAM_TEST_PORT`
- PostgreSQL: `DATADAM_TEST_PG_PORT`, `DATADAM_TEST_PG_TLS`
- Keychain: `DATADAM_TEST_KEYCHAIN`
- `relaunching_starts_the_app_with_the_same_home` and `datadam_updates_itself` (macOS only): `DATADAM_TEST_UPDATE`. `release.yml` does not set it, so these two do nothing at a release either.

## Not checked

- The workflow has not run on GitHub, because I do not push. It parses as YAML; `actionlint` is not installed here. The first push is the real test.
- The fork condition, cancelling, and the separate runs on `main` can only be seen on GitHub.
- The readme of the arm64 image does not list clippy. The script that builds that image (`install-rust.sh` in actions/runner-images) does install it.
- The image follows stable Rust, so a new Rust version can bring new clippy warnings and turn CI red without a change here. `release.yml` has the same.

## Left behind

- Docker stopped answering around my cleanup (a `docker ps` that is not mine, pid 16642, was already hanging before it): `docker rm -f dd-dev-2-linux`, `docker ps` and `docker version` all hang. I did not restart it, because others use it. The container `dd-dev-2-linux` may therefore still exist. Once Docker answers: `docker rm -f dd-dev-2-linux`.
- The image `ubuntu:24.04` was not on this computer before; I pulled it and did not remove it.
- The build directory in the worktree and the copies in my scratchpad are removed.

Nit N1 fixed: 5038d2da028204ef8a07922600cda7f4e8259cf4
