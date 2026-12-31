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

- conclusão `FAILURE`: há anotações de nível `failure`
  (`repos/<repo>/check-runs/<job>/annotations`) e **todas** são uma destas
  mensagens do GitHub, ancoradas no início:
  `The hosted runner: … lost communication with the server`,
  `The self-hosted runner: … lost communication with the server`,
  `The job was not acquired by Runner of type`,
  `GitHub Actions has encountered an internal error when running your job`;
- conclusão `STARTUP_FAILURE`: nenhuma anotação `failure` fora dessa lista
  (pode não haver nenhuma). A política já trata startup como infraestrutura.

Todo o resto é ambíguo e vai para `fix`: `TIMED_OUT`, `CANCELLED`, `exit code`,
desligamento do runner, `StatusContext`, CI externo, anotação ilegível. A
repetição só acontece quando **todos** os checks falhos são de infraestrutura,
porque `gh run rerun --failed` repete todos os jobs falhos da execução.

## Repetição

No passo `ci` do controlador, antes de `fix`:

- A execução é conferida em `repos/<repo>/actions/runs/<run>`: `head_sha` tem
  de ser o SHA do PR (senão é ambíguo). `run_attempt > 1` significa que já foi
  repetida: não repete (vale mesmo sem estado local).
- A tentativa (`{sha, run, jobs}`) entra em `pending.reruns` **antes** de
  `gh run rerun <run> --failed`, e vai para o ledger ao encerrar. Uma queda no
  meio nunca gera segunda repetição.
- Depois o controlador comenta no PR
  `autopilot: rerun de infraestrutura — <checks> (run <id>)` (melhor esforço;
  é o marcador que a fase `fix` já respeita) e volta a esperar o CI.
- Falha com os mesmos ids de job registrados é o GitHub ainda mostrando a
  tentativa antiga: espera, até `AUTOPILOT_CI_TIMEOUT`, e então bloqueia.
- Job novo falhando por infraestrutura na mesma execução e SHA: bloqueia.
- `gh run rerun` recusado: bloqueia com o erro do `gh`.

O motivo de parada diz checks, execução (URL), SHA e o que fazer: conferir o
status do GitHub Actions (e o workflow, se o PR o altera), repetir o job à mão
e rodar `--issue N`.

## Encaminhamento à fase `fix`

O contexto filtrado da fase (`AUTOPILOT_CONTEXT_FILE`) ganha `ci`: para cada
check falho (até 10), `name`, `conclusion`, `url`, `annotations` e `log`
(o fim de `gh run view <run> --job <job> --log-failed`, até 60 linhas e
4000 caracteres). O que não puder ser lido fica vazio. Vale para Claude e
Codex, inclusive no `autopilot phase … fix` avulso, e em retomadas, porque é
coletado no despacho. O Flow 4 do orchestrator passa a citar a chave e a
tratá-la como dado.

A revisão e o merge não mudam: continuam amarrados ao SHA.

## Testes

Unidade para o reconhecimento das mensagens. Contrato com `gh` e modelos
falsos: repetição sem modelo nem push; persistência; retomada sem segunda
repetição; falha de código e timeout seguindo para `fix` com nome e log.
