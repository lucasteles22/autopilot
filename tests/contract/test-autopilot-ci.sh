#!/bin/sh
# Testes de autopilot-ci.sh
. "$(dirname "$0")/lib.sh"
T="$(cd "$(dirname "$0")" && pwd)"
S="$T/bin/autopilot-ci.sh"
export AUTOPILOT_GH="$T/stub-gh.sh"
export AUTOPILOT_CI_POLL_S=0 AUTOPILOT_CI_NONE_S=0 AUTOPILOT_CI_TIMEOUT=30
export STUB_GH_DIR="${TMPDIR:-/tmp}/autopilot-ci-test-$$"
trap 'rm -rf "$STUB_GH_DIR"' EXIT
KEY="pr_view_42_--json_headRefOid,statusCheckRollup"

novo() { rm -rf "$STUB_GH_DIR"; mkdir -p "$STUB_GH_DIR"; }
# roll '<itens json>' => {"headRefOid":"abc123","statusCheckRollup":[...]}
roll() { jq -cn --argjson r "$1" '{headRefOid:"abc123", statusCheckRollup:$r}'; }
cr() { printf '{"__typename":"CheckRun","name":"%s","status":"%s","conclusion":"%s"}' "$1" "$2" "$3"; }
sc() { printf '{"__typename":"StatusContext","context":"%s","state":"%s"}' "$1" "$2"; }
roda() { OUT="$("$S" 42 2>/dev/null)"; RC=$?; }

novo; roll "[$(cr build COMPLETED SUCCESS),$(sc ci/x SUCCESS)]" > "$STUB_GH_DIR/$KEY"
roda
assert_rc "todos SUCCESS => rc 0" "$RC" 0
assert_eq "todos SUCCESS => green" "$(printf '%s' "$OUT" | jq -r .ci)" "green"
assert_eq "devolve o sha" "$(printf '%s' "$OUT" | jq -r .sha)" "abc123"

novo; roll "[$(cr build COMPLETED SUCCESS),$(cr test COMPLETED FAILURE)]" > "$STUB_GH_DIR/$KEY"
roda
assert_rc "CheckRun FAILURE => rc 2" "$RC" 2
assert_eq "CheckRun FAILURE => red" "$(printf '%s' "$OUT" | jq -r .ci)" "red"
assert_eq "failed lista o check" "$(printf '%s' "$OUT" | jq -c .failed)" '["test"]'

novo; roll "[$(cr build COMPLETED SUCCESS),$(sc autopilot/review FAILURE)]" > "$STUB_GH_DIR/$KEY"
roda
assert_rc "autopilot/review em FAILURE é ignorado (rc)" "$RC" 0
assert_eq "autopilot/review em FAILURE é ignorado" "$(printf '%s' "$OUT" | jq -r .ci)" "green"

novo; roll "[]" > "$STUB_GH_DIR/$KEY"
roda
assert_rc "rollup vazio => rc 0" "$RC" 0
assert_eq "rollup vazio => none" "$(printf '%s' "$OUT" | jq -r .ci)" "none"

# só o check do revisor também é "nenhum check"
novo; roll "[$(sc autopilot/review PENDING)]" > "$STUB_GH_DIR/$KEY"
roda
assert_eq "só autopilot/review => none" "$(printf '%s' "$OUT" | jq -r .ci)" "none"

novo
{ roll "[$(cr build IN_PROGRESS '')]"; roll "[$(cr build COMPLETED SUCCESS)]"; } > "$STUB_GH_DIR/$KEY.seq"
roda
assert_rc "IN_PROGRESS depois SUCCESS => rc 0" "$RC" 0
assert_eq "IN_PROGRESS depois SUCCESS => green" "$(printf '%s' "$OUT" | jq -r .ci)" "green"
assert_eq "consultou 2 vezes" "$(wc -l < "$STUB_GH_DIR/calls.log" | tr -d ' ')" "2"

novo; roll "[$(cr build IN_PROGRESS '')]" > "$STUB_GH_DIR/$KEY"
AUTOPILOT_CI_TIMEOUT=0 "$S" 42 >/dev/null 2>"$STUB_GH_DIR/err"; RC=$?
assert_rc "sempre IN_PROGRESS com timeout 0 => rc 3" "$RC" 3
assert_contains "timeout diz que é erro do laço" "$(cat "$STUB_GH_DIR/err")" "laço"

novo
"$S" 42 >/dev/null 2>"$STUB_GH_DIR/err"; RC=$?
assert_rc "gh falha => rc 3" "$RC" 3
assert_contains "gh falha diz que é erro do laço" "$(cat "$STUB_GH_DIR/err")" "laço"

"$S" >/dev/null 2>&1; assert_rc "sem argumento => 64" "$?" 64

novo; roll "[$(cr a COMPLETED SKIPPED),$(cr b COMPLETED NEUTRAL)]" > "$STUB_GH_DIR/$KEY"
roda
assert_eq "SKIPPED e NEUTRAL contam como sucesso" "$(printf '%s' "$OUT" | jq -r .ci)" "green"

for c in CANCELLED TIMED_OUT STARTUP_FAILURE ACTION_REQUIRED; do
  novo; roll "[$(cr job COMPLETED $c)]" > "$STUB_GH_DIR/$KEY"
  roda
  assert_rc "CheckRun $c conta como falha" "$RC" 2
  assert_eq "CheckRun $c => failed" "$(printf '%s' "$OUT" | jq -c .failed)" '["job"]'
done
novo; roll "[$(sc ci/y ERROR)]" > "$STUB_GH_DIR/$KEY"
roda
assert_rc "StatusContext ERROR conta como falha" "$RC" 2
assert_eq "StatusContext ERROR => failed" "$(printf '%s' "$OUT" | jq -c .failed)" '["ci/y"]'

finish
