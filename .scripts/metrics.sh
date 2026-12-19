#!/usr/bin/env bash
set -euo pipefail

BOLD='\033[1m'; YELLOW='\033[0;33m'; RED='\033[0;31m'; GREEN='\033[0;32m'; CYAN='\033[0;36m'; RESET='\033[0m'
WARN_LOC=300; RED_LOC=400
section() { echo -e "\n${BOLD}${CYAN}=== $1 ===${RESET}"; }
warn() { echo -e "${YELLOW}  ⚠  $1${RESET}"; }
error() { echo -e "${RED}  ✖  $1${RESET}"; }
ok() { echo -e "${GREEN}  ✔  $1${RESET}"; }

section "Rust lines of code (cloc)"
if command -v cloc >/dev/null 2>&1; then
  echo "src/ including inline tests"
  cloc src --quiet --include-lang=Rust
  echo "test/ external tests"
  cloc test --quiet --include-lang=Rust
else
  warn "cloc not found — install with: brew install cloc"
fi

section "Source file sizes (physical lines)"
red=0; yellow=0; total=0
while IFS= read -r file; do
  loc=$(wc -l < "$file" | tr -d ' ')
  total=$((total + loc))
  if [ "$loc" -ge "$RED_LOC" ]; then error "$file → $loc lines"; red=$((red + 1));
  elif [ "$loc" -ge "$WARN_LOC" ]; then warn "$file → $loc lines"; yellow=$((yellow + 1)); fi
done < <(find src -name '*.rs' -print | sort)
[ "$red" -eq 0 ] && [ "$yellow" -eq 0 ] && ok "All source files under ${WARN_LOC} lines"
[ "$yellow" -gt 0 ] && warn "$yellow source file(s) in yellow zone"
[ "$red" -gt 0 ] && error "$red source file(s) in red zone — refactor before adding code"

section "Complexity (Topo)"
if command -v topo >/dev/null 2>&1; then
  echo "src/ including inline tests"
  topo score --guide --limit 20 src
  echo "test/ external tests"
  topo score --tests --limit 20 test
else
  warn "topo not found — skipping complexity metrics"
fi

section "Binary Size"
if [ -f target/release/orchid ]; then
  bytes=$(wc -c < target/release/orchid | tr -d ' ')
  ok "target/release/orchid → $(ls -lh target/release/orchid | awk '{print $5}') (${bytes} bytes)"
else
  warn "Release binary not found — run make build first"
fi

section "Summary"
[ "$red" -eq 0 ] && ok "No red-zone source files"
echo "src/ contains $total physical Rust lines including comments, blanks and inline tests"
