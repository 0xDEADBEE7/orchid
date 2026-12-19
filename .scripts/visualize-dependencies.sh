#!/usr/bin/env bash
set -euo pipefail

stash_bin=${STASH_BIN:-stash}
stash_dir=${STASH_DIR:-.stash}
fig_bin=${FIG_BIN:-fig}

command -v jq >/dev/null 2>&1 || { echo "jq is required" >&2; exit 1; }
command -v "$stash_bin" >/dev/null 2>&1 || { echo "stash is required" >&2; exit 1; }
command -v "$fig_bin" >/dev/null 2>&1 || { echo "fig is required" >&2; exit 1; }

figure=$(mktemp "${TMPDIR:-/tmp}/topo-dependencies.XXXXXX")
trap 'rm -f "$figure"' EXIT

export STASH_DIR="$stash_dir"
{ "$stash_bin" get type=file && "$stash_bin" get type=import; } | jq -s '
  # Topo leaves Rust imports unresolved. Match explicit local module paths
  # and imports of one item from them against files in this index.
  def rust_target($files):
    select(.path | endswith(".rs"))
    | .source // "" | select(test("^(crate|orchid)::"))
    | sub("^(crate|orchid)::"; "src/") | gsub("::"; "/")
    | first((., sub("/[^/]+$"; "")) as $path
        | ($path + ".rs", $path + "/mod.rs") | select($files[.]));

  INDEX(.[] | select(.type == "file" and .path); .path) as $files
  | map(select(.type == "import" and $files[.path])
      | {from: .path, to: (.resolved_path // rust_target($files))}
      | select(.from != .to and $files[.to])) | unique
  | {type: "graph", nodes: ($files | keys | map({id: ., label: .})), edges: .}
' > "$figure"

"$fig_bin" "$figure"
