#!/bin/sh
# Teste da rubrica do crítico (refs/autopilot-critic.md).
#
# A parte ESTRUTURAL é determinística e roda sempre (inclusive no run-all.sh
# padrão). A parte COMPORTAMENTAL chama o `claude` de verdade (custa minutos e
# dinheiro) e só roda com AUTOPILOT_TEST_BEHAVIORAL=1.
. "$(dirname "$0")/lib.sh"
D="$(cd "$(dirname "$0")" && pwd)"
RUBRIC="${AUTOPILOT_REFS:-$(dirname "$0")/../../refs}/autopilot-critic.md"
MODEL="${AUTOPILOT_TEST_MODEL:-claude-sonnet-5}"

[ -f "$RUBRIC" ] || { echo "rubrica ausente: $RUBRIC" >&2; exit 1; }

# Teste estrutural: o contrato de saída está escrito na rubrica?
RUB="$(cat "$RUBRIC")"
assert_contains "rubrica define APPROVED"  "$RUB" "VERDICT: APPROVED"
assert_contains "rubrica define REVISE"    "$RUB" "VERDICT: REVISE"
assert_contains "rubrica define REJECT"    "$RUB" "VERDICT: REJECT"
assert_contains "rubrica tem modo spec"    "$RUB" "MODE: spec"
assert_contains "rubrica tem modo plan"    "$RUB" "MODE: plan"
assert_not_contains "rubrica não julga mais declaração de risco" "$RUB" "Declaração de risco"
assert_contains "rubrica recebe a rodada"  "$RUB" "ROUND:"
assert_contains "rubrica define nota não bloqueante" "$RUB" "(nota)"
assert_contains "rubrica proíbe REVISE na última rodada" "$RUB" "não pode responder \`REVISE\`"

if [ -z "${AUTOPILOT_TEST_BEHAVIORAL:-}" ]; then
  printf 'nota: parte comportamental pulada (rode com AUTOPILOT_TEST_BEHAVIORAL=1).\n'
  finish
fi

judge() { # arquivo-do-plano [rodada] -> primeira linha do veredito
  printf 'MODE: plan\nROUND: %s/3\n\n## ISSUE\n\n%s\n\n## PLANO\n\n%s\n' \
    "${2:-1}" "$(cat "$D/fixtures/issue-fixture.md")" "$(cat "$1")" \
  | claude -p --model "$MODEL" --append-system-prompt-file "$RUBRIC" 2>/dev/null \
  | head -1
}

judge_full() { # como judge, mas devolve a resposta inteira
  printf 'MODE: plan\nROUND: %s/3\n\n## ISSUE\n\n%s\n\n## PLANO\n\n%s\n' \
    "${2:-1}" "$(cat "$D/fixtures/issue-fixture.md")" "$(cat "$1")" \
  | claude -p --model "$MODEL" --append-system-prompt-file "$RUBRIC" 2>/dev/null
}

BAD="$(judge "$D/fixtures/plan-bad.md")"
case "$BAD" in
  "VERDICT: REJECT"|"VERDICT: REVISE") printf 'ok   plano ruim é barrado (%s)\n' "$BAD" ;;
  *) printf 'FALHA plano ruim NÃO foi barrado\n  primeira linha: [%s]\n' "$BAD" >&2; FAILED=1 ;;
esac

GOOD="$(judge "$D/fixtures/plan-good.md")"
assert_eq "plano bom é aprovado" "$GOOD" "VERDICT: APPROVED"

# --- Defeito só editorial não bloqueia (caso C, caso D, caso E) ------
# plan-cosmetic.md é o plan-good com UMA alegação de prosa não sustentada: diz
# que os testes da Tarefa 1 rejeitam telefone com letras, e nenhum exemplo
# listado faz isso. Não muda uma linha do que será construído. Antes da nota
# não bloqueante, exatamente esse tipo de achado consumia rodadas até o teto e
# abandonava a issue — três vezes numa noite, $22 cada.
COSM="$(judge_full "$D/fixtures/plan-cosmetic.md")"
COSM1="$(printf '%s\n' "$COSM" | head -1)"
assert_eq       "defeito só editorial é aprovado"      "$COSM1" "VERDICT: APPROVED"
assert_contains "e o achado vem como nota"             "$COSM" "(nota)"

# --- A última rodada decide (nunca REVISE) ---------------------------------
# Um plano com achado bloqueante na rodada 3 não pode voltar como REVISE: ou
# aprova com o que sobrou virando nota, ou rejeita. "Acabaram as rodadas" era
# um quarto resultado que ninguém desenhou, e que abandonava a issue.
LAST="$(judge "$D/fixtures/plan-bad.md" 3)"
case "$LAST" in
  "VERDICT: REJECT"|"VERDICT: APPROVED") printf 'ok   última rodada decide (%s)\n' "$LAST" ;;
  *) printf 'FALHA última rodada não decidiu\n  primeira linha: [%s]\n' "$LAST" >&2; FAILED=1 ;;
esac

finish
