# Closeout: PostgreSQL adapter next to datadam-mysql

Factory: a08e169-dirty. GitHub mode: off. Everything is on local `main`; **nothing was pushed** (`.factory/rules.md`).

Datadam connects to PostgreSQL next to MySQL and MariaDB: navigator with schemas, structure and rebuilt DDL,
data viewer, row edits, foreign key peek, export, and SQL tabs with manual commit. The spec is `../spec.md`,
as amended in `../decisions.md`.

## Units

| Unit | On main | Review | QA |
|---|---|---|---|
| U1 Dialect seam | dc623a6 | APPROVE, round 1 | `suite` |
| U2 Reading rules, guards, transactions | eb8b830 | APPROVE, round 2 | PASS_WITH_FINDINGS (aaf2b45); fixes checked by the reviewer |
| U4 Dialog and row editor | da74c54 (merge) | APPROVE, round 2 | PASS_WITH_FINDINGS |
| U3 Adapter `datadam-postgres` | d106281 (merge) | APPROVE, round 3 | PASS_WITH_FINDINGS, with M1 |
| U5 Wiring and docs | f739d6a | APPROVE, round 2 | PASS_WITH_FINDINGS, with M2 |

## Final checks, on f739d6a

- Workspace: 394 tests pass, clippy and fmt clean (reviewer, QA, dev-2).
- Real servers: PostgreSQL 17 with TLS 43/43, MySQL 8.4 and MariaDB 11 14/14 each. Through PgBouncer 42/43; the
  other is the accepted wrong-password case (dev-2).
- MySQL reads and writes the same SQL as before: compared on random input in U1 (400,000 rounds) and U2 (1.7 million texts).

## Look-check, waiting for a human

Nobody has seen the real window with PostgreSQL. The six points are at the end of `qa-u5.md`: starting the app,
the keychain, keyboard and mouse, exporting with "Save…", looks, and wording. **Back up `connections.json` first**: an older
Datadam loses the list once it holds a PostgreSQL connection. To hide PostgreSQL again, take it out of
`DriverKind::ALL`: it can then no longer be chosen in the app, and MySQL is not affected.

## Follow-ups, not started

Could lose or misplace data:
1. An older build drops all saved connections on an unknown driver and overwrites the file (spec 9).
2. Settings saved while connecting, another host or read-only among them, apply only after connecting again.
3. Duplicating a row: an empty string is left out, so the column's default is used; MySQL text that is not UTF-8 is
   replaced by a label; generated columns are copied too (the last two seen in the code, not run).

Behaviour:

4. No limit on waiting for a lock or for the pool, and 10 s per idle connection when a server is frozen (qa-u3 F1, F2).
5. A wrong password from the prompt is used again without asking (qa-u5 F2).
6. The wrong type for a server gives a misleading error (qa-u5 F1).
7. Rows with a composite type or `regclass` as key cannot be opened (qa-u3 F3).
8. Rebuilt DDL leaves out sequences and a few other parts; its first line says so.
9. Cosmetic: qa-u5 F3 to F5.

## Decisions

All `autonomous`. `../alignment.md` holds the nine answers from before the spec, `../decisions.md` everything after it, with
reasons. The ones a user notices:

| Question | Choice | How to reverse |
|---|---|---|
| What is a "database" for PostgreSQL? | The schemas of the connected database | A level more in the navigator |
| Does a chosen schema also search `public`? | No, so a write cannot hit another table by accident | One line in the adapter |
| DDL in manual commit | Opens a transaction and can be rolled back | The rules in `domain/sql.rs` |
| `set_config` on a read-only connection | The app refuses it, and the adapter sets read-only again before each statement | Not advised |
| MySQL integration test for 8.4 | One line changed; it failed before this task | Revert 3dfee56 |

## Left behind

- Containers: `dd-qa-postgres-gone` (stopped), `dd-reviewer-2-postgres` and `dd-reviewer-2-bouncer` (running). All three
  are test containers of this team. Their removal was part of commands that were refused, so it is left to a human.
- Reviewer-2's scratch files; the list is at the end of `reviewer-2-u3.md`.
- QA removed containers without their anonymous volumes.
