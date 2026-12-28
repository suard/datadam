# Decisions: cmd-q-en-ci

- **D1. The question to quit is drawn on top of every other dialog, on Linux and Windows too.** This departs from "nothing changes on
  Linux and Windows" in the spec. Before, it was drawn under the delete question and the foreign key pop-up, while Escape already
  answered it first, so someone could cancel a question they could not see. (dev-1; reviewer agrees)
- **D2. Cmd+Q, the menu and the Dock get "cancel" from macOS's point of view; Datadam then asks and quits by itself.** With "later", a
  second `terminate:` ends the app without asking. Only a logout, restart or shutdown gets "later". Price: a script that asks
  Datadam to quit hears "cancelled". (dev-1; reviewer confirmed it separately)
- **D3. Datadam comes to the front when macOS wanted to quit and there is a question.** Otherwise a Dock quit seems to do nothing.
- **D4. Review round 1 of U1 (APPROVE on 00eddc0): S1, N1 and N4 are fixed before landing.** S1 because the spec says "quits at once".
- **D5. Follow-ups, not in this task:** N2 (a logout can cut off an install or an export that is being written; it could before too) and
  N3 (a transaction that starts during the clean-up ends without a question; hard to reach, and shorter after S1).
- **D6. U2 landed first**, as 5038d2d, so that CI could prove itself. Its first run on GitHub is green: 544 tests.
- **D7. QA of U1 (PASS_WITH_FINDINGS on 15b176d) does not hold up landing.** Q1 (deleting a connection drops its open transaction
  without a question) and Q2 (a click in a password field can crash the app, a bug in iced) are older than this task. Q3 (2 seconds
  with a running query) is accepted: it is a limit, not a hang. All three are follow-ups.
