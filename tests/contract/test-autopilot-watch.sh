#!/bin/sh
# Testes de autopilot-watch.sh
. "$(dirname "$0")/lib.sh"
T="$(cd "$(dirname "$0")" && pwd)"
W="$T/bin/autopilot-watch.sh"
quando() { date -r "$1" "+$2" 2>/dev/null || date -d "@$1" "+$2"; } # epoch, formato (BSD ou GNU)
B="${TMPDIR:-/tmp}/autopilot-watch-test-$$"
WPID=''
trap '[ -n "$WPID" ] && kill "$WPID" 2>/dev/null; rm -rf "$B"' EXIT
export AUTOPILOT_STATE_DIR="$B/state"
export AUTOPILOT_WATCH_INTERVAL=1 AUTOPILOT_WATCH_STALL_S=300
SF="$AUTOPILOT_STATE_DIR/dono-app-issue-7.json"
LOGS="$AUTOPILOT_STATE_DIR/logs/app"

PATH="$B/bin:$PATH"

novo() {
  # Todos os instantes simulados deste caso usam o mesmo segundo de referência.
  referencia="$(date +%s)"
  rm -rf "$B"
  mkdir -p "$LOGS" "$AUTOPILOT_STATE_DIR/locks/dono-app/issue-7"
  # pmset/sysctl falsos: o sono da máquina de verdade não entra nos testes.
  mkdir -p "$B/bin"; : > "$B/pmset.log"; : > "$B/pmset.calls"; echo 0 > "$B/acordou"
  printf '#!/bin/sh\necho x >> "%s/pmset.calls"\ncat "%s/pmset.log"\n' "$B" "$B" > "$B/bin/pmset"
  printf '#!/bin/sh\necho "{ sec = $(cat "%s/acordou"), usec = 1 } Sat Dec 26 20:29:52 2026"\n' "$B" > "$B/bin/sysctl"
  chmod +x "$B/bin/pmset" "$B/bin/sysctl"
  # Dono vivo: este próprio teste.
  printf '%s\t%s\tsid\tdesde\n' "$$" "$(ps -o lstart= -p $$)" > "$AUTOPILOT_STATE_DIR/locks/dono-app/issue-7/owner"
}
# estado <fase|null> [pending] [ledger]
estado() {
  jq -cn --arg p "$1" --argjson pend "${2:-null}" --argjson l "${3:-[]}" \
    '{schema:2, repo:"dono/app@issue-7", started_at:"2026-12-26T10:00:00Z", queue:[{n:7}],
      current:(if $p == "null" then null else {n:7, phase:$p} end), pending:$pend, ledger:$l}' > "$SF.tmp"
  mv "$SF.tmp" "$SF"
}
atras() { # segundos, arquivo: põe o mtime no passado
  touch -t "$(quando "$((referencia - $1))" %Y%m%d%H%M.%S)" "$2"
}
bash_ev() { jq -cn --arg c "$1" '{type:"assistant", message:{content:[{type:"tool_use", name:"Bash", input:{command:$c}}]}}'; }
critico() { jq -cn --arg p "$1" '{type:"assistant", message:{content:[{type:"tool_use", name:"Agent", input:{subagent_type:"autopilot-critic", description:"x", prompt:$p}}]}}'; }
fim() { jq -cn --arg r "$1" '{type:"result", subtype:"success", result:$r}'; }
foto() { OUT="$(sh "$W" --once 2>&1)"; RC=$?; }

# --- uso e vazio -------------------------------------------------------------
novo
OUT="$(sh "$W" --xyz 2>&1)"; assert_rc "opção desconhecida => 64" "$?" 64
foto
assert_rc "sem estado => rc 0" "$RC" 0
assert_contains "sem estado => nada em andamento" "$OUT" "nada em andamento"

novo; estado null null '[{"n":7,"status":"merged","pr":"u","at":"t"}]'; foto
assert_contains "issue já registrada não aparece" "$OUT" "nada em andamento"

# --- fases -------------------------------------------------------------------
novo; estado deliver; atras 130 "$SF"
{ critico "MODE: spec
ROUND: 2/3"; } > "$LOGS/issue-7-deliver.log"
foto
assert_contains "mostra issue e fase" "$OUT" "#7 deliver"
assert_contains "mostra a rodada do crítico" "$OUT" "crítico spec r2"
assert_contains "mostra o tempo da fase" "$OUT" "2m1"

novo; estado deliver; atras 10 "$SF"
printf '%s\n' '{"type":"item.started","item":{"type":"command_execution","command":"git push"}}' > "$LOGS/issue-7-deliver-123.log"
foto
assert_contains "mostra atividade do Codex no log com timestamp" "$OUT" "push"

# marco => comando
marco() { # nome, comando, esperado
  novo; estado deliver; atras 5 "$SF"; bash_ev "$2" > "$LOGS/issue-7-deliver.log"; foto
  assert_contains "$1" "$OUT" "$3"
}
marco "marco: PR"        "cd x && gh pr create --draft=false" "abrindo o PR"
marco "marco: push"      "/usr/bin/git push -u origin b"      "push"
marco "marco: commit"    "/usr/bin/git commit -qm x"          "commit"
marco "marco: testes"    "bundle exec rspec spec/a"           "testes"
marco "marco: worktree"  "git worktree add .claude/worktrees/issue-7-x -b issue-7-x" "worktree criado"
marco "marco: diff"      "rtk proxy gh pr diff 9"             "lendo o diff"
marco "marco: review via variável" "R=repos/a/b
gh api \$R/pulls/9/reviews --input \$D/p.json" "publicando a review"
marco "marco: status do revisor" "gh api \$R/statuses/\$S -f state=failure -f context=autopilot/review" "publicando a review"
marco "texto dentro de heredoc não é marco" "cat > nota.md <<'EOT'
depois rode gh pr create
EOT
echo ok" "trabalhando"
marco "comando depois do heredoc conta" "cat > b.md <<'EOT'
texto
EOT
gh pr create --body-file b.md" "abrindo o PR"

# ferramenta de subagente não é marco da fase
novo; estado deliver; atras 5 "$SF"
{ critico "MODE: plan
ROUND: 1/3"; bash_ev "git push" | jq -c '.parent_tool_use_id="abc"'; } > "$LOGS/issue-7-deliver.log"
foto; assert_contains "evento de subagente é ignorado" "$OUT" "crítico plan r1"

# última linha cortada no meio da escrita
novo; estado deliver; atras 5 "$SF"
{ bash_ev "git push"; printf '{"type":"assistant","mess'; } > "$LOGS/issue-7-deliver.log"
foto; assert_contains "linha parcial não derruba a leitura" "$OUT" "push"

# review: rodada, custo e veredito já no log
P='{"issue":7,"pr":"https://github.com/dono/app/pull/9","cost_usd":4.126,"step":"review","review_round":2,"fix_count":1,"review":[],"models":{"dev":"m"}}'
novo; estado review "$P"; atras 60 "$SF"
bash_ev "gh pr diff 9" > "$LOGS/issue-7-review-r2.log"; foto
assert_contains "review mostra a rodada" "$OUT" "#7 review r2"
assert_contains "mostra o custo acumulado" "$OUT" 'US$ 4.13'
fim 'texto
AUTOPILOT_RESULT: {"status":"ok","verdict":"REVISE","sha":"s","blocking":2}' >> "$LOGS/issue-7-review-r2.log"; foto
assert_contains "log terminado mostra o veredito" "$OUT" "terminou: REVISE (2 bloqueante(s))"

novo; estado deliver; atras 9 "$SF"; fim 'sem marcador' > "$LOGS/issue-7-deliver.log"; foto
assert_contains "log terminado sem marcador" "$OUT" "terminou"

# log mais velho que o estado é da rodada anterior
novo; estado fix "$P"; fim 'x' > "$LOGS/issue-7-fix-1.log"; atras 100 "$LOGS/issue-7-fix-1.log"; foto
assert_contains "fix numera a correção corrente" "$OUT" "#7 fix 2"
assert_contains "log velho não vale para a fase nova" "$OUT" "iniciando"
assert_not_contains "log velho não vira terminou" "$OUT" "terminou"

novo; estado ci "$P"; foto
assert_contains "ci não depende de log" "$OUT" "aguardando os checks"
novo; estado merge "$P"; foto
assert_contains "merge não depende de log" "$OUT" "#7 merge"

# o diretório de logs tem o nome da pasta do clone, não o do repo
novo; estado deliver; atras 5 "$SF"; mkdir -p "$AUTOPILOT_STATE_DIR/logs/outra-pasta"
bash_ev "git push" > "$AUTOPILOT_STATE_DIR/logs/outra-pasta/issue-7-deliver.log"; foto
assert_contains "acha o log em pasta de outro nome" "$OUT" "push"
fim x > "$LOGS/issue-7-deliver.log"; atras 100 "$LOGS/issue-7-deliver.log"; foto
assert_contains "log velho na pasta do repo não esconde o corrente" "$OUT" "push"
bash_ev "git commit" > "$LOGS/issue-7-deliver.log"; atras 2 "$LOGS/issue-7-deliver.log"; foto
assert_contains "com os dois correntes, vale o da pasta do repo" "$OUT" "commit"

# --- travamento e sessão morta ----------------------------------------------
novo; estado deliver; atras 900 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
atras 400 "$LOGS/issue-7-deliver.log"; foto
assert_contains "log parado avisa" "$OUT" "SEM ATIVIDADE há 6m"
atras 100 "$LOGS/issue-7-deliver.log"; foto
assert_not_contains "silêncio curto não avisa" "$OUT" "SEM ATIVIDADE"

sleep 0 & MORTO=$!; wait "$MORTO"
printf '%s\tx\ty\tz\n' "$MORTO" > "$AUTOPILOT_STATE_DIR/locks/dono-app/issue-7/owner"; foto
assert_contains "sessão morta aparece como parada" "$OUT" "PARADA"
printf '%s\tWed Jan  1 01:02:03 2020\ty\tz\n' "$$" > "$AUTOPILOT_STATE_DIR/locks/dono-app/issue-7/owner"; foto
assert_contains "pid reusado por outro processo é parada" "$OUT" "PARADA"
# A trava guarda o horário no idioma de quem travou; o watch pode ter outro.
for lc in C pt_BR.UTF-8; do
  printf '%s\t%s\ty\tz\n' "$$" "$(LC_ALL=$lc ps -o lstart= -p $$)" > "$AUTOPILOT_STATE_DIR/locks/dono-app/issue-7/owner"
  OUT="$(LC_ALL=en_US.UTF-8 sh "$W" --once 2>&1)"
  assert_not_contains "trava escrita em $lc continua viva" "$OUT" "PARADA"
done
rm -rf "$AUTOPILOT_STATE_DIR/locks"; foto
assert_contains "sem trava também é parada" "$OUT" "PARADA"

# --- Mac dormindo -------------------------------------------------------------
energia() { # segundos atrás, tipo, texto: uma linha como a do `pmset -g log`
  printf '%s %-20s\t%s\n' "$(quando "$((referencia - $1))" '%Y-%m-%d %H:%M:%S %z')" "$2" "$3" >> "$B/pmset.log"
}
acordou() { echo "$((referencia - $1))" > "$B/acordou"; }

novo; estado deliver; atras 3600 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
energia 3000 Sleep "Entering Sleep state due to 'Maintenance Sleep'"
energia 2900 "Wake Requests" "[process=x request=Maintenance]"
energia 1200 DarkWake "DarkWake from Deep Idle"
energia 1100 Sleep "Entering Sleep state"
energia 600 Wake "Wake from Deep Idle"
acordou 600; foto
assert_contains "o sono sai do tempo da fase" "$OUT" "· 21m4"
assert_contains "e aparece à parte, sem as janelas acordadas" "$OUT" "(+38m2"

novo; estado deliver; atras 600 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
energia 1000 Sleep x; energia 300 Wake x; acordou 300; foto
assert_contains "só conta o sono depois do início da fase" "$OUT" "(+5m00s dormindo)"

novo; estado deliver; atras 1200 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
energia 900 Sleep x; acordou 200; foto
assert_contains "sono sem Wake no registro fecha no kern.waketime" "$OUT" "(+11m40s dormindo)"

novo; estado deliver; atras 1200 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
(export TZ=UTC; energia 900 Sleep x); (export TZ=Asia/Tokyo; energia 600 Wake x); acordou 600; foto
assert_contains "respeita o fuso de cada linha" "$OUT" "(+5m00s dormindo)"

novo; estado deliver; atras 1500 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
atras 1000 "$LOGS/issue-7-deliver.log"; energia 990 Sleep x; energia 30 Wake x; acordou 30; foto
assert_not_contains "log parado durante o sono não é travamento" "$OUT" "SEM ATIVIDADE"

novo; estado deliver; atras 100 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
energia 900 Sleep x; energia 200 Wake x; acordou 200; foto
assert_not_contains "sem sono na fase, nada a mais na linha" "$OUT" "dormindo"
assert_eq "e o pmset (3 s) nem é chamado" "$(wc -l < "$B/pmset.calls" | tr -d ' ')" "0"

novo; estado deliver; atras 1200 "$SF"; bash_ev "git push" > "$LOGS/issue-7-deliver.log"
energia 900 Sleep x; energia 600 Wake x; acordou 600
# A tela existe antes do laço: sem o arquivo, o grep não conta e a espera acaba na hora.
: > "$B/tela"
sh "$W" --no-notify > "$B/tela" 2>&1 & WPID=$!
i=0; while [ "$i" -lt 50 ] && [ "$(grep -c dormindo "$B/tela" 2>/dev/null)" -lt 3 ]; do sleep 0.2; i=$((i + 1)); done
assert_eq "ao vivo, pmset roda uma vez por despertar" "$(grep -c dormindo "$B/tela") $(wc -l < "$B/pmset.calls" | tr -d ' ')" "3 1"
kill "$WPID"; wait "$WPID" 2>/dev/null; WPID=''

# --- robustez ----------------------------------------------------------------
novo; estado deliver; mv "$SF" "$AUTOPILOT_STATE_DIR/dono-app-issue-7.20261226T174710Z.json"; foto
assert_contains "estado arquivado é ignorado" "$OUT" "nada em andamento"
novo; echo '[{"n":1}]' > "$AUTOPILOT_STATE_DIR/amostra.json"; echo '{"x":1}' > "$AUTOPILOT_STATE_DIR/outro.json"; foto
assert_eq "JSON que não é estado é ignorado" "$OUT" "nada em andamento"
novo; echo '{quebrado' > "$SF"; foto
assert_rc "estado ilegível não derruba" "$RC" 0
assert_contains "estado ilegível é dito" "$OUT" "ilegível"

# --- notificações ------------------------------------------------------------
cat_notif() { cat "$B/notif" 2>/dev/null; }
espera() { # agulha no arquivo de notificações, até 10 s
  i=0; while [ "$i" -lt 50 ]; do case "$(cat_notif)" in *"$1"*) return 0 ;; esac; sleep 0.2; i=$((i + 1)); done; return 1
}
espera_tela() { i=0; while [ "$i" -lt 50 ]; do grep -q "$1" "$B/tela" 2>/dev/null && return 0; sleep 0.2; i=$((i + 1)); done; return 1; }
novo
printf '#!/bin/sh\nprintf "%%s|%%s\\n" "$1" "$2" >> "%s/notif"\n' "$B" > "$B/notifica"; chmod +x "$B/notifica"
export AUTOPILOT_WATCH_NOTIFY="$B/notifica"
estado deliver null '[{"n":3,"status":"merged","pr":"velho","at":"t0"}]'
sh "$W" > "$B/tela" 2>&1 & WPID=$!
espera_tela "#7 deliver"
assert_eq "o que já existia não notifica" "$(cat_notif)" ""

P1='{"issue":7,"pr":"https://github.com/dono/app/pull/9","cost_usd":1,"step":"ci","review_round":1,"fix_count":0,"review":[],"models":{"dev":"m"}}'
estado ci "$P1"; espera "PR aberto"
assert_contains "notifica PR aberto" "$(cat_notif)" "#7: PR aberto https://github.com/dono/app/pull/9"

P2="$(printf '%s' "$P1" | jq -c '.review=[{round:1,verdict:"REVISE",sha:"s1",blocking:2}]')"
estado fix "$P2"; espera "REVISE"
assert_contains "notifica o veredito" "$(cat_notif)" "#7: revisor REVISE na rodada 1 (2 bloqueante(s))"

estado null null '[{"n":7,"status":"blocked","pr":null,"reason":"falta \"x\"\u001b[31m\ne $(y)","at":"t1"}]'; espera "bloqueada"
assert_contains "notifica bloqueio com motivo, sem caractere de controle" "$(cat_notif)" '#7: bloqueada: falta "x" [31m e $(y)'
estado null null '[{"n":7,"status":"merged","pr":"https://p/9","at":"t2"}]'; espera "mergeada"
assert_contains "notifica merge" "$(cat_notif)" "#7: mergeada https://p/9"
estado null null '[{"n":7,"status":"ready","pr":"https://p/9","reason":"r","at":"t3"}]'; espera "sua leitura"
sleep 2
assert_eq "cada evento notifica uma vez só" "$(cat_notif | wc -l | tr -d ' ')" "5"
kill "$WPID"; wait "$WPID" 2>/dev/null; WPID=''
assert_contains "eventos ficam listados na tela" "$(cat "$B/tela")" "#7: mergeada"

# PR adotado (sem deliver) não é "aberto" agora
novo; printf '#!/bin/sh\necho "$2" >> "%s/notif"\n' "$B" > "$B/notifica"; chmod +x "$B/notifica"
sh "$W" > "$B/tela" 2>&1 & WPID=$!
espera_tela "nada em andamento"
estado ci "$(printf '%s' "$P1" | jq -c 'del(.models)')"; espera_tela "#7 ci"; sleep 1
assert_eq "PR adotado não notifica abertura" "$(cat_notif)" ""
kill "$WPID"; wait "$WPID" 2>/dev/null; WPID=''

# --no-notify
novo; printf '#!/bin/sh\necho x >> "%s/notif"\n' "$B" > "$B/notifica"; chmod +x "$B/notifica"
sh "$W" --no-notify > "$B/tela" 2>&1 & WPID=$!
espera_tela "nada em andamento"
estado ci "$P1"; espera_tela "PR aberto"
assert_eq "--no-notify só lista na tela" "$(cat_notif)" ""
kill "$WPID"; wait "$WPID" 2>/dev/null; WPID=''

finish
