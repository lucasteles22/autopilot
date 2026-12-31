# Filtro de issues e comentários de terceiros (#8)

## Intenção

Em repositório público, qualquer pessoa escreve issues e comentários, e esse
texto chega a um modelo que executa comandos. O controlador passa a decidir,
antes de chamar o modelo, o que é confiável.

## Abordagens

1. **Só instrução nos prompts** (pedir ao modelo que ignore terceiros): pouco
   código, mas o texto continua chegando ao modelo. Não atende à issue.
2. **Controlador filtra e entrega um snapshot** (escolhida): um módulo
   `trust.rs` decide a confiança, monta o contexto já filtrado e os dois
   executores usam só esse contexto.
3. **Filtrar só a fila**: não cobre comentários nem mudanças depois do congelamento.

## Regras

- **Permissão de escrita**: `gh api repos/<repo>/collaborators/<login>/permission`
  com `permission` em `admin`, `maintain` ou `write`. HTTP 404 (bot ou conta que
  não é usuário) e autor ausente contam como sem permissão. Outra falha é
  "não confirmado".
- **Issue confiável**: o autor tem permissão de escrita; ou a label
  `autopilot-approved` está na issue, o último evento `labeled` dela é de quem
  tem permissão de escrita ("mantenedor" = `write` ou mais; triagem não basta),
  e não houve edição depois: nenhum evento `renamed`
  (`repos/<repo>/issues/<n>/events --paginate`) nem `lastEditedAt` do corpo
  (GraphQL) em horário maior ou igual ao da label. Empate no mesmo segundo
  recusa. Para reaprovar, remove-se e aplica-se a label de novo.
- O título e o corpo são lidos **antes** dos metadados de edição: uma edição no
  meio do caminho aparece nos metadados e recusa a issue.
- "Não confirmado" vale para qualquer consulta que falhe: permissão (inclusive do
  autor de um comentário), eventos ou GraphQL. Um comentário nunca é omitido em
  silêncio por falha de consulta.
- Não há cache entre avaliações; só dentro de uma montagem de fila ou contexto.

## Onde o controlador aplica

| Ponto | Não confiável | Não confirmado |
|---|---|---|
| Fila (`candidates`, também `--candidates` e `--dry-run`) | fica fora, com `#N fora da fila: <motivo>` em stderr (stdout segue JSON) | idem |
| `--issue N` (antes de `select_pr`, estado, worktree) | erro com o motivo e como aprovar | erro |
| Antes de despachar cada issue da fila congelada | ver abaixo | erro retomável, a issue fica na fila |
| Dentro de cada executor, a cada fase (inclui `autopilot phase`) | fase `blocked` com o motivo | erro retomável do laço |

O filtro de issues com responsável ou label excludente continua antes, para não
gastar consultas.

Perda de confiança no despacho da fila congelada:

- com `--issue N`: erro com o motivo, sem tocar em `pending` (nada é perdido);
- na fila, issue sem trabalho iniciado (sem `pending` e sem ser a `current`):
  registra `skipped` com o motivo;
- na fila, issue em andamento: registra `blocked` com os dados do `pending`
  (PR, custo, modelos, rodadas, correções; valores padrão se não há `pending`), o
  motivo e o caminho do `worktree`, que fica de pé.
  Isso vale também nos passos `ci` e `merge`, que não chamam modelo.

## Contexto entregue ao modelo

Vale o mesmo critério de permissão para todo comentário, mesmo em issue confiável.

- **Issue**: `number`, `title`, `body`, `comments` no formato de
  `gh issue view --json`, sem os comentários de terceiros. Para o Codex o JSON
  é igual ao de hoje quando nada é filtrado, então o `issue_version` de um
  planejamento em andamento não muda.
- **PR** (fases `review` e `fix`): comentários inline, reviews e comentários da
  conversa (REST, paginados), filtrados por `user.login`. Sem isso o texto de
  terceiros voltaria pelas threads, inclusive forjando um `**Veredito:`.
- **Arquivo de contexto**: os dois executores gravam o contexto em
  `<log>.context.json` e definem `AUTOPILOT_CONTEXT_FILE` no processo do modelo.
  `orchestrator.md` (passo 1 do Flow 1 e passos do Flow 4 que leem o PR) e
  `autopilot-reviewer.md` passam a dizer: com a variável, leia issue, reviews e
  comentários **só** desse arquivo; os comandos `gh` que leem issue, reviews e
  comentários valem apenas sem ela (os de checks, logs e estado do PR continuam) (uso manual). A mesma regra está em
  `autopilot-policy.md`, porque a cópia instalada do `orchestrator.md` pode estar
  desatualizada. Assim não há instruções opostas em nenhum harness.
- **Codex**: planejamento, implementação e revisão recebem o contexto filtrado no
  prompt, como hoje (a revisão sem as chamadas `gh api` atuais). A correção, que
  reaproveita o Flow 4, recebe também a variável, e o prompt cita o caminho do
  arquivo (para o caso de o sandbox filtrar o ambiente).
- **Claude**: o prompt da revisão usa título e corpo do contexto e cita o
  arquivo. As fases também negam `Bash(gh issue view:*)`.
- **Campos**: as threads vão como os objetos crus da API REST (`id`,
  `in_reply_to_id`, `pull_request_review_id`, `created_at`, `body`, `html_url`).
- **De onde vem o PR**: o controlador passa a URL para `review` e `fix`. O
  `autopilot phase <issue> fix` avulso procura o único PR aberto da issue
  (`gh pr list` + mesma regra de relação do controlador, sem PRs de fork). Sem PR ou com mais de
  um, a fase termina `blocked` sem chamar o modelo, para o Flow 4 nunca concluir
  "nada pendente" por falta de threads.

Limite declarado: nas fases do Claude e nas fases com escrita do Codex
(implementação e correção) o modelo tem shell; o
controlador tira todo caminho que o fluxo usava, mas não impede um `gh api`
espontâneo. O uso manual de `/orchestrator`, com humano presente, não muda.

## Fora do escopo

Adoção de PRs de terceiros que citam a issue; logs de CI, diff e conteúdo do
repositório; assinatura ou isolamento de rede das fases.

## Testes

Contrato com GitHub simulado (`tests/contract`) e unitários:

- autor sem escrita e sem label: fora de `--candidates` e `--dry-run`, motivo em stderr;
- label de mantenedor: entra; label de quem só tem triagem: não entra;
- título renomeado ou corpo editado depois da label: fica fora;
- `--issue` não confiável: nenhum evento de modelo e nenhum worktree;
- confiança perdida depois de congelar a fila: não despacha;
- falha na consulta de permissão: não processa;
- comentários e threads de terceiros ausentes do prompt (Codex) e do arquivo de contexto (Claude);
- autor com escrita segue sem label;
- reaprovação: label, edição (fora), label removida e reaplicada (volta);
- empate de horário entre label e edição recusa;
- `--resume` com issue em andamento que deixou de ser confiável: `blocked` com o
  PR preservado, sem modelo; issue não iniciada: `skipped`;
- falha na consulta no redespacho: erro retomável, issue mantida na fila;
- fase recusada dentro do executor (`autopilot phase`): `blocked`;
- `fix` do Claude e do Codex: arquivo de contexto com as threads confiáveis e
  sem as de terceiros, e a variável definida no processo do modelo.

Mais casos: `--issue N --resume` não confiável (erro, `pending` intacto),
`phase fix` sem PR único e a negação de `gh issue view`.

`SECURITY.md` é atualizado com a regra e o limite do `gh api` espontâneo.
`docs/uso.md` descreve a regra, inclusive que a label `autopilot-approved`
precisa ser criada no repositório. A mensagem de recusa diz como aprovar (criar a
label se preciso, aplicar; se o motivo for edição posterior, remover e
reaplicar).
