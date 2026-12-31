# Passa um marcador pelo binário real, com o Claude e o gh falsos.
# uso: phase_with_marker <fase> <marcador> [sha]  -> JSON da fase em stdout
phase_with_marker() (
  T="$(mktemp -d "${TMPDIR:-/tmp}/marker.XXXXXX")" || exit 1
  trap 'rm -rf "$T"' EXIT
  C="$(cd "$(dirname "$0")" && pwd)"
  mkdir "$T/gh"
  printf '{"headRefOid":"%s","url":"https://github.com/o/r/pull/1"}\n' "${3:-}" > "$T/gh/pr_view"
  printf '{"number":1,"title":"t","body":"b","comments":[],"author":{"login":"maintainer"},"labels":[]}\n' > "$T/gh/issue_view"
  printf '{"permission":"write"}\n' > "$T/gh/api_repos%2F{owner}%2F{repo}%2Fcollaborators%2Fmaintainer%2Fpermission"
  printf '[{"url":"https://github.com/o/r/pull/1","headRefName":"issue-1-a","body":"","isCrossRepository":false}]\n' > "$T/gh/pr_list"
  for p in pulls%2F1%2Fcomments pulls%2F1%2Freviews issues%2F1%2Fcomments; do
    printf '[]\n' > "$T/gh/api_repos%2F{owner}%2F{repo}%2F$p"
  done
  export AUTOPILOT_STATE_DIR="$T/state" AUTOPILOT_USER_SETTINGS="$T/none" AUTOPILOT_MIN_FREE_MB=0 \
    AUTOPILOT_MEM_SAMPLE_S=0 AUTOPILOT_CLAUDE="$C/stub-claude.sh" AUTOPILOT_GH="$C/stub-gh.sh" \
    STUB_GH_DIR="$T/gh" STUB_RESULT="AUTOPILOT_RESULT: $2"
  case "$1" in
    review) set -- 1 review https://github.com/o/r/pull/1 1 ;;
    *) set -- 1 "$1" ;;
  esac
  "$C/bin/autopilot-run.sh" "$@"
)
