# Asserções mínimas para testes em sh. Sem dependências.
FAILED=0

assert_eq() { # nome, obtido, esperado
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FALHA %s\n  esperado: [%s]\n  obtido:   [%s]\n' "$1" "$3" "$2" >&2; FAILED=1; fi
}

assert_contains() { # nome, palheiro, agulha
  case "$2" in
    *"$3"*) printf 'ok   %s\n' "$1" ;;
    *) printf 'FALHA %s\n  esperava conter: [%s]\n  em: [%s]\n' "$1" "$3" "$2" >&2; FAILED=1 ;;
  esac
}

assert_not_contains() { # nome, palheiro, agulha
  case "$2" in
    *"$3"*) printf 'FALHA %s\n  não devia conter: [%s]\n' "$1" "$3" >&2; FAILED=1 ;;
    *) printf 'ok   %s\n' "$1" ;;
  esac
}

assert_rc() { # nome, obtido, esperado
  if [ "$2" -eq "$3" ]; then printf 'ok   %s (rc=%s)\n' "$1" "$2"
  else printf 'FALHA %s\n  rc esperado: %s\n  rc obtido:   %s\n' "$1" "$3" "$2" >&2; FAILED=1; fi
}

finish() {
  if [ "$FAILED" -eq 0 ]; then printf '\nTODOS OS TESTES PASSARAM\n'; exit 0
  else printf '\nHOUVE FALHAS\n' >&2; exit 1; fi
}
