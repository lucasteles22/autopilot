#!/bin/sh
# Testes de autopilot-merge.sh (gh falso + repositório git temporário)
. "$(dirname "$0")/lib.sh"
T="$(cd "$(dirname "$0")" && pwd)"
S="$T/bin/autopilot-merge.sh"
BASE="${TMPDIR:-/tmp}/autopilot-merge-test-$$"
export AUTOPILOT_GH="$T/stub-gh.sh"
export AUTOPILOT_CI_POLL_S=0
export STUB_GH_DIR="$BASE/gh"
export AUTOPILOT_RESCUE_DIR="$BASE/rescue"
trap 'rm -rf "$BASE"' EXIT

VIEW="pr_view_42_--json_state,isDraft,headRefOid,headRefName,mergeable,statusCheckRollup,url"
MERGEABLE="pr_view_42_--json_mergeable"
STATE="pr_view_42_--json_state,headRefOid"
RECHECK="pr_view_42_--json_headRefOid,statusCheckRollup"
REPO="repo_view_--json_squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed"
ISSUE="issue_view_7_--json_state"
URL="https://github.com/o/r/pull/42"

# CI falso: AUTOPILOT_CI aponta para um script que imprime $FAKE_CI_OUT e sai com $FAKE_CI_RC
cat > "$BASE.ci" <<'EOS'
#!/bin/sh
printf '%s\n' "$FAKE_CI_OUT"; exit "${FAKE_CI_RC:-0}"
EOS
chmod 755 "$BASE.ci"
trap 'rm -rf "$BASE" "$BASE.ci"' EXIT
export AUTOPILOT_CI="$BASE.ci"

novo() {
  rm -rf "$BASE"; mkdir -p "$STUB_GH_DIR"
  FAKE_CI_OUT='{"sha":"abc123","ci":"green","failed":[]}'; FAKE_CI_RC=0
  export FAKE_CI_OUT FAKE_CI_RC
  ISSUE_STATE=CLOSED; CWD=
}
sc() { printf '{"__typename":"StatusContext","context":"%s","state":"%s"}' "$1" "$2"; }
# view <state> <mergeable> <rollup> [draft] [sha] [branch]
view() {
  jq -cn --arg st "$1" --arg m "$2" --argjson r "$3" --argjson d "${4:-false}" \
    --arg sha "${5:-abc123}" --arg br "${6:-feat/x}" --arg u "$URL" \
    '{state:$st,isDraft:$d,headRefOid:$sha,headRefName:$br,mergeable:$m,statusCheckRollup:$r,url:$u}' > "$STUB_GH_DIR/$VIEW"
  jq -c '{headRefOid,statusCheckRollup}' "$STUB_GH_DIR/$VIEW" > "$STUB_GH_DIR/$RECHECK"
}
OKROLL="[$(sc autopilot/review SUCCESS)]"
# tudo pronto para um merge feliz (squash permitido, PR vira MERGED)
feliz() {
  view OPEN MERGEABLE "$OKROLL"
  printf '{"squashMergeAllowed":true,"mergeCommitAllowed":true,"rebaseMergeAllowed":true}' > "$STUB_GH_DIR/$REPO"
  printf '{"state":"MERGED","headRefOid":"abc123"}' > "$STUB_GH_DIR/$STATE"
  printf '{"state":"%s"}' "$ISSUE_STATE" > "$STUB_GH_DIR/$ISSUE"
  : > "$STUB_GH_DIR/pr_merge_42"; : > "$STUB_GH_DIR/issue_close_7"
}
roda() { OUT="$(cd "${CWD:-$BASE}" 2>/dev/null && "$S" 42 7 2>"$BASE/err")"; RC=$?; CALLS="$(cat "$STUB_GH_DIR/calls.log" 2>/dev/null)"; }
campo() { printf '%s' "$OUT" | jq -r "$1"; }
sem_merge() { case "$CALLS" in *"pr merge"*) echo "mergeou" ;; *) echo "nao-mergeou" ;; esac; }

novo; feliz; mkdir -p "$BASE"
roda
assert_rc "caminho feliz => rc 0" "$RC" 0
assert_eq "status merged" "$(campo .status)" "merged"
assert_eq "devolve url" "$(campo .pr)" "$URL"
assert_eq "devolve sha" "$(campo .sha)" "abc123"
assert_contains "usa squash" "$CALLS" "pr merge 42 --squash"
assert_contains "não apaga branch" "$CALLS" "--delete-branch=false"
assert_contains "trava no sha revisado" "$CALLS" "--match-head-commit abc123"

novo; feliz; view OPEN MERGEABLE "[]"
roda
assert_rc "sem autopilot/review => rc 5" "$RC" 5
assert_eq "sem autopilot/review => stale" "$(campo .status)" "stale"
assert_eq "sem autopilot/review => não mergeou" "$(sem_merge)" "nao-mergeou"

# aprovação num SHA antigo: o rollup do SHA novo não tem o status
novo; feliz; view OPEN MERGEABLE "[$(sc ci/x SUCCESS)]" false newsha999
roda
assert_rc "aprovação em SHA antigo (rollup novo sem status) => rc 5" "$RC" 5
assert_eq "SHA antigo => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz; view OPEN MERGEABLE "[$(sc autopilot/review FAILURE)]"
roda
assert_rc "autopilot/review failure => rc 5" "$RC" 5
assert_eq "failure => não mergeou" "$(sem_merge)" "nao-mergeou"

# push durante a espera do CI: o CI devolve outro sha
novo; feliz; FAKE_CI_OUT='{"sha":"outro999","ci":"green","failed":[]}'
roda
assert_rc "sha do CI diferente do aprovado => rc 5" "$RC" 5
assert_eq "sha mudou => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz; view OPEN CONFLICTING "$OKROLL"
roda
assert_rc "CONFLICTING => rc 4" "$RC" 4
assert_eq "CONFLICTING => conflict" "$(campo .status)" "conflict"
assert_eq "CONFLICTING => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz; view OPEN UNKNOWN "$OKROLL"
printf '{"mergeable":"UNKNOWN"}\n{"mergeable":"MERGEABLE"}\n' > "$STUB_GH_DIR/$MERGEABLE.seq"
roda
assert_rc "UNKNOWN depois MERGEABLE => rc 0" "$RC" 0
assert_eq "UNKNOWN depois MERGEABLE => merged" "$(campo .status)" "merged"

novo; feliz; view OPEN UNKNOWN "$OKROLL"
printf '{"mergeable":"UNKNOWN"}\n' > "$STUB_GH_DIR/$MERGEABLE"
roda
assert_rc "UNKNOWN para sempre => rc 2" "$RC" 2
assert_eq "UNKNOWN para sempre => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz
printf '{"squashMergeAllowed":false,"mergeCommitAllowed":true,"rebaseMergeAllowed":true}' > "$STUB_GH_DIR/$REPO"
roda
assert_contains "squash proibido => --merge" "$CALLS" "pr merge 42 --merge"

novo; feliz
printf '{"squashMergeAllowed":false,"mergeCommitAllowed":false,"rebaseMergeAllowed":true}' > "$STUB_GH_DIR/$REPO"
roda
assert_contains "só rebase => --rebase" "$CALLS" "pr merge 42 --rebase"

novo; feliz; printf '{"state":"OPEN","headRefOid":"abc123"}' > "$STUB_GH_DIR/$STATE"
roda
assert_rc "após merge, state OPEN => rc 2" "$RC" 2
assert_eq "state OPEN => blocked" "$(campo .status)" "blocked"

novo; feliz; ISSUE_STATE=OPEN; feliz
roda
assert_contains "issue ainda OPEN => fecha" "$CALLS" "issue close 7"
assert_contains "comentário de fechamento" "$CALLS" "Closed via $URL"

novo; feliz
roda
case "$CALLS" in *"issue close"*) assert_eq "issue já fechada não é fechada de novo" "fechou" "nao" ;; *) assert_eq "issue já fechada não é fechada de novo" "nao" "nao" ;; esac

novo; feliz; FAKE_CI_OUT='{"sha":"abc123","ci":"red","failed":["build"]}'; FAKE_CI_RC=2
roda
assert_rc "CI vermelho => rc 2" "$RC" 2
assert_eq "CI vermelho => blocked" "$(campo .status)" "blocked"
assert_eq "CI vermelho => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz; FAKE_CI_OUT=''; FAKE_CI_RC=3
roda
assert_rc "CI com erro (timeout) => rc 3" "$RC" 3

novo; feliz; view OPEN MERGEABLE "$OKROLL" true
roda
assert_rc "PR draft => rc 2" "$RC" 2
assert_eq "draft => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz; view CLOSED MERGEABLE "$OKROLL"
roda
assert_rc "PR fechado => rc 2" "$RC" 2

novo; mkdir -p "$BASE"
roda
assert_rc "gh falha => rc 3" "$RC" 3

"$S" >/dev/null 2>&1; assert_rc "sem argumento => 64" "$?" 64

# --- limpeza com worktree real ---
# real: configura o PR para o sha real da branch feat/x (head aprovado == head mergeado)
real() {
  REAL="$(git -C "$BASE/main" rev-parse feat/x)"
  feliz; view OPEN MERGEABLE "$OKROLL" false "$REAL"
  FAKE_CI_OUT="{\"sha\":\"$REAL\",\"ci\":\"green\",\"failed\":[]}"; export FAKE_CI_OUT
  printf '{"state":"MERGED","headRefOid":"%s"}' "$REAL" > "$STUB_GH_DIR/$STATE"
}
repo() { # cria $BASE/main com um worktree para a branch feat/x em $BASE/wt
  mkdir -p "$BASE/main" && cd "$BASE/main" || exit 1
  git init -q -b main . && git config user.email t@t && git config user.name t
  echo a > a.txt && git add a.txt && git commit -qm init
  git worktree add -q -b feat/x "$BASE/wt"
  cd "$T"
}

novo; repo; real
echo sujo > "$BASE/wt/novo.txt"; echo mod >> "$BASE/wt/a.txt"
CWD="$BASE/main" roda
assert_rc "worktree sujo => rc 0" "$RC" 0
RES="$(campo .rescue)"
case "$RES" in "$BASE/rescue/orchestrator-issue-7-"*) assert_eq "rescue não nulo" "ok" "ok" ;; *) assert_eq "rescue não nulo" "$RES" "$BASE/rescue/orchestrator-issue-7-*" ;; esac
[ -d "$RES" ] && assert_eq "diretório de rescue criado" ok ok || assert_eq "diretório de rescue criado" "ausente" ok
[ -f "$RES/uncommitted.patch" ] && [ -f "$RES/untracked.tar.gz" ] && assert_eq "patch e tar criados" ok ok || assert_eq "patch e tar criados" "faltam" ok
assert_eq "worktree removido" "$([ -d "$BASE/wt" ] && echo existe || echo removido)" "removido"
assert_eq "branch apagada" "$(git -C "$BASE/main" branch --list feat/x)" ""

novo; repo; real
CWD="$BASE/wt" roda
assert_rc "rodando de dentro do worktree => rc 0" "$RC" 0
assert_eq "worktree limpo => rescue nulo" "$(campo .rescue)" "null"
assert_eq "worktree limpo removido" "$([ -d "$BASE/wt" ] && echo existe || echo removido)" "removido"
assert_eq "branch apagada (limpo)" "$(git -C "$BASE/main" branch --list feat/x)" ""

# --- merge recusado pelo gh ---
novo; feliz; printf '{"state":"OPEN","headRefOid":"abc123"}' > "$STUB_GH_DIR/$STATE"
echo 1 > "$STUB_GH_DIR/pr_merge_42.rc"; echo "protected branch: review required" > "$STUB_GH_DIR/pr_merge_42.err"
roda
assert_rc "merge recusado, head igual => rc 2" "$RC" 2
assert_eq "merge recusado => blocked" "$(campo .status)" "blocked"
assert_contains "reason traz o stderr do gh" "$(campo .reason)" "review required"

novo; feliz; printf '{"state":"OPEN","headRefOid":"novo999"}' > "$STUB_GH_DIR/$STATE"
echo 1 > "$STUB_GH_DIR/pr_merge_42.rc"
roda
assert_rc "merge recusado, head mudou => rc 5" "$RC" 5
assert_eq "head mudou => stale" "$(campo .status)" "stale"

novo; feliz; ISSUE_STATE=OPEN; feliz; echo 1 > "$STUB_GH_DIR/pr_merge_42.rc"
roda
assert_rc "gh falhou mas PR MERGED => rc 0" "$RC" 0
assert_eq "gh falhou mas MERGED => merged" "$(campo .status)" "merged"
assert_contains "gh falhou mas MERGED => fecha a issue" "$CALLS" "issue close 7"

# aprovação some entre o CI e o merge (reconferência)
novo; feliz
printf '%s\n%s\n' "$(cat "$STUB_GH_DIR/$RECHECK")" '{"headRefOid":"abc123","statusCheckRollup":[]}' > "$STUB_GH_DIR/$RECHECK.seq"
sed -n 1p "$STUB_GH_DIR/$RECHECK.seq" > /dev/null
printf '%s\n' '{"headRefOid":"abc123","statusCheckRollup":[]}' > "$STUB_GH_DIR/$RECHECK.seq"
roda
assert_rc "aprovação some antes do merge => rc 5" "$RC" 5
assert_eq "aprovação some => não mergeou" "$(sem_merge)" "nao-mergeou"

novo; feliz
printf '%s\n' '{"headRefOid":"outro999","statusCheckRollup":[{"__typename":"StatusContext","context":"autopilot/review","state":"SUCCESS"}]}' > "$STUB_GH_DIR/$RECHECK.seq"
roda
assert_rc "SHA muda antes do merge => rc 5" "$RC" 5
assert_eq "SHA muda => não mergeou" "$(sem_merge)" "nao-mergeou"

# branch local à frente do head mergeado não é apagada
novo; repo; real
echo x > "$BASE/wt/extra.txt"; git -C "$BASE/wt" add extra.txt; git -C "$BASE/wt" commit -qm extra
CWD="$BASE/main" roda
assert_rc "branch à frente => rc 0" "$RC" 0
assert_eq "branch à frente é mantida" "$(git -C "$BASE/main" branch --list feat/x | tr -d ' ')" "feat/x"
assert_contains "aviso no reason" "$(campo .reason)" "mantida"

# repo principal sumiu: limpeza pulada, rc 0 mantido

novo; feliz; mkdir -p "$BASE/vazio"; git -C "$BASE/vazio" init -q
CWD="$BASE/vazio" roda
assert_rc "sem worktree/branch => rc 0" "$RC" 0
assert_eq "sem worktree => reason nulo" "$(campo .reason)" "null"

finish
