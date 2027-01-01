#!/bin/sh
# Testes de autopilot-state.sh
. "$(dirname "$0")/lib.sh"
S="$(dirname "$0")/bin/autopilot-state.sh"
export AUTOPILOT_STATE_DIR="${TMPDIR:-/tmp}/autopilot-test-$$"
REPO="dono/app"
Q='[{"n":31,"gain":4,"effort":2,"score":2.0,"why":"a"},{"n":33,"gain":3,"effort":3,"score":1.0,"why":"b"}]'

# path: slug determinístico, sem barra, contido no diretório de estado
assert_eq "path faz slug de owner/repo" \
  "$("$S" path "$REPO")" "$AUTOPILOT_STATE_DIR/dono-app.json"
assert_eq "path neutraliza caracteres de caminho" \
  "$("$S" path 'ow ner/re:po')" "$AUTOPILOT_STATE_DIR/ow-ner-re-po.json"

# init
"$S" init "$REPO" "$Q"
F="$("$S" path "$REPO")"
assert_eq "init grava schema 2"           "$(jq -r .schema "$F")" "2"
assert_eq "init grava pending null"       "$(jq -c .pending "$F")" "null"
assert_eq "init não grava pending_deliver" "$(jq -r "has(\"pending_deliver\")" "$F")" "false"
assert_eq "init grava a fila"             "$(jq -r '.queue|length' "$F")" "2"
assert_eq "init zera o ledger"            "$(jq -r '.ledger|length' "$F")" "0"
assert_eq "init zera as falhas"           "$(jq -r .consecutive_failures "$F")" "0"
assert_rc  "init rejeita fila não-array"  "$("$S" init "$REPO" '{"n":1}' >/dev/null 2>&1; echo $?)" 65

# Crítico 3: a invariante é "todo elemento tem `n` inteiro". Sem ela, uma fila
# com a chave `issue` no lugar de `n` fazia `next` devolver vazio, e o laço
# relatava "fila vazia, fim normal" sobre uma fila cheia.
assert_rc "init rejeita elemento com chave issue no lugar de n" \
  "$("$S" init "outro/repo" '[{"n":1},{"issue":2}]' >/dev/null 2>&1; echo $?)" 65
assert_contains "init diz qual elemento está errado" \
  "$("$S" init "outro/repo" '[{"n":1},{"issue":2}]' 2>&1 >/dev/null)" "elemento 1"
assert_rc "init rejeita elemento sem n" \
  "$("$S" init "outro/repo" '[{"gain":3}]' >/dev/null 2>&1; echo $?)" 65
assert_rc "init rejeita n não inteiro" \
  "$("$S" init "outro/repo" '[{"n":1.5}]' >/dev/null 2>&1; echo $?)" 65
assert_rc "init rejeita n string" \
  "$("$S" init "outro/repo" '[{"n":"7"}]' >/dev/null 2>&1; echo $?)" 65
assert_rc "init rejeita elemento que não é objeto" \
  "$("$S" init "outro/repo" '[31,33]' >/dev/null 2>&1; echo $?)" 65
assert_rc "init aceita fila vazia" \
  "$("$S" init "outro/repo" '[]' >/dev/null 2>&1; echo $?)" 0

# next
assert_eq "next devolve o topo da fila" "$("$S" next "$REPO")" "31"

# phase
"$S" phase "$REPO" 31 deliver
assert_eq "phase grava current" "$(jq -r '.current.phase' "$F")" "deliver"

# record merged: sai da fila, entra no ledger, zera falhas
"$S" record "$REPO" '{"issue":31,"status":"merged","pr":"http://x/1","reason":null,"cost_usd":4.12}'
assert_eq "record merged remove da fila"   "$(jq -r '.queue|length' "$F")" "1"
assert_eq "record merged entra no ledger"  "$(jq -r '.ledger[0].status' "$F")" "merged"
assert_eq "record merged guarda o custo"   "$(jq -r '.ledger[0].cost_usd' "$F")" "4.12"
assert_eq "record merged carimba a hora"   "$(jq -r '.ledger[0].at|length>0' "$F")" "true"
assert_eq "record limpa current"           "$(jq -r '.current' "$F")" "null"
assert_eq "record merged zera falhas"      "$("$S" failures "$REPO")" "0"
assert_eq "next avança para a próxima"     "$("$S" next "$REPO")" "33"

# record blocked: incrementa falhas, preserva motivo e worktree
"$S" record "$REPO" '{"issue":33,"status":"blocked","pr":null,"reason":"critic REJECT","cost_usd":1.03,"worktree":"/tmp/wt"}'
assert_eq "record blocked incrementa falhas" "$("$S" failures "$REPO")" "1"
assert_eq "record blocked guarda o motivo"   "$(jq -r '.ledger[1].reason' "$F")" "critic REJECT"
assert_eq "record blocked guarda o worktree" "$(jq -r '.ledger[1].worktree' "$F")" "/tmp/wt"
assert_rc  "record rejeita status inválido"  "$("$S" record "$REPO" '{"issue":9,"status":"ok"}' >/dev/null 2>&1; echo $?)" 65
assert_rc  "record rejeita issue ausente"    "$("$S" record "$REPO" '{"status":"merged","pr":"x"}' >/dev/null 2>&1; echo $?)" 65
assert_rc  "record rejeita issue nula"       "$("$S" record "$REPO" '{"issue":null,"status":"merged"}' >/dev/null 2>&1; echo $?)" 65
assert_rc  "record rejeita issue não numérica" "$("$S" record "$REPO" '{"issue":"31","status":"merged"}' >/dev/null 2>&1; echo $?)" 65

# fila vazia
assert_rc "next com fila vazia sai com 1" "$("$S" next "$REPO" >/dev/null 2>&1; echo $?)" 1

# Crítico 3: fila NÃO vazia com cabeça inutilizável é estado malformado (65),
# nunca "fila vazia" (1) — o comando trata 1 como término bem-sucedido.
jq '.queue = [{"issue":7}]' "$F" > "$F.t" && mv "$F.t" "$F"
assert_rc "next com cabeça sem n sai com 65" "$("$S" next "$REPO" >/dev/null 2>&1; echo $?)" 65
assert_contains "next explica a cabeça malformada" \
  "$("$S" next "$REPO" 2>&1 >/dev/null)" "cabeça da fila"
jq '.queue = [{"n":41},{"n":42}]' "$F" > "$F.t" && mv "$F.t" "$F"

# Crítico 1(b): issue fora da fila é linha órfã — a fila não drena e um
# "merged" órfão zeraria o breaker de graça.
LEDGER_ANTES="$(jq -r '.ledger|length' "$F")"
assert_rc "record rejeita issue fora da fila" \
  "$("$S" record "$REPO" '{"issue":999,"status":"merged","pr":"http://x/9"}' >/dev/null 2>&1; echo $?)" 65
assert_contains "record explica issue fora da fila" \
  "$("$S" record "$REPO" '{"issue":999,"status":"merged","pr":"x"}' 2>&1 >/dev/null)" "não está na fila"
assert_eq "record fora da fila não grava nada" "$(jq -r '.ledger|length' "$F")" "$LEDGER_ANTES"
assert_eq "record fora da fila não mexe na fila" "$(jq -r '.queue|length' "$F")" "2"

# Crítico 1: invariante — cada record drena exatamente uma issue. Fila com `n`
# duplicado dreno dois de uma vez; é bug, e bug não grava.
jq '.queue = [{"n":41},{"n":41},{"n":42}]' "$F" > "$F.t" && mv "$F.t" "$F"
assert_rc "record aborta se a fila não diminuir em exatamente 1" \
  "$("$S" record "$REPO" '{"issue":41,"status":"merged","pr":"http://x/41"}' >/dev/null 2>&1; echo $?)" 65
assert_contains "record explica a invariante violada" \
  "$("$S" record "$REPO" '{"issue":41,"status":"merged","pr":"x"}' 2>&1 >/dev/null)" "invariante"
assert_eq "record com invariante violada não grava" "$(jq -r '.ledger|length' "$F")" "$LEDGER_ANTES"
assert_eq "record com invariante violada preserva a fila" "$(jq -r '.queue|length' "$F")" "3"
assert_eq "record com invariante violada não deixa .tmp" "$([ -e "$F.tmp" ] && echo sim || echo nao)" "nao"

# M4: cost_usd string sobreviveria até o `add` do summary e mataria o último
# passo do laço. Tipa como `.issue`.
jq '.queue = [{"n":41},{"n":42}]' "$F" > "$F.t" && mv "$F.t" "$F"
assert_rc "record rejeita cost_usd string" \
  "$("$S" record "$REPO" '{"issue":41,"status":"merged","pr":"x","cost_usd":"4.12"}' >/dev/null 2>&1; echo $?)" 65
assert_rc "record rejeita cost_usd array" \
  "$("$S" record "$REPO" '{"issue":41,"status":"merged","pr":"x","cost_usd":[1]}' >/dev/null 2>&1; echo $?)" 65
assert_rc "record aceita cost_usd ausente" \
  "$("$S" record "$REPO" '{"issue":41,"status":"merged","pr":"x"}' >/dev/null 2>&1; echo $?)" 0
assert_eq "record sem cost_usd grava 0" "$(jq -r '.ledger[-1].cost_usd' "$F")" "0"

assert_rc "record rejeita queue que não é array" \
  "$(jq '.queue = "nada"' "$F" > "$F.t" && mv "$F.t" "$F"; "$S" record "$REPO" '{"issue":41,"status":"merged","pr":"x"}' >/dev/null 2>&1; echo $?)" 65
jq '.queue = [{"n":41},{"n":42}]' "$F" > "$F.t" && mv "$F.t" "$F"

# Importante 4 / D3: a guarda do init pergunta "há trabalho PENDENTE?", e por
# isso é chaveada em `.queue`. Chaveada no ledger ela protegia a coisa errada.
assert_rc "init recusa sobrescrever fila pendente" \
  "$("$S" init "$REPO" '[{"n":50}]' >/dev/null 2>&1; echo $?)" 65
assert_contains "init recusado sugere --resume" \
  "$("$S" init "$REPO" '[{"n":50}]' 2>&1 >/dev/null)" "resume"
assert_contains "init recusado também oferece --reset" \
  "$("$S" init "$REPO" '[{"n":50}]' 2>&1 >/dev/null)" "--reset"
assert_eq "init recusado preserva o ledger" "$(jq -r '.ledger|length' "$F")" "$((LEDGER_ANTES + 1))"
assert_rc "init --reset sobrescreve" \
  "$("$S" init --reset "$REPO" '[{"n":50}]' >/dev/null 2>&1; echo $?)" 0
assert_eq "init --reset zera o ledger" "$(jq -r '.ledger|length' "$F")" "0"
assert_eq "init --reset grava a fila nova" "$(jq -r '.queue[0].n' "$F")" "50"
assert_rc "init --reset depois dos posicionais também vale" \
  "$("$S" init "$REPO" '[{"n":51}]' --reset >/dev/null 2>&1; echo $?)" 0

# D3, ramo (iii): noite INTERROMPIDA antes do primeiro record — ledger vazio,
# fila congelada cheia. A guarda antiga não disparava e descartava, sem aviso,
# a fila que o humano tinha revisado.
D3="d3/interrompida"; D3F="$("$S" path "$D3")"
"$S" init "$D3" '[{"n":61},{"n":62}]'
assert_eq "cenário: ledger vazio, fila cheia" \
  "$(jq -r '(.ledger|length|tostring) + "/" + (.queue|length|tostring)' "$D3F")" "0/2"
assert_rc "init recusa fila cheia mesmo com ledger vazio" \
  "$("$S" init "$D3" '[{"n":99}]' >/dev/null 2>&1; echo $?)" 65
assert_eq "init recusado preserva a fila revisada" "$(jq -r '[.queue[].n]|@csv' "$D3F")" "61,62"

# D3, ramo principal: noite CONCLUÍDA — fila vazia, ledger cheio. `init` é a
# ação certa e não deve exigir flag nenhuma; o ledger de ontem é arquivado,
# nunca descartado calado. Antes isso saía 65 e empurrava para um `--resume`
# que só reimprimia o summary de ontem sob "Parou: fila vazia" — o Crítico 3
# um nível acima.
D4="d3/concluida"; D4F="$("$S" path "$D4")"
"$S" init "$D4" '[{"n":71}]'
"$S" record "$D4" '{"issue":71,"status":"merged","pr":"http://x/71","cost_usd":3.0}'
assert_eq "cenário: fila vazia, ledger cheio" \
  "$(jq -r '(.ledger|length|tostring) + "/" + (.queue|length|tostring)' "$D4F")" "1/0"
MSG_ARQ="$("$S" init "$D4" '[{"n":72}]' 2>&1 >/dev/null)"; RC_ARQ=$?
assert_rc "init sobre noite concluída passa sem flag" "$RC_ARQ" 0
assert_contains "init avisa que arquivou" "$MSG_ARQ" "arquivado"
assert_eq "init sobre noite concluída grava a fila nova" "$(jq -r '.queue[0].n' "$D4F")" "72"
assert_eq "init sobre noite concluída zera o ledger" "$(jq -r '.ledger|length' "$D4F")" "0"
ARQ="$(ls "$AUTOPILOT_STATE_DIR" | grep '^d3-concluida\..*\.json$' | head -1)"
assert_eq "init arquivou o estado anterior" "$([ -n "$ARQ" ] && echo sim || echo nao)" "sim"
assert_eq "o arquivo arquivado guarda o ledger de ontem" \
  "$(jq -r '.ledger[0].pr' "$AUTOPILOT_STATE_DIR/$ARQ")" "http://x/71"

# D3, ramo (ii): arquivo ilegível. Sobrescrever calado é a pior opção.
D5="d3/corrompida"; D5F="$("$S" path "$D5")"
printf 'isto nao e json' > "$D5F"
assert_rc "init recusa estado ilegível" \
  "$("$S" init "$D5" '[{"n":81}]' >/dev/null 2>&1; echo $?)" 65
assert_contains "init ilegível cita --reset" \
  "$("$S" init "$D5" '[{"n":81}]' 2>&1 >/dev/null)" "--reset"
assert_eq "init ilegível não sobrescreve" "$(cat "$D5F")" "isto nao e json"
assert_rc "init --reset supera o estado ilegível" \
  "$("$S" init --reset "$D5" '[{"n":81}]' >/dev/null 2>&1; echo $?)" 0

# `.queue` que não é array também é estado ilegível.
D6="d3/semfila"; D6F="$("$S" path "$D6")"
"$S" init "$D6" '[]' && jq '.queue = "nada"' "$D6F" > "$D6F.t" && mv "$D6F.t" "$D6F"
assert_rc "init recusa .queue que não é array" \
  "$("$S" init "$D6" '[{"n":91}]' >/dev/null 2>&1; echo $?)" 65

# D3, ramo (i): schema incompatível COM fila pendente era beco sem saída —
# a mensagem mandava usar --resume, que sai 67.
D7="d3/schema"; D7F="$("$S" path "$D7")"
"$S" init "$D7" '[{"n":101}]' && jq '.schema = 99' "$D7F" > "$D7F.t" && mv "$D7F.t" "$D7F"
assert_rc "init com schema incompatível e fila cheia sai 65" \
  "$("$S" init "$D7" '[{"n":102}]' >/dev/null 2>&1; echo $?)" 65
assert_contains "mensagem de schema incompatível cita --reset" \
  "$("$S" init "$D7" '[{"n":102}]' 2>&1 >/dev/null)" "--reset"
assert_contains "mensagem de schema incompatível avisa que --resume sai 67" \
  "$("$S" init "$D7" '[{"n":102}]' 2>&1 >/dev/null)" "67"
assert_rc "init --reset sai do beco do schema" \
  "$("$S" init --reset "$D7" '[{"n":102}]' >/dev/null 2>&1; echo $?)" 0

# `n` duplicado passa na validação de elemento mas trava o `record` para sempre
# naquela issue: ele remove as duas cópias, a fila encolhe 2, e a invariante
# do record dispara em todo retry.
assert_rc "init rejeita n duplicado" \
  "$("$S" init "d3/dup" '[{"n":5},{"n":6},{"n":5}]' >/dev/null 2>&1; echo $?)" 65
assert_contains "init diz qual n está repetido" \
  "$("$S" init "d3/dup" '[{"n":5},{"n":6},{"n":5}]' 2>&1 >/dev/null)" "5"
assert_rc "init aceita n distintos" \
  "$("$S" init "d3/dup" '[{"n":5},{"n":6}]' >/dev/null 2>&1; echo $?)" 0

# três falhas consecutivas
"$S" init --reset "$REPO" '[{"n":1},{"n":2},{"n":3}]'
for i in 1 2 3; do
  "$S" record "$REPO" "{\"issue\":$i,\"status\":\"blocked\",\"reason\":\"r\",\"cost_usd\":0}"
done
assert_eq "três bloqueios acumulam" "$("$S" failures "$REPO")" "3"

# estado ausente e schema incompatível
assert_rc "next sem estado sai com 66" "$("$S" next "sem/estado" >/dev/null 2>&1; echo $?)" 66
jq '.schema = 99' "$F" > "$F.tmp" && mv "$F.tmp" "$F"
assert_rc "schema incompatível sai com 67" "$("$S" next "$REPO" >/dev/null 2>&1; echo $?)" 67

# summary
"$S" init --reset "$REPO" '[{"n":7}]'
"$S" record "$REPO" '{"issue":7,"status":"merged","pr":"http://x/7","cost_usd":2.5}'
OUT="$("$S" summary "$REPO")"
assert_contains "summary mostra a issue"    "$OUT" "#7"
assert_contains "summary mostra o PR"       "$OUT" "http://x/7"
assert_contains "summary totaliza o custo"  "$OUT" "2.5"

# --- Custo ambiental (caso A e caso B) ------------------------------
# Falha de ambiente gasta dinheiro sem ser resultado de issue: o caso A queimou
# $2,26 e o caso B $0,85 com o Docker desligado. Se entram no ledger como
# `blocked`, drenam a fila; se saem do ledger para voltar à fila, o total do
# summary passa a mentir. Então o custo mora fora do ledger e o summary soma
# os dois. Campo opcional de propósito: `// 0` cobre estado antigo, e assim
# nenhum schema precisa ser bumpado — bumpar exigiria `init --reset`, que
# apagaria o ledger de noites inteiras.
assert_eq "envcost começa em zero" "$("$S" envcost "$REPO")" "0"
"$S" envcost "$REPO" 2.256354
"$S" envcost "$REPO" 0.853773
assert_eq "envcost acumula"        "$("$S" envcost "$REPO")" "3.110127"
OUT="$("$S" summary "$REPO")"
assert_contains "summary soma o ambiental no total"     "$OUT" "5.61"
assert_contains "summary discrimina o custo sem resultado" "$OUT" "sem resultado de issue"
# O campo nasceu para falha de ambiente (caso A/caso B, Docker desligado), mas o
# furo é mais geral: TODO gasto real que não corresponde a resultado de issue
# no ledger. Reenfileirar uma issue abandonada no gate (caso C/caso D/caso E/caso F,
#) tirou $23,24 do ledger e encolheu o total relatado pelo mesmo
# mecanismo. A asserção cobra o rótulo genérico, não o de ambiente.
case "$OUT" in
  *"em falha de ambiente"*) printf 'FALHA summary ainda rotula como só de ambiente\n' >&2; FAILED=1 ;;
  *) printf 'ok   rótulo não restringe a causa a ambiente\n' ;;
esac
assert_rc       "envcost recusa valor não numérico"     "$("$S" envcost "$REPO" abc >/dev/null 2>&1; echo $?)" 65

# Estado sem o campo continua legível: é o caso de toda noite anterior a hoje.
jq 'del(.environment_cost_usd)' "$F" > "$F.tmp" && mv "$F.tmp" "$F"
assert_eq       "estado sem o campo lê como zero" "$("$S" envcost "$REPO")" "0"
OUT="$("$S" summary "$REPO")"
assert_contains "summary sem ambiental mostra só o ledger" "$OUT" "2.5"
case "$OUT" in *"sem resultado de issue"*) printf 'FALHA summary cita a linha com custo zero\n' >&2; FAILED=1 ;;
               *) printf 'ok   summary omite a linha quando não há custo sem resultado\n' ;; esac

# --- Schema 2: passo pendente do ciclo de revisão --------------------------
# O ciclo é deliver -> ci -> review -> fix... -> merge. `pending` guarda em que
# passo a cabeça da fila está, para o --resume continuar do meio do ciclo (a
# O caso C perdeu $27 refazendo um deliver concluído).
REPON="teste/pending"
"$S" init "$REPON" '[{"n":41},{"n":42},{"n":43}]' >/dev/null
FN="$("$S" path "$REPON")"
assert_eq "pending começa null" "$("$S" pending "$REPON")" "null"

# Review Focus 5: pendente em review, rodada 2, com fixes já gastos.
PJ='{"issue":41,"pr":"http://x/41","cost_usd":6.5,"step":"review","review_round":2,"fix_count":1,"review":[{"round":1,"verdict":"REVISE","sha":"abc","blocking":2}]}'
"$S" pending "$REPON" "$PJ"
assert_eq "pending guarda step review"      "$("$S" pending "$REPON" | jq -r .step)" "review"
assert_eq "pending guarda review_round 2"   "$("$S" pending "$REPON" | jq -r .review_round)" "2"
assert_eq "pending guarda fix_count"        "$("$S" pending "$REPON" | jq -r .fix_count)" "1"
assert_eq "pending guarda o PR"             "$("$S" pending "$REPON" | jq -r .pr)" "http://x/41"
assert_eq "pending guarda o custo"          "$("$S" pending "$REPON" | jq -r .cost_usd)" "6.5"
assert_eq "pending guarda o histórico de revisão" "$("$S" pending "$REPON" | jq -r '.review[0].sha')" "abc"
assert_eq "pending sem critic grava array vazio"  "$("$S" pending "$REPON" | jq -c .critic)" "[]"
assert_eq "pending sem models grava null"         "$("$S" pending "$REPON" | jq -c .models)" "null"
assert_eq "pending não drena a fila"        "$("$S" next "$REPON")" "41"

"$S" pending "$REPON" '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"critic":[{"verdict":"APPROVED"}],"models":{"deliver":"sonnet"}}'
assert_eq "pending guarda critic"  "$("$S" pending "$REPON" | jq -r '.critic[0].verdict')" "APPROVED"
assert_eq "pending guarda models"  "$("$S" pending "$REPON" | jq -r '.models.deliver')" "sonnet"
"$S" pending "$REPON" "$PJ"

# Guardas: cada campo fora do domínio é 65 e não toca o pendente anterior.
bad() { # nome, json
  assert_rc "pending recusa $1" "$("$S" pending "$REPON" "$2" >/dev/null 2>&1; echo $?)" 65
}
bad 'step "validate"'  '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"validate","review_round":1,"fix_count":0,"review":[]}'
bad 'step ausente'     '{"issue":41,"pr":"http://x/41","cost_usd":1,"review_round":1,"fix_count":0,"review":[]}'
bad 'step array ["ci"]' '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":["ci"],"review_round":1,"fix_count":0,"review":[]}'
bad 'step array ["merge"]' '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":["merge"],"review_round":1,"fix_count":0,"review":[]}'
bad 'review_round 4'   '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"review","review_round":4,"fix_count":0,"review":[]}'
bad 'review_round 0'   '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"review","review_round":0,"fix_count":0,"review":[]}'
bad 'fix_count 6'      '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"fix","review_round":1,"fix_count":6,"review":[]}'
bad 'fix_count -1'     '{"issue":41,"pr":"http://x/41","cost_usd":1,"step":"fix","review_round":1,"fix_count":-1,"review":[]}'
bad 'pr vazio'         '{"issue":41,"pr":"","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[]}'
bad 'pr ausente'       '{"issue":41,"cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[]}'
bad 'custo string'     '{"issue":41,"pr":"x","cost_usd":"1","step":"ci","review_round":1,"fix_count":0,"review":[]}'
bad 'review string'    '{"issue":41,"pr":"x","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":"nada"}'
bad 'critic string'    '{"issue":41,"pr":"x","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"critic":"x"}'
bad 'models array'     '{"issue":41,"pr":"x","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"models":[]}'
bad 'reruns string'    '{"issue":41,"pr":"x","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"reruns":"x"}'
bad 'reruns não objeto' '{"issue":41,"pr":"x","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"reruns":[{},1]}'
bad 'issue fora da cabeça' '{"issue":42,"pr":"http://x/42","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[]}'
assert_eq "recusas não alteraram o pendente" "$("$S" pending "$REPON" | jq -r '.review_round')" "2"
# Limites aceitos.
assert_rc "pending aceita review_round 3 e fix_count 5" \
  "$("$S" pending "$REPON" '{"issue":41,"pr":"x","cost_usd":1,"step":"merge","review_round":3,"fix_count":5,"review":[]}' >/dev/null 2>&1; echo $?)" 0

# `record` fecha a issue e limpa o pendente — senão a próxima issue herdaria
# o PR e o custo da anterior.
RV='[{"round":1,"verdict":"REVISE","sha":"abc","blocking":2},{"round":2,"verdict":"APPROVED","sha":"def","blocking":0}]'
"$S" record "$REPON" '{"issue":41,"status":"merged","pr":"http://x/41","cost_usd":5,"review":'"$RV"',"fixes":1,"models":{"review":"opus","deliver":"sonnet"}}'
assert_eq "record guarda review no ledger"   "$(jq -r '.ledger[-1].review|length' "$FN")" "2"
assert_eq "record guarda o veredito"         "$(jq -r '.ledger[-1].review[1].verdict' "$FN")" "APPROVED"
assert_eq "record guarda fixes"              "$(jq -r '.ledger[-1].fixes' "$FN")" "1"
assert_eq "record guarda models"             "$(jq -r '.ledger[-1].models.review' "$FN")" "opus"
assert_eq "record zera o pending"            "$("$S" pending "$REPON")" "null"
assert_eq "record não grava validation"      "$(jq -r '.ledger[-1]|has("validation")' "$FN")" "false"
assert_eq "record drenou a fila"             "$("$S" next "$REPON")" "42"

"$S" record "$REPON" '{"issue":42,"status":"merged","pr":"http://x/42","cost_usd":1}'
assert_eq "record sem review grava array vazio" "$(jq -c '.ledger[-1].review' "$FN")" "[]"
assert_eq "record sem fixes grava 0"            "$(jq -r '.ledger[-1].fixes' "$FN")" "0"
assert_eq "record sem models grava null"        "$(jq -c '.ledger[-1].models' "$FN")" "null"

# `validation` deixou de existir: se vier, é ignorado, não recusado.
assert_rc "record ignora validation legado" \
  "$("$S" record "$REPON" '{"issue":43,"status":"merged","pr":"http://x/43","cost_usd":1,"validation":"full"}' >/dev/null 2>&1; echo $?)" 0
assert_eq "validation legado não vai ao ledger" "$(jq -r '.ledger[-1]|has("validation")' "$FN")" "false"

"$S" init --reset "$REPON" '[{"n":51}]' >/dev/null
rec_bad() { assert_rc "record recusa $1" "$("$S" record "$REPON" "$2" >/dev/null 2>&1; echo $?)" 65; }
rec_bad 'review string'  '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"review":"APPROVED"}'
rec_bad 'review objeto'  '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"review":{}}'
rec_bad 'fixes string'   '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"fixes":"1"}'
rec_bad 'fixes fracionário' '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"fixes":1.5}'
rec_bad 'fixes negativo' '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"fixes":-1}'
rec_bad 'reruns string'  '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"reruns":"x"}'
rec_bad 'models string'  '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"models":"opus"}'
rec_bad 'models array'   '{"issue":51,"status":"merged","pr":"x","cost_usd":1,"models":[]}'
assert_eq "recusas do record não drenaram a fila" "$(jq -r '.queue[0].n' "$FN")" "51"

# Estado schema 1 com fila: next (base do --resume) sai 67; init explica --reset.
SV1="teste/schema1"; SV1F="$("$S" path "$SV1")"
"$S" init "$SV1" '[{"n":1}]' >/dev/null && jq '.schema = 1' "$SV1F" > "$SV1F.t" && mv "$SV1F.t" "$SV1F"
assert_rc "estado schema 1 com fila: next sai 67" "$("$S" next "$SV1" >/dev/null 2>&1; echo $?)" 67
assert_rc "estado schema 1 com fila: pending sai 67" "$("$S" pending "$SV1" >/dev/null 2>&1; echo $?)" 67
assert_contains "schema 1 com fila: mensagem cita init --reset" \
  "$("$S" init "$SV1" '[{"n":2}]' 2>&1 >/dev/null)" "init --reset"

# --- `critic`: o histórico do juiz entra no ledger (#1) -----------------------
# Vem do autopilot-run.sh (extraído do log), nunca do autorrelato do filho.
# Gravado sem interpretação, como `validation`; ausente vira null.
REPOC="dono/critic-ledger"
FC="$("$S" path "$REPOC")"
"$S" init --reset "$REPOC" '[{"n":71},{"n":72},{"n":73}]'
CR='[{"mode":"spec","round":1,"verdict":"REVISE","blocking":1,"notes":2,"findings":["- A: b"]},{"mode":"spec","round":2,"verdict":"APPROVED","blocking":0,"notes":1,"findings":[]}]'
"$S" record "$REPOC" '{"issue":71,"status":"merged","pr":"http://x/71","cost_usd":1,"critic":'"$CR"'}'
assert_eq "critic: veredito da rodada 1 gravado"   "$(jq -r '.ledger[0].critic[0].verdict' "$FC")" "REVISE"
assert_eq "critic: todas as rodadas gravadas"      "$(jq -r '.ledger[0].critic | length' "$FC")" "2"
assert_eq "critic: contagem de bloqueantes gravada" "$(jq -r '.ledger[0].critic[0].blocking' "$FC")" "1"
"$S" record "$REPOC" '{"issue":72,"status":"blocked","reason":"r","cost_usd":1}'
assert_eq "critic: ausente vira null no ledger"    "$(jq -c '.ledger[1].critic' "$FC")" "null"
assert_rc "critic: string é recusada"  "$("$S" record "$REPOC" '{"issue":73,"status":"merged","pr":"http://x/73","cost_usd":1,"critic":"APPROVED"}' >/dev/null 2>&1; echo $?)" 65
assert_rc "critic: objeto é recusado"  "$("$S" record "$REPOC" '{"issue":73,"status":"merged","pr":"http://x/73","cost_usd":1,"critic":{"verdict":"APPROVED"}}' >/dev/null 2>&1; echo $?)" 65
assert_eq "critic: recusa não drenou a fila" "$(jq -r '.queue[0].n' "$FC")" "73"
"$S" record "$REPOC" '{"issue":73,"status":"merged","pr":"http://x/73","cost_usd":1,"critic":[]}'
assert_eq "critic: array vazio é aceito" "$(jq -c '.ledger[2].critic' "$FC")" "[]"

# O summary mostra o histórico do juiz por issue e o total.
SUMC="$("$S" summary "$REPOC")"
assert_contains "critic: summary mostra as rodadas da issue" "$SUMC" "critic: REVISE>APPROVED"
assert_contains "critic: summary totaliza vereditos"         "$SUMC" "crítico: 1 APPROVED, 1 REVISE, 0 REJECT"
# O histórico do crítico sobrevive ao resume junto com PR e custo.
"$S" init --reset "$REPOC" '[{"n":81}]'
"$S" pending "$REPOC" '{"issue":81,"pr":"http://x/81","cost_usd":2,"step":"ci","review_round":1,"fix_count":0,"review":[],"critic":[{"mode":"plan","round":1,"verdict":"APPROVED","blocking":0,"notes":0,"findings":[]}]}'
assert_eq "critic: pending guarda o histórico" "$("$S" pending "$REPOC" | jq -r '.critic[0].verdict')" "APPROVED"

# summary: rodadas de revisão e fixes por issue.
REPOS="teste/summary"
"$S" init --reset "$REPOS" '[{"n":91},{"n":92}]' >/dev/null
"$S" record "$REPOS" '{"issue":91,"status":"merged","pr":"http://x/91","cost_usd":3,"review":'"$RV"',"fixes":1}'
"$S" record "$REPOS" '{"issue":92,"status":"blocked","reason":"r","cost_usd":1}'
SUMR="$("$S" summary "$REPOS")"
assert_contains "summary mostra rodadas e fixes" "$SUMR" "rodadas: 2 · fixes: 1"
assert_contains "summary sem review mostra zeros" "$SUMR" "rodadas: 0 · fixes: 0"
assert_contains "summary preserva a linha da issue" "$SUMR" "#91	merged	http://x/91	\$3"

# active: issues em andamento em qualquer estado ativo do repo — a fila normal
# e as execuções `--issue N` (chave <owner/repo>@issue-<N>). É o que impede
# duas execuções paralelas de pegarem a mesma issue.
REPOA="teste/ativo"
"$S" init --reset "$REPOA" '[{"n":11},{"n":12}]' >/dev/null
"$S" init --reset "$REPOA@issue-20" '[{"n":20}]' >/dev/null
"$S" init --reset "$REPOA@issue-21" '[{"n":21}]' >/dev/null
"$S" record "$REPOA@issue-21" '{"issue":21,"status":"merged","pr":"http://x/21","cost_usd":1}'
assert_eq "active: chave --issue vira arquivo próprio" \
  "$("$S" path "$REPOA@issue-20")" "$AUTOPILOT_STATE_DIR/teste-ativo-issue-20.json"
# Da fila normal só conta a issue em que ela está (current/pending), não o
# resto da fila congelada: depois de um --max, o resto nunca seria trabalhado
# e bloquearia o --issue à toa.
assert_eq "active: fila parada não prende o resto da fila" \
  "$("$S" active "$REPOA" | tr '\n' ' ')" "20 "
"$S" phase "$REPOA" 11 deliver
assert_eq "active: fila normal conta a issue em fase + --issue em andamento" \
  "$("$S" active "$REPOA" | tr '\n' ' ')" "11 20 "
assert_eq "active: --except tira a própria chave" \
  "$("$S" active "$REPOA" --except "$REPOA@issue-20" | tr '\n' ' ')" "11 "
assert_eq "active: --except da fila normal deixa só as --issue" \
  "$("$S" active "$REPOA" --except "$REPOA" | tr '\n' ' ')" "20 "
# pending conta mesmo que a issue já tenha saído da cabeça por algum motivo
"$S" pending "$REPOA@issue-20" '{"issue":20,"pr":"http://x/20","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"critic":[]}'
assert_contains "active: issue com pending aparece" "$("$S" active "$REPOA")" "20"
# arquivo arquivado (<slug>-issue-N.<ts>.json) não conta
printf '{"schema":2,"queue":[{"n":99}],"pending":null}' > "$AUTOPILOT_STATE_DIR/teste-ativo-issue-99.20261220T000000Z.json"
assert_not_contains "active: estado arquivado não conta" "$("$S" active "$REPOA")" "99"
# outro repo com prefixo parecido não vaza
"$S" init --reset "teste/ativo-issue-x" '[{"n":77}]' >/dev/null
assert_not_contains "active: outro repo não vaza" "$("$S" active "$REPOA")" "77"
assert_eq "active: repo sem estado devolve vazio" "$("$S" active "teste/nada")" ""
# record skipped: tira da fila sem contar para o breaker
"$S" record "$REPOA" '{"issue":11,"status":"blocked","reason":"r","cost_usd":0}'
assert_eq "skipped: falhas antes" "$("$S" failures "$REPOA")" "1"
"$S" record "$REPOA" '{"issue":12,"status":"skipped","reason":"em andamento num --issue paralelo"}'
assert_eq "skipped: não conta para o breaker" "$("$S" failures "$REPOA")" "1"
assert_eq "skipped: sai da fila" "$(jq -r '.queue|length' "$("$S" path "$REPOA")")" "0"
SUMK="$("$S" summary "$REPOA")"
assert_contains "skipped: summary mostra a linha" "$SUMK" "#12	skipped	em andamento num --issue paralelo"
assert_contains "skipped: summary conta as puladas" "$SUMK" "1 puladas"
assert_rc "active: sem repo é uso errado" "$("$S" active >/dev/null 2>&1; echo $?)" 64

# lock/unlock: trava atômica por recurso (fila | issue-N), dona = processo
# claude da sessão. Duas execuções nunca seguram o mesmo recurso; a trava de
# uma sessão morta expira sozinha. Nos testes, AUTOPILOT_OWNER_PID faz o papel
# do processo claude.
REPOL="teste/trava"
sleep 300 & DONO_A=$!
sleep 300 & DONO_B=$!
A() { AUTOPILOT_OWNER_PID=$DONO_A "$S" "$@"; }
B() { AUTOPILOT_OWNER_PID=$DONO_B "$S" "$@"; }
assert_rc "lock: A pega issue-20"            "$(A lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: A pega de novo (reentrante)" "$(A lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: B não pega issue-20 (75)"   "$(B lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 75
assert_contains "lock: recusa diz quem segura" "$(B lock "$REPOL" issue-20 2>&1 >/dev/null)" "pid $DONO_A"
assert_rc "lock: B pega outra issue"         "$(B lock "$REPOL" issue-21 >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: B pega a fila"              "$(B lock "$REPOL" fila >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: A não pega a fila"          "$(A lock "$REPOL" fila >/dev/null 2>&1; echo $?)" 75
assert_rc "lock: recurso inválido é uso errado" "$(A lock "$REPOL" 'issue-x' >/dev/null 2>&1; echo $?)" 64
assert_rc "unlock: B não solta trava de A"   "$(B unlock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 75
assert_rc "lock: issue-20 continua de A"     "$(B lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 75
assert_rc "unlock: A solta a sua"            "$(A unlock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: agora B pega issue-20"      "$(B lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
assert_rc "unlock --force solta a de outro"  "$(A unlock "$REPOL" issue-20 --force >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: A pega issue-20 após force" "$(A lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
# --mine solta só as da própria sessão
B unlock "$REPOL" --mine
assert_rc "unlock --mine: fila de B foi solta" "$(A lock "$REPOL" fila >/dev/null 2>&1; echo $?)" 0
assert_rc "unlock --mine: issue-20 de A ficou" "$(B lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 75
# sessão morta: a trava expira sozinha
kill $DONO_A; wait $DONO_A 2>/dev/null
assert_rc "lock: trava de sessão morta é tomada" "$(B lock "$REPOL" issue-20 >/dev/null 2>&1; echo $?)" 0
assert_rc "lock: e fica com o novo dono"          "$(B lock "$REPOL" fila >/dev/null 2>&1; echo $?)" 0
# record solta a trava da issue (a do próprio dono), também pela chave --issue
B lock "$REPOL" issue-30 >/dev/null 2>&1
AUTOPILOT_OWNER_PID=$DONO_B "$S" init --reset "$REPOL@issue-30" '[{"n":30}]' >/dev/null
B record "$REPOL@issue-30" '{"issue":30,"status":"merged","pr":"http://x/30","cost_usd":1}'
sleep 300 & DONO_C=$!
assert_rc "record: soltou a trava da issue" \
  "$(AUTOPILOT_OWNER_PID=$DONO_C "$S" lock "$REPOL" issue-30 >/dev/null 2>&1; echo $?)" 0
# record de quem não segura (skipped) não solta a trava alheia
"$S" init --reset "$REPOL" '[{"n":30}]' >/dev/null
B record "$REPOL" '{"issue":30,"status":"skipped","reason":"r"}'
assert_rc "record: não solta trava de outro dono" "$(B lock "$REPOL" issue-30 >/dev/null 2>&1; echo $?)" 75
# sem sessão claude acima e sem override: recusa em vez de criar trava órfã
assert_rc "lock: sem processo claude dono sai 69" \
  "$(env -u AUTOPILOT_OWNER_PID AUTOPILOT_OWNER_SEARCH=nao-existe "$S" lock "$REPOL" issue-99 >/dev/null 2>&1; echo $?)" 69
kill $DONO_B $DONO_C 2>/dev/null

# holds: 0 só se a trava é desta sessão
sleep 300 & DONO_H=$!
AUTOPILOT_OWNER_PID=$DONO_H "$S" lock "$REPOL" issue-40 >/dev/null 2>&1
assert_rc "holds: dono vê a própria trava"  "$(AUTOPILOT_OWNER_PID=$DONO_H "$S" holds "$REPOL" issue-40 >/dev/null 2>&1; echo $?)" 0
sleep 300 & DONO_I=$!
assert_rc "holds: outro não segura"         "$(AUTOPILOT_OWNER_PID=$DONO_I "$S" holds "$REPOL" issue-40 >/dev/null 2>&1; echo $?)" 1
assert_rc "holds: trava livre não é de ninguém" "$(AUTOPILOT_OWNER_PID=$DONO_H "$S" holds "$REPOL" issue-41 >/dev/null 2>&1; echo $?)" 1
kill $DONO_H $DONO_I 2>/dev/null

# repo: owner/repo do origin, em https e ssh; outro host não é GitHub
RT="$(mktemp -d)"; (cd "$RT" && git init -q .)
SABS="$(cd "$(dirname "$S")" && pwd)/autopilot-state.sh"
rr() { git -C "$RT" remote remove origin 2>/dev/null; git -C "$RT" remote add origin "$1"; (cd "$RT" && "$SABS" repo 2>/dev/null); }
assert_eq "repo: https"           "$(rr https://github.com/dono/app.git)" "dono/app"
assert_eq "repo: https sem .git"  "$(rr https://github.com/dono/app)" "dono/app"
assert_eq "repo: ssh"             "$(rr git@github.com:dono/app.git)" "dono/app"
assert_eq "repo: gitlab não é github" "$(rr https://gitlab.com/a/b.git)" ""
rm -rf "$RT"

# --reset arquiva o estado anterior em vez de apagar o ledger
REPOR="teste/reset"
"$S" init --reset "$REPOR" '[{"n":1},{"n":2}]' >/dev/null
"$S" record "$REPOR" '{"issue":1,"status":"merged","pr":"http://x/1","cost_usd":1}'
"$S" init --reset "$REPOR" '[{"n":9}]' 2>/dev/null
ARQ="$(ls "$AUTOPILOT_STATE_DIR"/teste-reset.2*.json 2>/dev/null | head -1)"
assert_eq "reset: arquivou o estado anterior" "$([ -n "$ARQ" ] && jq -r '.ledger[0].n' "$ARQ")" "1"
assert_eq "reset: estado novo tem a fila nova" "$(jq -c '[.queue[].n]' "$("$S" path "$REPOR")")" "[9]"

# ready: aprovada esperando leitura humana; sai da fila, zera o breaker
"$S" init --reset "$REPOR" '[{"n":5},{"n":6}]' >/dev/null 2>&1
"$S" record "$REPOR" '{"issue":5,"status":"blocked","reason":"r","cost_usd":0}'
"$S" record "$REPOR" '{"issue":6,"status":"ready","pr":"http://x/6","cost_usd":2,"reason":"--needs-review"}'
assert_eq "ready: zera o breaker" "$("$S" failures "$REPOR")" "0"
SUMY="$("$S" summary "$REPOR")"
assert_contains "ready: summary conta" "$SUMY" "1 aguardando sua leitura"
assert_contains "ready: summary mostra o PR" "$SUMY" "#6	ready	http://x/6"

rm -rf "$AUTOPILOT_STATE_DIR"
finish
