#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${repo_root}"

# Tokio task-local compatibility shims are intentionally allowed until the
# upstream tool trait accepts an explicit invocation context. What must never
# return is process-global mutable request ownership or an optional respawn.
forbidden='set_active_tool_sink|with_optional_turn_execution_context|SNAPSHOT_TX|ACT_TX|NAV_STATE_TX|FIND_TX|RwLock<Option<TurnContinuationScope>>'

# The Linux runner has grep but may not have ripgrep installed.
roots=(src apps/medousa-home/src-tauri/src)
for root in "${roots[@]}"; do
  if [[ ! -d "$root" ]]; then
    echo "runtime-context guard: missing source directory $root" >&2
    exit 2
  fi
done

if grep -rEn --include='*.rs' "${forbidden}" "${roots[@]}"; then
  echo "runtime-context guard: forbidden request-state compatibility symbol found" >&2
  exit 1
else
  status=$?
  if [[ ${status} -ne 1 ]]; then
    echo "runtime-context guard: scan failed (exit ${status})" >&2
    exit "${status}"
  fi
fi

echo "runtime-context guard: OK"
