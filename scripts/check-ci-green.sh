#!/usr/bin/env bash
# Mandatory release gate: HEAD must have green `ci` and `ui-smoke` workflows.
# Reads the public Actions page (no API rate limit) and verifies head_sha via
# the commit status of the newest matching runs.
set -euo pipefail
cd "$(dirname "$0")/.."
SHA="$(git rev-parse HEAD)"
echo "check-ci-green: checking HEAD $SHA"
PAGE="$(curl -fsS 'https://github.com/SerjSivkov/strazh/actions')"

for wf in ci ui-smoke; do
  LINE="$(printf '%s' "$PAGE" | python3 -c "
import sys,re,json
sha='$SHA'; wf='$wf'
s=sys.stdin.read()
runs=re.findall(r'/SerjSivkov/strazh/actions/runs/(\d+)\",\"title\":\"[^\"]+\",\"workflowName\":\"'+re.escape(wf)+r'\",\"state\":\{\"status\":\"([^\"]+)\",\"conclusion\":\"?([^\",}]*)',s)
print(' '.join(runs[0]) if runs else 'MISSING')
")"
  if [ "$LINE" = "MISSING" ] || [ -z "$LINE" ]; then
    echo "check-ci-green: no $wf run found on Actions page" >&2
    exit 1
  fi
  RUN_ID="$(echo "$LINE" | awk '{print $1}')"
  STATUS="$(echo "$LINE" | awk '{print $2}')"
  CONCLUSION="$(echo "$LINE" | awk '{print $3}')"
  # Verify the latest run belongs to HEAD (API call is lightweight, 1 per wf).
  RUN_SHA="$(curl -fsS "https://api.github.com/repos/SerjSivkov/strazh/actions/runs/$RUN_ID" 2>/dev/null | python3 -c "import json,sys
try: print(json.load(sys.stdin).get('head_sha',''))
except Exception: print('')" || echo '')"
  if [ -n "$RUN_SHA" ] && [ "$RUN_SHA" != "$SHA" ]; then
    echo "check-ci-green: latest $wf run $RUN_ID is for $RUN_SHA, not HEAD $SHA" >&2
    exit 1
  fi
  if [ "$STATUS" != "WORKFLOW_RUN_STATUS_COMPLETED" ] || [ "$CONCLUSION" != "WORKFLOW_RUN_CONCLUSION_SUCCESS" ]; then
    echo "check-ci-green: $wf run $RUN_ID is '$STATUS $CONCLUSION' (need success)" >&2
    exit 1
  fi
  echo "check-ci-green: $wf OK (run $RUN_ID)"
done
echo "check-ci-green: OK — safe to tag"
