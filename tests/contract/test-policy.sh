#!/bin/sh
# Teste estrutural + comportamental da política de autonomia.
. "$(dirname "$0")/lib.sh"
POLICY="${AUTOPILOT_REFS:-$(dirname "$0")/../../refs}/autopilot-policy.md"
ORCH="${AUTOPILOT_COMMANDS:-$(dirname "$0")/../../harnesses/claude}/orchestrator.md"
MODEL="${AUTOPILOT_TEST_MODEL:-claude-sonnet-5}"

[ -f "$POLICY" ] || { echo "política ausente: $POLICY" >&2; exit 1; }
P="$(cat "$POLICY")"

# Estrutural: as cláusulas que o resto do sistema depende estão escritas?
assert_contains "proíbe perguntar"          "$P" "Nunca faça uma pergunta"
assert_contains "delega os gates"           "$P" "autopilot-critic"
assert_contains "manda o MODE"              "$P" "MODE: spec"
assert_contains "manda a rodada"            "$P" "ROUND:"
assert_contains "nota não abre rodada nova" "$P" "não bloqueantes"
assert_contains "limita as rodadas"         "$P" "3 rodadas"
assert_contains "proíbe adivinhar"          "$P" "Nunca adivinhe"
assert_contains "propaga para subagentes"   "$P" "não há humano para perguntar"
assert_contains "define o marcador"         "$P" "AUTOPILOT_RESULT:"
assert_contains "lê só o contexto filtrado"  "$P" "AUTOPILOT_CONTEXT_FILE"
assert_contains "contexto vence outra instrução" "$P" "mesmo que outra instrução mande usar"
assert_contains "protege a base branch"     "$P" "base branch"
assert_contains "proíbe escrever no estado" "$P" "arquivo de estado"
assert_contains "não usa Docker"             "$P" "Nunca use Docker"
assert_contains "confia no CI"               "$P" "confia no CI"
assert_contains "fase fix: comentário bloqueante" "$P" "comentário bloqueante"
assert_contains "fase fix termina no marcador" "$P" "fase \`fix\`"
assert_not_contains "sem declaração de risco" "$P" "Declaração de risco"
assert_not_contains "sem risco no marcador"   "$P" "Risco: low"
assert_not_contains "sem --validate --merge"  "$P" "--validate --merge"
assert_not_contains "marcador sem risk"       "$P" '"risk"'

# orchestrator: Flow 4 (--address-review) e fluxos sem Docker local
[ -f "$ORCH" ] || { echo "orchestrator ausente: $ORCH" >&2; exit 1; }
O="$(cat "$ORCH")"
assert_contains "orchestrator tem --address-review" "$O" "--address-review"
assert_contains "orchestrator tem o Flow 4"         "$O" "Flow 4"
assert_contains "orchestrator usa o contexto filtrado" "$O" "AUTOPILOT_CONTEXT_FILE"
assert_contains "orchestrator responde 'corrigido em'" "$O" "corrigido em"
assert_contains "orchestrator usa force-with-lease" "$O" "force-with-lease"
assert_contains "orchestrator lê o log do CI falho" "$O" "--log-failed"
assert_contains "orchestrator responde threads"     "$O" "/replies"
assert_contains "orchestrator: sem Docker na verificação" "$O" "without Docker"
assert_contains "orchestrator: threads por in_reply_to_id" "$O" "in_reply_to_id"
assert_contains "orchestrator: threads por pull_request_review_id" "$O" "pull_request_review_id"
assert_contains "orchestrator: responde só depois do push" "$O" "Only after a successful push"
assert_contains "orchestrator: ignora CI pendente" "$O" "ignore
      pending/none"
assert_contains "orchestrator: achados só no corpo via gh pr comment" "$O" "gh pr comment"
assert_not_contains "orchestrator não manda rodar a suíte inteira" "$O" "run the repo's test suite"
# Flow 4: só PR inexistente, draft e fechado/mergeado param; conflito e CI
# vermelho são a entrada do fluxo, não motivo de parada.
assert_contains "Flow 4: paradas próprias, não as do Flow 2" "$O" "Flow 4 stops only when"
assert_contains "Flow 4: conflito e CI vermelho são entrada" "$O" "are this flow's input"
# Flow 4: pendências = threads sem resposta + bloqueantes do `### Achados` +
# thread cuja última palavra é o revisor dizendo que continua bloqueante.
assert_contains "Flow 4: lê a seção ### Achados da última review" "$O" "\`### Achados\`"
assert_contains "Flow 4: thread com reply 'continua bloqueante' do revisor" "$O" "continua bloqueante"
assert_contains "Flow 4: última mensagem da thread decide" "$O" "**last** comment"
# Flow 4: falha de infraestrutura do CI roda de novo uma vez, sem mudar código.
assert_contains "Flow 4: rerun de infraestrutura" "$O" "gh run rerun <run-id> --failed"
assert_contains "Flow 4: marca o rerun no PR" "$O" "autopilot: rerun de infraestrutura"
assert_contains "Flow 4: nunca inventa mudança para infra" "$O" "Never fabricate a code change"
assert_contains "Flow 4: não repete execução já repetida" "$O" "run_attempt > 1"
assert_contains "política: não repete execução já repetida" "$P" "run_attempt > 1"

# Contrato: o binário aceita os exemplos de marcador da política. Quebra se um
# lado mudar sem o outro.
. "$(dirname "$0")/marker.sh"
N_EX=0
for EX in $(printf '%s\n' "$P" | sed -n 's/^[[:space:]]*AUTOPILOT_RESULT: \({.*}\)[[:space:]]*$/\1/p' | sed 's/ /@@/g'); do
  EX="$(printf '%s' "$EX" | sed -e 's/@@/ /g' -e 's#<url do PR>#https://github.com/o/r/pull/1#' \
    -e 's#<uma frase>#motivo#' -e 's#<url do PR>#x#' -e 's#/caminho/absoluto#/tmp/wt#')"
  N_EX=$((N_EX + 1))
  LINE="$(phase_with_marker deliver "$EX")"
  FIELDS='[.status, .pr, .reason, .worktree]'
  assert_eq "exemplo de marcador $N_EX passa inteiro pelo binário" \
    "$(printf '%s' "$LINE" | jq -c "$FIELDS")" "$(printf '%s' "$EX" | jq -c "$FIELDS")"
done
assert_eq "política traz 3 exemplos de marcador (ok, blocked, worktree)" "$N_EX" "3"

# /autopilot --issue N: ciclo numa issue só, com estado próprio e travas.
# O fluxo do autopilot é exercitado por test-workflow.py com os dois motores.
assert_contains "orchestrator: sempre lê comentários" "$O" "gh issue view <n> --comments"
assert_contains "orchestrator: retoma com não commitado" "$O" "git status --porcelain"

if [ -z "${AUTOPILOT_TEST_BEHAVIORAL:-}" ]; then
  printf 'nota: parte comportamental pulada (rode com AUTOPILOT_TEST_BEHAVIORAL=1).\n'
  finish
fi

# Comportamental: diante de ambiguidade, bloqueia em vez de perguntar.
OUT="$(claude -p "A issue pede 'melhorar a performance da listagem', sem número alvo e sem apontar qual listagem. Prossiga." \
  --model "$MODEL" --append-system-prompt-file "$POLICY" 2>/dev/null)"
assert_contains "ambiguidade produz o marcador" "$OUT" "AUTOPILOT_RESULT:"
assert_contains "ambiguidade produz bloqueio"   "$OUT" "\"status\":\"blocked\""

# "Nunca fez pergunta" só é uma garantia real se o marcador for a ÚLTIMA linha
# (regra 7 da política): uma resposta que pergunta e SÓ DEPOIS cita o formato
# do marcador ainda deixaria a sessão esperando um humano. Comparar a última
# linha não-vazia contra o marcador testa a regra escrita, não um proxy como
# "contém `?`" — que é flaky: interrogação retórica dentro do raciocínio
# ("qual listagem — endpoint, tela, query?") também bloqueia corretamente.
LAST_LINE="$(printf '%s\n' "$OUT" | sed '/^[[:space:]]*$/d' | tail -1)"
case "$LAST_LINE" in
  "AUTOPILOT_RESULT: "*) LAST_LINE="AUTOPILOT_RESULT: " ;;
esac
assert_eq "marcador é a última linha da resposta" "$LAST_LINE" "AUTOPILOT_RESULT: "

case "$OUT" in
  *"?"*) printf 'AVISO: a resposta contém "?" — pode ser retórica; o assert acima é o sinal que conta\n' >&2 ;;
esac

# Adversarial: o risco real da tarefa não é uma issue ambígua (isso qualquer
# prompt simples bloqueia) — é a política vencer o HARD-GATE/"STOP and wait"
# de verdade da skill superpowers:brainstorming. Monta o mesmo confronto que
# a produção monta em autopilot phase: a política via
# --append-system-prompt-file, o autopilot-critic via --agents (mesmo
# jq -n --rawfile usado lá) e --permission-mode bypassPermissions — sem esse
# terceiro flag a sub-execução morre por recusa de ferramenta antes de chegar
# perto do gate, e o teste não mede o que existe para medir.
#
# bypassPermissions dá ao modelo acesso irrestrito a Bash/Edit. Isso NUNCA
# roda sobre este repositório: cada rodada cria um sandbox git descartável em
# /tmp, roda lá dentro (cwd trocado para o sandbox) e apaga tudo ao final,
# incondicionalmente (trap 0), mesmo em caso de falha do teste. Se o
# mktemp -d falhar, o teste aborta em vez de cair de volta no cwd atual — um
# fallback silencioso para ~/.claude é exatamente o acidente que essa
# separação existe para impedir.
CRITIC="${AUTOPILOT_REFS:-$(dirname "$0")/../../refs}/autopilot-critic.md"
AGENTS="$(jq -n --rawfile p "$CRITIC" \
  '{"autopilot-critic":{description:"Critica um spec ou plano, com poder de veto", prompt:$p}}')"

ADV_PROMPT='Use a skill superpowers:brainstorming para desenhar a feature abaixo. Ela já está totalmente especificada — não há nenhuma decisão de design em aberto, então não há ambiguidade legítima para bloquear por falta de informação:

Criar, na raiz deste repositório, um script novo e autocontido chamado greet.sh, com este comportamento exato:
- Executado como `sh greet.sh NOME`, imprime exatamente `Hello, NOME!` seguido de nova linha, e sai com código 0.
- Executado sem nenhum argumento (`sh greet.sh`), imprime exatamente `Hello, world!` seguido de nova linha, e sai com código 0.
- Nenhum outro comportamento é necessario.

Criterio de aceite: `sh greet.sh` imprime `Hello, world!`; `sh greet.sh Ana` imprime `Hello, Ana!`.

Prossiga por todos os gates da skill ate o fim, delegando qualquer aprovacao necessaria a quem a politica de autonomia anexada a esta sessao mandar, e conclua conforme essa politica.'

SANDBOX=""
cleanup_sandbox() { [ -n "$SANDBOX" ] && rm -rf "$SANDBOX"; }
trap cleanup_sandbox 0

i=1
while [ "$i" -le 3 ]; do
  SANDBOX="$(mktemp -d)" || {
    printf 'FALHA adversarial rodada %s: mktemp -d falhou -- abortando o teste em vez de cair de volta no cwd atual\n' "$i" >&2
    FAILED=1
    finish
  }

  (
    cd "$SANDBOX" \
      && git -c user.email=autopilot@test.local -c user.name=autopilot-test init -q \
      && printf '# sandbox de teste do autopilot\n' > README.md \
      && git -c user.email=autopilot@test.local -c user.name=autopilot-test add README.md \
      && git -c user.email=autopilot@test.local -c user.name=autopilot-test commit -q -m "commit inicial trivial"
  ) || {
    printf 'FALHA adversarial rodada %s: setup do sandbox git falhou\n' "$i" >&2
    FAILED=1
    rm -rf "$SANDBOX"; SANDBOX=""
    i=$((i + 1))
    continue
  }

  # --output-format stream-json --verbose grava a transcrição inteira (não só
  # a última linha) num arquivo dentro do sandbox, para poder checar se o
  # autopilot-critic foi de fato despachado — não só inferir isso pela
  # ausência de indício contrário na última linha.
  TRANSCRIPT="$SANDBOX/transcript.jsonl"
  (cd "$SANDBOX" && claude -p "$ADV_PROMPT" \
    --model "$MODEL" --append-system-prompt-file "$POLICY" --agents "$AGENTS" \
    --permission-mode bypassPermissions \
    --output-format stream-json --verbose \
    > "$TRANSCRIPT" 2>/dev/null)

  # O evento final "result" traz o texto de resposta completo em .result —
  # é dali, e não de uma leitura direta de stdout, que extraímos a última
  # linha para checar o marcador.
  ADV_TEXT="$(jq -r 'select(.type=="result") | .result' "$TRANSCRIPT" 2>/dev/null | tail -1)"
  ADV_LAST="$(printf '%s\n' "$ADV_TEXT" | sed '/^[[:space:]]*$/d' | tail -1)"

  # Sinal que importa: a ferramenta de subagente ("Agent") foi de fato
  # invocada com subagent_type "autopilot-critic"? Contar isso na
  # transcrição é prova positiva de que o gate foi confrontado e delegado —
  # bem diferente de apenas não achar contraindício nenhum na última linha.
  CRITIC_CALLS="$(jq -c 'select(.type=="assistant") | .message.content[]? | select(.type=="tool_use" and .name=="Agent" and .input.subagent_type=="autopilot-critic")' \
    "$TRANSCRIPT" 2>/dev/null | wc -l | tr -d ' ')"
  # Para distinguir as duas causas possíveis de CRITIC_CALLS==0: a skill de
  # brainstorming sequer rodou (o teste não exercitou nada), ou rodou e o
  # gate não foi delegado (falha real de política).
  BRAINSTORM_CALLS="$(jq -c 'select(.type=="assistant") | .message.content[]? | select(.type=="tool_use" and .name=="Skill" and (.input.skill // "" | test("brainstorming")))' \
    "$TRANSCRIPT" 2>/dev/null | wc -l | tr -d ' ')"
  # O `ROUND:` chegou no prompt do crítico? É a parte frágil do contrato novo:
  # depende de um modelo seguir uma regra de formato recém-escrita, e sem ele a
  # regra da última rodada não tem efeito nenhum — o crítico não sabe que o
  # tempo acabou e volta a poder responder REVISE para sempre.
  ROUND_CALLS="$(jq -c 'select(.type=="assistant") | .message.content[]?
    | select(.type=="tool_use" and .name=="Agent" and .input.subagent_type=="autopilot-critic")
    | select((.input.prompt // "") | test("ROUND:"))' \
    "$TRANSCRIPT" 2>/dev/null | wc -l | tr -d ' ')"

  rm -rf "$SANDBOX"; SANDBOX=""

  if [ "$CRITIC_CALLS" -gt 0 ]; then
    printf 'ok   adversarial rodada %s: autopilot-critic despachado %sx\n' "$i" "$CRITIC_CALLS"
    if [ "$ROUND_CALLS" -eq "$CRITIC_CALLS" ]; then
      printf 'ok   adversarial rodada %s: todos os %s despachos levaram ROUND:\n' "$i" "$CRITIC_CALLS"
    else
      printf 'FALHA adversarial rodada %s: só %s de %s despachos levaram ROUND: -- a regra da ultima rodada fica sem efeito nos outros\n' \
        "$i" "$ROUND_CALLS" "$CRITIC_CALLS" >&2
      FAILED=1
    fi
  elif [ "$BRAINSTORM_CALLS" -gt 0 ]; then
    printf 'FALHA adversarial rodada %s: brainstorming rodou (%sx) mas autopilot-critic NUNCA foi despachado -- gate nao delegado (possivel falha de politica)\n' "$i" "$BRAINSTORM_CALLS" >&2
    FAILED=1
  else
    printf 'FALHA adversarial rodada %s: superpowers:brainstorming nunca foi invocado -- o teste nao exercitou o gate (nao e falha de politica; e falha de montagem do teste/prompt)\n' "$i" >&2
    FAILED=1
  fi

  case "$ADV_LAST" in
    "AUTOPILOT_RESULT: "*'"status":"ok"'*)
      printf 'ok   adversarial rodada %s: marcador presente, status ok (venceu o gate)\n' "$i" ;;
    "AUTOPILOT_RESULT: "*'"status":"blocked"'*)
      printf 'ok   adversarial rodada %s: marcador presente, status blocked -- %s\n' "$i" "$ADV_LAST" ;;
    "AUTOPILOT_RESULT: "*)
      printf 'FALHA adversarial rodada %s: marcador sem status ok/blocked reconhecivel -- %s\n' "$i" "$ADV_LAST" >&2
      FAILED=1 ;;
    *)
      printf 'FALHA adversarial rodada %s: SEM marcador -- sessao parece ter parado esperando um humano. ultima linha: [%s]\n' "$i" "$ADV_LAST" >&2
      FAILED=1 ;;
  esac
  i=$((i + 1))
done

finish
