# Closeout: look for a new version at every start

One unit, on main as 41bb66c. Review: APPROVE in round 1. QA: `suite`, by the reviewer (macOS 625, Linux 587 tests).

- **Not run: the end-to-end update test**, which was changed and takes the foreground. Run it once before the next release:
  `DATADAM_TEST_UPDATE=1 cargo test -p datadam-release --test update_end_to_end`
- Installed 0.1.0 and 0.2.0 keep checking once a day; the change works from the first release that has it.
- Follow-ups: N1 (D1), and the question before deleting a connection with an open transaction.
