#!/bin/bash
# wait-report.sh <report> [text]: waits (at most 45 min) until the report exists (and has the text) and is 20 s old.
F=/Users/suard/Code/datadam/.factory/new-connection-menu/reports/$1
for ((i = 0; i < 270; i++)); do
  if [[ -s $F ]] && grep -q -- "${2:-.}" "$F" && (( $(date +%s) - $(stat -f %m "$F") > 20 )); then echo "$1 ready"; exit 0; fi
  sleep 10
done
echo "$1 not ready"; exit 1
