---
name: autopilot
description: Executa o fluxo de desenvolvimento por issue ou fila no GitHub com Codex, CI, revisão independente e merge. Use quando o usuário invocar o Autopilot para executar, retomar ou simular uma fila.
---

# Autopilot

Execute o comando abaixo a partir do projeto do usuário, com os argumentos
fornecidos a `$autopilot`.

    {{AUTOPILOT}} run --provider codex

O controlador precisa de acesso aos processos locais, ao estado e ao GitHub.
Se o ambiente exigir autorização para isso, use os mecanismos de aprovação
do ambiente. Preserve o diretório de estado compartilhado. Somente no Codex,
`--issue N --retry-planning` inicia nova tentativa após um bloqueio de
planejamento, reaproveitando o worktree e o parecer anterior. Você pode
combinar com `--needs-review` ou simular com `--dry-run`.

{{GUIDE}}
