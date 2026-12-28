#!/bin/bash
# wait-head.sh <unit> <old short sha> <report>: waits (at most 40 min) for a new head that the report names.
R=/Users/suard/Code/datadam; F=$R/.factory/releases-en-updaten/reports/$3
for ((i = 0; i < 240; i++)); do
  h=$(git -C $R rev-parse "factory/releases-en-updaten/$1")
  if [[ $h != "$2"* ]] && grep -q "${h:0:7}" "$F"; then echo "$1 $h"; exit 0; fi
  sleep 10
done
echo "no new head for $1"; exit 1
