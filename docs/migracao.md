# Migração e proveniência

O Autopilot nasceu dentro de um repositório privado de dotfiles, com o controlador
em shell e Python. Este repositório começa com histórico limpo, porque o anterior
contém configurações pessoais e dados de projetos privados.

## Origem

| Linha | Commit | Conteúdo |
|---|---|---|
| `dotfiles-claude-code`, branch `feature/autopilot-codex` | `1844759` | controlador unificado, Codex e planejamento |
| `dotfiles-claude-code`, `main` remoto | `6e586ce` | fases só com plugins próprios e sem MCP (`9b2560e`) |
| `dotfiles-claude-code`, `main` local | `c544ed5` | já contido na branch do Codex |

A base é a união das duas primeiras. Nenhum checkout tinha as duas.

| Antes | Agora |
|---|---|
| `scripts/autopilot.py`, `autopilot_common.py` | `autopilot run` (`controller.rs`, `github.rs`) |
| `scripts/codex_provider.py`, `codex_planning.py` | `codex.rs`, `planning.rs` |
| `scripts/autopilot-run.sh` | `autopilot phase` (`claude.rs`, `mem.rs`) |
| `scripts/autopilot-state.sh`, `autopilot-lock.sh` | `autopilot state` (`state.rs`, `lock.rs`) |
| `scripts/autopilot-ci.sh`, `autopilot-merge.sh` | `autopilot ci`, `autopilot merge` |
| `scripts/autopilot-watch.sh` | `autopilot watch` |
| `scripts/install-autopilot-codex.sh` | `autopilot install codex` |
| `scripts/tests/` | `tests/contract/`, com dados sintéticos |

Ficaram de fora o conjunto de avaliação do crítico (casos de um projeto privado),
configurações pessoais, statuslines e planos antigos.

## O que continua igual

Caminho e schema do estado, formato das travas, nomes de fases, códigos de saída,
linhas JSON, variáveis de ambiente e prompts. Uma execução iniciada pelo
controlador antigo pode ser retomada pelo novo, e o contrário também.

Diferenças intencionais:

- Os prompts vêm do binário. `AUTOPILOT_REFS` ainda aponta para uma pasta.
- O tempo máximo de uma fase encerra também os processos que ela deixou abertos.
- O resgate de alterações antes da limpeza do worktree inclui arquivos binários.
- No Linux e no Windows, a memória disponível é a informada pelo sistema.

## Trocar uma instalação existente

1. Espere as execuções terminarem. `autopilot watch --once` mostra as ativas.
2. Rode `autopilot install all --dry-run`. Se `~/.claude` ou `~/.codex` já tiverem
   o Autopilot antigo, os destinos aparecem como ocupados.
3. Simule com o controlador novo, sem instalar nada:
   `autopilot run --provider claude --issue N --dry-run`.
4. Faça um piloto real com `--needs-review` numa issue de baixo risco, em cada
   harness.
5. Execute `autopilot install all --replace`. Se `~/.claude` for um checkout Git,
   os arquivos substituídos aparecem como modificados. Faça o commit da remoção
   ou da troca quando quiser.

Para voltar, use `autopilot uninstall all`. Os arquivos e links anteriores são
restaurados. O repositório antigo deve continuar existindo até o piloto terminar.
