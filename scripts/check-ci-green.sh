#!/usr/bin/env bash
# Mandatory release gate: HEAD must have green `ci` and `ui-smoke` workflows.
set -euo pipefail
cd "$(dirname "$0")/.."
SHA="$(git rev-parse HEAD)"
echo "check-ci-green: checking HEAD $SHA"
RUNS="$(curl -fsS 'https://api.github.com/repos/SerjSivkov/strazh/actions/runs?per_page=30')"
for wf in ci ui-smoke; do
  LINE="$(printf '%s' "$RUNS" | python3 -c "
import json,sys
sha='$SHA'; wf='$wf'
d=json.load(sys.stdin)
found=[r for r in d.get('workflow_runs',[]) if r['head_sha']==sha and r['name']==wf]
if not found:
    print('MISSING'); sys.exit(0)
r=found[0]
print(r['status'], r['conclusion'])
")"
  if [ "$LINE" != "completed success" ]; then
    echo "check-ci-green: $wf for $SHA is '$LINE' (need 'completed success')" >&2
    exit 1
  fi
  echo "check-ci-green: $wf OK"
done
echo "check-ci-green: OK — safe to tag"
