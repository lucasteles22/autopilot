#!/bin/sh
# Testes de autopilot-run.sh
. "$(dirname "$0")/lib.sh"
D="$(cd "$(dirname "$0")" && pwd)"
R="$D/bin/autopilot-run.sh"

T="${TMPDIR:-/tmp}/autopilot-run-test-$$"
rm -rf "$T"; mkdir -p "$T/refs"
: > "$T/refs/autopilot-policy.md"
: > "$T/refs/autopilot-critic.md"

export AUTOPILOT_STATE_DIR="$T/state"
export AUTOPILOT_REFS="$T/refs"
export AUTOPILOT_CLAUDE="$D/stub-claude.sh"
export STUB_ARGV="$T/argv"

# Os plugins que a fase desliga vêm dos settings do usuário: a suíte usa um
# arquivo fixo, nunca o ~/.claude/settings.json real da máquina.
export AUTOPILOT_USER_SETTINGS="$T/user-settings.json"
printf '%s\n' '{"enabledPlugins":{"superpowers@claude-plugins-official":true,"asana@claude-plugins-official":true,"chrome-devtools-mcp@claude-plugins-official":true,"context7@claude-plugins-official":false}}' \
  > "$AUTOPILOT_USER_SETTINGS"

# A suíte NÃO pode depender da memória real da máquina: com a fórmula corrigida
# uma máquina sob pressão faria cada despacho esperar 10x60s. O pré-voo fica
# desligado por padrão aqui; os testes que o exercitam o religam explicitamente.
export AUTOPILOT_MIN_FREE_MB=0

# E a amostragem também: com AUTOPILOT_MEM_SAMPLE_S vindo do settings.json do
# usuário, todo despacho da suíte ganhava um amostrador. O teste que exercita a
# amostragem a religa.
export AUTOPILOT_MEM_SAMPLE_S=0

# A lista dos maiores processos na mensagem de memória vem do `ps` real: um
# Docker de verdade rodando na máquina fazia o teste "a mensagem não fala de
# Docker" falhar. A suíte usa uma lista fixa.
export AUTOPILOT_PS_CMD="printf '2048000 /Applications/Navegador\n512000 /usr/bin/claude\n'"

gh_defaults() { # respostas confiáveis para qualquer issue; nenhuma fase chama o gh real
  mkdir -p "$T/gh"
  printf '%s\n' '{"number":1,"title":"T","body":"C","comments":[],"author":{"login":"maintainer"},"labels":[]}' > "$T/gh/issue_view"
  printf '%s\n' '{"permission":"write"}' > "$T/gh/api_repos%2F{owner}%2F{repo}%2Fcollaborators%2Fmaintainer%2Fpermission"
  printf '%s\n' '{"permission":"read"}' > "$T/gh/api_repos%2F{owner}%2F{repo}%2Fcollaborators%2Fintruder%2Fpermission"
  printf '%s\n' '[{"url":"https://github.com/acme/widgets/pull/9","headRefName":"b","body":"#7 #32 #61 #88 #218 #363 #364 #612","isCrossRepository":false}]' > "$T/gh/pr_list"
  for p in pulls%2F9%2Fcomments pulls%2F9%2Freviews issues%2F9%2Fcomments; do
    printf '[]\n' > "$T/gh/api_repos%2F{owner}%2F{repo}%2F$p"
  done
}
export AUTOPILOT_GH="$D/stub-gh.sh" STUB_GH_DIR="$T/gh"
gh_defaults

# uso inválido
assert_rc "sem argumentos sai com 64"  "$("$R" >/dev/null 2>&1; echo $?)" 64
assert_rc "fase inválida sai com 64"   "$("$R" 31 explodir >/dev/null 2>&1; echo $?)" 64
assert_rc "fase validate-merge saiu: rc 64" "$("$R" 31 validate-merge >/dev/null 2>&1; echo $?)" 64
assert_rc "fase validate-merge-light saiu: rc 64" "$("$R" 31 validate-merge-light >/dev/null 2>&1; echo $?)" 64
assert_rc "review sem PR e rodada sai com 64" "$("$R" 31 review >/dev/null 2>&1; echo $?)" 64
assert_rc "review com rodada não numérica sai com 64" "$("$R" 31 review 9 x >/dev/null 2>&1; echo $?)" 64

# caminho feliz
STUB_RESULT='Entreguei a issue.
AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/44","reason":null}'
export STUB_RESULT
OUT="$("$R" 31 deliver)"; RC=$?
assert_rc        "ok sai com 0"            "$RC" 0
assert_eq        "ok propaga o status"     "$(printf '%s' "$OUT" | jq -r .status)" "ok"
assert_eq        "ok propaga o PR"         "$(printf '%s' "$OUT" | jq -r .pr)" "http://x/44"
assert_eq        "ok injeta a issue"       "$(printf '%s' "$OUT" | jq -r .issue)" "31"
assert_eq        "ok injeta a fase"        "$(printf '%s' "$OUT" | jq -r .phase)" "deliver"
assert_eq        "ok propaga o custo"      "$(printf '%s' "$OUT" | jq -r .cost_usd)" "1.5"
assert_contains  "ok aponta o log"         "$(printf '%s' "$OUT" | jq -r .log)" "issue-31-deliver.log"
assert_eq        "ok injeta o modelo"      "$(printf '%s' "$OUT" | jq -r .model)" "sonnet"
assert_eq        "ok não tem mais risk"    "$(printf '%s' "$OUT" | jq -r 'has("risk")')" "false"
assert_eq        "ok emite exatamente uma linha" "$(printf '%s' "$OUT" | wc -l | tr -d ' ')" "0"

# prompt correto por fase
assert_contains "fase deliver monta o prompt" "$(cat "$T/argv")" "/orchestrator 31"
"$R" 32 fix >/dev/null 2>&1 || true
assert_contains "fase fix monta o prompt" "$(cat "$T/argv")" "/orchestrator 32 --address-review"
assert_contains "passa a política"                   "$(cat "$T/argv")" "--append-system-prompt-file"
assert_contains "passa o agente crítico"             "$(cat "$T/argv")" "autopilot-critic"
assert_contains "não pede permissão"                 "$(cat "$T/argv")" "bypassPermissions"
# Spec §14: --system-prompt-snapshot grava o system prompt na primeira request e
# o reusa em todo resume. Uma sub-execução com --resume ignoraria a política nova.
case "$(cat "$T/argv")" in
  *--resume*) printf 'FALHA despacho usa --resume (viola spec §14)\n' >&2; FAILED=1 ;;
  *) printf 'ok   despacho nunca usa --resume\n' ;;
esac

# bloqueio declarado pela sub-execução
STUB_RESULT='AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"critic REJECT no plano"}'
OUT="$("$R" 33 deliver)"; RC=$?
assert_rc "blocked sai com 2"      "$RC" 2
assert_eq "blocked traz o motivo"  "$(printf '%s' "$OUT" | jq -r .reason)" "critic REJECT no plano"

# Review Focus 2: marcador repetido — vale o último
STUB_RESULT='Vou emitir assim:
AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"exemplo"}
Feito de verdade agora:
AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/99","reason":null}'
OUT="$("$R" 34 deliver)"; RC=$?
assert_rc "marcador repetido: vale o último" "$RC" 0
assert_eq "marcador repetido: PR do último"  "$(printf '%s' "$OUT" | jq -r .pr)" "http://x/99"

# Review Focus 3: JSON malformado
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok",,,}'
OUT="$("$R" 35 deliver)"; RC=$?
assert_rc       "malformado vira bloqueio" "$RC" 2
assert_contains "malformado explica"       "$(printf '%s' "$OUT" | jq -r .reason)" "malformado"

# Achado 2 (revisão): tipos errados em pr/reason devem bloquear, não passar como "ok"
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":123,"reason":null}'
OUT="$("$R" 361 deliver)"; RC=$?
assert_rc       "pr numérico vira bloqueio"     "$RC" 2

STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":null,"reason":["não","é","string"]}'
OUT="$("$R" 362 deliver)"; RC=$?
assert_rc       "reason como array vira bloqueio" "$RC" 2


# Crítico 2: `ok` é autorrelato do filho. Um `ok` sem PR é incoerente por
# construção — sem esta recusa ele viraria `merged` e zeraria o breaker.
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":null,"reason":null}'
OUT="$("$R" 363 fix)"; RC=$?
assert_rc       "ok sem PR vira bloqueio"    "$RC" 2
assert_eq       "ok sem PR não passa como ok" "$(printf '%s' "$OUT" | jq -r .status)" "blocked"
assert_contains "ok sem PR explica"          "$(printf '%s' "$OUT" | jq -r .reason)" "sem PR"

STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","reason":null}'
OUT="$("$R" 364 fix)"; RC=$?
assert_rc       "ok com pr ausente vira bloqueio" "$RC" 2

# Importante 6: `worktree` é campo opcional do contrato (política, regra 7).
# Sem propagá-lo o humano nunca descobre onde está o estado parado.
STUB_RESULT='AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"critic REJECT","worktree":"/tmp/wt-42"}'
OUT="$("$R" 42 deliver)"; RC=$?
assert_rc "blocked com worktree sai com 2"     "$RC" 2
assert_eq "blocked propaga o worktree"         "$(printf '%s' "$OUT" | jq -r .worktree)" "/tmp/wt-42"
assert_eq "blocked com worktree é uma linha"   "$(printf '%s' "$OUT" | wc -l | tr -d ' ')" "0"

STUB_RESULT='AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"sem worktree"}'
OUT="$("$R" 43 deliver)"
assert_eq "worktree ausente vira null"         "$(printf '%s' "$OUT" | jq -r .worktree)" "null"

STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/44","reason":null,"worktree":"/tmp/wt-44"}'
OUT="$("$R" 44 deliver)"; RC=$?
assert_rc "ok com worktree ainda sai com 0"    "$RC" 0
assert_eq "ok propaga o worktree"              "$(printf '%s' "$OUT" | jq -r .worktree)" "/tmp/wt-44"

STUB_RESULT='AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"r","worktree":42}'
OUT="$("$R" 45 deliver)"; RC=$?
assert_rc       "worktree não-string vira bloqueio" "$RC" 2
assert_contains "worktree não-string explica"       "$(printf '%s' "$OUT" | jq -r .reason)" "malformado"

# Bloqueio interno (sem marcador) carrega a mesma forma de linha.
STUB_RESULT='nada aqui'
OUT="$("$R" 46 deliver)"
assert_eq "bloqueio interno traz worktree null" "$(printf '%s' "$OUT" | jq -r 'has("worktree") and .worktree == null')" "true"
# marcador ausente
STUB_RESULT='Terminei, mas esqueci de emitir a linha.'
OUT="$("$R" 36 deliver)"; RC=$?
assert_rc       "sem marcador vira bloqueio" "$RC" 2
assert_contains "sem marcador explica"       "$(printf '%s' "$OUT" | jq -r .reason)" "AUTOPILOT_RESULT"
assert_eq       "bloqueio emite exatamente uma linha" "$(printf '%s' "$OUT" | wc -l | tr -d ' ')" "0"

# claude falhou
STUB_RESULT=''; STUB_RC=7; export STUB_RC
OUT="$("$R" 37 deliver)"; RC=$?
assert_rc       "falha do claude vira bloqueio" "$RC" 2
assert_contains "falha do claude cita o código" "$(printf '%s' "$OUT" | jq -r .reason)" "7"
unset STUB_RC

# Review Focus 1: timeout
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/1","reason":null}'
export STUB_SLEEP=5
export AUTOPILOT_PHASE_TIMEOUT=1
OUT="$("$R" 38 deliver)"; RC=$?
assert_rc       "timeout vira bloqueio" "$RC" 2
assert_contains "timeout explica"       "$(printf '%s' "$OUT" | jq -r .reason)" "timeout"
unset STUB_SLEEP AUTOPILOT_PHASE_TIMEOUT

# --- Regressão (caso G) ---------------------------------
# O CLI real escreve avisos em stderr (ex.: "Background tasks still running
# after 600s; terminating."). Com `> "$LOG" 2>&1` esse aviso virava a primeira
# linha do log, o jq saía 5, e TODA leitura falhava — inclusive a do custo.
# No caso G isso reportou $0 para uma execução que custou $5,63.
unset STUB_RC STUB_SLEEP
export STUB_STDERR='Background tasks still running after 600s; terminating.'
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/215","reason":null}'
STUB_COST=5.63; export STUB_COST
OUT="$("$R" 215 deliver)"; RC=$?
assert_rc "stderr no log não quebra o parse"     "$RC" 0
assert_eq "status sobrevive ao aviso em stderr"  "$(printf '%s' "$OUT" | jq -r .status)" "ok"
assert_eq "CUSTO sobrevive ao aviso em stderr"   "$(printf '%s' "$OUT" | jq -r .cost_usd)" "5.63"

# Mesmo no caminho de bloqueio o custo não pode ser perdido: foi assim que a
# O caso G reportou $0 e pareceu "falhou cedo, nem começou".
STUB_RESULT='terminei sem emitir o marcador'
OUT="$("$R" 216 deliver)"; RC=$?
assert_rc "bloqueio com stderr ainda sai 2"      "$RC" 2
assert_eq "bloqueio preserva o custo real"       "$(printf '%s' "$OUT" | jq -r .cost_usd)" "5.63"
unset STUB_STDERR STUB_COST

# O teto de espera por tarefas em background do CLI (600s) disparava antes do
# nosso watchdog de 3h e cortava a sub-execução no meio de um gate do crítico.
# O despacho precisa desligá-lo; quem limita o tempo é o perl alarm.
export STUB_ENVFILE="$T/env"
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/1","reason":null}'
"$R" 217 deliver >/dev/null 2>&1 || true
assert_contains "desliga o teto de espera do CLI" "$(cat "$T/env")" "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS=0"
unset STUB_ENVFILE

# --- Pré-voo de memória (após a OOM do caso A) ------------------
# Uma OOM produz dois logs de 0 bytes e nenhum veredito — o pior resultado
# diagnóstico possível. O pré-voo troca isso por uma parada explícita.
# Memória insuficiente é erro do LAÇO, não da issue: não pode virar `blocked`,
# senão drena a fila, grava no ledger e move o breaker. Por isso sai com 3,
# que a regra geral do comando ("fora de {0,2} é erro do laço") já captura.
unset STUB_STDERR STUB_COST STUB_RC STUB_SLEEP
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/1","reason":null}'
export AUTOPILOT_MEM_WAIT_S=0        # sem espera real nos testes
export AUTOPILOT_MEM_RETRIES=3
export AUTOPILOT_MIN_FREE_MB=3000

# nunca recupera -> recusa despachar
printf '#!/bin/sh\necho 500\n' > "$T/mem-low.sh"; chmod +x "$T/mem-low.sh"
export AUTOPILOT_FREE_MB_CMD="$T/mem-low.sh"
rm -f "$T/argv"
OUT="$("$R" 300 deliver 2>&1)"; RC=$?
assert_rc       "memória: recusa sai 3 (erro de laço, não bloqueio)" "$RC" 3
assert_contains "memória: explica o que faltou"                      "$OUT" "500"
assert_eq       "memória: NÃO despachou o claude"                    "$([ -f "$T/argv" ] && echo sim || echo nao)" "nao"
assert_contains "memória: mostra progresso das tentativas"           "$OUT" "1/3"
assert_eq       "memória: esperou exatamente retries-1 vezes"         "$(printf '%s\n' "$OUT" | grep -c 'aguardando memória')" "2"
assert_contains "memória: diz que é erro de laço, não bloqueio"      "$OUT" "erro do laço, não da issue"
assert_contains "memória: diz que a issue segue no topo"             "$OUT" "segue no topo da fila"

# recupera na 2a tentativa -> despacha normalmente
printf '#!/bin/sh\nN="$TMPDIR/memcount"; C=$(cat "$N" 2>/dev/null || echo 0); C=$((C+1)); echo $C > "$N"\n[ $C -ge 2 ] && echo 9000 || echo 500\n' > "$T/mem-recover.sh"
chmod +x "$T/mem-recover.sh"; rm -f "${TMPDIR:-/tmp}/memcount"
export AUTOPILOT_FREE_MB_CMD="$T/mem-recover.sh"
OUT="$("$R" 301 deliver 2>/dev/null)"; RC=$?
assert_rc "memória: recuperou na 2a tentativa, despacha" "$RC" 0
assert_eq "memória: e o despacho aconteceu de verdade"   "$(printf '%s' "$OUT" | jq -r .status)" "ok"

# acima do limite -> nem espera
printf '#!/bin/sh\necho 9000\n' > "$T/mem-ok.sh"; chmod +x "$T/mem-ok.sh"
export AUTOPILOT_FREE_MB_CMD="$T/mem-ok.sh"
OUT="$("$R" 302 deliver 2>&1)"; RC=$?
assert_rc "memória: acima do limite despacha direto" "$RC" 0
case "$OUT" in *"1/3"*) printf 'FALHA memória: esperou mesmo com memória sobrando\n' >&2; FAILED=1 ;;
               *) printf 'ok   memória: não espera quando há folga\n' ;; esac
unset AUTOPILOT_FREE_MB_CMD AUTOPILOT_MEM_WAIT_S AUTOPILOT_MEM_RETRIES
export AUTOPILOT_MIN_FREE_MB=0


# --- Timeout mostra quanto andou, não só que morreu (caso H/caso F) --
# O alarm mata o processo aos 10800s antes do evento "result" existir, então
# custo em dólar nunca é recuperável — limitação real do CLI, sem incremental
# por evento. Mas o número de eventos e a última ferramenta JÁ estavam no log,
# e o script já sabia extrair isso para a "morte no meio" (RC=0, sem result) —
# só não fazia isso para o timeout (RC=142/14), que saía com uma frase vazia
# antes mesmo de olhar o log. Duas issues caras (caso H, caso F) morreram e o
# humano só soube "3h se foram", sem saber se travou no passo 1 ou no 90.
export STUB_STDERR="" STUB_RC=142
STUB_RESULT='' # nunca chega a emitir o evento final
OUT="$("$R" 250 deliver 2>&1)"; RC=$?
assert_rc       "timeout: ainda bloqueia (rc=2)"        "$RC" 2
assert_contains "timeout: cita o teto"                  "$OUT" "10800"
assert_contains "timeout: diz quantos eventos houve"    "$OUT" "evento(s)"
assert_contains "timeout: nomeia a última ferramenta"   "$OUT" "última ferramenta"
unset STUB_RC

# --- Fórmula de memória disponível (incidente caso A, 2a morte) -------------
# A métrica original somava `inactive` como reclamável. Mas liberar uma página
# inativa suja exige escrevê-la no swap — e se o swap está cheio, ela NÃO é
# reclamável. Na máquina do incidente a soma ingênua dizia 3389 MB enquanto o
# real era ~808 MB, então o pré-voo passava e o processo morria em seguida.
# Correção: available = free + speculative + purgeable + min(inactive, swap livre)
cat > "$T/vmstat-incidente.sh" <<'VM'
#!/bin/sh
echo "Mach Virtual Memory Statistics: (page size of 4096 bytes)"
echo "Pages free:                                  35072."
echo "Pages inactive:                             819456."
echo "Pages speculative:                           11776."
echo "Pages purgeable:                              1024."
VM
chmod +x "$T/vmstat-incidente.sh"
printf '#!/bin/sh\necho "vm.swapusage: total = 3072,00M  used = 2451,88M  free = 620,12M  (encrypted)"\n' > "$T/swap-cheio.sh"
printf '#!/bin/sh\necho "vm.swapusage: total = 8192,00M  used = 100,00M  free = 8092,00M  (encrypted)"\n' > "$T/swap-livre.sh"
chmod +x "$T/swap-cheio.sh" "$T/swap-livre.sh"

export AUTOPILOT_VMSTAT_CMD="$T/vmstat-incidente.sh"
export AUTOPILOT_SWAP_CMD="$T/swap-cheio.sh"
GOT="$("$R" --free-mb)"
assert_eq "swap cheio: inactive limitada pelo swap livre" "$GOT" "807"

export AUTOPILOT_SWAP_CMD="$T/swap-livre.sh"
GOT="$("$R" --free-mb)"
assert_eq "swap livre: inactive conta inteira"            "$GOT" "3388"

# --- Swap inexistente ≠ swap cheio (máquina recém-reiniciada) ---
# O reboot recomendado para destravar o caso A PIOROU a métrica: de 1137 MB para
# 489 MB. Causa: num boot limpo o macOS ainda não criou arquivo de swap, então
# `vm.swapusage` diz total=0 free=0, e `min(inactive, swap livre)` descartava
# 5,5 GB de RAM inativa real. O estado mais saudável possível era lido como o
# mais pessimista, e nenhuma quantidade de memória liberada consertava.
#
# total=0 significa "nenhum swap ainda", não "não posso paginar": o macOS cria
# swap sob demanda, limitado pelo disco livre. Nesse caso o teto de `inactive`
# passa a ser o disco. Com total>0 nada muda — o swap existente continua
# mandando, que é o que a morte do caso A provou.
cat > "$T/vmstat-boot-limpo.sh" <<'VM'
#!/bin/sh
echo "Mach Virtual Memory Statistics: (page size of 16384 bytes)"
echo "Pages free:                                    52834."
echo "Pages inactive:                               352749."
echo "Pages speculative:                              6374."
echo "Pages purgeable:                               15007."
VM
chmod +x "$T/vmstat-boot-limpo.sh"
printf '#!/bin/sh\necho "vm.swapusage: total = 0,00M  used = 0,00M  free = 0,00M  (encrypted)"\n' > "$T/swap-inexistente.sh"
printf '#!/bin/sh\necho "Filesystem 1M-blocks Used Avail Capacity Mounted"\necho "/dev/disk3s5 233752 164916 43718 80%% /"\n' > "$T/disco-folgado.sh"
printf '#!/bin/sh\necho "Filesystem 1M-blocks Used Avail Capacity Mounted"\necho "/dev/disk3s5 233752 233252 500 99%% /"\n' > "$T/disco-cheio.sh"
chmod +x "$T/swap-inexistente.sh" "$T/disco-folgado.sh" "$T/disco-cheio.sh"

export AUTOPILOT_VMSTAT_CMD="$T/vmstat-boot-limpo.sh"
export AUTOPILOT_SWAP_CMD="$T/swap-inexistente.sh"
export AUTOPILOT_DISK_CMD="$T/disco-folgado.sh"
GOT="$("$R" --free-mb)"
assert_eq "sem swap: inactive conta, limitada pelo disco" "$GOT" "6671"

# Disco quase cheio: aí o macOS realmente não tem onde crescer o swap, e o teto
# volta a morder. Sem isso a correção viraria "sem swap = confie em tudo".
export AUTOPILOT_DISK_CMD="$T/disco-cheio.sh"
GOT="$("$R" --free-mb)"
assert_eq "sem swap e disco cheio: inactive limitada pelo disco" "$GOT" "1659"

# Regressão do incidente original: com swap EXISTENTE o disco não entra na
# conta. Se entrasse, o caso A voltaria a passar no pré-voo e a morrer depois.
export AUTOPILOT_VMSTAT_CMD="$T/vmstat-incidente.sh"
export AUTOPILOT_SWAP_CMD="$T/swap-cheio.sh"
export AUTOPILOT_DISK_CMD="$T/disco-folgado.sh"
GOT="$("$R" --free-mb)"
assert_eq "swap existente: disco não afrouxa o teto" "$GOT" "807"
unset AUTOPILOT_DISK_CMD
unset AUTOPILOT_VMSTAT_CMD AUTOPILOT_SWAP_CMD

# --- stream-json preserva evidência de execuções mortas (caso A) -------------
# Com `--output-format json` o CLI só escreve o arquivo AO TERMINAR. O caso A foi
# morta por OOM depois de 8 commits — spec, 3 revisões do crítico, plano e
# implementação — e deixou um log de 0 bytes. A evidência sumiu inteira, e o
# diagnóstico apontou "morreu antes de começar", que era falso.
# Com stream-json o log cresce evento a evento e sobrevive à morte.
unset STUB_STDERR STUB_COST STUB_RC STUB_SLEEP STUB_NO_RESULT
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/1","reason":null}'
"$R" 400 deliver >/dev/null 2>&1
assert_contains "stream-json: o despacho pede stream-json"  "$(cat "$T/argv")" "stream-json"
assert_contains "stream-json: com --verbose, que ele exige" "$(cat "$T/argv")" "--verbose"

# morte no meio: sem evento final, mas COM transcrição parcial em disco
export STUB_NO_RESULT=1
OUT="$("$R" 401 deliver)"; RC=$?
LOG401="$(printf '%s' "$OUT" | jq -r .log)"
assert_rc       "morte no meio: bloqueia"                    "$RC" 2
assert_eq       "morte no meio: a transcrição SOBREVIVEU"    "$([ -s "$LOG401" ] && echo sim || echo nao)" "sim"
assert_contains "morte no meio: o motivo diz que é parcial"  "$(printf '%s' "$OUT" | jq -r .reason)" "parcial"
assert_contains "morte no meio: e conta quanto andou"        "$(printf '%s' "$OUT" | jq -r .reason)" "evento"

# --- Sucesso sem marcador ≠ morte (caso I) -----------------------
# A fase fix do caso I rodou 95 turnos em 20 min, validou o PR com
# Chrome de verdade, escreveu "safe to merge" — e não emitiu AUTOPILOT_RESULT.
# A mensagem dizia só "não emitiu AUTOPILOT_RESULT", sem distinguir isso de uma
# morte, e o diagnóstico virou "a fase morreu": o humano foi procurar um crash
# que não existia, num log de 660 KB. O veredito estava pronto no fim dele.
unset STUB_NO_RESULT STUB_STDERR STUB_RC STUB_SLEEP
STUB_RESULT='## Relatorio de validacao
Rodei os specs, o frontend e um Chrome de verdade. Nenhuma regressao.
Safe to merge'
export STUB_RESULT STUB_COST=6.2932 STUB_TURNS=95
OUT="$("$R" 218 fix)"; RC=$?
REASON="$(printf '%s' "$OUT" | jq -r .reason)"
assert_rc       "sem marcador: bloqueia (rc=2)"            "$RC" 2
assert_contains "sem marcador: diz que TERMINOU, não morreu" "$REASON" "terminou com sucesso"
assert_contains "sem marcador: nomeia o contrato violado"   "$REASON" "AUTOPILOT_RESULT"
assert_contains "sem marcador: aponta onde está o veredito" "$REASON" "fim do log"
assert_eq       "sem marcador: preserva o custo real"       "$(printf '%s' "$OUT" | jq -r .cost_usd)" "6.2932"
assert_contains "sem marcador: diz quantos turnos rodou"      "$REASON" "95 turno(s)"
case "$REASON" in
  *morreu*) printf 'FALHA sem marcador: chamou de morte uma execução bem-sucedida\n' >&2; FAILED=1 ;;
  *) printf 'ok   sem marcador: não chama de morte\n' ;;
esac
unset STUB_COST STUB_TURNS

# --- Filho que termina o turno esperando segundo plano (caso J e caso K)
# Em `claude -p` encerrar o turno é encerrar o processo. Duas fases deliver
# terminaram com "Aguardando a conclusão da suíte em segundo plano", sem
# marcador, e deixaram trabalho commitado num worktree que o registro dava como
# `null`: o humano refez o deliver três vezes (US$ 0,18 cada) contra a stop
# condition de worktree com commits, sem saber que o trabalho estava intacto.
STUB_RESULT='Aguardando a conclusão da suíte em segundo plano (notificação automática).'
export STUB_RESULT STUB_COST=2.6325 STUB_TURNS=40
OUT="$("$R" 412 deliver)"; RC=$?
REASON="$(printf '%s' "$OUT" | jq -r .reason)"
assert_rc       "esperando bg: bloqueia (rc=2)"               "$RC" 2
assert_contains "esperando bg: diz que esperava segundo plano" "$REASON" "esperando tarefa em segundo plano"
assert_contains "esperando bg: explica que -p termina o processo" "$REASON" "modo -p"
assert_eq       "esperando bg: preserva o custo real"          "$(printf '%s' "$OUT" | jq -r .cost_usd)" "2.6325"
assert_eq       "esperando bg: sem worktree, continua null"     "$(printf '%s' "$OUT" | jq -r .worktree)" "null"
case "$REASON" in
  *"violação de contrato"*) printf 'FALHA esperando bg: caiu no texto genérico de violação\n' >&2; FAILED=1 ;;
  *) printf 'ok   esperando bg: não usa o texto genérico\n' ;;
esac

# Com um worktree da issue de pé, o registro passa a dizer onde ele está.
REPO="$T/repo612"; mkdir -p "$REPO"
git -C "$REPO" init -q
git -C "$REPO" -c user.email=t@t -c user.name=t commit --allow-empty -q -m base
git -C "$REPO" worktree add -q "$REPO/.claude/worktrees/issue-612-subscricao" -b issue-612-subscricao
OUT="$(cd "$REPO" && "$R" 612 deliver)"; RC=$?
REASON="$(printf '%s' "$OUT" | jq -r .reason)"
assert_rc       "esperando bg + worktree: bloqueia"            "$RC" 2
assert_contains "esperando bg + worktree: informa o caminho"   "$(printf '%s' "$OUT" | jq -r .worktree)" "issue-612-subscricao"
assert_contains "esperando bg + worktree: manda conferir os commits" "$REASON" "conferir os commits"

# O texto genérico (caso I) continua igual, mas também passa a informar o worktree.
STUB_RESULT='## Relatorio de validacao
Nenhuma regressao.
Safe to merge'
export STUB_RESULT STUB_TURNS=95
OUT="$(cd "$REPO" && "$R" 612 fix)"; RC=$?
assert_contains "sem marcador genérico + worktree: texto do caso I intacto" "$(printf '%s' "$OUT" | jq -r .reason)" "terminou com sucesso"
assert_contains "sem marcador genérico + worktree: informa o caminho"     "$(printf '%s' "$OUT" | jq -r .worktree)" "issue-612-subscricao"
# Worktree de OUTRA issue não é atribuído a esta.
OUT="$(cd "$REPO" && "$R" 61 fix)"
assert_eq       "worktree de outra issue não é atribuído"      "$(printf '%s' "$OUT" | jq -r .worktree)" "null"
unset STUB_COST STUB_TURNS

# --- O pré-voo nomeia quem come a memória) ---------------------
# A recusa dizia "755 MB disponíveis, mínimo 3000" e calava sobre a causa. O
# humano foi caçar e apostou no Chrome do /regression-validation — errado: era
# o navegador dele, de 27 horas de idade, e não havia órfão nenhum. Três linhas
# com os maiores consumidores teriam respondido na hora. O modo de falha real
# não foi a memória, foi o diagnóstico humano sem dado.
cat > "$T/ps-carregado.sh" <<'PSS'
#!/bin/sh
echo " 372896 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
echo " 303328 /Applications/Google Chrome.app/Contents/Frameworks/Chrome Framework.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"
echo " 492544 /Applications/Spotify.app/Contents/MacOS/Spotify"
echo " 409600 claude"
echo "  10240 /usr/sbin/notifyd"
PSS
chmod +x "$T/ps-carregado.sh"
export AUTOPILOT_PS_CMD="$T/ps-carregado.sh"
export AUTOPILOT_MIN_FREE_MB=3000 AUTOPILOT_MEM_RETRIES=2 AUTOPILOT_MEM_WAIT_S=0
export AUTOPILOT_FREE_MB_CMD="$T/mem-low.sh"
OUT="$("$R" 239 deliver 2>&1)"; RC=$?
assert_rc       "consumidores: ainda sai 3"                  "$RC" 3
assert_contains "consumidores: nomeia o maior app"           "$OUT" "Google Chrome"
assert_contains "consumidores: soma os processos do app"     "$OUT" "660 MB"
assert_contains "consumidores: nomeia o segundo"             "$OUT" "Spotify"
assert_contains "consumidores: nomeia o terceiro"            "$OUT" "claude"
case "$OUT" in
  *notifyd*) printf 'FALHA consumidores: listou processo irrelevante\n' >&2; FAILED=1 ;;
  *) printf 'ok   consumidores: corta na cauda\n' ;;
esac
# Nome longo não pode arrebentar o alinhamento da coluna.
cat > "$T/ps-vm.sh" <<'PSS'
#!/bin/sh
echo " 833536 /System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine"
PSS
chmod +x "$T/ps-vm.sh"
LONGEST="$(AUTOPILOT_PS_CMD="$T/ps-vm.sh" "$R" --top-mem | awk '{print length($0)}' | sort -rn | head -1)"
assert_eq "consumidores: linha não passa de 48 colunas" "$([ "$LONGEST" -le 48 ] && echo sim || echo "nao ($LONGEST)")" "sim"
unset AUTOPILOT_PS_CMD AUTOPILOT_FREE_MB_CMD
export AUTOPILOT_MIN_FREE_MB=0

# --- Amostragem de memória durante a fase (calibração do piso) --------------
# O piso de 3000 nunca foi validado em nenhuma direção — é um chute. Para virar
# número, precisa do pico real de uma fase de validação. A amostragem é opt-in
# e escreve um arquivo ao lado do log; `--mem-peak` o resume.
printf '#!/bin/sh\necho 4200\n' > "$T/mem-var.sh"; chmod +x "$T/mem-var.sh"
export AUTOPILOT_FREE_MB_CMD="$T/mem-var.sh"
export AUTOPILOT_MEM_SAMPLE_S=1
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/7","reason":null}'
export STUB_RESULT STUB_SLEEP=2
OUT="$("$R" 240 deliver 2>/dev/null)"; RC=$?
MEMF="$(printf '%s' "$OUT" | jq -r .log).mem"
assert_rc "amostragem: não atrapalha o despacho" "$RC" 0
assert_eq "amostragem: gravou o arquivo"         "$([ -f "$MEMF" ] && echo sim || echo nao)" "sim"
assert_eq "amostragem: com pelo menos 1 amostra" "$([ "$(wc -l < "$MEMF")" -ge 1 ] && echo sim || echo nao)" "sim"

# Regressão do travamento: com intervalo longo, o despacho tem de RETORNAR
# rápido. O amostrador herdava o stdout do script e seu `sleep` sobrevivia ao
# kill, segurando o pipe que o pai lê por substituição de comando — cada fase
# ficava pendurada o intervalo inteiro depois de já ter terminado. Margem larga
# de propósito: o defeito custava 30s, o limite aqui é 10.
export AUTOPILOT_MEM_SAMPLE_S=30
T0="$(date +%s)"
OUT="$("$R" 243 deliver 2>/dev/null)"; RC=$?
ELAPSED=$(( $(date +%s) - T0 ))
assert_rc "amostrador não segura o stdout: despacho retorna" "$RC" 0
assert_eq "amostrador não segura o stdout: sem espera morta" \
  "$([ "$ELAPSED" -lt 10 ] && echo sim || echo "nao (${ELAPSED}s)")" "sim"
unset STUB_SLEEP AUTOPILOT_FREE_MB_CMD
export AUTOPILOT_MEM_SAMPLE_S=0

# --mem-peak resume um arquivo de amostras sem despachar nada
printf '1790000000\t4200\n1790000030\t1850\n1790000060\t3100\n' > "$T/amostras.mem"
PK="$("$R" --mem-peak "$T/amostras.mem")"
assert_contains "mem-peak: mostra o mínimo (o pico de uso)" "$PK" "1850"
assert_contains "mem-peak: mostra o início"                 "$PK" "4200"
assert_contains "mem-peak: conta as amostras"               "$PK" "3"
unset STUB_NO_RESULT

# --- Vereditos do crítico saem do log, não do autorrelato do filho (#1) -------
# O crítico roda DENTRO do filho; o laço pai nunca o vê. O run.sh extrai do
# stream-json cada despacho do autopilot-critic (MODE/ROUND do prompt) e o
# resultado correspondente (task_notification ou tool_result), para o ledger
# poder guardar o histórico — insumo do conjunto de ouro e da taxa por rodada.
EV="$T/critic-events.jsonl"
{
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_c1", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: spec\nROUND: 1/3\n\n## Issue\nx"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_c1", status:"completed", summary:"VERDICT: REVISE\n- Seção 2: ambíguo\n- (nota) Seção 3: redação\n- (nota) Seção 4: prosa"}'
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_c2", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: spec\nROUND: 2/3\n\n## Issue\nx"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_c2", status:"completed", summary:"VERDICT: APPROVED\n- (nota) Seção 3: redação"}'
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_c3", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: plan\nROUND: 1/3\n\n## Issue\nx"}}]}}'
  jq -cn '{type:"user", message:{content:[{type:"tool_result", tool_use_id:"toolu_c3", content:[{type:"text", text:"VERDICT: REJECT\n- Tarefa 1: placeholder"}]}]}}'
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_o1", name:"Agent", input:{subagent_type:"general-purpose", prompt:"MODE: spec\nROUND: 1/3"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_o1", status:"completed", summary:"VERDICT: APPROVED"}'
} > "$EV"
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/60","reason":null}'
OUT="$(STUB_EXTRA_EVENTS="$EV" "$R" 600 deliver)"; RC=$?
assert_rc "crítico: ok continua saindo 0"                 "$RC" 0
assert_eq "crítico: só despachos do autopilot-critic"     "$(printf '%s' "$OUT" | jq '.critic | length')" "3"
assert_eq "crítico: mode da rodada 1"                     "$(printf '%s' "$OUT" | jq -r '.critic[0].mode')" "spec"
assert_eq "crítico: round da rodada 1"                    "$(printf '%s' "$OUT" | jq -r '.critic[0].round')" "1"
assert_eq "crítico: veredito via task_notification"       "$(printf '%s' "$OUT" | jq -r '.critic[0].verdict')" "REVISE"
assert_eq "crítico: bloqueantes contados"                 "$(printf '%s' "$OUT" | jq -r '.critic[0].blocking')" "1"
assert_eq "crítico: notas contadas"                       "$(printf '%s' "$OUT" | jq -r '.critic[0].notes')" "2"
assert_eq "crítico: achados guardados"                    "$(printf '%s' "$OUT" | jq -r '.critic[0].findings | length')" "3"
assert_eq "crítico: APPROVED com nota"                    "$(printf '%s' "$OUT" | jq -r '.critic[1].verdict + "/" + (.critic[1].blocking|tostring)')" "APPROVED/0"
assert_eq "crítico: veredito via tool_result síncrono"    "$(printf '%s' "$OUT" | jq -r '.critic[2].verdict')" "REJECT"
assert_eq "crítico: mode plan"                            "$(printf '%s' "$OUT" | jq -r '.critic[2].mode')" "plan"

# Bullet em negrito na prosa não é achado (caso L: APPROVED com "2 bloqueantes").
{
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_d1", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: spec\nROUND: 1/3\n\nx"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_d1", status:"completed", summary:"VERDICT: APPROVED\n- (nota) Regra 2: limitação\n- **Abril:** exemplo numérico\n- **Junho:** outro"}'
} > "$EV"
OUT="$(STUB_EXTRA_EVENTS="$EV" "$R" 605 deliver)"
assert_eq "crítico: bullet em negrito não vira bloqueante" "$(printf '%s' "$OUT" | jq -r '.critic[0].blocking')" "0"
assert_eq "crítico: bullet em negrito não vira achado"     "$(printf '%s' "$OUT" | jq -r '.critic[0].findings | length')" "1"

# Sem despacho de crítico: array vazio, nunca ausente (forma estável da linha).
OUT="$("$R" 601 deliver)"
assert_eq "crítico: sem despachos vira array vazio"       "$(printf '%s' "$OUT" | jq -c '.critic')" "[]"

# Despacho sem resultado (filho morto antes de o crítico responder): verdict
# null, para a ausência ficar visível em vez de sumir.
{
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_c9", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: plan\nROUND: 3/3\n\nx"}}]}}'
} > "$EV"
OUT="$(STUB_EXTRA_EVENTS="$EV" "$R" 602 deliver)"
assert_eq "crítico: sem resultado vira verdict null"      "$(printf '%s' "$OUT" | jq -c '.critic[0].verdict')" "null"
assert_eq "crítico: a rodada sem resultado continua listada" "$(printf '%s' "$OUT" | jq '.critic | length')" "1"

# Resposta fora do contrato (primeira linha não é VERDICT): null, não adivinha.
{
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_c8", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: spec\nROUND: 1/3\n\nx"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_c8", status:"completed", summary:"Claro! VERDICT: APPROVED"}'
} > "$EV"
OUT="$(STUB_EXTRA_EVENTS="$EV" "$R" 603 deliver)"
assert_eq "crítico: primeira linha fora do contrato é null" "$(printf '%s' "$OUT" | jq -c '.critic[0].verdict')" "null"
assert_eq "crítico: a rodada fora do contrato continua listada" "$(printf '%s' "$OUT" | jq '.critic | length')" "1"

# O bloqueio também carrega o histórico: é onde o REJECT mora.
STUB_RESULT='AUTOPILOT_RESULT: {"status":"blocked","pr":null,"reason":"critic REJECT"}'
{
  jq -cn '{type:"assistant", message:{content:[{type:"tool_use", id:"toolu_b1", name:"Agent", input:{subagent_type:"autopilot-critic", prompt:"MODE: plan\nROUND: 1/3\n\nx"}}]}}'
  jq -cn '{type:"system", subtype:"task_notification", tool_use_id:"toolu_b1", status:"completed", summary:"VERDICT: REJECT\n- Tarefa 1: placeholder"}'
} > "$EV"
OUT="$(STUB_EXTRA_EVENTS="$EV" "$R" 604 deliver)"; RC=$?
assert_rc "crítico: blocked continua saindo 2"            "$RC" 2
assert_eq "crítico: blocked carrega o REJECT"             "$(printf '%s' "$OUT" | jq -r '.critic[0].verdict')" "REJECT"
unset STUB_RESULT

# Limite de uso (429) não é falha da issue: o laço para (3), nada é
# registrado e o breaker não conta. O caso M morreu assim no
# meio do deliver e foi registrada como bloqueada, com worktree preservado.
EV429="$T/ev429.jsonl"
jq -cn '{type:"result", subtype:"success", is_error:true, api_error_status:429, api_error:"usage_limit_reached", result:"You have hit your session limit", total_cost_usd:4.96, session_id:"stub"}' > "$EV429"
OUT="$(STUB_EXTRA_EVENTS="$EV429" STUB_RC=1 "$R" 516 deliver 2>"$T/err429")"; RC=$?
assert_rc       "limite de uso sai com 3, não 2"       "$RC" 3
assert_eq       "limite de uso não emite linha"        "$OUT" ""
assert_contains "limite de uso explica no stderr"      "$(cat "$T/err429")" "limite de uso"
assert_contains "limite de uso diz que nada foi registrado" "$(cat "$T/err429")" "nada foi registrado"
assert_contains "limite de uso informa o custo gasto"  "$(cat "$T/err429")" "4.96"

# Mesmo com código 0 (o CLI devolveu o 429 como resultado), é limite, não marcador ausente.
OUT="$(STUB_EXTRA_EVENTS="$EV429" STUB_NO_RESULT=1 "$R" 516 deliver 2>/dev/null)"; RC=$?
assert_rc       "limite de uso com rc 0 também sai 3"  "$RC" 3

# Um 429 de API sem ser o limite da conta também é transitório.
jq -cn '{type:"assistant", error:"rate_limit", api_error_status:429, message:{content:[]}}' > "$EV429"
OUT="$(STUB_EXTRA_EVENTS="$EV429" STUB_RC=1 "$R" 517 deliver 2>/dev/null)"; RC=$?
assert_rc       "rate limit 429 sai com 3"             "$RC" 3

# Um 429 no meio, repetido pelo CLI, seguido de sucesso: a fase vale normalmente.
OUT="$(STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/518","reason":null}' \
  STUB_EXTRA_EVENTS="$EV429" "$R" 518 deliver 2>/dev/null)"; RC=$?
assert_rc       "429 transitório no meio não derruba um ok" "$RC" 0
assert_eq       "429 transitório: o PR passa"          "$(printf '%s' "$OUT" | jq -r .pr)" "http://x/518"

# --- Sem Docker: a nenhuma fase toca o daemon) ---------------
# AUTOPILOT_DOCKER_CMD e um `docker` na frente do PATH gravam um marcador se
# alguém os chamar. Nenhuma das três fases pode chamá-los.
mkdir -p "$T/shim" "$T/gh"
printf '#!/bin/sh\necho chamado >> "%s/docker-marca"\nexit 0\n' "$T" > "$T/shim/docker"
chmod +x "$T/shim/docker"
cp "$T/shim/docker" "$T/docker-cmd.sh"
printf 'RUBRICA-REVISOR\n' > "$T/refs/autopilot-reviewer.md"
export AUTOPILOT_GH="$D/stub-gh.sh" STUB_GH_DIR="$T/gh"
gh_fixture() { # pr url, sha, issue, titulo, corpo
  rm -rf "$T/gh"; gh_defaults
  printf '{"headRefOid":"%s","url":"%s"}\n' "$2" "$1" > "$T/gh/pr_view_9_--json_headRefOid,url"
  jq -cn --arg t "$4" --arg b "$5" '{number:7, title:$t, body:$b, comments:[], author:{login:"maintainer"}, labels:[]}' > "$T/gh/issue_view_$3"
}
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "Titulo da issue" "Corpo da issue"
REV_OK='AUTOPILOT_RESULT: {"status":"ok","verdict":"APPROVED","sha":"abc123","blocking":0}'
DEV_OK='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/9","reason":null}'
export AUTOPILOT_DOCKER_CMD="$T/docker-cmd.sh"
(
  PATH="$T/shim:$PATH"
  STUB_RESULT="$DEV_OK" "$R" 7 deliver >/dev/null 2>&1
  STUB_RESULT="$DEV_OK" "$R" 7 fix >/dev/null 2>&1
  STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
)
assert_eq "nenhuma chamada a docker (deliver, fix, review)" "$([ -e "$T/docker-marca" ] && echo sim || echo nao)" "nao"
unset AUTOPILOT_DOCKER_CMD

# --- fix: prompt e saída iguais às do deliver --------------------------------
STUB_RESULT="$DEV_OK"; export STUB_RESULT
OUT="$("$R" 7 fix)"; RC=$?
assert_rc       "fix: ok sai 0"                         "$RC" 0
assert_contains "fix: STUB_ARGV tem o prompt"           "$(cat "$T/argv")" "/orchestrator 7 --address-review"
assert_eq       "fix: fase na saída"                    "$(printf '%s' "$OUT" | jq -r .phase)" "fix"
assert_eq       "fix: tem critic (como o deliver)"      "$(printf '%s' "$OUT" | jq -c '.critic')" "[]"
assert_contains "fix: passa a política"                 "$(cat "$T/argv")" "$T/refs/autopilot-policy.md"
assert_contains "fix: passa o agente crítico"           "$(cat "$T/argv")" "autopilot-critic"

# --- modelos por papel ---------------------------------------------------------
"$R" 7 deliver >/dev/null 2>&1
assert_contains "deliver sem env: --model sonnet"       "$(cat "$T/argv")" "--model sonnet"
"$R" 7 fix >/dev/null 2>&1
assert_contains "fix sem env: --model sonnet"           "$(cat "$T/argv")" "--model sonnet"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_contains "review sem env: --model opus"          "$(cat "$T/argv")" "--model opus"
AUTOPILOT_DEV_MODEL=haiku "$R" 7 fix >/dev/null 2>&1
assert_contains "AUTOPILOT_DEV_MODEL=haiku: fix usa haiku" "$(cat "$T/argv")" "--model haiku"
AUTOPILOT_REVIEW_MODEL=sonnet STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_contains "AUTOPILOT_REVIEW_MODEL=sonnet: review usa sonnet" "$(cat "$T/argv")" "--model sonnet"
agents_model() { sed -n 's/.*--agents //p' "$T/argv" | jq -r '.["autopilot-critic"].model'; }
"$R" 7 deliver >/dev/null 2>&1
assert_eq "critic: padrão é o modelo do revisor (opus)" "$(agents_model)" "opus"
AUTOPILOT_CRITIC_MODEL=sonnet "$R" 7 deliver >/dev/null 2>&1
assert_eq "critic: AUTOPILOT_CRITIC_MODEL manda"        "$(agents_model)" "sonnet"
AUTOPILOT_REVIEW_MODEL=haiku "$R" 7 deliver >/dev/null 2>&1
assert_eq "critic: sem CRITIC_MODEL segue REVIEW_MODEL" "$(agents_model)" "haiku"
# toda linha de saída tem .model, inclusive as de bloqueio
assert_eq "deliver: linha tem model"        "$("$R" 7 deliver | jq -r .model)" "sonnet"
assert_eq "fix: linha tem model"            "$("$R" 7 fix | jq -r .model)" "sonnet"
assert_eq "review: linha tem model"         "$(STUB_RESULT="$REV_OK" "$R" 7 review 9 1 | jq -r .model)" "opus"
assert_eq "bloqueio: linha tem model"       "$(STUB_RESULT=nada "$R" 7 deliver | jq -r .model)" "sonnet"
assert_eq "bloqueio de review: linha tem model" "$(STUB_RESULT=nada "$R" 7 review 9 1 | jq -r .model)" "opus"

# --- review ---------------------------------------------------------------------
OUT="$(STUB_RESULT="$REV_OK" "$R" 7 review 9 2)"; RC=$?
ARGV="$(cat "$T/argv")"
assert_rc       "review: APPROVED sai 0"                "$RC" 0
assert_contains "review: ROUND no prompt"               "$ARGV" "ROUND: 2/3"
assert_contains "review: SHA no prompt"                 "$ARGV" "SHA: abc123"
assert_contains "review: REPO e PR no prompt"           "$ARGV" "REPO: acme/widgets  PR: https://github.com/acme/widgets/pull/9  SHA: abc123"
assert_contains "review: issue no prompt"               "$ARGV" "ISSUE #7: Titulo da issue"
assert_contains "review: corpo no prompt"               "$ARGV" "Corpo da issue"
assert_contains "review: proíbe escrever e mexer no git/merge" "$ARGV" "--disallowedTools Edit,Write,NotebookEdit,Agent,Bash(git push:*),Bash(git commit:*),Bash(git checkout:*),Bash(git switch:*),Bash(git reset:*),Bash(gh pr merge:*),Bash(gh issue view:*)"
assert_contains "review: system prompt é o revisor"     "$ARGV" "$T/refs/autopilot-reviewer.md"
case "$ARGV" in
  *--agents*) printf 'FALHA review: passou --agents\n' >&2; FAILED=1 ;;
  *) printf 'ok   review: sem --agents\n' ;;
esac
assert_eq "review: campos da saída" "$(printf '%s' "$OUT" | jq -cS 'del(.log)')" \
  '{"blocking":0,"cost_usd":1.5,"issue":7,"model":"opus","phase":"review","sha":"abc123","status":"ok","verdict":"APPROVED"}'
assert_contains "review: log próprio, por rodada" "$(printf '%s' "$OUT" | jq -r .log)" "issue-7-review-r2.log"
assert_eq "review: não carrega critic" "$(printf '%s' "$OUT" | jq 'has("critic")')" "false"
# o prompt é exatamente o contrato (prefixo até o corpo)
EXPECT="$(printf 'ROUND: 2/3\nREPO: acme/widgets  PR: https://github.com/acme/widgets/pull/9  SHA: abc123\nISSUE #7: Titulo da issue\n\nCorpo da issue\n\nContexto filtrado (issue e threads do PR): %s.context.json. Leia comentários só desse arquivo.' "$(printf '%s' "$OUT" | jq -r .log)")"
case "$ARGV" in *"-p $EXPECT --output-format"*) printf 'ok   review: prompt exato\n' ;;
  *) printf 'FALHA review: prompt difere do contrato\n' >&2; FAILED=1 ;; esac

OUT="$(STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","verdict":"REVISE","sha":"abc123","blocking":2}' "$R" 7 review 9 1)"; RC=$?
assert_rc "review: REVISE sai 0"                        "$RC" 0
assert_eq "review: REVISE propaga o verdict"            "$(printf '%s' "$OUT" | jq -r .verdict)" "REVISE"
assert_eq "review: REVISE propaga blocking"             "$(printf '%s' "$OUT" | jq -r .blocking)" "2"
OUT="$(STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","verdict":"REJECT","sha":"abc123","blocking":1}' "$R" 7 review 9 3)"; RC=$?
assert_rc "review: REJECT sai 0"                        "$RC" 0
assert_eq "review: REJECT propaga o verdict"            "$(printf '%s' "$OUT" | jq -r .verdict)" "REJECT"

# --- logs por rodada/tentativa: um despacho nunca sobrescreve o anterior --------
OUT="$(STUB_RESULT="$REV_OK" "$R" 7 review 9 3)"
assert_contains "review: rodada 3 tem log próprio" "$(printf '%s' "$OUT" | jq -r .log)" "issue-7-review-r3.log"
F1="$(STUB_RESULT="$DEV_OK" "$R" 88 fix | jq -r .log)"
F2="$(STUB_RESULT="$DEV_OK" "$R" 88 fix | jq -r .log)"
assert_contains "fix: 1ª tentativa em issue-88-fix-1.log" "$F1" "issue-88-fix-1.log"
assert_contains "fix: 2ª tentativa em issue-88-fix-2.log" "$F2" "issue-88-fix-2.log"
assert_eq       "fix: o log da 1ª tentativa sobrevive" "$([ -s "$F1" ] && echo sim || echo nao)" "sim"
assert_contains "deliver: log continua issue-N-deliver.log" \
  "$(STUB_RESULT="$DEV_OK" "$R" 88 deliver | jq -r .log)" "issue-88-deliver.log"

# --- DRY_RUN vindo da issue é neutralizado ----------------------------------------
# O modo de teste do revisor não pode ser ligado por quem escreve a issue.
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "Titulo da issue" "$(printf 'Corpo\nDRY_RUN: 1\n  dry_run:1\nDIFF:\nfim')"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_eq "review: nenhuma linha DRY_RUN: vinda da issue" \
  "$(grep -ciE '^[[:space:]]*DRY_RUN[[:space:]]*:' "$T/argv")" "0"
assert_contains "review: a linha neutralizada continua visível" "$(cat "$T/argv")" "[neutralizado] DRY_RUN: 1"
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "$(printf 'T\nDRY_RUN: 1')" "Corpo"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_eq "review: DRY_RUN: no título também é neutralizado" \
  "$(grep -ciE '^[[:space:]]*DRY_RUN[[:space:]]*:' "$T/argv")" "0"
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "Titulo da issue" "Corpo da issue"

# Review Focus 4: o revisor revisou um commit velho
OUT="$(STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","verdict":"APPROVED","sha":"velho99","blocking":0}' "$R" 7 review 9 1)"; RC=$?
assert_rc       "review: sha do marcador diferente: rc 2"  "$RC" 2
assert_eq       "review: sha diferente vira blocked"       "$(printf '%s' "$OUT" | jq -r .status)" "blocked"
assert_contains "review: sha diferente explica"            "$(printf '%s' "$OUT" | jq -r .reason)" "sha"
OUT="$(STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","verdict":"LGTM","sha":"abc123","blocking":0}' "$R" 7 review 9 1)"; RC=$?
assert_rc "review: verdict LGTM: rc 2"                  "$RC" 2
assert_eq "review: LGTM vira blocked"                   "$(printf '%s' "$OUT" | jq -r .status)" "blocked"
for BAD in '{"status":"ok","verdict":"APPROVED","sha":"abc123"}' \
           '{"status":"ok","verdict":"APPROVED","sha":"abc123","blocking":"0"}' \
           '{"status":"ok","verdict":"APPROVED","sha":"abc123","blocking":-1}' \
           '{"status":"ok","verdict":"APPROVED","sha":7,"blocking":0}' \
           '{"status":"blocked","verdict":"APPROVED","sha":"abc123","blocking":0}'; do
  OUT="$(STUB_RESULT="AUTOPILOT_RESULT: $BAD" "$R" 7 review 9 1)"; RC=$?
  assert_rc "review: marcador inválido $BAD: rc 2" "$RC" 2
done
OUT="$(STUB_RESULT='sem marcador' "$R" 7 review 9 1)"; RC=$?
assert_rc "review: sem marcador: rc 2" "$RC" 2

# gh falhou ao montar o prompt: erro do laço
rm -f "$T/argv"
printf '1' > "$T/gh/issue_view_7.rc"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1; RC=$?
assert_rc "review: gh issue view falha: rc 3"           "$RC" 3
assert_eq "review: gh issue view falha: claude não rodou" "$([ -f "$T/argv" ] && echo sim || echo nao)" "nao"
rm "$T/gh/issue_view_7.rc"
mv "$T/gh/pr_view_9_--json_headRefOid,url" "$T/pr.bak"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1; RC=$?
assert_rc "review: gh pr view falha: rc 3"              "$RC" 3
mv "$T/pr.bak" "$T/gh/pr_view_9_--json_headRefOid,url"
# url que não é de PR do GitHub: não dá para derivar o repo
gh_fixture "https://example.com/nao-e-pr" abc123 7 "T" "C"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1; RC=$?
assert_rc "review: url não parseia: rc 3"               "$RC" 3
gh_fixture "https://github.com/acme/widgets/pull/9" "" 7 "T" "C"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1; RC=$?
assert_rc "review: headRefOid vazio: rc 3"              "$RC" 3
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "Titulo da issue" "Corpo da issue"

# Rubrica do revisor ausente/vazia: erro do laço, nada rodou
rm -f "$T/argv"
mv "$T/refs/autopilot-reviewer.md" "$T/reviewer.bak"
OUT="$(STUB_RESULT="$REV_OK" "$R" 7 review 9 1 2>&1)"; RC=$?
assert_rc       "review sem rubrica: rc 3"              "$RC" 3
assert_contains "review sem rubrica: nomeia o arquivo"  "$OUT" "autopilot-reviewer.md"
: > "$T/refs/autopilot-reviewer.md"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1; RC=$?
assert_rc       "review com rubrica vazia: rc 3"        "$RC" 3
assert_eq       "review sem rubrica: claude não rodou"  "$([ -f "$T/argv" ] && echo sim || echo nao)" "nao"
mv "$T/reviewer.bak" "$T/refs/autopilot-reviewer.md"

# timeout próprio da fase review
OUT="$(STUB_SLEEP=5 AUTOPILOT_REVIEW_TIMEOUT=1 STUB_RESULT="$REV_OK" "$R" 7 review 9 1)"; RC=$?
assert_rc       "review: AUTOPILOT_REVIEW_TIMEOUT estoura: rc 2" "$RC" 2
assert_contains "review: timeout explica"                        "$(printf '%s' "$OUT" | jq -r .reason)" "timeout de 1s"


# --- trava da issue durante a fase (rodar fase à mão não colide com um laço) ---
LR="$T/lockrepo"; mkdir -p "$LR"; (cd "$LR" && git init -q . && git remote add origin https://github.com/teste/trava.git)
SSH_="$D/bin/autopilot-state.sh"
sleep 300 & OUTRA=$!
AUTOPILOT_OWNER_PID=$OUTRA "$SSH_" lock teste/trava issue-77 >/dev/null 2>&1
rm -f "$T/argv"
OUT="$(cd "$LR" && STUB_RESULT="$DEV_OK" "$R" 77 deliver 2>&1)"; RC=$?
assert_rc       "trava: issue com outra sessão sai 75"   "$RC" 75
assert_contains "trava: diz que está com outra sessão"   "$OUT" "outra sessão"
assert_eq       "trava: claude não rodou"                "$([ -f "$T/argv" ] && echo sim || echo nao)" "nao"
kill $OUTRA 2>/dev/null; wait $OUTRA 2>/dev/null
OUT="$(cd "$LR" && STUB_RESULT="$DEV_OK" "$R" 77 deliver 2>/dev/null)"; RC=$?
assert_rc       "trava: dona morta, a fase roda"          "$RC" 0
sleep 300 & OUTRA2=$!
assert_rc       "trava: fase soltou a trava ao sair" \
  "$(AUTOPILOT_OWNER_PID=$OUTRA2 "$SSH_" lock teste/trava issue-77 >/dev/null 2>&1; echo $?)" 0
kill $OUTRA2 2>/dev/null; wait $OUTRA2 2>/dev/null

# --- memória: padrão 1500 --------------------------------------------------------
unset AUTOPILOT_MIN_FREE_MB
# lista de processos fixa: o `ps` real pode mostrar um Docker de verdade
export AUTOPILOT_PS_CMD="printf '2048000 /Applications/Navegador\n512000 /usr/bin/claude\n'"
export AUTOPILOT_MEM_WAIT_S=0 AUTOPILOT_MEM_RETRIES=2
STUB_RESULT="$DEV_OK"
OUT="$(AUTOPILOT_FREE_MB_CMD='echo 1600' "$R" 7 deliver 2>&1)"; RC=$?
assert_rc "memória padrão 1500: 1600 passa" "$RC" 0
case "$OUT" in *aguardando*) printf 'FALHA memória padrão: esperou com 1600\n' >&2; FAILED=1 ;;
  *) printf 'ok   memória padrão: 1600 passa sem esperar\n' ;; esac
OUT="$(AUTOPILOT_FREE_MB_CMD='echo 1400' "$R" 7 deliver 2>&1)"; RC=$?
assert_rc       "memória padrão 1500: 1400 recusa" "$RC" 3
assert_contains "memória padrão: mínimo 1500 na mensagem" "$OUT" "mínimo 1500"
case "$OUT" in *Docker*|*docker*|*VM*) printf 'FALHA memória: mensagem ainda fala de Docker/VM\n' >&2; FAILED=1 ;;
  *) printf 'ok   memória: mensagem sem Docker/VM\n' ;; esac
unset AUTOPILOT_MEM_WAIT_S AUTOPILOT_MEM_RETRIES
export AUTOPILOT_MIN_FREE_MB=0
unset STUB_RESULT


# --- plugins por fase: allowlist, o resto desligado explicitamente --------------
# O arquivo vai ao lado do log da fase (é a evidência do que a fase enxergou).
phase_settings() { sed -n 's/.*--settings \([^ ]*\) .*/\1/p' "$T/argv"; }
plugins_on()  { jq -r '.enabledPlugins | to_entries | map(select(.value)) | map(.key) | sort | join(",")' "$(phase_settings)"; }
plugins_off() { jq -r '.enabledPlugins | to_entries | map(select(.value | not)) | map(.key) | sort | join(",")' "$(phase_settings)"; }
STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/44","reason":null}' "$R" 7 deliver >/dev/null 2>&1
assert_contains "plugins: deliver passa --settings ao lado do log" "$(phase_settings)" "issue-7-deliver.log.settings.json"
assert_contains "plugins: deliver tira os MCP do usuário"          "$(cat "$T/argv")" "--strict-mcp-config"
assert_eq "plugins: deliver liga só o superpowers" "$(plugins_on)" "superpowers@claude-plugins-official"
assert_eq "plugins: deliver desliga os outros do usuário" "$(plugins_off)" \
  "asana@claude-plugins-official,chrome-devtools-mcp@claude-plugins-official,context7@claude-plugins-official"
"$R" 7 fix >/dev/null 2>&1
assert_eq "plugins: fix liga só o superpowers" "$(plugins_on)" "superpowers@claude-plugins-official"
STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_contains "plugins: review tira os MCP do usuário" "$(cat "$T/argv")" "--strict-mcp-config"
assert_eq "plugins: review não liga nenhum" "$(plugins_on)" ""
assert_eq "plugins: review desliga todos do usuário" "$(plugins_off)" \
  "asana@claude-plugins-official,chrome-devtools-mcp@claude-plugins-official,context7@claude-plugins-official,superpowers@claude-plugins-official"
# plugin ligado só no projeto também sai
WTP="$T/proj"; mkdir -p "$WTP/.claude"; git -C "$WTP" init -q 2>/dev/null
printf '%s\n' '{"enabledPlugins":{"frontend-design@claude-plugins-official":true}}' > "$WTP/.claude/settings.json"
printf '%s\n' '{"enabledPlugins":{"gopls-lsp@claude-plugins-official":true}}' > "$WTP/.claude/settings.local.json"
(cd "$WTP" && "$R" 7 fix >/dev/null 2>&1)
assert_contains "plugins: desliga o que o projeto liga" "$(plugins_off)" "frontend-design@claude-plugins-official"
assert_contains "plugins: desliga o que o local liga"   "$(plugins_off)" "gopls-lsp@claude-plugins-official"
assert_eq "plugins: projeto não religa nada"            "$(plugins_on)" "superpowers@claude-plugins-official"
# a allowlist é configurável, e vazia desliga tudo
AUTOPILOT_PLUGINS_DEV='' "$R" 7 fix >/dev/null 2>&1
assert_eq "plugins: AUTOPILOT_PLUGINS_DEV vazia desliga todos" "$(plugins_on)" ""
AUTOPILOT_PLUGINS_DEV='superpowers@claude-plugins-official  context7@claude-plugins-official' "$R" 7 fix >/dev/null 2>&1
assert_eq "plugins: AUTOPILOT_PLUGINS_DEV com dois" "$(plugins_on)" \
  "context7@claude-plugins-official,superpowers@claude-plugins-official"
AUTOPILOT_PLUGINS_REVIEW='code-review@claude-plugins-official' STUB_RESULT="$REV_OK" "$R" 7 review 9 1 >/dev/null 2>&1
assert_eq "plugins: AUTOPILOT_PLUGINS_REVIEW manda no review" "$(plugins_on)" "code-review@claude-plugins-official"
# sem settings do usuário: só a allowlist
AUTOPILOT_USER_SETTINGS="$T/nao-existe.json" "$R" 7 fix >/dev/null 2>&1
assert_eq "plugins: sem settings do usuário, só a allowlist" "$(jq -c .enabledPlugins "$(phase_settings)")" \
  '{"superpowers@claude-plugins-official":true}'
# settings do usuário ilegível não derruba a fase
printf 'isto não é json' > "$T/ruim.json"
OUT="$(AUTOPILOT_USER_SETTINGS="$T/ruim.json" STUB_RESULT='AUTOPILOT_RESULT: {"status":"ok","pr":"http://x/44","reason":null}' "$R" 7 deliver 2>/dev/null)"; RC=$?
assert_rc "plugins: settings do usuário ilegível não bloqueia" "$RC" 0
assert_eq "plugins: com ilegível, só a allowlist" "$(plugins_on)" "superpowers@claude-plugins-official"
unset STUB_RESULT

# --- confiança -------------------------------------------------------------
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "T" "C"
jq -cn '{number:31, title:"T", body:"C", comments:[], author:{login:"intruder"}, labels:[]}' > "$T/gh/issue_view_31"
rm -f "$T/argv"
OUT="$("$R" 31 deliver)"; RC=$?
assert_rc       "não confiável: bloqueia"            "$RC" 2
assert_contains "não confiável: diz como aprovar"    "$(printf '%s' "$OUT" | jq -r .reason)" "autopilot-approved"
assert_eq       "não confiável: sem rodadas de crítico antigas" "$(printf '%s' "$OUT" | jq -c .critic)" "[]"
assert_eq       "não confiável: sem modelo"          "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
printf '1' > "$T/gh/api_repos%2F{owner}%2F{repo}%2Fcollaborators%2Fintruder%2Fpermission.rc"
"$R" 31 deliver >/dev/null 2>&1; RC=$?
assert_eq       "permissão falhou: erro, não bloqueio" "$([ "$RC" != 0 ] && [ "$RC" != 2 ] && echo sim || echo nao)" "sim"
assert_eq       "permissão falhou: sem modelo"       "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
# Autor confiável, mas a permissão de quem comentou não é confirmada: nada é omitido em silêncio.
jq -cn '{number:31, title:"T", body:"C", comments:[{author:{login:"intruder"}, body:"x"}], author:{login:"maintainer"}, labels:[]}' > "$T/gh/issue_view_31"
"$R" 31 deliver >/dev/null 2>&1; RC=$?
assert_eq       "permissão de comentário falhou: erro" "$([ "$RC" != 0 ] && [ "$RC" != 2 ] && echo sim || echo nao)" "sim"
assert_eq       "permissão de comentário falhou: sem modelo" "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "T" "C"
printf '[]\n' > "$T/gh/pr_list"
OUT="$("$R" 7 fix)"; RC=$?
assert_rc "fix sem PR: bloqueia"   "$RC" 2
printf '%s\n' '[{"url":"https://github.com/acme/widgets/pull/9","headRefName":"issue-7-a","body":"","isCrossRepository":false},{"url":"https://github.com/acme/widgets/pull/10","headRefName":"issue-7-b","body":"","isCrossRepository":false}]' > "$T/gh/pr_list"
OUT="$("$R" 7 fix)"; RC=$?
assert_rc "fix com dois PRs: bloqueia" "$RC" 2
assert_eq "fix sem PR único: sem modelo" "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
printf '%s\n' '[{"url":"https://github.com/acme/widgets/pull/10","headRefName":"issue-7-b","body":"","isCrossRepository":true}]' > "$T/gh/pr_list"
OUT="$("$R" 7 fix)"; RC=$?
assert_rc "fix só com PR de fork: bloqueia" "$RC" 2
assert_eq "fix só com PR de fork: sem modelo" "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
printf '%s\n' '[{"url":"https://github.com/acme/widgets/pull/9","headRefName":"issue-7-a","body":"","isCrossRepository":false},{"url":"https://github.com/acme/widgets/pull/10","headRefName":"issue-7-b","body":"","isCrossRepository":true}]' > "$T/gh/pr_list"
OUT="$(STUB_RESULT="$DEV_OK" "$R" 7 fix)"; RC=$?
assert_rc "fix ignora PR de fork" "$RC" 0
assert_contains "fix pede isCrossRepository" "$(cat "$T/gh/calls.log")" "url,headRefName,body,isCrossRepository"
rm -f "$T/argv"
OUT="$(STUB_RESULT="$DEV_OK" "$R" 7 fix 'um pr' 2>&1)"; RC=$?
assert_rc "fix com PR inválido: rc 64" "$RC" 64
assert_contains "uso: pr opcional no fix" "$OUT" "fix [pr]"
assert_eq "fix com PR inválido: sem modelo" "$([ -e "$T/argv" ] && echo sim || echo nao)" "nao"
gh_fixture "https://github.com/acme/widgets/pull/9" abc123 7 "T" "C"
STUB_RESULT="$DEV_OK" "$R" 7 deliver >/dev/null 2>&1
assert_contains "deliver nega gh issue view" "$(cat "$T/argv")" "--disallowedTools Bash(gh issue view:*)"
# Sem nada a filtrar, a issue do contexto é number,title,body,comments, com os comentários intactos.
ISSUE_RAW='{"number":7,"title":"T","body":"C","comments":[{"id":"c1","author":{"login":"maintainer"},"body":"oi","createdAt":"2026-01-01T00:00:00Z"}],"author":{"login":"maintainer"},"labels":[]}'
printf '%s\n' "$ISSUE_RAW" > "$T/gh/issue_view_7"
OUT="$(STUB_RESULT="$DEV_OK" "$R" 7 deliver)"
assert_eq "contexto sem filtragem: issue intacta" \
  "$(jq -c .issue "$(printf '%s' "$OUT" | jq -r .log).context.json")" \
  "$(printf '%s' "$ISSUE_RAW" | jq -c 'del(.author, .labels)')"

rm -rf "$T"
finish
