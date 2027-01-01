# Known limitations

What Datadam cannot do yet, and what to know about saved queries and PostgreSQL.

## Not there yet

- [ ] Cancelling a running query (`KILL QUERY <id>`).
- [ ] Resizable columns in the result grid.
- [ ] Import (CSV, SQL).
- [ ] SSH tunnel.
- [ ] Query history, and keeping open tabs between sessions.
- [ ] More navigator nodes: routines, triggers, events, users.
- [ ] Extra drivers: SQLite.

## Saved queries

- `queries.json` is not encrypted. What you type in a query, such as an email address in a `WHERE`, can be
  read there by who can read your files, and in a backup of them.
- Two windows of Datadam can have the same saved queries open: neither loses one. That does not go for
  the connections: the window that saves last decides what is in `connections.json`. A query for a
  connection that is gone that way says "not found", and opens on another connection.
- The check that a query only reads does not see what a function of your own does.

## PostgreSQL

- A connection is to one database; leave it empty for the one named after the user. Add a
  connection for each other database.
- Connect straight to the server where you can. Behind PgBouncer, use session pooling
  (`pool_mode = session`) with `ignore_startup_parameters = options`: without that PgBouncer
  refuses the connection, and transaction pooling does not work. Datadam sets what it needs
  again after connecting, so *Read only* is enforced by the server there too.
- With a schema chosen in a SQL tab, only that schema is searched. Tables, and functions of
  extensions, in `public` then need `public.` in front.
- Use *Auto commit* for what cannot run in a transaction and Datadam does not recognize:
  `CREATE SUBSCRIPTION`, `REINDEX` and `CLUSTER` on a partitioned table, and a procedure that
  commits by itself.
- In *Manual commit*, `SET LOCAL`, `SET CONSTRAINTS`, `LOCK TABLE`, `DECLARE` and `SAVEPOINT` do
  not start a transaction by themselves. Type `BEGIN` first.
- Reading a table waits as long as a tab holds an uncommitted lock on it, for example after an
  `ALTER TABLE` in *Manual commit*. There is no time limit; Commit or Rollback in that tab ends the
  wait. When many reads wait, the navigator waits too.
- A row whose key is of a composite type or `regclass` cannot be opened or edited.
- After `SET standard_conforming_strings = off` the checks before a run misread plain strings with
  a backslash.
- `COPY` from `STDIN` or to `STDOUT` is refused. There is no support for client certificates, Unix
  sockets, `LISTEN`/`NOTIFY` or showing the server's notices.
- `bytea` values are read-only. A value with a NUL character is refused, as PostgreSQL text cannot
  hold one.
- The DDL in the Structure tab is rebuilt, and leaves out the owner, grants, triggers, policies,
  storage options, sequences and the options of a foreign table. For a partition or child table
  it also leaves out changes to inherited columns.
- A result shows the base type of a column with a domain type; the Structure tab shows the domain.
- Text that is not UTF-8 (after `SET client_encoding`) shows as binary, without its real length.
