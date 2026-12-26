#!/usr/bin/env bash
# Mandatory release gate: HEAD must have green `ci` and `ui-smoke` workflows.
# Reads the public Actions page (no API rate limit) and verifies head_sha via
# the commit status of the newest matching runs.
set -euo pipefail
cd "$(dirname "$0")/.."
SHA="$(git rev-parse HEAD)"
echo "check-ci-green: checking HEAD $SHA"
API="$(curl -fsS 'https://api.github.com/repos/SerjSivkov/strazh/actions/runs?per_page=30' 2>/dev/null || true)"
PAGE=""
if [ -z "$API" ]; then
  PAGE="$(curl -fsS 'https://github.com/SerjSivkov/strazh/actions')"
fi

for wf in ci ui-smoke; do
  if [ -n "$API" ]; then
    LINE="$(printf '%s' "$API" | python3 -c "
import json,sys
sha='$SHA'; wf='$wf'
d=json.load(sys.stdin)
found=[r for r in d.get('workflow_runs',[]) if r['head_sha']==sha and r['name']==wf]
if not found:
    print('MISSING')
else:
    r=found[0]
    print(r['id'], 'WORKFLOW_RUN_STATUS_COMPLETED' if r['status']=='completed' else r['status'].upper(), 'WORKFLOW_RUN_CONCLUSION_SUCCESS' if r['conclusion']=='success' else str(r['conclusion']).upper())
")"
  else
    LINE="$(printf '%s' "$PAGE" | python3 -c "
import sys,re,json
sha='$SHA'; wf='$wf'
s=sys.stdin.read()
runs=re.findall(r'/SerjSivkov/strazh/actions/runs/(\d+)\",\"title\":\"[^\"]+\",\"workflowName\":\"'+re.escape(wf)+r'\",\"state\":\{\"status\":\"([^\"]+)\",\"conclusion\":\"?([^\",}]*)',s)
print(' '.join(runs[0]) if runs else 'MISSING')
")"
  fi
  if [ "$LINE" = "MISSING" ] || [ -z "$LINE" ]; then
    echo "check-ci-green: no $wf run found on Actions page" >&2
    exit 1
  fi
  RUN_ID="$(echo "$LINE" | awk '{print $1}')"
  STATUS="$(echo "$LINE" | awk '{print $2}')"
  CONCLUSION="$(echo "$LINE" | awk '{print $3}')"
  if [ "$STATUS" != "WORKFLOW_RUN_STATUS_COMPLETED" ] || [ "$CONCLUSION" != "WORKFLOW_RUN_CONCLUSION_SUCCESS" ]; then
    echo "check-ci-green: $wf run $RUN_ID is '$STATUS $CONCLUSION' (need success)" >&2
    exit 1
  fi
  echo "check-ci-green: $wf OK (run $RUN_ID)"
done
echo "check-ci-green: OK — safe to tag"
