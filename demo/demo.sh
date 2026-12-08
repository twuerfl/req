#!/usr/bin/env bash
# req demo: requirements as code, from the first requirement to a reviewed change.
#
#   bash demo.sh                 # interactive pacing
#   DEMO_FAST=1 bash demo.sh     # no pauses (for testing)
#   DEMO_KEEP=1 bash demo.sh     # keep the demo project afterwards
#
# Needs `req` on the PATH (`cargo install req-trace` or a release binary) and git.
# Works in a fresh temporary directory; nothing outside it is touched.
set -euo pipefail

REQ=${REQ:-req}
command -v "$REQ" >/dev/null || { echo "req not found (cargo install req-trace)"; exit 1; }

pause() { [ -n "${DEMO_FAST:-}" ] || sleep "${1:-1.2}"; }
say()   { printf '\n\033[1;36m# %s\033[0m\n' "$*"; pause 1.5; }
type_out() {
  local s="$*"
  printf '\033[1;32m$\033[0m '
  if [ -n "${DEMO_FAST:-}" ]; then printf '%s' "$s"
  else for ((i = 0; i < ${#s}; i++)); do printf '%s' "${s:i:1}"; sleep 0.03; done; fi
  printf '\n'
}
run()   { type_out "$*"; eval "$*" || true; pause; }
git_q() { git -c user.name=demo -c user.email=demo@example.invalid -c commit.gpgsign=false "$@"; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/req-demo.XXXX")
[ -n "${DEMO_KEEP:-}" ] || trap 'rm -rf "$WORK"' EXIT
cd "$WORK"
git init -q brake-controller && cd brake-controller
printf '.req/cache.db*\n' > .gitignore

say "A brake controller. Requirements live next to the code, in Git."
run "$REQ init"
run "$REQ new hlr 'Vehicle braking' --status approved"
printf '\n## Description\n\nThe vehicle shall decelerate at 7.5 m/s² on full brake demand.\n' >> requirements/hlr/HLR-0001.md
run "$REQ new llr 'Brake pressure ramp' --parent HLR-0001 --status approved"
printf '\n## Description\n\nThe brake pressure shall reach its target within 150 ms.\n\n## Acceptance Criteria\n\n- [ ] Target pressure after 150 ms\n' >> requirements/llr/LLR-0001.md
run "cat requirements/llr/LLR-0001.md"

say "Code and tests point to the requirement they implement or verify."
mkdir -p src tests
cat > src/brake.rs <<'RS'
// REQ: LLR-0001
pub fn pressure_ramp(target: f32, t_ms: u32) -> f32 {
    target * (t_ms as f32 / 150.0).min(1.0)
}
RS
cat > tests/brake.rs <<'RS'
// VERIFIES: LLR-0001
#[test]
fn ramp_reaches_target_after_150_ms() {}
RS
run "cat src/brake.rs"
run "$REQ check"
run "$REQ coverage | sed -n '/Low-Level/,\$p'"
run "$REQ trace LLR-0001"
git_q add -A && git_q commit -qm "brake ramp"

say "Now the system engineer tightens the high-level requirement ..."
sed -i.bak 's/^title: "Vehicle braking"/title: "Vehicle braking within 150 ms"/' requirements/hlr/HLR-0001.md
rm requirements/hlr/HLR-0001.md.bak
run "git diff requirements/hlr"

say "... and every requirement below it becomes suspect until someone reviews it."
run "$REQ check"
run "$REQ check --fail-on suspect; echo \"exit code: \$?\""

say "A person reviews LLR-0001 and confirms it still fits its parent."
run "$REQ confirm LLR-0001"
run "git diff --stat"

say "In the pull request, the reviewer sees exactly what was decided."
run "$REQ check --diff HEAD | sed -n '/Decisions/,\$p'"

say "AI assistants get the MCP server: they may propose drafts, never approve or confirm."
run "$REQ check --fail-on suspect && echo 'ready to merge'"

say "Done. Try it: cargo install req-trace  —  https://github.com/twuerfl/req"
[ -z "${DEMO_KEEP:-}" ] || echo "(demo project: $WORK/brake-controller)"
