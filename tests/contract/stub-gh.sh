#!/bin/sh
# gh falso, para testar os scripts que leem o GitHub (AUTOPILOT_GH=stub-gh.sh).
#
# Responde por CHAVE, lendo arquivos em $STUB_GH_DIR:
#   chave = argumentos unidos por `_`; DENTRO de cada argumento aplica-se
#           percent-encoding (sem colisão): `%`->%25  `_`->%5F  `/`->%2F
#           espaço->%20  quebra de linha->%0A. Assim `a/b` e `a_b` são chaves
#           diferentes, e `"a b"` difere de `"a" "b"`.
#           ex.: gh pr view 42 --json headRefOid,statusCheckRollup
#                => pr_view_42_--json_headRefOid,statusCheckRollup
#   FALLBACK: se não existir arquivo para a chave completa (ou ela passar de
#           200 bytes — limite de nome de arquivo), tenta prefixos cada
#           vez menores da lista de argumentos (os N primeiros, de N-1 até 2;
#           chamada de 1 argumento só tenta a própria chave)
#           e usa o mais longo que existir. Assim `gh pr comment 7 --body
#           "<texto longo>"` cai em `pr_comment_7` ou `pr_comment`.
#   Arquivos da chave escolhida (qualquer um — inclusive só .err — basta
#   para ela "existir"):
#   <chave>      — o conteúdo vai para stdout
#   <chave>.seq  — tem prioridade sobre <chave>: cada chamada devolve a
#                  próxima linha ainda não usada (a última se repete quando
#                  acabam), para simular checks que terminam com o tempo. O
#                  contador fica em <chave>.seq.n
#   <chave>.err  — conteúdo vai para stderr
#   <chave>.rc   — código de saída (depois de imprimir stdout/stderr)
#   nenhuma chave existe => rc 1 (simula `gh` falhando)
# Cada chamada é gravada em $STUB_GH_DIR/calls.log: UMA linha por chamada
# (quebras de linha dentro de argumentos viram espaços).
D="${STUB_GH_DIR:?STUB_GH_DIR não definido}"
printf '%s\n' "$*" | tr '\n' ' ' | sed 's/ $//' >> "$D/calls.log"
printf '\n' >> "$D/calls.log"

existe() { [ -f "$D/$1" ] || [ -f "$D/$1.seq" ] || [ -f "$D/$1.rc" ] || [ -f "$D/$1.err" ]; }

SOH="$(printf '\001')"
codifica() { # percent-encoding de um argumento
  printf '%s' "$1" | tr '\n' '\001' \
    | sed -e 's/%/%25/g' -e 's/_/%5F/g' -e 's|/|%2F|g' -e 's/ /%20/g' -e "s/$SOH/%0A/g"
}

N=$#
MIN=2; [ "$N" -lt 2 ] && MIN="$N"
KEY=''
while [ "$N" -ge 1 ] && [ "$N" -ge "$MIN" ]; do
  KEY=''; i=0
  for a in "$@"; do
    i=$((i + 1)); [ "$i" -gt "$N" ] && break
    a="$(codifica "$a")"
    KEY="${KEY:+${KEY}_}$a"
  done
  if [ "$(printf '%s' "$KEY" | wc -c | tr -d ' ')" -le 200 ] && existe "$KEY"; then break; fi
  KEY=''; N=$((N - 1))
done
[ -n "$KEY" ] || exit 1

if [ -f "$D/$KEY.seq" ]; then
  C=0; [ -f "$D/$KEY.seq.n" ] && C="$(cat "$D/$KEY.seq.n")"
  C=$((C + 1)); printf '%s' "$C" > "$D/$KEY.seq.n"
  TOTAL="$(wc -l < "$D/$KEY.seq" | tr -d ' ')"
  [ "$C" -gt "$TOTAL" ] && C="$TOTAL"
  sed -n "${C}p" "$D/$KEY.seq"
elif [ -f "$D/$KEY" ]; then
  cat "$D/$KEY"
fi
[ -f "$D/$KEY.err" ] && cat "$D/$KEY.err" >&2
if [ -f "$D/$KEY.rc" ]; then exit "$(cat "$D/$KEY.rc")"; fi
exit 0
