#!/bin/sh
# Roda todas as suítes de contrato em paralelo contra AUTOPILOT_BIN.
# uso: AUTOPILOT_BIN=/caminho/autopilot tests/contract/run-all.sh
D="$(cd "$(dirname "$0")" && pwd)"
: "${AUTOPILOT_BIN:=$D/../../target/debug/autopilot}"
[ -x "$AUTOPILOT_BIN" ] || { echo "binário ausente: $AUTOPILOT_BIN" >&2; exit 64; }
AUTOPILOT_BIN="$(cd "$(dirname "$AUTOPILOT_BIN")" && pwd)/$(basename "$AUTOPILOT_BIN")"
export AUTOPILOT_BIN PYTHONDONTWRITEBYTECODE=1
# Nada do ambiente de quem roda pode chegar às suítes.
for v in $(env | sed -n 's/^\(AUTOPILOT_[A-Z0-9_]*\)=.*/\1/p'); do
  case "$v" in AUTOPILOT_BIN | AUTOPILOT_TEST_*) ;; *) unset "$v" ;; esac
done
OUT="$(mktemp -d "${TMPDIR:-/tmp}/autopilot-contract.XXXXXX")" || exit 1
trap 'rm -rf "$OUT"' EXIT

run() { # nome, comando...
  name="$1"; shift
  mkdir "$OUT/$name"
  if TMPDIR="$OUT/$name" "$@" > "$OUT/$name.txt" 2>&1; then
    printf 'ok    %s\n' "$name"
  else
    printf 'FALHA %s\n' "$name"; : > "$OUT/failed"
    grep -A4 -E 'FALHA|FAIL|Error' "$OUT/$name.txt" | head -60
  fi
}

for t in "$D"/test-*.sh; do
  run "$(basename "$t" .sh)" sh "$t" &
done
wait
# Cada teste do fluxo tem o próprio repositório e estado. Quatro por vez, porque
# alguns verificam disputa de trava com limite de tempo.
n=0
for t in $(sed -n 's/^    def \(test_[a-z_]*\).*/\1/p' "$D/test-workflow.py"); do
  run "$t" python3 "$D/test-workflow.py" "Workflow.$t" &
  n=$((n + 1)); [ $((n % 4)) -eq 0 ] && wait
done
wait
printf '%s asserções em shell, %s testes de fluxo\n' "$(cat "$OUT"/test-*.txt | grep -c '^ok  ')" "$n"
[ ! -e "$OUT/failed" ]
