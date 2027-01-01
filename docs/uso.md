# Uso

Execute dentro do projeto. O `origin` do GitHub define o repositório. No Claude
Code use `/autopilot`, no Codex use `$autopilot`. No terminal, o equivalente é
`autopilot run --provider claude` ou `--provider codex`.

| Opções | Efeito |
|---|---|
| `--dry-run` | Simula a seleção sem criar estado, trava ou worktree. |
| `--issue 31 --dry-run` | Confere a issue e mostra o PR que seria adotado. |
| `--issue 31 --needs-review` | Processa uma issue e para antes do merge. |
| `--issue 31` | Processa a issue ou adota o PR existente, até o merge. |
| `--label bug --max 2` | Filtra uma fila nova e processa até duas issues. |
| `--resume --max 2` | Retoma a fila congelada, até mais duas issues. |
| `--issue 31 --resume` | Continua o estado individual da issue. |
| `--issue 31 --retry-planning` | Só no Codex: refaz um planejamento bloqueado, no mesmo worktree. |
| `--reset` | Arquiva o estado antigo e recomeça a seleção. |
| `--order labels` ou `score` | Escolhe como ordenar uma fila nova, acima do `.autopilot.json`. |

Issues com responsável ou com as labels `blocked`, `wontfix`, `question`, `epic`,
`duplicate` e `needs-human` ficam fora da fila. `needs-human-review` impede o
merge automático enquanto a label existir.

Numa fila nova pelo terminal no modo padrão (`score`), consulte `--candidates` e
envie as notas em JSON pela entrada padrão, como descreve o
[guia das entradas](../refs/autopilot-entry.md). Os assistentes fazem isso
sozinhos. No modo `labels` não há notas.

## Ordem da fila

Por padrão o assistente dá notas de ganho e esforço, e a fila sai por ganho sobre
esforço. Se o repositório já usa labels de prioridade e esforço, crie
`.autopilot.json` na raiz:

```json
{
  "order": "labels",
  "priority": {"P0": 1, "P1": 2, "P2": 3},
  "effort": {"effort:S": 1, "effort:M": 2, "effort:L": 3}
}
```

O número menor vem antes: mais prioritário ou menor esforço (de 1 a 1000000).
Labels diferentes podem ter o mesmo número, a caixa é ignorada e não há nomes
padrão. A fila sai por prioridade, depois esforço, depois número da issue. Como
no modo padrão, só entram as 200 issues abertas mais recentes.

| Na issue, em cada dimensão | Valor usado |
|---|---|
| labels mapeadas com o mesmo número | esse número |
| nenhuma label mapeada | maior número do mapa + 1 (vai para o fim) |
| labels mapeadas com números diferentes | o maior deles (o pior) |

`--dry-run` mostra, por candidata, os valores, as labels usadas e a regra
aplicada. `--candidates` imprime só `{"order": "labels"}`; para listar as
candidatas, acrescente `--order score`. Nesse modo nada é lido da entrada padrão.

Versione o arquivo: um worktree só o vê se ele estiver no commit. Arquivo
inválido interrompe a montagem da fila (código 3). Ele só vale para filas novas:
`--resume` conserva a ordem gravada e `--issue` não ordena. Os filtros de
elegibilidade não mudam.

## Quem pode entrar na fila

Só chega ao modelo o texto de quem o repositório confia. Uma issue é confiável
quando:

- o autor tem permissão de escrita (`write`, `maintain` ou `admin`; triagem não
  basta); ou
- ela tem a label `autopilot-approved`, aplicada por último por alguém com essa
  permissão, e o título e o corpo não foram editados desde então (edição no
  mesmo segundo da label também recusa).

A label precisa existir no repositório
(`gh label create autopilot-approved`). Depois de uma edição, reaprove: remova a
label e aplique de novo.

Os comentários da issue e do PR (inline, reviews e conversa) só entram no
contexto se o autor tiver permissão de escrita, mesmo em issue confiável. O
harness recebe esse contexto já filtrado.

A regra vale na fila, no `--issue`, antes de despachar cada issue congelada e em
cada fase, inclusive `autopilot phase`. Na fila, a issue recusada fica de fora e
o motivo sai em stderr como `#N fora da fila: ...` (o stdout segue em JSON). Com
`--issue`, o comando termina em erro e diz como aprovar. Se a confiança se perde
depois de a fila congelar, a issue não iniciada é pulada e a iniciada fica
`blocked`, com PR e worktree preservados. Se o GitHub não confirmar uma permissão
ou edição, nada é processado: na montagem da fila a issue fica fora; no
`--issue`, no despacho e nas fases é erro, e o que já está na fila continua lá.

Um planejamento do Codex em andamento guarda a versão do contexto filtrado. Se
havia comentário de terceiro na issue antes desta regra, ou se a permissão de
quem comentou mudar, o `--resume` para com "O contexto da aprovação mudou".
Preserve o que quiser do worktree e recomece com `--reset` (junto de `--issue N`
no estado individual).

Limite: nas fases em que o modelo tem shell, nada o impede de consultar o GitHub
por conta própria (`gh api`). O uso manual de `/orchestrator` não aplica o filtro.

`autopilot update` preserva um `orchestrator.md` que você editou. A cópia antiga
não traz a instrução do arquivo de contexto, mas a política que o Autopilot
anexa a cada fase de implementação e correção continua exigindo o uso dele.

## Quando algo para

- **Issue bloqueada**: o motivo aparece no resumo e o worktree é preservado.
  Inspecione os arquivos antes de limpar.
- **Erro do laço** (rede, limite de uso, memória): a issue continua pendente.
  Repita o comando com `--resume`.
- **Três bloqueios seguidos** encerram a fila.

Quando o próprio GitHub Actions informa que a falha é de infraestrutura (runner
sem comunicação, job não adquirido ou erro interno), o Autopilot repete sozinho os
jobs falhos uma única vez, sem chamar o modelo nem fazer push. Se a falha
continuar, a issue é bloqueada e o motivo diz os checks, a URL da execução e o
SHA. Confira o status do GitHub Actions, repita o job à mão e rode o comando
de novo com `--issue N`.

| Código | Significado |
|---|---|
| 0 | terminou, com ou sem issues bloqueadas |
| 2 | argumentos inválidos |
| 3 | erro retomável do laço |
| 65 | estado ilegível, ou fila pendente que pede `--resume` ou `--reset` |
| 66 | não há estado para retomar |
| 67 | estado de um schema incompatível |
| 69 | não foi possível confirmar o dono da trava |
| 75 | issue ou fila em uso por outra sessão |
| 128+N | interrompido pelo sinal N |

## Acompanhar

`autopilot watch` mostra o andamento ao vivo e notifica PRs, revisões e fins de
issue. `--once` imprime uma vez, `--no-notify` silencia. Os logs de cada fase ficam
em `~/.claude/state/autopilot/logs`.

## Custo por fase

`autopilot usage [dono/repo] [--issue N]` mostra, por issue, o custo, o tempo e
os tokens de cada fase e o que cada revisão e o CI detectaram. Sem `dono/repo`
vale o `origin`. Com `--issue N` saem só essa issue, os achados e os logs. Os
dados vêm do diário (`~/.claude/state/autopilot/usage`) e dos estados; a
confirmação de merge usa o `gh`. Cada consulta do relatório e do diário ao
GitHub tem limite de 15 s (`AUTOPILOT_DIARY_TIMEOUT`).

Limites:

- No Codex, um parecer recusado depois da resposta (push durante a revisão,
  comentário sem `path` ou `line`, plano sem tarefas) ainda pode aparecer no
  diário como válido.
- Um processo morto com SIGKILL não registra a chamada.
- No Claude, a revisão local é reconhecida pela descrição do subagente: precisa
  citar `review` ou `revis`, e pedidos de correção (`fix`, `apply`, `address`,
  `implement`, `corrig` antes disso, ou `fix` logo depois) ficam de fora. Uma
  descrição fora desse padrão pode ser contada errado ou não aparecer.
- O Codex não informa custo em USD. Custo desconhecido aparece como
  `indisponível` ou `(+N sem custo)`, nunca como zero.
- O Claude não separa planejamento e implementação, e o custo dos subagentes já
  está no da fase.
- CI verde, falha de infraestrutura e CI não alcançado não geram registro.
- `sem detalhe (ledger)` é custo do estado que o diário não detalha, como o
  anterior à existência dele.

Para comparar, olhe juntos o custo, o tempo e as detecções de cada fase. A média
considera só as entregues com algum custo conhecido, e o parêntese ao lado dela
diz quantas estão incompletas ou de fora. Issues bloqueadas e prontas não
confirmadas têm linha própria: uma média baixa com muitas delas não é economia.
Poucas issues, ou issues de tamanhos muito diferentes, não permitem conclusão.

Um experimento futuro (por exemplo, dispensar uma revisão) só deve valer com
todas estas condições:

- é opt-in;
- cobre mudança circunscrita, com critérios verificáveis e checks configurados;
- mantém a revisão independente do SHA no PR;
- não toca o fluxo arquitetural.

## Estado e travas

O estado fica em `~/.claude/state/autopilot`, também para o Codex. É isso que
permite começar com um harness e retomar com o outro, e que impede os dois de
trabalharem a mesma issue. A proteção vale para um computador. Comandos manuais e
outras máquinas não participam dela.

Uma trava de processo morto é retomada sozinha. Só force uma trava
(`autopilot state unlock <dono/repo> issue-N --force`) se tiver certeza de que não
há sessão viva.

## Configuração

| Variável | Padrão | Uso |
|---|---|---|
| `AUTOPILOT_DEV_MODEL` | `sonnet` | implementação e correção no Claude |
| `AUTOPILOT_REVIEW_MODEL` | `opus` | revisão no Claude |
| `AUTOPILOT_CRITIC_MODEL` | o da revisão | crítica de specs e planos no Claude |
| `AUTOPILOT_CODEX_DEV_MODEL`, `_CRITIC_MODEL`, `_REVIEW_MODEL` | o da CLI | modelos no Codex |
| `AUTOPILOT_PHASE_TIMEOUT` | `10800` | segundos por fase |
| `AUTOPILOT_REVIEW_TIMEOUT` | `1800` | segundos por revisão |
| `AUTOPILOT_MIN_FREE_MB` | `1500` | memória mínima para iniciar uma fase, `0` desliga |
| `AUTOPILOT_PLUGINS_DEV` | `superpowers@claude-plugins-official` | plugins ligados na implementação (Claude) |
| `AUTOPILOT_PLUGINS_REVIEW` | nenhum | plugins ligados na revisão (Claude) |
| `AUTOPILOT_REFS` | embutidas | pasta com rubricas alternativas |
| `AUTOPILOT_CLAUDE`, `AUTOPILOT_CODEX`, `AUTOPILOT_GH` | `claude`, `codex`, `gh` | executáveis |
| `AUTOPILOT_STATE_DIR` | `~/.claude/state/autopilot` | estado, igual para todas as sessões |
| `AUTOPILOT_HOME` | `~/.autopilot` | registro e backups do instalador |
| `AUTOPILOT_REPO` | `lucasteles22/autopilot` | origem do `update` |

As fases do Claude rodam sem servidores MCP e só com os plugins listados.

## Windows

O suporte é experimental. O código compila para Windows e a CI roda os testes
unitários, mas o fluxo completo ainda não foi exercitado nesse sistema.

- Use o instalador nativo do Claude Code. A versão do npm é um `.cmd`, que não
  aceita prompts com várias linhas.
- Os prompts das fases supõem ferramentas Unix, como as do Git Bash.
- `autopilot watch` não envia notificações.
- Os comandos `phase` e `state lock` avulsos precisam de `AUTOPILOT_OWNER_PID`.
