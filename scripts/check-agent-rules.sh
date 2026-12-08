#!/bin/sh
# Mechanical checks replacing prose rules in AGENTS.md. Exit non-zero on violation.
set -eu
cd "$(dirname "$0")/.."
fail=0
# R1: no trait objects in forge_services (AGENTS.md "No trait objects")
if grep -rn 'Box<dyn' crates/forge_services/src; then echo "FAIL R1: Box<dyn> in forge_services"; fail=1; fi
# R2: ratchet - files using assert_eq! without pretty_assertions must not grow
BASELINE=45
n=$(for f in $(git ls-files 'crates/*.rs'); do grep -q 'assert_eq!' "$f" && ! grep -q pretty_assertions "$f" && echo "$f"; done | wc -l)
if [ "$n" -gt "$BASELINE" ]; then echo "FAIL R2: $n files use assert_eq! without pretty_assertions (baseline $BASELINE)"; fail=1; fi
# R3: no stale doc paths referenced in AGENTS.md
for p in $(grep -oE 'crates/[A-Za-z0-9_/.-]+' AGENTS.md docs/tool-guidelines.md | cut -d: -f2- | sort -u); do [ -e "$p" ] || { echo "FAIL R3: stale path $p"; fail=1; }; done
exit $fail
