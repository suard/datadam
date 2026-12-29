APPROVE

# Review: check-every-start, unit 1 (reviewer, blueprint 1a7fd1d-dirty)

Pinned commit `41bb66c61295cfebec0183aba59d307a987986e1`, base `80f6abc`, in my own clone. I would merge this.
No blocking findings. One nit (N1), which can wait.

## Checks I ran myself, on the pin

| Check | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| clippy, macOS | exit 0; only the known future-incompatibility note on the dependency `block` |
| `cargo test --workspace`, macOS | 625 passed, 0 failed |
| clippy, Linux (ubuntu 24.04 container) | exit 0 |
| `cargo test --workspace`, Linux | 587 passed, 0 failed |
| Random walk over `Updater`: 60,000 runs, 4.8 million steps, 26,740 daily checks beside another state | every rule held, except N1 (4 times) |
| 11 deliberate mistakes in `usecase/update.rs`, one at a time | each caught by a unit test |
| End-to-end update test | **not run**, as asked; read only. The suite skips it, so its green says nothing |

The walk mixes, in any order: time passing, a clock set back, answers with each kind of error or an older, same or newer version,
Later, Update, Check now, Cancel, both settings, and an update that succeeds or fails. The probes are not in the repo.

## Finding

**N1 (nit). Later on a failed update can be undone by a check that was already running.**
`crates/datadam-core/src/usecase/update.rs:271`, in `checked`
- Input: 0.10.0 is on offer and the daily check is running. The user presses Update, it fails, the user presses Later, and then the
  check answers with 0.10.0.
- Happens: the strip "Datadam 0.10.0 is available" comes back at once.
- Should: stay away until the next start or the next daily check (spec 5). `later` is recorded, but `same` only looks at `Available`,
  not at `Failed { release: Some(_), .. }`.
- Why only a nit: the update has to fail, and Later be pressed, within the few seconds that one small request takes. It costs one
  extra click.
- Fix: let the pattern match both: `State::Available(r) | State::Failed { release: Some(r), .. } if …`. With that, the walk finds no
  case any more and the core tests on updating still pass.

## The points you asked about

| Point | Judgement |
|---|---|
| Daily check beside Available or a dismissed failure | Right. The state stays, so nothing flickers, and a failed check keeps the offer. Never two requests at once. Check now takes over the running request |
| Update in progress when the answer comes | Preparing, Staged, Installing, Installed and a visible failure were never changed by a daily answer. The answer still counts for the day |
| The two settings | Off: no automatic check in any order. Turned off during a check: offered, not downloaded. Turned on: at once when due |
| A check every minute | Cannot happen. Ten days of minutes, from Idle, Available and a dismissed failure: 9 checks for each error kind that counts as an answer (404, status 500, bad signature, panic, and so on), 213 to 236 for offline, so about one an hour. A clock set back does not break this |
| Panic or lost answer | Does not block. `worker::downloading` turns a panic, or a thread that could not start, into an error. In the app, with a `latest` that always panics: no check for the rest of the day, then the next one. Each network step has a time limit |
| Clean-up against the first check | Right. `starting` holds back the timer and the setting until the clean-up has answered, and that answer also comes after a panic |
| Cost of the timer | One wake-up and one redraw a minute, by reading iced: it redraws after every message. No animation starts, and an open menu stays open (tested). By reading, it is an ordinary timer that takes no power assertion, so it does not keep the Mac awake. No timer when checking is off or not possible |
| `settings.json` with 0.1.0 and 0.2.0 | Right both ways: `#[serde(default)]` on both sides, compared with the source at tag `v0.1.0`, and unknown fields are ignored. An older version that reads our file just checks at its next start |
| README and comments | True. No "at most once a day" is left in the code or the README |

## Could it be much simpler?

No. The obvious smaller version goes through `Checking` for the daily check too. That makes the strip vanish for a moment and loses the
offer when offline, unless the old state is kept, which is what `Recheck` does. The two times are both needed: with one, a failed
Check now would shorten the day to an hour. Only `Recheck::later` guards something rare, and it is a few lines.

## dev-1's five choices

I agree with all five. One addition to 1: turning the check on also waits when a check failed less than an hour ago. That
follows from "not more than about once an hour" in spec 2.

## `update_end_to_end.rs`, by reading

I think it is right.
- `serve` clears the list of requests, so the second `sent_the_zip` can only be about the second start.
- The app makes its folder before it asks for the zip, so "the folder is gone" after `sent_the_zip` means thrown away, not "not yet
  made".
- `serve_nothing` answers 404. That is only logged, so the clean-up is all that happens at that start.
- In the last step of each update, 0.2.0 checks at its start and finds 0.2.0, which is not newer.
- Nothing still relies on "once a day".

Someone should run it once before the next release, when taking the focus is fine:
`DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end`

## Not checked

The end-to-end test, the real app, and a Mac that really sleeps and wakes.
