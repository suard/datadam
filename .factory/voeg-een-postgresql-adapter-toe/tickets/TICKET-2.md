# TICKET-2: PostgreSQL reading rules: tokenizer, splitter, guards, transactions

status: done
assigned: dev-2
blocking: [5]
blocked-by: [1]
task: voeg-een-postgresql-adapter-toe
qa: full
branch: factory/voeg-een-postgresql-adapter-toe/u2

Spec: ../spec.md (sections named below are the contract)

Scope: spec 4. Owns `core/domain/sql.rs` and `core/usecase/{run,transaction}.rs`.

- [x] Tokenizer and splitter follow 4.1 and 4.2, each rule with a test.
- [x] Every row of the guard table (4.3) is a test with exactly that verdict.
- [x] Every row of the transaction table (4.4) is a test, plus manual commit with DDL and with a `Standalone` statement first.
- [x] MySQL behaviour and assertions unchanged.
- [x] Workspace tests and clippy are green.
