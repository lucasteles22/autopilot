# Falhas conhecidas de infraestrutura do CI no controlador (#5)

## Intenção

Um check vermelho hoje sempre despacha `fix`, e o modelo lê o log só para
decidir se deve repetir o job. Quando o próprio CI diz que a falha é de
infraestrutura, o controlador repete sozinho, sem chamar modelo e sem push.

Não objetivos: adivinhar infraestrutura a partir do log, repetir CI que não é
GitHub Actions, mudar a revisão ou o merge.

## Abordagens

1. **Regex nos logs**: cobre mais casos, mas o log contém a saída do código
   testado e um teste pode imitar a mensagem. Descartada.
2. **Sinais do próprio CI** (conclusão do check e anotações do check run)
   (escolhida): conjunto pequeno, explícito e conservador.
3. **Repetir todo vermelho uma vez**: simples, mas gasta CI em falha de código
   e não atende ao pedido de sinais explícitos.

## Reconhecimento

Um check falho é de infraestrutura só se for `CheckRun` do GitHub Actions
(`detailsUrl` = `https://github.com/<repo>/actions/runs/<run>/job/<job>`) e:

- conclusão `FAILURE` ou `STARTUP_FAILURE`, **com ao menos uma** anotação de
  nível `failure` (`repos/<repo>/check-runs/<job>/annotations`, todas as
  páginas) e **todas** elas sendo uma destas mensagens do GitHub, ancoradas no
  início:
  `The hosted runner: … lost communication with the server`,
  `The self-hosted runner: … lost communication with the server`,
  `The job was not acquired by Runner of type`,
  `GitHub Actions has encountered an internal error when running your job`.

Startup sem anotação (ex.: workflow inválido no próprio PR) vai para `fix`.

Todo o resto é ambíguo e vai para `fix`: `TIMED_OUT`, `CANCELLED`, `exit code`,
desligamento do runner, `StatusContext`, CI externo, anotação ilegível. A
repetição só acontece quando **todos** os checks falhos são de infraestrutura,
porque `gh run rerun --failed` repete todos os jobs falhos da execução.
Limitação aceita: numa matriz com `fail-fast`, os irmãos `CANCELLED` mandam o
conjunto para `fix`.

## Repetição

No passo `ci` do controlador, antes de `fix`. Cada execução falha é conferida
em `repos/<repo>/actions/runs/<run>`. O `run_attempt` do GitHub é a fonte de
verdade sobre "já foi repetida"; o registro local serve de auditoria e para
reconhecer a tentativa antiga ainda visível. Falha nessa leitura é erro do laço
(retomável). `head_sha` diferente do SHA do PR: ambíguo, `fix`.

Para cada execução, com registro `{sha, run, jobs, names, requested}`:

| Situação | Desfecho |
|---|---|
| job falho está no registro com `requested: true` | o GitHub ainda mostra a tentativa antiga: esperar |
| `run_attempt > 1`, sem registro e `status` diferente de `completed` | repetição feita à mão em curso: esperar |
| `run_attempt > 1` e job falho fora do registro, nos demais casos | persistente |
| `run_attempt == 1` e `status` diferente de `completed` | esperar |
| `run_attempt == 1` e `completed`, sem `requested` | repetir |

`run_attempt > 1` com job do registro sem `requested` (queda logo após o
comando) também é a tentativa antiga: esperar. Com várias execuções: se
**qualquer** uma é persistente, bloqueia sem repetir nenhuma; senão repete as
que pedem repetição; senão espera. A espera usa `AUTOPILOT_CI_POLL_S` e dura no
máximo `AUTOPILOT_CI_TIMEOUT`; estourou, bloqueia dizendo que a execução não
concluiu ou que o GitHub não mostrou nova tentativa. Um check visto em curso ou
um pedido aceito renova o prazo.

Ao repetir: grava o registro em `pending.reruns` com `requested: false`, roda
`gh run rerun <run> --failed --repo <repo>`, grava `requested: true` e comenta no PR
`autopilot: rerun de infraestrutura — <checks> (run <id>)` (melhor esforço; é o
marcador que a fase `fix` já respeita, por check e por PR). Depois volta a
esperar o CI. Se o comando falha:

- recusa definitiva (`HTTP 403` ou "cannot be rerun", salvo se o erro cita
  `rate limit`): bloqueia com o erro;
- qualquer outra falha: erro do laço. Na retomada, `run_attempt == 1` com
  `requested: false` prova que nada foi repetido e o comando pode ir de novo;
  `run_attempt > 1` mostra que foi, e não há segunda repetição. Se a releitura
  da execução também falha, a mensagem mantém o erro original do comando.

## Aceite do CI sem falhas

Depois de uma repetição, o resumo do PR pode omitir o check por instantes e
parecer verde ou vazio. Antes de aceitar `green` ou `none`, o controlador lê cada
execução registrada no SHA atual (`requested` ou não) e cada uma que já esperou
nesta rodada, mesmo sem registro:

| Execução | Desfecho |
|---|---|
| `completed` com `success`, `neutral` ou `skipped` | aceita |
| `completed`, `run_attempt == 1`, sem `requested`, resumo `green` | aceita: nada foi repetido |
| `status` diferente de `completed` | esperar; no prazo, "não concluiu" |
| `requested` e ainda `run_attempt == 1` | esperar; no prazo, "não mostrou nova tentativa" |
| qualquer outra conclusão | esperar; no prazo, bloqueia como falha persistente |

A espera é a mesma da repetição. Se o resumo fica vermelho, vale a tabela
anterior. A saída de `autopilot ci` não muda. Limitação aceita: uma repetição
feita à mão não é gravada, e uma retomada no meio dela não a reconhece.
Também: se outra execução é repetida na mesma volta em que há uma manual em
curso, a manual só passa a ser acompanhada na próxima leitura vermelha.

`state.rs` passa a preservar `reruns` em `set_pending` e em `record` (ledger).

O motivo de parada diz checks, execução (URL), SHA e o que fazer: conferir o
status do GitHub Actions, repetir o job à mão e rodar `--issue N`.

## Encaminhamento à fase `fix`

O contexto filtrado da fase (`AUTOPILOT_CONTEXT_FILE`) ganha `ci`: para cada
check falho (até 10), `name`, `conclusion`, `url`, `run_attempt`, `annotations` (até 20, com até 500
caracteres cada) e `log` (o fim de
`gh run view <run> --job <job> --log-failed --repo <repo>`, até 60 linhas e
4000 caracteres). O que não puder ser lido fica vazio. Vale para Claude e
Codex, inclusive no `autopilot phase … fix` avulso, e em retomadas, porque é
coletado no despacho. O Flow 4 do orchestrator passa a citar a chave e a
tratá-la como dado, sem repetir execução com `run_attempt > 1`.

A revisão e o merge não mudam: continuam amarrados ao SHA.

## Testes

Unidade para o reconhecimento das mensagens. Contrato com `gh` e modelos
falsos: repetição sem modelo nem push, com a tentativa no ledger; persistência;
`run_attempt = 2` sem estado local (bloqueia, sem rerun); execução ainda não
concluída; recusa do rerun (definitiva e transitória); retomada sem segunda
repetição; check repetido omitido do resumo, sozinho, com outros e na retomada;
repetição feita à mão em curso; duas execuções repetidas juntas; `head_sha` divergente, mistura de infraestrutura com código,
`STARTUP_FAILURE` sem anotação, falha de código e timeout seguindo para `fix`
com nome e log.
