#!/bin/sh
# claude falso, emitindo stream-json (JSONL), como a produção passou a usar.
#   STUB_RESULT    — texto que vai no .result do evento final
#   STUB_COST      — valor de .total_cost_usd (default 1.5)
#   STUB_RC        — código de saída (default 0)
#   STUB_SLEEP     — segundos de sono antes de responder (default 0)
#   STUB_ARGV      — arquivo onde gravar os argumentos recebidos
#   STUB_STDERR    — linha escrita em stderr ANTES do JSON
#   STUB_ENVFILE   — arquivo onde gravar variáveis de ambiente relevantes
#   STUB_NO_RESULT — emite eventos mas NÃO o evento final (simula morte no meio)
#   STUB_TURNS     — valor de .num_turns no evento final (default 3)
#   STUB_BASH_CMD  — quando definida, vira o .input.command do tool_use de Bash
#                    (default: input vazio) e o tool_use ganha id "toolu_stub_1"
#                    e um tool_result correspondente (ver STUB_BASH_IS_ERROR)
#   STUB_BASH_IS_ERROR — .is_error do tool_result desse tool_use: true | false |
#                    null (default false); "none" omite o tool_result inteiro
#   STUB_TOOL_NAME — nome da ferramenta do tool_use com STUB_BASH_CMD (default
#                    Bash), para simular um "npm run build" fora do Bash
#   STUB_EXTRA_EVENTS — arquivo JSONL cujos eventos são emitidos antes do final
#                    (despachos do crítico e suas task_notification)
[ -n "${STUB_ARGV:-}" ] && printf '%s\n' "$*" > "$STUB_ARGV"
[ -n "${STUB_ENVFILE:-}" ] && printf 'CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS=%s\n' \
  "${CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS-UNSET}" > "$STUB_ENVFILE"
[ -n "${STUB_STDERR:-}" ] && printf '%s\n' "$STUB_STDERR" >&2
[ "${STUB_SLEEP:-0}" -gt 0 ] 2>/dev/null && sleep "$STUB_SLEEP"

# eventos intermediários: é o que sobrevive a uma morte no meio (RC != 0
# incluído — um processo real já escreveu isso no LOG antes de ser morto por
# sinal ou de falhar; o RC só se sabe depois, então o stub reflete isso vindo
# ANTES da checagem de STUB_RC, não antes dela).
jq -cn '{type:"system", subtype:"init", session_id:"stub"}'
if [ -n "${STUB_BASH_CMD:-}" ]; then
  jq -cn --arg c "$STUB_BASH_CMD" --arg n "${STUB_TOOL_NAME:-Bash}" \
    '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_stub_1", name:$n, input:{command:$c}}]}}'
  case "${STUB_BASH_IS_ERROR:-false}" in
    none) ;;
    *) jq -cn --argjson e "${STUB_BASH_IS_ERROR:-false}" \
         '{type:"user", message:{role:"user", content:[{type:"tool_result", tool_use_id:"toolu_stub_1", content:"saida", is_error:$e}]}}' ;;
  esac
else
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", name:"Bash", input:{}}]}}'
fi
jq -cn '{type:"assistant", message:{content:[{type:"tool_use", name:"Edit", input:{}}]}}'

[ -n "${STUB_EXTRA_EVENTS:-}" ] && cat "$STUB_EXTRA_EVENTS"

[ "${STUB_RC:-0}" -ne 0 ] && exit "${STUB_RC}"
[ -n "${STUB_NO_RESULT:-}" ] && exit 0

jq -cn --arg r "${STUB_RESULT:-}" --argjson c "${STUB_COST:-1.5}" --argjson t "${STUB_TURNS:-3}" \
  '{type:"result", subtype:"success", result:$r, total_cost_usd:$c, num_turns:$t, session_id:"stub"}'
