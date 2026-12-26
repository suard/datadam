# Dispatch: architect, spec for the PostgreSQL adapter

Project: /Users/suard/Code/datadam. Factory: a08e169-dirty. GitHub mode: off.
Task: "Voeg een PostgreSQL-adapter toe naast datadam-mysql".

Read first: /Users/suard/Code/datadam/.factory/voeg-een-postgresql-adapter-toe/alignment.md, ARCHITECTURE.md, crates/datadam-core/src/{ports.rs,domain/dialect.rs,domain/sql.rs},
crates/datadam-mysql/src/lib.rs.

Your mandate is validation, not transcription: challenge the alignment answers against
the repo, then write the spec to /Users/suard/Code/datadam/.factory/voeg-een-postgresql-adapter-toe/spec.md (header names you as author). Amend an
answer where the repo proves it wrong, and record that with the reason.

The spec must settle:
1. The dialect seam in core: its interface, and what each call site does with it.
   MySQL output stays byte-identical; existing MySQL assertions are not edited.
2. The tokenizer, guards and transaction rules per dialect. Name the PostgreSQL cases that
   can fool the read-only or no-WHERE guard (dollar quotes, E'' strings, nested comments,
   data-modifying CTEs, SELECT INTO, EXPLAIN ANALYZE, ...) and the expected verdicts.
3. The driver approach. Verify against the real tokio-postgres API (a throwaway prototype
   outside the repo is fine): text for every cell type, column type and origin, scripts
   with several statements, row edits with text values into typed columns, pooling, TLS,
   and aborted transactions.
4. The mapping of each `Database`/`Session` method to PostgreSQL, including DDL text
   (there is no SHOW CREATE TABLE) and a row edit that must hit exactly one row without LIMIT.
5. How the connector is chosen, and connection dialog defaults (user, port, database).
6. Decomposition: modules, seams, dependencies, and interfaces pinned tightly enough
   that two developers can work in parallel. Aim for 3 to 5 units, each a behavior seam.
7. Test strategy: integration tests with their own environment variables, skipped when unset.

Constraints:
- Never push (.factory/rules.md). No production code and no commits from you.
- Do not touch Docker containers you did not start; several on this machine belong to
  other projects. For a server, start your own: name dd-architect-postgres, image
  postgres:17-alpine, a free host port bound to 127.0.0.1. Remove only that one afterwards.
- Keep commands quick: run independent slow checks at the same time, without skipping any.

End with /Users/suard/Code/datadam/.factory/voeg-een-postgresql-adapter-toe/reports/architect.md: what was decided, what was amended, what remains.
