#!/bin/bash
# wait-agent.sh <agent> <chunks>: wait until the agent settles, in chunks of 120 s.
for ((i = 1; i <= $2; i++)); do
  out=$(herdr agent wait "$1" --timeout 120000 2>&1)
  if ! grep -q '"code":"timeout"' <<<"$out"; then
    grep -oE '"agent_status":"[a-z]+"|"code":"[a-z_]+"' <<<"$out"; exit 0
  fi
done
echo "$1 still working after $i chunks"; exit 1
