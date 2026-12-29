# Look for a new version at every start

Author: orchestrator. Approved by the human on 2026-12-29. Size: small, one unit.

## Why

The human restarted 0.1.0 with "Check automatically" on, and was not told about 0.2.0. The check at the start runs at most once in 24
hours, and a version that was found is forgotten when the app closes. So a restart can hide a known update for a day.

## What

1. With "Check automatically" on, Datadam checks at **every** start, whenever the last check was.
2. While it stays open, it checks again once 24 hours have passed since the last answer of a server. Wall-clock time: a Mac that slept through
   the moment checks soon after it wakes. A check that failed (offline) does not count, and is not repeated more than about once an hour.
3. An automatic check stays quiet as now: no message when there is nothing new or when it fails, only the log.
4. It never disturbs an update in progress, one that is ready or installed, or the strip of a failed update.
5. After Later, the same version may show again at the next start or the next daily check, not sooner.
6. With "Check automatically" off, nothing is sent unless the user asks. Turning it on or off works at once, also for the daily check.
7. "Update automatically" follows every automatic check, as it does now for the one at the start.

`settings.json` written by 0.1.0 and 0.2.0 still loads, and those versions can still read what this one writes. Drop `last_check` if nothing needs it.

The rules stay in `datadam_core::usecase::update`; the app only supplies the time. No timer when automatic checks are off or updating is
not possible. The README ("at most once a day") and the comments say what is true.

## Not in this task

The version number, a release, the CHANGELOG (that comes with the version), and the question before deleting a connection.
