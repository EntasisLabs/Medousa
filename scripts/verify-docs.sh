#!/usr/bin/env bash
# Advisory doc consistency checks. Exit 0 unless --strict.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DOCS="$ROOT/docs"
STRICT=0
if [[ "${1:-}" == "--strict" ]]; then
  STRICT=1
fi

errors=0
warn() { echo "WARN: $*" >&2; ((errors++)) || true; }
fail() { echo "ERROR: $*" >&2; ((errors++)) || true; }

# Banned stale route (daemon removed engine/load) — allow explicit "removed" / "not" mentions
while IFS= read -r -d '' f; do
  while IFS= read -r line; do
    if echo "$line" | grep -q '/v1/local/engine/load'; then
      if echo "$line" | grep -qiE 'removed|not `POST|not a daemon|probe-only'; then
        continue
      fi
      fail "stale route /v1/local/engine/load in $f: $line"
    fi
  done < "$f"
done < <(find "$DOCS" -name '*.md' -print0)

# docs/README.md must link SDK
if ! grep -q 'docs/sdk/README.md\|sdk/README.md' "$DOCS/README.md"; then
  fail "docs/README.md missing SDK link"
fi

# docs/README.md must link Python SDK
if ! grep -q 'sdk/python.md' "$DOCS/README.md"; then
  fail "docs/README.md missing Python SDK link"
fi

if [[ ! -f "$DOCS/sdk/python.md" ]]; then
  fail "docs/sdk/python.md missing"
fi

if [[ ! -f "$ROOT/sdk-contract/openapi.json" ]]; then
  fail "sdk-contract/openapi.json missing"
fi

# Plain folders: compare the documented surface with the daemon's generated
# SDK contract. Regenerate the contract on a checkout containing both slices.
if ! grep -Fq '](engine/folders.md)' "$DOCS/README.md"; then
  fail "docs/README.md missing plain folders link"
fi
if ! python3 - "$ROOT" <<'PY'
import json
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
try:
    guide = (root / "docs/engine/folders.md").read_text(encoding="utf-8")
    openapi = json.loads((root / "sdk-contract/openapi.json").read_bytes())
    inventory = json.loads((root / "sdk-contract/route-inventory.json").read_bytes())
except (OSError, ValueError) as error:
    sys.exit(str(error))

base = "/v1/folders"
file = base + "/{id}/file"
expected = {
    ("GET", base): ("folders.get", "ContentRead", "200"),
    ("POST", base): ("folders.post", "AdminRuntime", "200"),
    ("DELETE", base + "/{id}"): ("folders.by_id.delete", "AdminRuntime", "204"),
    ("GET", base + "/browse"): ("folders.browse.get", "AdminRuntime", "200"),
    ("GET", base + "/{id}/tree"): ("folders.by_id.tree.get", "ContentRead", "200"),
    ("GET", base + "/{id}/index"): ("folders.by_id.index.get", "ContentRead", "200"),
    ("GET", base + "/{id}/search"): ("folders.by_id.search.get", "ContentRead", "200"),
    ("GET", base + "/{id}/stream"): ("folders.by_id.stream.get", "ContentRead", "200"),
    ("GET", file): ("folders.by_id.file.get", "ContentRead", "200"),
    ("PUT", file): ("folders.by_id.file.put", "ContentWrite", "200"),
    ("POST", file): ("folders.by_id.file.post", "ContentWrite", "201"),
    ("PATCH", file): ("folders.by_id.file.patch", "ContentWrite", "200"),
    ("DELETE", file): ("folders.by_id.file.delete", "ContentWrite", "204"),
}
schemas = {
    "folders.by_id.index.get": (None, "FolderIndexResponse"),
    "folders.by_id.search.get": (None, "FolderSearchResponse"),
    "folders.get": (None, "FolderRootsResponse"),
    "folders.post": ("FolderRegisterRequest", "FolderRoot"),
    "folders.browse.get": (None, "FolderBrowseResponse"),
    "folders.by_id.tree.get": (None, "FolderTreeResponse"),
    "folders.by_id.file.get": (None, "FolderFileResponse"),
    "folders.by_id.file.put": ("FolderWriteRequest", "FolderWriteResponse"),
    "folders.by_id.file.post": ("FolderCreateRequest", "FolderPathResponse"),
    "folders.by_id.file.patch": ("FolderMoveRequest", "FolderPathResponse"),
}
expected_errors = {
    "folders.by_id.file.put": {"409", "413", "415"},
    "folders.by_id.file.post": {"409"},
    "folders.by_id.file.patch": {"409"},
    "folders.by_id.file.delete": {"409", "501"},
}
expected_queries = {
    "folders.by_id.search.get": {("q", True, "string"), ("glob", False, "string"), ("case", False, "boolean"), ("regex", False, "boolean")},

    "folders.browse.get": {("path", False, "string")},
    "folders.by_id.tree.get": {("path", False, "string"), ("depth", False, "integer")},
    "folders.by_id.file.get": {("path", True, "string")},
    "folders.by_id.file.delete": {("path", True, "string"), ("expected_digest", True, "string")},
}
policy = {
    "AdminRuntime": ("administration", "admin.runtime"),
    "ContentRead": ("portal", "content.read"),
    "ContentWrite": ("portal", "content.write"),
}


def is_folder(path):
    return path == base or path.startswith(base + "/")


rows = re.findall(
    r"^\| `([A-Z]+) (/v1/folders[^`]*)` \| `([^`]+)` \| `([^`]+)` \| `(\d{3})`",
    guide,
    re.MULTILINE,
)
documented = {(method, path): (op, cap, status) for method, path, op, cap, status in rows}
openapi_ops = {
    (method.upper(), path): operation
    for path, methods in openapi["paths"].items() if is_folder(path)
    for method, operation in methods.items()
    if method in {"get", "post", "put", "delete", "patch", "head", "options", "trace"}
}
inventory_rows = [row for row in inventory["operations"] if is_folder(row["path"])]
inventory_ops = {(row["method"], row["path"]): row for row in inventory_rows}
errors = []
if documented != expected or len(rows) != len(expected):
    errors.append("docs/engine/folders.md route table does not match the contract")
for label, ops in [("OpenAPI", openapi_ops), ("route inventory", inventory_ops)]:
    for method, path in sorted(expected.keys() - ops.keys()):
        errors.append(f"{label} missing {method} {path}")
    for method, path in sorted(ops.keys() - expected.keys()):
        errors.append(f"{label} has unexpected {method} {path}")
if len(inventory_rows) != len(inventory_ops):
    errors.append("route inventory has duplicate plain folders routes")
def check_schema(owner, name, label, media_type="application/json"):
    content = owner.get("content", {})
    if name is None:
        if content:
            errors.append(f"OpenAPI unexpectedly publishes content for {label}")
        return
    schema = content.get(media_type, {}).get("schema", {})
    components = openapi["components"]["schemas"]
    component = components.get(name)
    if (schema.get("$ref") != f"#/components/schemas/{name}"
            or not component or component.get("x-medousa-unresolved")):
        errors.append(f"OpenAPI must publish the resolved {name} schema for {label}")


for key, (op, cap, status) in expected.items():
    group, capability = policy[cap]
    if key in openapi_ops:
        operation = openapi_ops[key]
        meta = operation["x-medousa-policy"]
        responses = operation["responses"]
        if operation.get("operationId") != op:
            errors.append(f"OpenAPI operation ID mismatch for {key}")
        if {code for code in responses if code.startswith("2")} != {status}:
            errors.append(f"OpenAPI success status mismatch for {op}: expected {status}")
        request, response = schemas.get(op, (None, None))
        check_schema(operation.get("requestBody", {}), request, f"{op} request")
        if op == "folders.by_id.stream.get":
            stream = responses[status].get("content", {}).get("text/event-stream", {})
            if (stream.get("itemSchema", {}).get("$ref") != "#/components/schemas/FolderChangeBatch"
                    or not openapi["components"]["schemas"].get("FolderChangeBatch")
                    or operation.get("x-medousa-stream", {}).get("replay") is not False):
                errors.append(f"OpenAPI must publish non-replayable FolderChangeBatch items for {op}")
        else:
            check_schema(responses.get(status, {}), response, f"{op} {status} response")
        if (request is None) != ("requestBody" not in operation):
            errors.append(f"OpenAPI request body presence mismatch for {op}")
        for error in sorted(expected_errors.get(op, set())):
            check_schema(responses.get(error, {}), "ApiErrorEnvelope", f"{op} {error} response")
        if status == "204" and "content" in responses.get(status, {}):
            errors.append(f"OpenAPI must not publish a body for {op}")
        queries = [
            (param["name"], param.get("required"), param.get("schema", {}).get("type"))
            for param in operation.get("parameters", []) if param.get("in") == "query"
        ]
        if set(queries) != expected_queries.get(op, set()) or len(queries) != len(set(queries)):
            errors.append(f"OpenAPI query metadata mismatch for {op}")
        if (meta.get("credential_scheme"), meta.get("trust_group"), meta.get("capabilities")) != ("bearer", group, [capability]):
            errors.append(f"OpenAPI permission mismatch for {op}")
    if key in inventory_ops:
        row = inventory_ops[key]
        if (row.get("operation_id"), row.get("trust_group"), row.get("capabilities"), row.get("bootstrap_public")) != (op, group, [capability], False):
            errors.append(f"route inventory ID or permission mismatch for {op}")
if errors:
    sys.exit("\n".join(errors))
PY
then
  fail "plain folders docs/contract check failed (requires Python 3 and regenerated SDK artifacts)"
fi

# ADR index must list ADR-003 and ADR-004
if ! grep -q 'adr-003' "$DOCS/architecture/decisions/README.md"; then
  fail "ADR index missing adr-003"
fi
if ! grep -q 'adr-004' "$DOCS/architecture/decisions/README.md"; then
  fail "ADR index missing adr-004"
fi

# Integrator streaming guides must document spine replay cursor
for f in "$DOCS/engine/interactive-streaming.md" "$DOCS/sdk/interactive-streaming.md"; do
  if [[ -f "$f" ]] && ! grep -q 'since' "$f"; then
    fail "missing ?since= replay docs in $f"
  fi
done

# Stale Tauri transport wording in canonical app/sdk docs
check_transport_naming() {
  local f="$1"
  [[ ! -f "$f" ]] && return
  if grep -q 'workshop_transport' "$f" && ! grep -q 'medousa-sdk-iroh' "$f"; then
    warn "workshop_transport without medousa-sdk-iroh in $f"
  fi
}
check_transport_naming "$DOCS/apps/medousa-home.md"
check_transport_naming "$DOCS/sdk/README.md"

# component-engine doc exists after crate split
if [[ ! -f "$ROOT/architecture/component-engine.md" ]]; then
  fail "missing architecture/component-engine.md"
fi

# Resolve relative markdown links from docs/README.md (simple check)
while read -r link; do
  [[ "$link" =~ ^https?:// ]] && continue
  [[ "$link" =~ ^# ]] && continue
  target="${link%%#*}"
  [[ -z "$target" ]] && continue
  path="$DOCS/$target"
  if [[ ! -e "$path" ]]; then
    warn "broken link in README: $link -> $path"
  fi
done < <(grep -oE '\]\([^)]+\)' "$DOCS/README.md" | sed 's/](//;s/)$//')

if [[ $errors -gt 0 ]]; then
  echo "verify-docs: $errors issue(s)" >&2
  [[ $STRICT -eq 1 ]] && exit 1
  exit 0
fi

echo "verify-docs: OK"
exit 0
