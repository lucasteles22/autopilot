#!/bin/sh
# Testes de stub-gh.sh (usado pelos testes dos scripts que chamam o gh)
. "$(dirname "$0")/lib.sh"
G="$(cd "$(dirname "$0")" && pwd)/stub-gh.sh"
export STUB_GH_DIR="${TMPDIR:-/tmp}/stub-gh-test-$$"
trap 'rm -rf "$STUB_GH_DIR"' EXIT
mkdir -p "$STUB_GH_DIR"

printf 'completo\n' > "$STUB_GH_DIR/pr_view_42_--json_x"
assert_eq "chave completa" "$("$G" pr view 42 --json x)" "completo"

printf 'curto\n' > "$STUB_GH_DIR/pr_comment"
printf 'meio\n' > "$STUB_GH_DIR/pr_comment_7"
assert_eq "fallback para o prefixo mais longo" "$("$G" pr comment 7 --body "oi")" "meio"
assert_eq "fallback para pr_comment" "$("$G" pr comment 8 --body "oi")" "curto"

LONGO="$(printf 'x%.0s' $(seq 1 400))"
assert_eq "argumento gigante cai no prefixo" "$("$G" pr comment 8 --body "$LONGO")" "curto"
printf 'api\n' > "$STUB_GH_DIR/api_repos%2Fo%2Fr%2Fstatuses%2Fabc"
assert_eq "gh api com -f longo" "$("$G" api repos/o/r/statuses/abc -f "description=$LONGO")" "api"

"$G" nada existe >/dev/null 2>&1; assert_rc "sem arquivo => rc 1" "$?" 1

rm -f "$STUB_GH_DIR/calls.log"
"$G" pr comment 7 --body "linha1
linha2" >/dev/null
"$G" pr view 42 --json x >/dev/null
assert_eq "uma linha por chamada" "$(wc -l < "$STUB_GH_DIR/calls.log" | tr -d ' ')" "2"
assert_contains "quebra vira espaço" "$(head -1 "$STUB_GH_DIR/calls.log")" "linha1 linha2"

printf 'saida\n' > "$STUB_GH_DIR/pr_merge_9"; printf '4' > "$STUB_GH_DIR/pr_merge_9.rc"
printf 'conflito\n' > "$STUB_GH_DIR/pr_merge_9.err"
OUT="$("$G" pr merge 9 2>"$STUB_GH_DIR/e")"; RC=$?
assert_rc ".rc define a saída" "$RC" 4
assert_eq ".rc ainda imprime stdout" "$OUT" "saida"
assert_eq ".err vai para stderr" "$(cat "$STUB_GH_DIR/e")" "conflito"
printf '3' > "$STUB_GH_DIR/pr_edit.rc"
"$G" pr edit 1 >/dev/null; assert_rc ".rc sozinho existe" "$?" 3

printf 'a\nb\n' > "$STUB_GH_DIR/seq_1.seq"
assert_eq "seq 1ª" "$("$G" seq 1)" "a"
assert_eq "seq 2ª" "$("$G" seq 1)" "b"
assert_eq "seq repete a última" "$("$G" seq 1)" "b"

# sem colisão: a/b, a_b e "a b" vs "a" "b" são chaves distintas
printf 'barra\n' > "$STUB_GH_DIR/x_a%2Fb"
printf 'sublinhado\n' > "$STUB_GH_DIR/x_a%5Fb"
printf 'espaco\n' > "$STUB_GH_DIR/x_a%20b"
printf 'dois\n' > "$STUB_GH_DIR/x_a_b"
assert_eq "a/b" "$("$G" x a/b)" "barra"
assert_eq "a_b" "$("$G" x a_b)" "sublinhado"
assert_eq "\"a b\"" "$("$G" x "a b")" "espaco"
assert_eq "\"a\" \"b\"" "$("$G" x a b)" "dois"

# chamada de 1 argumento resolve a própria chave
printf 'um\n' > "$STUB_GH_DIR/version"
assert_eq "1 argumento" "$("$G" version)" "um"
"$G" inexistente >/dev/null 2>&1; assert_rc "1 argumento sem arquivo => rc 1" "$?" 1

# chave só com .err existe
printf 'so erro\n' > "$STUB_GH_DIR/auth_status.err"
"$G" auth status >/dev/null 2>&1; assert_rc "só .err existe (rc 0)" "$?" 0

# chave com acentos (multibyte) acima de 200 bytes não quebra
ACENTO="$(printf 'é%.0s' $(seq 1 150))"
assert_eq "chave multibyte longa cai no prefixo" "$("$G" pr comment 8 --body "$ACENTO")" "curto"

finish
