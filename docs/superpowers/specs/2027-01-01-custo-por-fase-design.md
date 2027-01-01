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
  estado e logs, não muda o schema 2 e não perde tentativas.
- B. Só relatar, a partir de logs e estado. Sem escrita nova, mas perde tentativas
  sobrescritas, não tem duração do Claude e não separa issues por repositório.
- C. Linhas por fase no ledger do schema 2. Muda o formato compartilhado com
  versões antigas, e o arquivo é arquivado no `--reset`.

## Design

### Diário

Arquivo `<estado>/usage/<slug(dono/repo)>.jsonl` (sem o sufixo `@issue-N`), só
acrescentado, uma linha por registro. Gravar é melhor esforço: uma falha vira
aviso em stderr e nunca muda o resultado da fase. Nada vai para stdout.

- `kind: "call"`: `id` (único), `at`, `issue`, `phase` (`deliver`, `fix`,
  `review`), `stage`, `provider`, `model`, `duration_s`, `result`, `cost_usd`
  (`null` = indisponível), `tokens` `{input, cached, output}` ou `null`, `log`,
  e, quando há parecer, `findings` (linhas) e `blocking`.
- `stage`: `critic` e `local-review` nas chamadas do Codex com esses papéis; no
  resto, o nome da fase. `input` inclui os tokens em cache.
- `result`: veredito (`APPROVED`, `REVISE`, `REJECT`), `ok`, `blocked`, `error`
  (processo falhou, estourou o tempo, limite de uso, sem resposta) ou
  `interrupted`.
- `subagents` (só Claude, fases `deliver` e `fix`): crítico (`autopilot-critic`)
  e revisão local (subagente cuja descrição casa com `review|revis` e não com
  `fix|apply|address|implement|corrig`), com `duration_ms` e `tokens_total` do
  `task_notification` (ou `null`), veredito e achados do crítico, e o texto do
  parecer da revisão local (até 4000 caracteres). O custo deles já está na
  chamada pai: nunca é somado de novo.
- `kind: "ci"`: `id`, `at`, `issue`, `sha`, `failed` (nomes dos checks), gravado
  quando a triagem do CI decide corrigir.

Claude: custo é `total_cost_usd` e tokens são a soma de `modelUsage`; sem evento
`result` (morte, timeout), ambos `null`. Codex: tokens somam os `turn.completed`
do trecho acrescentado pela chamada, custo `null`.

Sem contagem dupla: só uma chamada real a um modelo grava linha. Retomada que
reaproveita artefato em disco não chama o modelo. Uma fase refeita é uma nova
tentativa, paga de novo, e conta. Registros com o mesmo `id` contam uma vez; CI
com o mesmo `issue` e `sha` conta uma vez.

### Relatório

`autopilot usage [<dono/repo>] [--issue N]` (repositório padrão: o do `origin`).
Só lê. Sai 64 em argumento inválido.

- Por issue: situação no ledger (entregue se alguma linha, em qualquer estado do
  repositório, inclusive arquivado e `--issue`, for `merged`; senão a última;
  sem linha, em andamento) e uma linha por `stage` e provedor: chamadas, duração
  somada, contagem por resultado, tokens, custo. Subagentes aparecem abaixo,
  marcados como incluídos na fase, com custo indisponível.
- Custo com parte desconhecida aparece como `US$ X (+N sem custo)`; sem nada
  conhecido, `indisponível`. Nunca `0` no lugar de desconhecido.
- Totais: custo conhecido de todas as chamadas; por issue entregue, a média do
  custo conhecido (todas as tentativas, inclusive bloqueadas) das entregues; e à
  parte o custo das não entregues.
- Detecções por issue: revisão local (vereditos e bloqueantes do Codex; no
  Claude, número de pareceres, sem contagem), CI (checks falhos por SHA) e
  revisão no PR (rodada, veredito, bloqueantes, SHA, vindos de `review` do ledger
  ou do pendente). `--issue N` filtra e mostra também os textos dos achados e o
  caminho do log.
- Issues do ledger anteriores ao diário: listadas à parte, com o custo do ledger
  (indisponível no Codex), sem detalhe por fase, com revisão local e CI como `sem
  registro`. Ficam fora das médias.

### Experimento

Nenhum caminho curto nesta entrega: faltam os dados que o justificariam.
`docs/uso.md` registra como ler a comparação e as condições de um experimento
futuro (opt-in, mudança circunscrita com critérios verificáveis e checks
configurados, revisão independente do SHA no PR mantida, fluxo arquitetural
intacto). O fluxo padrão não muda.

## Fora de escopo

Implementar o caminho curto; importar logs antigos; tabela de preços para o
Codex; mudar o schema 2, o `summary` ou o `watch`.

## Testes

- Unitários: extração de tokens/custo de logs Claude e Codex sintéticos, com e
  sem evento final; subagentes; agregação (indisponível, média por entregue,
  bloqueadas, `id` repetido, ledger anterior ao diário).
- Fluxo (`test-workflow.py`), nos dois harnesses: após uma entrega, `usage` mostra
  as fases; retomada do Codex não duplica chamadas em cache; tentativa bloqueada
  entra no total; CI vermelho aparece nas detecções.
