#!/bin/bash
# The tests that need a real server, on MariaDB, MySQL and PostgreSQL. Starts all
# three in Docker, on ports that are free, and removes them in the end. CI runs
# this too:
#
#     scripts/test-servers.sh
#
# Here no test may be skipped: that is a failure.
set -euo pipefail
cd "$(dirname "$0")/.."

# With a digest, so that a new image only comes with a change of this file.
MARIADB=mariadb:11@sha256:2b25eed044d8a905fc485627cd479a424b44561ae5f5a39b63cc3e89edbb20d8
MYSQL=mysql:8.4@sha256:40cbe63f35f4ebcf8261d4bf3eceabce8a7d0043fef38b36315206a0c91a60ea
POSTGRES=postgres:17-alpine@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325

# Every program with such tests. `workflows.rs` checks that none is missing.
PROGRAMS=(
    --test mysql_integration
    --test postgres_integration
    --test idle_session_app
    --test run_again_app
    --test unknown_outcome_app
    --test stop_export_app
)

# Built first: a fault in the code then shows before anything starts.
cargo test --workspace --locked "${PROGRAMS[@]}" --no-run

work=$(mktemp -d)
started=()
finish() {
    [ ${#started[@]} = 0 ] || docker rm --force --volumes "${started[@]}" > /dev/null
    rm -rf "$work"
}
trap finish EXIT

# One test needs a socket path that is free on this computer, see there.
start() {
    started+=("$(docker run --detach --publish "127.0.0.1::$1" "${@:2}")")
}
start 3306 -e MARIADB_ROOT_PASSWORD=secret "$MARIADB" "--socket=/tmp/dd-maria-$$.sock"
start 3306 -e MYSQL_ROOT_PASSWORD=secret "$MYSQL" "--socket=/tmp/dd-mysql-$$.sock"
# The tests of the app open many connections at once; the standard is 100.
start 5432 -e POSTGRES_PASSWORD=secret "$POSTGRES" -c max_connections=400
mariadb=${started[0]} mysql=${started[1]} postgres=${started[2]}

# Waits until a command in a container succeeds. Over TCP: while a server
# prepares itself it only has a socket.
ready() {
    for _ in $(seq 120); do
        if docker exec "$@" > /dev/null 2>&1; then return; fi
        sleep 1
    done
    echo "This server does not start:"
    docker logs --tail 50 "$1"
    return 1
}
ready "$mariadb" mariadb -h127.0.0.1 -uroot -psecret -e 'SELECT 1'
ready "$mysql" mysql -h127.0.0.1 -uroot -psecret -e 'SELECT 1'
ready "$postgres" psql -h 127.0.0.1 -U postgres -c 'SELECT 1'

# PostgreSQL with a certificate of its own, for the test with TLS.
openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=localhost \
    -keyout "$work/server.key" -out "$work/server.crt" 2> /dev/null
data=$(docker exec "$postgres" printenv PGDATA)
docker cp --quiet "$work/server.key" "$postgres:$data/"
docker cp --quiet "$work/server.crt" "$postgres:$data/"
docker exec "$postgres" sh -c 'cd "$PGDATA" && chown postgres server.* && chmod 600 server.key'
docker exec "$postgres" psql -qU postgres -c 'ALTER SYSTEM SET ssl = on' -c 'SELECT pg_reload_conf()' > /dev/null

port() { docker port "$1" "$2" | sed 's/.*://'; }
mariadb_port=$(port "$mariadb" 3306)
mysql_port=$(port "$mysql" 3306)
DATADAM_TEST_PG_PORT=$(port "$postgres" 5432)
export DATADAM_TEST_PG_PORT DATADAM_TEST_PG_PASSWORD=secret DATADAM_TEST_PG_TLS=1
export DATADAM_TEST_PASSWORD=secret DATADAM_TEST_NO_SKIP=1

failed=0
echo "=== MariaDB and PostgreSQL"
DATADAM_TEST_PORT=$mariadb_port DATADAM_TEST_OTHER_PORT=$mysql_port \
    cargo test --workspace --locked --no-fail-fast "${PROGRAMS[@]}" || failed=1
echo "=== MySQL and PostgreSQL"
DATADAM_TEST_PORT=$mysql_port DATADAM_TEST_OTHER_PORT=$mariadb_port \
    cargo test --workspace --locked --no-fail-fast "${PROGRAMS[@]}" || failed=1
echo "=== Inside the driver for PostgreSQL"
cargo test -p datadam-postgres --locked --lib || failed=1
exit $failed
