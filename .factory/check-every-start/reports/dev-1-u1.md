# TICKET-1: Look for a new version at every start (dev-1, blueprint 1a7fd1d-dirty)

Head: `41bb66c61295cfebec0183aba59d307a987986e1` on `factory/check-every-start/u1`, one commit on main `80f6abc`. Not pushed.

## How it works

- `Updater::started` checks at every start. `Updater::time_passed(now)` checks when the last answer of a server is a day old,
  and not within an hour after a check without an answer.
- The app tells the clock time every minute, only while `Updater::checks_itself()`. A timer of a day would stand still while
  the Mac sleeps; now the first tick after waking sees that the day has passed.
- While a version is on offer, the daily check runs without changing the state. So the strip does not flicker, and the offer
  is not lost when the check fails. The notes stay unfolded when the same version is found again.
- `last_check` is gone from `Settings`: the times are only needed while Datadam runs.

## Evidence per requirement

Tests are in `usecase/update.rs`, those marked (app) in `tests/updates_app.rs`.

| | Test |
|---|---|
| 1 | `every_start_checks` |
| 2 | `it_checks_again_a_day_after_the_last_answer_of_a_server` (also after three days asleep), `a_check_that_failed_is_repeated_after_an_hour`, `a_check_the_user_asked_for_counts_for_the_day`, `a_clock_that_was_set_back_does_not_stop_the_checks`, `an_open_datadam_checks_again_after_a_day` (app) |
| 3 | `a_failed_check_is_only_shown_when_asked`, `a_check_that_failed_is_repeated_after_an_hour`, `an_open_datadam_checks_again_after_a_day` (app) |
| 4 | `the_daily_check_leaves_an_update_alone`, `an_answer_does_not_touch_an_update_that_began_during_the_daily_check`, `a_version_on_offer_stays_during_the_daily_check` |
| 5 | `after_later_the_same_version_shows_again_with_the_next_daily_check`, `later_during_the_daily_check_counts_for_that_version` |
| 6 | `it_does_not_check_by_itself_when_turned_off_or_blocked`, `turning_checking_on_or_off_works_at_once`, `turned_off_during_a_check_nothing_is_downloaded`, `with_checking_off_nothing_is_sent_until_it_is_turned_on` (app) |
| 7 | `updating_automatically_follows_the_daily_check` |
| Settings | `settings_are_exchanged_with_the_first_versions` (`domain/update.rs`), with a copy of the old fields |
| No timer | `a_timer_runs_only_while_datadam_checks_by_itself` (app) |

## Checks, on the committed head

- `cargo test --workspace`: 625 passed, 0 failed, and `quit_hook` passed. Clippy: no warnings in our code. fmt: clean.
- Test first: the core tests ran against empty stubs, and four of the five new app tests before the app was connected; they
  failed. The fifth, `no_check_overtakes_the_clean_up_at_the_start`, fails when I take its guard out.
  Not seen failing: `the_daily_check_leaves_an_update_alone` and
  `an_answer_does_not_touch_an_update_that_began_during_the_daily_check`, which an empty stub passes, and
  `settings_are_exchanged_with_the_first_versions`, written together with the change.

## Not run: the end-to-end update test

`datadam-release/tests/update_end_to_end.rs` relied on "once a day", so I changed it. It compiles, but **I did not run it**: it
opens Datadam in the foreground and would take the human's focus. Without `DATADAM_TEST_UPDATE=1` it skips itself, so the green
suite says nothing about it. Someone has to run this when that is fine:

    DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end

## Choices for the reviewer

1. Turning "Check automatically" on checks at once, unless a server answered in the last day of this run.
2. After Later on a **failed** update the strip is gone, so the daily check goes on; what it finds is offered. While the
   strip shows the failure, there is no daily check.
3. With "Check automatically" turned off during a check, a version that is found is offered but not downloaded.
4. When a server answers the daily check with no newer version, an earlier offer disappears, as with Check for updates….
5. After waking, the first check can come before the network is back. The next one is then an hour later.

Also not checked: the real app, a real night of sleep, and a Linux build.
