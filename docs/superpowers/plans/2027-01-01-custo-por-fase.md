# Custo por fase Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Registrar cada chamada de modelo num diário local e relatar custo e detecções por issue com `autopilot usage`.

**Architecture:** `usage.rs` grava o diário e extrai dados de logs (funções puras). `claude.rs`, `codex.rs` e `controller.rs` chamam `usage::append`. `report.rs` só lê diário e estados e imprime.

**Tech Stack:** Rust 1.101, `serde_json`, `chrono`, `regex` (já presentes). Sem dependência nova. Testes de fluxo em Python (`tests/contract/test-workflow.py`).

**Spec:** `docs/superpowers/specs/2027-01-01-custo-por-fase-design.md`

## Global Constraints

- Diário `<estado>/usage/<slug(dono/repo)>.jsonl`, sem `@issue-N`, só acréscimo, uma escrita por linha.
- Gravar é melhor esforço: falha vira aviso em stderr, nunca muda o resultado; nada em stdout.
- Schema 2, `summary` e `watch` não mudam. Fluxo padrão não muda.
- Nunca `0` no lugar de desconhecido: `null` no diário, `indisponível` ou `(+N sem custo)` no relatório.
- `autopilot usage` não grava nada e sai 64 em argumento inválido.
- Verificação: `export RUSTUP_HOME=/private/tmp/autopilot-rust-toolchain/rustup CARGO_HOME=/private/tmp/autopilot-rust-toolchain/cargo PATH=/private/tmp/autopilot-rust-toolchain/rustup/toolchains/1.101.0-aarch64-apple-darwin/bin:$PATH` e `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked && cargo build --locked && tests/contract/run-all.sh` (a última passa de 10 min: rodar com `nohup` e esperar num laço). Sem Docker.

## Review Focus

- Diário ausente ou estado ilegível no `usage`: relata o que há e avisa, sem falhar.
- Linha truncada no diário: pulada e contada.
- Repositório cujo slug colide com outro (`a/b-c` e `a-b/c`): filtrar pelo campo `repo` de cada registro e estado.
- Log Claude com linha não JSON no meio: tokens das linhas legíveis, sem pânico.
- `--issue N` sem nenhum dado: mensagem clara, saída 0.

---

### Task 1: Diário e extração (`usage.rs`)

**Files:**
- Create: `crates/autopilot-core/src/usage.rs` (testes unitários no fim do arquivo)
- Modify: `crates/autopilot-core/src/lib.rs` (`pub mod usage;`)

**Interfaces (Produces):**
```rust
#[derive(Clone, Debug)] pub struct Run { pub key: String, pub started_at: String }
pub fn path(store: &Store, repo: &str) -> PathBuf
/// Acrescenta `id` e `at` se faltarem e `repo`; erro vira aviso em stderr.
pub fn append(store: &Store, repo: &str, record: Value)
/// Registros deste repo (campo `repo`, sem distinguir `id` repetido) e linhas ilegíveis.
pub fn read(store: &Store, repo: &str) -> (Vec<Value>, usize)
pub fn events(raw: &str) -> Vec<Value>            // uma por linha; ilegível é ignorada
pub fn claude_totals(events: &[Value]) -> (Value, Value)   // (cost_usd, tokens), null sem `result`
pub fn codex_tokens(chunk: &str) -> Value          // soma dos turn.completed; null sem nenhum
pub fn is_local_review(description: &str) -> bool
pub fn subagents(raw: &str) -> Value               // array
pub fn findings(body: &str) -> Option<(Vec<String>, i64)>  // seção `### Achados`: (itens, bloqueantes)
pub fn verdict_lines(text: &str) -> Option<(String, Vec<String>, i64)> // `VERDICT: X` + linhas `- `
```
Formato de `tokens`: `{"input","cached","output"}`. Claude: soma de `modelUsage`; `input = inputTokens + cacheReadInputTokens + cacheCreationInputTokens`, `cached = cacheReadInputTokens`. Codex: `usage.input_tokens`, `usage.cached_input_tokens` (0 se ausente), `usage.output_tokens`.

`id`: `codex::unique()`. Escrita: `OpenOptions` append + um único `write_all` de `dumps(record) + "\n"`, com `create_dir_all`.

`subagents`: cada `tool_use` de `assistant` com `input.subagent_type == "autopilot-critic"` (`kind: "critic"`, testado primeiro; `verdict`, `findings`, `blocking` da rodada de mesma ordem em `claude::critic_rounds`) ou com `input.description` que passe em `is_local_review` (`kind: "local-review"`, `report` = `summary` do `task_notification` de mesmo `tool_use_id` que não seja só aviso de lançamento, senão o `tool_result`; corta em 16000 caracteres e marca `truncated: true`). Ambos: `description`, `duration_ms`, `tokens_total` de `task_notification.usage` ou `null`. Nenhum tem custo.

`is_local_review` (minúsculas): contém `re-review`, ou começa com `review`/`revis`, ou contém `review|revis` e não contém `fix|apply|address|implement|corrig`.

- [ ] **Step 1: Testes que falham**: `local_review_rule` (verdadeiros: "Re-review Task 1 fix round 1", "Review the fix commit", "Revisão final da branch", "Final code review"; falsos: "Fix final review findings", "Final-review fix wave", "Implement Task 2"); `claude_totals_sums_model_usage` (dois modelos; e sem `result` → `(Null, Null)`); `codex_tokens_sums_turns` (dois `turn.completed` + linha lixo → soma; vazio → `Null`); `critic_named_review_is_critic` ("Critic review of spec" → `kind == "critic"`, e revisão local com `tokens_total` e `report`; `report` de 17000 chars → truncado); `findings_counts_blocking` (2 itens + 1 `- (nota)` → bloqueantes 2; `nenhum bloqueante` → 0; sem a seção → `None`); `append_and_read` (dois appends, uma linha lixo → `(2, 1)`; registro de outro `repo` no mesmo arquivo fica fora; diretório impossível não dá pânico).
- [ ] **Step 2:** `cargo test -p autopilot-core usage` → falha de compilação/asserção.
- [ ] **Step 3:** Implementar as assinaturas acima.
- [ ] **Step 4:** `cargo test -p autopilot-core usage` → PASS; `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings`.
- [ ] **Step 5:** Commit `feat: diário de chamadas de modelo (#6)`.

### Task 2: Gravar nas fases e no CI

**Files:**
- Modify: `crates/autopilot-core/src/claude.rs` (`run`, `execute`, `cli`), `codex.rs` (`ask`, `run`, `review`, `fix`, `Step`), `controller.rs` (`phase`, `ci`)
- Modify: `tests/contract/fixtures/autopilot-fake.py`, `tests/contract/test-workflow.py`

**Interfaces:**
- Consumes: Task 1.
- Produces: `claude::run(issue, name, pr, round, run: Option<&usage::Run>) -> Res<Value>`; `codex::Step` ganha `run: &'a usage::Run`. Linhas:
  `{"kind":"call","id","at","repo","issue","phase","stage","provider","model","duration_s","result","cost_usd","tokens","log","run":{"key","started_at"}|null,"counted"}` + opcionais `findings` (array), `blocking`, `subagents`, `pr`, `sha`, `url`;
  `{"kind":"ci","id","at","repo","issue","sha","failed":[nomes]}`.

Regras:
- `run` do controlador: `{key: self.key, started_at: store.load(self.key)["started_at"]}`. `autopilot phase` avulso: `null`. `repo` é o `dono/repo` do origin (nunca a chave).
- Só grava se o processo do modelo foi disparado (`Refused` e falhas anteriores não gravam).
- `counted`: Claude `true` quando `execute` devolve linha (inclusive `Blocked`), `false` em `Halt::Stop` (429, interrupção, consulta ao GitHub). Codex: `true` se `ask` teve resposta.
- `result`, primeira regra que valer: `interrupted`; `error` (código ≠ 0, timeout, 429, `Stop`, sem resposta final); veredito; `blocked`; `ok`. Fase Claude que respondeu sem `AUTOPILOT_RESULT` = `blocked`.
- Claude: `cost_usd`/`tokens` de `claude_totals` (nunca o `0` da linha de bloqueio). `stage` = `phase`. `subagents` em `deliver` e `fix`.
- Claude `review` com linha `ok`: `gh api repos/<repo>/pulls/<n>/reviews --paginate`; entre as de `commit_id == sha`, com `### Achados` no corpo e `submitted_at` ≥ início − 60 s (sem `submitted_at`, vale), a mais recente → `findings`, `blocking`. `url` = URL do PR. Qualquer falha: sem os campos.
- Codex: `stage` por `(phase, role, writable)`: `("review",..)`→`review`; `("fix",..)`→`fix`; `(_, "critic", _)`→`critic`; `(_, "review", _)`→`local-review`; `(_, "dev", true)`→`implement`; senão `planning`. Tokens do trecho do log acrescentado pela chamada (offset antes de rodar). `cost_usd: null`. `model` = `codex:<modelo|default>`.
- Codex `result`/`findings`: `critic` e `local-review` por `verdict_lines`; `review` pelo JSON (`verdict`, `blocking`, `findings(body)`, `sha`, `pr`); `fix` pela linha `AUTOPILOT_RESULT` (`status`); `implement` pelo JSON `status`; `planning` `ok`. Resposta fora do formato: `error`.
- CI: em `Triage::Fix`, antes de `save(job, "fix")`, grava `failed = verdict["failed"]`.

- [ ] **Step 1: Fixtures.** Em `autopilot-fake.py`: Claude `result` ganha `modelUsage={"m":dict(inputTokens=10,cacheReadInputTokens=20,cacheCreationInputTokens=5,outputTokens=3)}`; antes dele, na fase `deliver`, emite `tool_use` (`autopilot-critic`, descrição "Critic reviews spec") e (`general-purpose`, "Final code review") com os `task_notification` (`usage.total_tokens` 100/200, `duration_ms` 1000); `pulls/44/reviews` sem `--input` devolve o knob `reviews.json` quando existir; knob `usage-limit` faz o Claude emitir `api_error_status=429` com custo 1.5 e sair 1; knob `exit-code` faz sair com esse código após o `result`.
- [ ] **Step 2: Testes que falham** em `Workflow`, com helper `diary()` lendo `state/usage/fixture-demo.jsonl`:
  - `test_usage_diary_records_calls`: nos dois providers, `--issue 31 --needs-review`; Claude: fases `["deliver","review"]`, custos 1.5, `counted`, `run.key == "fixture/demo@issue-31"`, `subagents` com kinds `critic`/`local-review`; com `reviews.json`, o registro `review` tem os achados. Codex: `stage` inclui `planning`, `critic`, `implement`, `local-review`, `review`; `cost_usd` null; `tokens.input == 50`; review com `findings` e `sha`.
  - `test_usage_diary_limits_and_errors`: 429 → uma linha `error`, `counted` falso, custo 1.5; `exit-code` 1 → `error`, `counted` verdadeiro.
  - `test_usage_diary_records_red_ci`: `ci.json` vermelho com correção → linha `kind=ci` com `failed == ["tests"]`.
  - `test_usage_diary_failure_is_harmless`: `state/usage` é um arquivo → entrega termina igual e stderr avisa.
  - `test_usage_diary_resume_does_not_repeat_cached_calls`: Codex com `publication-interrupt`, depois `--resume`: nenhum `stage` de planejamento/implementação repetido.
- [ ] **Step 3:** `cargo build --locked && AUTOPILOT_BIN=$PWD/target/debug/autopilot python3 tests/contract/test-workflow.py -k usage_diary` → FAIL.
- [ ] **Step 4:** Implementar. Para `interrupted`, testar unitariamente a função pura de classificação (`fn outcome(interrupted: bool, failed: bool, verdict: Option<&str>, blocked: bool) -> String` em `usage.rs`).
- [ ] **Step 5:** Mesmo comando → PASS; `cargo test --locked` e clippy limpos.
- [ ] **Step 6:** Commit `feat: registra chamadas e CI vermelho no diário (#6)`.

### Task 3: Relatório `autopilot usage`

**Files:**
- Create: `crates/autopilot-core/src/report.rs`
- Modify: `lib.rs` (`pub mod report;`), `crates/autopilot-cli/src/main.rs` (`"usage" => report::cli(rest)` e linha no `HELP`: `usage [dono/repo] [--issue N]  custo e detecções por fase`), `docs/uso.md`, `tests/contract/test-workflow.py`

**Interfaces:**
- Consumes: `usage::read`, linhas da Task 2, `github::{origin_repo, valid_repo}`.
- Produces: `report::cli(args: &[String]) -> Res<i32>`; `report::render(records: &[Value], skipped: usize, states: &[Value], merged: &dyn Fn(&str) -> bool, only: Option<i64>) -> String`.

`states`: todo `*.json` de `store.dir` com `schema == 2` e `repo` igual a `dono/repo` ou `dono/repo@issue-N` (atuais, arquivados e `--issue`). `merged(url)` = `gh pr view <url> --json state` == `MERGED` (falha = falso).

Agregação:
- `id` repetido conta uma vez; CI com mesmo `(issue, sha)` conta uma vez.
- Situação: ledger com `merged` → `entregue`; senão PR (ledger/pending) mesclado → `entregue`; senão última linha por `at`: `ready` → `pronta (merge não confirmado)`, `blocked` → `bloqueada`, `skipped` → `pulada`; sem linha: `em andamento`, ou `avulsa` se todos os registros têm `run: null`.
- Conciliação por par (estado = `repo`+`started_at`, issue): custo do estado = linha do ledger, senão `pending`; abate os registros `counted` com `run` igual; diferença > 0,005 entra uma vez como `sem detalhe (ledger)`. Par com `models` e nenhum registro do seu `run`, em issue que tem registros → custo parcial.
- Issue sem nenhum registro: seção `Só no ledger (sem registro no diário)`, custo do ledger (Codex: `indisponível`), revisão local e CI `sem registro`, subtotal próprio, fora das médias e totais.

Texto:
- Custo: `US$ 1.50`, `US$ 1.50 (+2 sem custo)`, `indisponível`. Tokens: `tokens: entrada X (cache Y), saída Z` ou `tokens: indisponíveis` (`+N sem tokens` se parcial).
- `#31 · entregue · <custo>`; por `(stage, provider)`: `  deliver (claude): 1 chamada(s) · 12s · ok 1 · tokens… · <custo>`; subagentes: `    subagente <crítico|revisão local>: N · Xs · Y tokens · custo incluído na fase, indisponível em separado`.
- Detecções: `  revisão local:` (Codex: veredito e bloqueantes por chamada; Claude: `N parecer(es), sem contagem`), `  CI:` (`sha12: nomes` ou `nenhum registro`), `  revisão no PR:` (do `review` do ledger/pending: `rodada R VEREDITO, B bloqueante(s), sha12`). `achados indisponíveis (URL)` quando o registro `review` com resultado de veredito não tem `findings`.
- Totais: `Custo conhecido (issues com diário)`, `Média por issue entregue` (entregues com algum custo conhecido; informa `K com custo parcial` e `M sem custo, fora da média`), `Prontas não confirmadas`, `Não entregues`.
- Rodapé: `Claude não separa planejamento e implementação.` e `CI verde, falha de infraestrutura e CI não alcançado não geram registro.`; `N linha(s) ilegível(is) pulada(s)` se houver.
- `--issue N`: só a issue, com os textos dos achados das três fontes e `log:` de cada chamada. Sem dados: `Sem registro para a issue N.`
- Argumento desconhecido, repo inválido ou `--issue` não inteiro positivo: `Stop::with(64, uso)`.

- [ ] **Step 1: Testes unitários que falham** (`render` com registros e estados sintéticos): `unknown_cost_is_never_zero`; `average_mixes_claude_and_codex_and_counts_blocked` (entregue Claude 3.0 com tentativa bloqueada 1.0 somada + entregue Codex sem custo → média `US$ 4.00`, `1 sem custo`); `duplicate_id_and_unreadable_lines`; `reconciliation` (fase com código ≠ 0 contada uma vez; 429 `counted:false` mais ledger sem ele conta uma vez; `pending` da fila + `--issue` mesclado + linha posterior da fila com o mesmo custo não dobra; estado arquivado com `pending`; issue que atravessa a atualização gera `sem detalhe (ledger)`); `ready_and_ledger_only`.
- [ ] **Step 2: Fluxo** `test_usage_report`: nos dois providers, `--issue 31 --needs-review` e `autopilot usage` mostra `pronta (merge não confirmado)`, as fases (Codex: `planning` e `implement` separados) e `revisão no PR`; com `merged` vira `entregue`; `--issue 31` mostra o achado; `--issue x` sai 64; tentativa bloqueada (`reject-code` no Codex) entra no total; CI vermelho aparece.
- [ ] **Step 3:** `cargo test -p autopilot-core report` e o `-k usage` → FAIL.
- [ ] **Step 4:** Implementar `report.rs`, `main.rs`.
- [ ] **Step 5:** `docs/uso.md`: seção "Custo por fase" com o comando, limites (SIGKILL não registra; Codex sem custo; Claude não separa planejamento), como ler a comparação e as condições de um experimento futuro (opt-in, mudança circunscrita com critérios verificáveis e checks configurados, revisão independente do SHA no PR mantida, fluxo arquitetural intacto).
- [ ] **Step 6:** Verificação completa das Global Constraints → tudo verde.
- [ ] **Step 7:** Commit `feat: autopilot usage relata custo e detecções por fase (#6)`.
