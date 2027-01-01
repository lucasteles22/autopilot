# Custo por fase e comparação das revisões (#6)

## Intenção

Saber quanto custa cada etapa, no Claude e no Codex, e o que a revisão local
acrescenta ao CI e à revisão no PR, antes de mudar o fluxo padrão.

## Critérios (da issue)

1. Resumo local por issue e fase: provedor, chamadas, duração, resultado, tokens e
   custo quando existirem, com o indisponível identificado.
2. Totais incluem tentativas bloqueadas e dão o custo conhecido por issue
   entregue, sem contar a mesma tentativa duas vezes após retomada.
3. Comparar o que a revisão local, o CI e a revisão no PR detectaram.
4. Qualquer experimento de redução de etapas é opt-in, limitado, e preserva a
   revisão do SHA no PR e o fluxo arquitetural.

## O que o código comprova

- O ledger guarda custo e vereditos por issue, não por fase. No Codex o custo é
  sempre 0 (indisponível).
- `issue-N-deliver.log` e `-review-rN.log` do Claude são sobrescritos em um novo
  despacho. O custo de uma fase parada por limite de uso não entra no ledger.
  Logo, relatar só a partir de logs e ledger perde tentativas.
- O evento `result` do Claude traz `total_cost_usd` e `modelUsage` (inclui
  subagentes). Subagentes (crítico, revisão local) emitem `task_notification` com
  tokens totais e duração, sem custo.
- O `turn.completed` do Codex traz tokens, sem custo. Cada chamada (`ask`) é um
  processo, que acrescenta ao log da fase.

## Abordagens

- **A. Diário de chamadas (escolhida).** Ao fim de cada chamada, o controlador lê o
  trecho de log que ela produziu e acrescenta uma linha a um JSONL. Aproveita
  estado e logs, não muda o schema 2 e mantém tentativas refeitas.
  Limite: a linha é gravada ao fim da chamada, então `SIGKILL` ou queda da máquina
  no meio dela não deixam registro.
- B. Só relatar, a partir de logs e estado. Sem escrita nova, mas perde tentativas
  sobrescritas, não tem duração do Claude e não separa issues por repositório.
- C. Linhas por fase no ledger do schema 2. Muda o formato compartilhado com
  versões antigas, e o arquivo é arquivado no `--reset`.

## Design

### Diário

Arquivo `<estado>/usage/<slug(dono/repo)>.jsonl` (sem o sufixo `@issue-N`), só
acrescentado, uma linha por registro. Gravar é melhor esforço: uma falha vira
aviso em stderr e nunca muda o resultado da fase. Nada vai para stdout. Cada linha
é uma única escrita em modo de acréscimo, porque a fila e um `--issue` podem gravar
no mesmo arquivo. O relatório pula linha ilegível e informa quantas pulou.

- `kind: "call"`: `id` (único), `at`, `issue`, `phase` (`deliver`, `fix`,
  `review`), `stage`, `provider`, `model`, `duration_s`, `result`, `cost_usd`
  (`null` = indisponível), `tokens` `{input, cached, output}` ou `null`, `log`,
  e, quando há parecer, `findings` (linhas) e `blocking`. Mais dois campos de
  conciliação: `run` e `counted`.
- `run`: identidade do estado que despachou a chamada, `{key, started_at}` (os
  campos `repo` e `started_at` do arquivo de estado, que acompanham o arquivamento).
  `null` em `autopilot phase` avulso, que não tem ledger.
- `counted`: `true` quando o custo voltou ao controlador na linha da fase, inclusive
  em bloqueio (código diferente de 0, sem marcador, sem resposta, timeout); `false`
  quando a chamada terminou em erro do laço ou interrupção (429, sinal, falha ao
  consultar o GitHub). Não se deduz de `result`.
- `stage`: no Codex, `planning` (escopo, spec e plano: papel `dev` sem escrita),
  `implement` (papel `dev` com escrita na fase `deliver`), `critic`,
  `local-review`, `fix` e `review`. No Claude, `deliver`, `fix` e `review`:
  planejamento e implementação acontecem na mesma sessão e não são separáveis, e o
  relatório diz isso. `input` dos tokens inclui leitura e criação de cache;
  `cached` é só a leitura.
- `result`, na primeira regra que valer: `interrupted`; `error` (processo saiu com
  código diferente de 0, estourou o tempo, limite de uso, morreu sem resposta);
  veredito (`APPROVED`, `REVISE`, `REJECT`); `blocked` (a fase respondeu e o
  resultado é bloqueio, inclusive sem `AUTOPILOT_RESULT`); `ok`.
- `subagents` (só Claude, fases `deliver` e `fix`): crítico (`autopilot-critic`)
  e revisão local, com `duration_ms` e `tokens_total` do
  `task_notification` (ou `null`), veredito e achados do crítico, e o texto do
  parecer da revisão local (até 16000 caracteres, marcado quando cortado; vem do
  `summary` do `task_notification` ou do `tool_result`, como em `critic_rounds`).
  `subagent_type == autopilot-critic` é testado antes da descrição. O custo deles já está na
  chamada pai: nunca é somado de novo.
  Um subagente é revisão local se a descrição contém `re-review` ou começa com
  `review`/`revis`; ou, fora desses casos, contém `review|revis` e não contém
  `fix|apply|address|implement|corrig`. Assim "Re-review Task 1 fix round 1" e
  "Review the fix commit" entram, e "Fix final review findings" e "Final-review fix
  wave" ficam fora.
- Chamadas `review` guardam também `pr`, `sha` e os achados da revisão no PR: a
  seção `### Achados` do corpo da review. No Codex ela vem da própria resposta. No
  Claude o controlador lê, depois da chamada, a review publicada naquele SHA
  (`gh api .../reviews`, só leitura, melhor esforço): entre as paginadas daquele SHA com `### Achados` no corpo, a mais recente
  publicada depois do início da chamada, para não herdar a da rodada anterior. Sem
  ela, o relatório diz
  `achados indisponíveis` e mostra a URL do PR.
- `kind: "ci"`: `id`, `at`, `issue`, `sha`, `failed` (nomes dos checks), gravado
  quando a triagem do CI decide corrigir. CI verde, falha de infraestrutura e CI não
  alcançado não geram registro, e o relatório diz isso na seção de detecções.

Claude: custo é `total_cost_usd` e tokens são a soma de `modelUsage`; sem evento
`result` (morte, timeout), ambos `null`. Codex: tokens somam os `turn.completed`
do trecho acrescentado pela chamada, custo `null`.

Sem contagem dupla: só uma chamada real a um modelo grava linha. Retomada que
reaproveita artefato em disco não chama o modelo. Uma fase refeita é uma nova
tentativa, paga de novo, e conta. Registros com o mesmo `id` contam uma vez; CI
com o mesmo `issue` e `sha` conta uma vez.

### Relatório

`autopilot usage [<dono/repo>] [--issue N]` (repositório padrão: o do `origin`).
Não grava nada. Sai 64 em argumento inválido.

- Fontes: o diário e todos os estados do repositório (atual, arquivados e
  `--issue`), com as linhas do ledger e o `pending`.
- Situação por issue: `entregue` se alguma linha do ledger for `merged`. Para issue
  sem `merged` mas com PR (caso comum de `ready`, mergeado à mão), consulta
  `gh pr view <url> --json state`: `MERGED` conta como entregue. Se continuar
  aberto, fechado ou a consulta falhar, vale a última linha (uma `skipped` só vale
  quando não há outra); `ready` aparece como
  `pronta (merge não confirmado)`, categoria própria, nem entregue nem não
  entregue. Sem linha, `em andamento`.
- Por issue, uma linha por `stage` e provedor: chamadas, duração somada, contagem
  por resultado, tokens, custo. Subagentes aparecem abaixo, marcados como incluídos
  na fase, com custo indisponível.
- Custo com parte desconhecida aparece como `US$ X (+N sem custo)`; sem nada
  conhecido, `indisponível`. Nunca `0` no lugar de desconhecido.
- Tentativas anteriores ao diário: a conciliação é por estado, sem janelas de
  tempo. A fila de um estado não repete issue, então cada par (estado, issue) tem no
  máximo um custo: o da linha do ledger ou, sem ela, o do `pending`. Comparam-se com
  ele os registros da mesma issue, com `run` igual ao estado e `counted`. Se o custo
  do estado for maior que a soma deles, a diferença entra uma vez como
  `sem detalhe (ledger)`; se não for, nada é somado. Registros `counted: false` ou
  de outro `run` nunca abatem. Par com modelo no ledger ou `pending` e sem nenhum
  registro do seu `run` marca a issue como parcial, se ela tiver registros de
  outros, só quando o par não tem custo ou usou Codex.
  Limite: se o laço parar entre receber o custo e gravá-lo (queda, resultado
  inválido), o registro fica e o ledger não o tem; a diferença de uma tentativa
  anterior ao diário no mesmo estado pode então sair menor.
- Totais: custo conhecido das issues com registro no diário; média por issue entregue = custo conhecido das
  entregues (todas as tentativas, inclusive bloqueadas) dividido pelo número de
  entregues que têm algum custo conhecido, informando quantas delas têm custo
  parcial e quantas entregues ficaram de fora por não ter custo nenhum; à parte, o
  custo das prontas não confirmadas e o das não entregues.
- Issues só do ledger, sem nenhum registro: listadas à parte, com o custo do ledger
  (indisponível quando rodou modelo e o ledger não tem custo; com Codex e custo,
  o valor conta um desconhecido), com revisão local e CI como `sem registro`. Ficam fora
  das médias e dos totais do diário e têm subtotal próprio.
- Detecções por issue: revisão local (vereditos e bloqueantes no Codex; no Claude,
  número de pareceres, sem contagem), CI (checks falhos por SHA) e revisão no PR
  (rodada, veredito, bloqueantes, SHA, do `review` do ledger ou pendente). `--issue
  N` filtra e mostra também os textos dos achados das três fontes e o caminho do
  log.

### Experimento

Nenhum caminho curto nesta entrega: faltam os dados que o justificariam.
`docs/uso.md` registra como ler a comparação e as condições de um experimento
futuro (opt-in, mudança circunscrita com critérios verificáveis e checks
configurados, revisão independente do SHA no PR mantida, fluxo arquitetural
intacto). O fluxo padrão não muda.

## Fora de escopo

Implementar o caminho curto; importar logs antigos; tabela de preços para o
Codex; mudar o schema 2, o `summary` ou o `watch`.

## Notas de implementação

- No Codex a chamada grava a linha dentro de `ask`, com o `result` decidido pelo
  processo e pela resposta (`VERDICT:`, `verdict`/`status` do JSON ou da linha
  `AUTOPILOT_RESULT`).
- Issue só com registros `run: null` aparece como `avulsa`, não `em andamento`.
- Diferença de conciliação abaixo de US$ 0,005 é ignorada.

## Testes

- Falha ao gravar o diário não muda o resultado da fase; resultado `interrupted`;
  saída 64 em argumento inválido.

- Unitários: extração de tokens e custo de logs Claude e Codex sintéticos, com e
  sem evento final; regra de descrição dos subagentes com os exemplos acima;
  agregação (indisponível, média misturando entrega Claude e Codex, bloqueadas,
  `id` repetido, linha ilegível, issue que atravessa a atualização, ledger
  arquivado e de estado `--issue`); conciliação: fase Claude com código diferente
  de 0 e `total_cost_usd` conta uma vez, 429 com custo conta uma vez, fila parada
  com `pending` e concluída por `--issue` (o `--resume` posterior não dobra), estado
  com `pending` arquivado por `--reset`.
- Fluxo (`test-workflow.py`), nos dois harnesses: após uma entrega, `usage` mostra
  as fases, com `planning` e `implement` separados no Codex e os achados da revisão
  no PR; uma issue `ready` aparece como não confirmada e vira entregue quando o PR
  está mergeado; limite de uso (429) fica registrado; retomada do Codex não duplica chamadas em cache; tentativa bloqueada
  entra no total; CI vermelho aparece nas detecções.
