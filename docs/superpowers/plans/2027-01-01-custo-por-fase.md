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
pub fn findings(body: &str) -> Option<Vec<String>>  // itens da seção `### Achados`
pub fn verdict_lines(text: &str) -> Option<(String, Vec<String>, i64)> // `VERDICT: X` + linhas `- `
```
Formato de `tokens`: `{"input","cached","output"}`. Claude: soma de `modelUsage`; `input = inputTokens + cacheReadInputTokens + cacheCreationInputTokens`, `cached = cacheReadInputTokens`. Codex: `usage.input_tokens`, `usage.cached_input_tokens` (0 se ausente), `usage.output_tokens`.

`id`: `codex::unique()`. Escrita: `OpenOptions` append + um único `write_all` de `dumps(record) + "\n"`, com `create_dir_all`.

`subagents`: só `tool_use` de `assistant` com `name` `Agent` ou `Task` (despacho de subagente; `Bash` e `Monitor` também têm `description`) com `input.subagent_type == "autopilot-critic"` (`kind: "critic"`, testado primeiro; `verdict`, `findings`, `blocking` da rodada de mesma ordem em `claude::critic_rounds`) ou com `input.description` que passe em `is_local_review` (`kind: "local-review"`, `report` = `summary` não vazio do `task_notification` de mesmo `tool_use_id`, senão o `tool_result` que não comece com `Async agent launched`, senão `null`; corta em 16000 caracteres e marca `truncated: true`). Ambos: `description`, `duration_ms`, `tokens_total` de `task_notification.usage` ou `null`. Nenhum tem custo.

`findings`: a seção vai de `### Achados` até o próximo `### ` ou o fim. Linha na coluna 0 com `N.`, `N)`, `-` ou `*` seguido de espaço abre um item; as seguintes são continuação (juntadas com `\n`). Sem nenhum marcador, cada parágrafo é um item. Seção vazia → lista vazia. Não conta bloqueantes: no `review` o número vem do `blocking` do veredito, e notas aparecem no próprio texto.

`is_local_review` (minúsculas): contém `re-review`, ou começa com `review`/`revis`, ou contém `review|revis` e não contém `fix|apply|address|implement|corrig`.

- [ ] **Step 1: Testes que falham** (módulo `tests` de `usage.rs`):

```rust
use super::*;
use serde_json::json;

fn jsonl(events: &[Value]) -> String {
    events.iter().map(|e| e.to_string() + "\n").collect()
}

#[test]
fn local_review_rule() {
    for yes in ["Re-review Task 1 fix round 1", "Review the fix commit", "Revisão final da branch", "Final code review"] {
        assert!(is_local_review(yes), "{yes}");
    }
    for no in ["Fix final review findings", "Final-review fix wave", "Implement Task 2"] {
        assert!(!is_local_review(no), "{no}");
    }
}

#[test]
fn claude_totals_sums_model_usage() {
    let m = json!({"inputTokens": 10, "cacheReadInputTokens": 20, "cacheCreationInputTokens": 5, "outputTokens": 3});
    let done = [json!({"type": "result", "total_cost_usd": 1.5, "modelUsage": {"a": m.clone(), "b": m}})];
    assert_eq!(claude_totals(&done), (json!(1.5), json!({"input": 70, "cached": 40, "output": 6})));
    assert_eq!(claude_totals(&[json!({"type": "assistant"})]), (Value::Null, Value::Null));
}

#[test]
fn codex_tokens_sums_turns() {
    let turn = json!({"type": "turn.completed", "usage": {"input_tokens": 50, "cached_input_tokens": 7, "output_tokens": 4}});
    let chunk = format!("{turn}\nlixo\n{turn}\n");
    assert_eq!(codex_tokens(&chunk), json!({"input": 100, "cached": 14, "output": 8}));
    assert_eq!(codex_tokens(""), Value::Null);
}

fn call(id: &str, name: &str, input: Value) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
}

fn done(id: &str, summary: &str, total: i64) -> Value {
    json!({"type": "system", "subtype": "task_notification", "tool_use_id": id, "summary": summary,
           "usage": {"total_tokens": total, "duration_ms": 1000}})
}

#[test]
fn critic_named_review_is_critic() {
    let raw = jsonl(&[
        call("a", "Agent", json!({"description": "Critic review of spec", "subagent_type": "autopilot-critic",
                                  "prompt": "MODE: spec\nROUND: 1/3"})),
        done("a", "VERDICT: REVISE\n- Escopo: demais.", 100),
        call("b", "Agent", json!({"description": "Final code review", "subagent_type": "general-purpose"})),
        done("b", &"x".repeat(17000), 200),
        call("c", "Bash", json!({"description": "Show diff for review range", "command": "git diff"})),
    ]);
    let subs = subagents(&raw);
    assert_eq!(subs.as_array().unwrap().len(), 2);
    assert_eq!((&subs[0]["kind"], &subs[0]["verdict"], &subs[0]["blocking"]), (&json!("critic"), &json!("REVISE"), &json!(1)));
    assert_eq!((&subs[1]["kind"], &subs[1]["tokens_total"], &subs[1]["duration_ms"]), (&json!("local-review"), &json!(200), &json!(1000)));
    assert_eq!(subs[1]["report"].as_str().unwrap().chars().count(), 16000);
    assert_eq!(subs[1]["truncated"], true);
}

#[test]
fn findings_reads_every_shape() {
    let body = |section: &str| format!("**Veredito: REVISE**\n\n### Achados\n{section}\n\n### O que foi conferido\ntudo");
    assert_eq!(findings(&body("1. **a.rs:3** quebra\n   no limite\n2. (nota) b")).unwrap(),
               ["1. **a.rs:3** quebra\n   no limite", "2. (nota) b"]);
    assert_eq!(findings(&body("- um\n- dois")).unwrap(), ["- um", "- dois"]);
    assert_eq!(findings(&body("O limite está errado em a.rs:3.\n\nFalta teste.")).unwrap(),
               ["O limite está errado em a.rs:3.", "Falta teste."]);
    assert_eq!(findings("### Achados\ndemo").unwrap(), ["demo"]);
    assert_eq!(findings("**Veredito: APPROVED**"), None);
}

#[test]
fn append_and_read() {
    let dir = std::env::temp_dir().join(format!("autopilot-usage-{}", crate::codex::unique()));
    let store = Store { dir: dir.clone() };
    append(&store, "a/b-c", json!({"kind": "call", "issue": 1}));
    append(&store, "a/b-c", json!({"kind": "call", "issue": 2}));
    append(&store, "a-b/c", json!({"kind": "call", "issue": 3})); // mesmo slug
    let mut text = std::fs::read_to_string(path(&store, "a/b-c")).unwrap();
    text.push_str("{cortada\n");
    std::fs::write(path(&store, "a/b-c"), text).unwrap();
    let (records, skipped) = read(&store, "a/b-c");
    assert_eq!((records.len(), skipped), (2, 1));
    assert!(records[0]["id"].is_string() && records[0]["at"].is_string());
    // Diretório impossível (um arquivo no caminho): sem pânico.
    append(&Store { dir: path(&store, "a/b-c") }, "a/b", json!({}));
    std::fs::remove_dir_all(dir).unwrap();
}
```

- [ ] **Step 2:** `cargo test -p autopilot-core usage` → falha de compilação/asserção.
- [ ] **Step 3:** Implementar as assinaturas acima.
- [ ] **Step 4:** `cargo test -p autopilot-core usage` → PASS; `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings`.
- [ ] **Step 5:** Commit `feat: diário de chamadas de modelo (#6)`.

### Task 2: Gravar nas fases e no CI

**Files:**
- Modify: `crates/autopilot-core/src/claude.rs` (`run`, `execute`, `cli`), `codex.rs` (`ask`, `run`, `review`, `fix`, `Step`), `controller.rs` (`phase`, `ci`)
- Modify: `tests/contract/fixtures/autopilot-fake.py`, `tests/contract/test-workflow.py`, `crates/autopilot-core/src/usage.rs` (`pub fn outcome(interrupted: bool, failed: bool, verdict: Option<&str>, blocked: bool) -> String`)

**Interfaces:**
- Consumes: Task 1.
- Produces: `claude::run(issue, name, pr, round, run: Option<&usage::Run>) -> Res<Value>`; `codex::Step` ganha `run: &'a usage::Run`. Linhas:
  `{"kind":"call","id","at","repo","issue","phase","stage","provider","model","duration_s","result","cost_usd","tokens","log","run":{"key","started_at"}|null,"counted"}` + opcionais `findings` (array), `blocking`, `subagents`, `pr`, `sha`, `url`;
  `{"kind":"ci","id","at","repo","issue","sha","failed":[nomes]}`.

Regras:
- `run` do controlador: `{key: self.key, started_at: store.load(self.key)["started_at"]}`. `autopilot phase` avulso: `null`. `repo` é o `dono/repo` do origin (nunca a chave).
- Só grava se o processo do modelo foi disparado (`Refused` e falhas anteriores não gravam).
- A leitura posterior das reviews aplica o mesmo filtro de autor de `trust::pr_context`. Obter o `dono/repo` (`origin_repo`) antes de disparar o modelo: depois do cancelamento nenhum subprocesso novo roda.
- Testes também: `verdict_lines` unitário; no Codex com `reject-code`, o registro `local-review` tem `result == "REJECT"`, `blocking == 1` e `findings == ["- Regressão: não publicar."]`.
- **Interrupção:** o cancelamento volta como `Err` de `proc::Run::output`, e hoje `claude.rs` (`out?.code`) e `codex.rs` (`.output()?`) saem ali. Guardar o `Result`, gravar a linha (`result: interrupted`, `counted: false`) e só então propagar o `Err`. O mesmo vale para qualquer `?` entre o disparo do modelo e a gravação.
- Fase `planning` do Codex cujo JSON traz `human_decision` não nulo: `blocked`.
- `counted`: Claude `true` quando `execute` devolve linha (inclusive `Blocked`), `false` em `Halt::Stop` (429, interrupção, consulta ao GitHub). Codex: `true` se `ask` teve resposta.
- `result`, primeira regra que valer: `interrupted`; `error` (código ≠ 0, timeout, 429, `Stop`, sem resposta final); veredito; `blocked`; `ok`. Fase Claude que respondeu sem `AUTOPILOT_RESULT` = `blocked`.
- Claude: `cost_usd`/`tokens` de `claude_totals` (nunca o `0` da linha de bloqueio). `stage` = `phase`. `subagents` em `deliver` e `fix`.
- Claude `review` com linha `ok`: `gh api repos/<repo>/pulls/<n>/reviews --paginate`; os `id` que já existiam são os de `reviews` no contexto que `write_context` já lê antes do modelo (`trust::pr_context(url)`, devolvido junto com o caminho), sem consulta nova; depois, entre as novas com `commit_id == sha` e `### Achados` no corpo, a última → `findings`. `blocking` vem do marcador do revisor. `url` = URL do PR. Qualquer falha: sem os campos.
- Codex: `stage` por `(phase, role, writable)`: `("review",..)`→`review`; `("fix",..)`→`fix`; `(_, "critic", _)`→`critic`; `(_, "review", _)`→`local-review`; `(_, "dev", true)`→`implement`; senão `planning`. Tokens do trecho do log acrescentado pela chamada (offset antes de rodar). `cost_usd: null`. `model` = `codex:<modelo|default>`.
- Codex `result`/`findings`: `critic` e `local-review` por `verdict_lines`; `review` pelo JSON (`verdict`, `blocking`, `findings(body)`, `sha`, `pr`); `fix` pela linha `AUTOPILOT_RESULT` (`status`); `implement` pelo JSON `status`; `planning` `ok`. Resposta fora do formato: `error`.
- CI: em `Triage::Fix`, antes de `save(job, "fix")`, grava `failed = verdict["failed"]`.

- [ ] **Step 1: Fixtures.** Em `autopilot-fake.py`: Claude `result` ganha `modelUsage={"m":dict(inputTokens=10,cacheReadInputTokens=20,cacheCreationInputTokens=5,outputTokens=3)}`; antes dele, na fase `deliver`, emite `tool_use` (`autopilot-critic`, descrição "Critic reviews spec") e (`general-purpose`, "Final code review") com os `task_notification` (`usage.total_tokens` 100/200, `duration_ms` 1000); `pulls/44/reviews` sem `--input` segue a regra do Step 2 (`reviews-old.json` sempre; `reviews.json` só depois do evento do revisor); knob `usage-limit` faz o Claude emitir `api_error_status=429` com custo 1.5 e sair 1; knob `exit-code` faz sair com esse código após o `result`.
- [ ] **Step 2: Testes que falham** em `Workflow` (a fixture do Codex passa a emitir `### Achados\n1. demo`; em `pulls/44/reviews` sem `--input`, a fixture devolve o knob `reviews-old.json` sempre e acrescenta `reviews.json` só depois que `events` tiver `APPROVED` ou `REVISE`, isto é, depois do revisor):

```python
    def diary(self, kind="call"):
        lines = (self.state/"usage"/"fixture-demo.jsonl").read_text().splitlines()
        return [r for r in map(json.loads, lines) if r["kind"] == kind]

    def test_usage_diary_records_calls(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.put("reviews.json", json.dumps([dict(id=7, commit_id=self.env["TEST_SHA"],
                         user=dict(login="maintainer"), body="### Achados\n1. demo\n### O que foi conferido\nx")]))
                self.put("reviews-old.json", json.dumps([dict(id=6, commit_id=self.env["TEST_SHA"],
                         user=dict(login="maintainer"), body="### Achados\n1. antigo\n### O que foi conferido\nx")]))
                self.invoke(provider, "--issue", "31", "--needs-review")
                rows = self.diary()
                review = rows[-1]
                # reviews-old.json (gravada antes da execução, mesmo SHA) nunca é herdada.
                self.assertEqual((review["phase"], review["result"], review["blocking"]), ("review", "APPROVED", 0))
                self.assertEqual((review["findings"], review["sha"]), (["1. demo"], self.env["TEST_SHA"]) if provider == "claude"
                                 else (["1. demo"], review["sha"]))
                self.assertTrue(all(r["run"]["key"] == "fixture/demo@issue-31" and r["counted"] for r in rows))
                if provider == "claude":
                    self.assertEqual([r["phase"] for r in rows], ["deliver", "review"])
                    self.assertEqual([r["cost_usd"] for r in rows], [1.5, 1.5])
                    self.assertEqual(rows[0]["tokens"], dict(input=35, cached=20, output=3))
                    self.assertEqual([s["kind"] for s in rows[0]["subagents"]], ["critic", "local-review"])
                else:
                    self.assertEqual([r["stage"] for r in rows],
                                     ["planning", "planning", "critic", "implement", "local-review", "review"])
                    self.assertTrue(all(r["cost_usd"] is None and r["tokens"]["input"] == 50 for r in rows))

    def test_usage_diary_limits_and_errors(self):
        for knob_name, counted in (("usage-limit", False), ("exit-code", True)):
            with self.subTest(knob_name):
                self.setUp()
                self.put(knob_name, "1")
                self.invoke("claude", "--issue", "31", rc=3 if knob_name == "usage-limit" else 0)
                [row] = self.diary()
                self.assertEqual((row["result"], row["counted"], row["cost_usd"]), ("error", counted, 1.5))

    def test_usage_diary_records_red_ci(self):
        self.put("ci.json", json.dumps(dict(mode="never", runs={}, checks=[
            dict(name="tests", run=5, conclusion="FAILURE", annotations=["assert failed"])])))
        self.invoke("claude", "--issue", "31", "--needs-review")
        [row] = self.diary("ci")
        self.assertEqual((row["failed"], row["issue"]), (["tests"], 31))

    def test_usage_diary_failure_is_harmless(self):
        self.state.mkdir()
        (self.state/"usage").write_text("arquivo no lugar do diretório")
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertEqual(self.ledger()["status"], "ready")
        self.assertIn("diário de uso", self.stderr)

    def test_usage_diary_resume_does_not_repeat_cached_calls(self):
        (self.root/"publication-interrupt").touch()
        self.invoke("codex", "--issue", "31", "--needs-review", rc=3)
        (self.root/"publication-interrupt").unlink()
        self.invoke("codex", "--issue", "31", "--resume", "--needs-review")
        stages = [r["stage"] for r in self.diary()]
        for stage, times in (("planning", 2), ("critic", 1), ("implement", 1), ("local-review", 1), ("review", 1)):
            self.assertEqual(stages.count(stage), times, stages)

    def test_usage_diary_records_interruption(self):
        import signal
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                env = dict(self.env, WAIT_AT_DELIVERY="1")
                process = subprocess.Popen([BIN, "run", "--provider", provider, "--issue", "31"], cwd=self.repo,
                                           env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                deadline = time.monotonic() + 30
                while not (self.root/"waiting").exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                process.send_signal(signal.SIGTERM)
                process.communicate(timeout=30)
                row = self.diary()[-1]
                self.assertEqual((row["result"], row["counted"]), ("interrupted", False))

    def test_usage_diary_fix_call(self):
        (self.root/"revise").touch()
        self.invoke("claude", "--issue", "31", "--needs-review")
        [row] = [r for r in self.diary() if r["phase"] == "fix"]
        self.assertEqual((row["stage"], row["result"], row["counted"]), ("fix", "ok", True))

    def test_usage_diary_standalone_phase_has_no_run(self):
        result = subprocess.run([BIN, "phase", "31", "deliver"], cwd=self.repo, env=self.env,
                                text=True, capture_output=True, timeout=45)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIsNone(self.diary()[0]["run"])
```

O aviso de falha ao gravar começa com `autopilot: diário de uso`. Se o cenário de CI vermelho ou de `--resume` pedir outro ajuste na fixture, ajuste a fixture, não a asserção de contagem.

Teste unitário da classificação (em `usage.rs`):

```rust
#[test]
fn outcome_takes_the_first_rule() {
    assert_eq!(outcome(true, true, Some("APPROVED"), true), "interrupted");
    assert_eq!(outcome(false, true, Some("APPROVED"), true), "error");
    assert_eq!(outcome(false, false, Some("REVISE"), true), "REVISE");
    assert_eq!(outcome(false, false, None, true), "blocked");
    assert_eq!(outcome(false, false, None, false), "ok");
}
```

- [ ] **Step 3:** `cargo build --locked && AUTOPILOT_BIN=$PWD/target/debug/autopilot python3 tests/contract/test-workflow.py -k usage_diary` → FAIL.
- [ ] **Step 4:** Implementar.
- [ ] **Step 5:** Mesmo comando → PASS; `cargo test --locked` e clippy limpos.
- [ ] **Step 6:** Commit `feat: registra chamadas e CI vermelho no diário (#6)`.

### Task 3: Relatório `autopilot usage`

**Files:**
- Create: `crates/autopilot-core/src/report.rs`
- Modify: `lib.rs` (`pub mod report;`), `crates/autopilot-cli/src/main.rs` (`"usage" => report::cli(rest)` e linha no `HELP`: `usage [dono/repo] [--issue N]  custo e detecções por fase`), `docs/uso.md`, `tests/contract/test-workflow.py`

**Interfaces:**
- Consumes: `usage::read`, linhas da Task 2, `github::{origin_repo, valid_repo}`.
- Produces: `report::cli(args: &[String]) -> Res<i32>`; `report::render(records: &[Value], skipped: usize, states: &[Value], merged: &dyn Fn(&str) -> bool, only: Option<i64>) -> String`.

`states`: todo `*.json` de `store.dir` com `schema == 2` e `repo` igual a `dono/repo` ou `dono/repo@issue-N` (atuais, arquivados e `--issue`). Arquivo `.json` ilegível: aviso em stderr com o nome, e segue. `merged(url)` = `gh pr view <url> --json state` == `MERGED` (falha = falso).

Agregação:
- `id` repetido conta uma vez; CI com mesmo `(issue, sha)` conta uma vez.
- Situação: ledger com `merged` → `entregue`; senão PR (ledger/pending) mesclado → `entregue`; senão última linha por `at`: `ready` → `pronta (merge não confirmado)`, `blocked` → `bloqueada`, `skipped` → `pulada`; sem linha: `em andamento`, ou `avulsa` se todos os registros têm `run: null`.
- Conciliação por par (estado = `repo`+`started_at`, issue): custo do estado = linha do ledger, senão `pending`; abate os registros `counted` com `run` igual; diferença > 0,005 entra uma vez como `sem detalhe (ledger)`. Par com `models` não vazio e nenhum registro do seu `run`, em issue que tem registros → custo parcial: cada par desses soma 1 ao `N` de `(+N sem custo)` da linha da issue e põe a issue em `K com custo parcial`. Registro com `cost_usd: null` também soma 1.
- Issue sem nenhum registro: seção `Só no ledger (sem registro no diário)`, custo do ledger (Codex: `indisponível`), revisão local e CI `sem registro`, subtotal próprio, fora das médias e totais.

Texto:
- Custo: `US$ 1.50`, `US$ 1.50 (+2 sem custo)`, `indisponível`. Tokens: `tokens: entrada X (cache Y), saída Z` ou `tokens: indisponíveis` (`+N sem tokens` se parcial).
- `#31 · entregue · <custo>`; por `(stage, provider)`: `  deliver (claude): 1 chamada(s) · 12s · ok 1 · tokens… · <custo>`; subagentes: `    subagente <crítico|revisão local>: N · Xs · Y tokens · custo incluído na fase, indisponível em separado`.
- Detecções: `  revisão local:` (Codex: veredito e bloqueantes por chamada; Claude: `N parecer(es), sem contagem`), `  CI:` (`sha12: nomes` ou `nenhum registro`), `  revisão no PR:` (do `review` do ledger/pending: `rodada R VEREDITO, B bloqueante(s), sha12`). `achados indisponíveis (URL)` quando o registro `review` com resultado de veredito não tem `findings`.
- Totais: `Custo conhecido (issues com diário)`, `Média por issue entregue` (entregues com algum custo conhecido; informa `K com custo parcial` e `M sem custo, fora da média`), `Prontas não confirmadas`, `Não entregues`.
- Rodapé: `Claude não separa planejamento e implementação.` e `CI verde, falha de infraestrutura e CI não alcançado não geram registro.`; `N linha(s) ilegível(is) pulada(s)` se houver.
- Sem diário e sem estado: `Sem registros para dono/repo.` e saída 0.
- `--issue N`: só a issue, com os textos dos achados das três fontes e `log:` de cada chamada. Sem dados: `Sem registro para a issue N.`
- Argumento desconhecido, repo inválido ou `--issue` não inteiro positivo: `Stop::with(64, uso)`.

- [ ] **Step 1: Testes unitários que falham** (módulo `tests` de `report.rs`):

```rust
use super::*;
use serde_json::{json, Value};

fn call(id: &str, issue: i64, run: &str, cost: Value, counted: bool) -> Value {
    json!({"kind": "call", "id": id, "at": "2027-01-01T00:00:00Z", "repo": "o/r", "issue": issue, "phase": "deliver",
           "stage": "deliver", "provider": "claude", "model": "m", "duration_s": 10, "result": "ok",
           "cost_usd": cost, "tokens": null, "log": "l", "counted": counted,
           "run": {"key": run, "started_at": "S"}})
}

fn row(issue: i64, status: &str, cost: f64) -> Value {
    json!({"n": issue, "status": status, "cost_usd": cost, "models": {"dev": "m"}, "review": [],
           "pr": null, "at": "2027-01-01T00:00:01Z"})
}

fn state(key: &str, ledger: Vec<Value>, pending: Value) -> Value {
    json!({"schema": 2, "repo": key, "started_at": "S", "queue": [], "ledger": ledger, "pending": pending})
}

fn show(records: &[Value], states: &[Value]) -> String {
    render(records, 0, states, &|_| false, None)
}

#[test]
fn unknown_cost_is_never_zero() {
    let out = show(&[call("a", 1, "o/r", Value::Null, true)], &[state("o/r", vec![row(1, "blocked", 0.0)], Value::Null)]);
    assert!(out.contains("#1 · bloqueada · indisponível"), "{out}");
    assert!(!out.contains("US$ 0.00"), "{out}");
}

#[test]
fn average_mixes_claude_and_codex_and_counts_blocked() {
    let mut codex = call("c", 2, "o/r", Value::Null, true);
    codex["provider"] = json!("codex");
    let records = [call("a", 1, "o/r", json!(1.0), true), call("b", 1, "o/r@issue-1", json!(3.0), true), codex];
    let states = [state("o/r", vec![row(1, "blocked", 1.0), row(2, "merged", 0.0)], Value::Null),
                  state("o/r@issue-1", vec![row(1, "merged", 3.0)], Value::Null)];
    let out = show(&records, &states);
    assert!(out.contains("#1 · entregue · US$ 4.00"), "{out}");
    assert!(out.contains("Média por issue entregue: US$ 4.00 (1 entregue(s) com custo; 0 com custo parcial; 1 sem custo, fora da média)"), "{out}");
}

#[test]
fn duplicate_id_and_unreadable_lines() {
    let a = call("a", 1, "o/r", json!(1.0), true);
    let out = render(&[a.clone(), a], 2, &[], &|_| false, None);
    assert!(out.contains("Custo conhecido (issues com diário): US$ 1.00"), "{out}");
    assert!(out.contains("2 linha(s) ilegível(is) pulada(s)"), "{out}");
}

#[test]
fn reconciliation() {
    let total = |out: &str, value: &str| {
        assert!(out.contains(&format!("Custo conhecido (issues com diário): US$ {value}")), "{out}")
    };
    // Bloqueio com custo (código != 0): conta uma vez.
    let mut failed = call("a", 6, "o/r", json!(3.0), true);
    failed["result"] = json!("error");
    let out = show(&[failed], &[state("o/r", vec![row(6, "blocked", 3.0)], Value::Null)]);
    total(&out, "3.00");
    assert!(!out.contains("sem detalhe"), "{out}");
    // 429 fora do ledger, e a repetição dentro.
    let records = [call("a", 6, "o/r", json!(1.5), false), call("b", 6, "o/r", json!(2.0), true)];
    let out = show(&records, &[state("o/r", vec![row(6, "merged", 2.0)], Value::Null)]);
    total(&out, "3.50");
    assert!(!out.contains("sem detalhe"), "{out}");
    // Fila parada com pending, concluída por --issue, e o --resume grava o mesmo custo depois.
    let records = [call("a", 6, "o/r", json!(5.0), true)];
    let single = state("o/r@issue-6", vec![row(6, "merged", 0.0)], Value::Null);
    total(&show(&records, &[state("o/r", vec![row(6, "merged", 5.0)], Value::Null), single]), "5.00");
    // Estado arquivado com pending.
    let pending = json!({"issue": 6, "n": 6, "cost_usd": 5.0, "models": {"dev": "m"}, "review": [], "pr": null});
    let out = show(&records, &[state("o/r", vec![], pending.clone())]);
    total(&out, "5.00");
    assert!(!out.contains("sem detalhe"), "{out}");
    // Issue que atravessa a atualização: US$ 2 antes do diário.
    let out = show(&records, &[state("o/r", vec![row(6, "merged", 7.0)], Value::Null)]);
    total(&out, "7.00");
    assert!(out.contains("sem detalhe (ledger): US$ 2.00"), "{out}");
}

#[test]
fn ready_and_ledger_only() {
    let mut ready = row(1, "ready", 1.0);
    ready["pr"] = json!("https://github.com/o/r/pull/9");
    let states = [state("o/r", vec![ready, row(7, "merged", 2.0)], Value::Null)];
    let records = [call("a", 1, "o/r", json!(1.0), true)];
    let out = show(&records, &states);
    assert!(out.contains("#1 · pronta (merge não confirmado)"), "{out}");
    assert!(out.contains("Só no ledger (sem registro no diário)") && out.contains("#7 · entregue · US$ 2.00"), "{out}");
    total_only_diary(&out);
    let out = render(&records, 0, &states, &|_| true, None);
    assert!(out.contains("#1 · entregue"), "{out}");
    let mut alone = call("z", 3, "o/r", json!(1.0), false);
    alone["run"] = Value::Null;
    assert!(show(&[alone], &[]).contains("#3 · avulsa"));
    assert!(render(&records, 0, &states, &|_| false, Some(99)).contains("Sem registro para a issue 99."));
}

#[test]
fn partial_cost_and_ci_once() {
    let records = [call("a", 1, "o/r", json!(2.0), true), call("b", 1, "o/r", Value::Null, true),
                   json!({"kind": "ci", "id": "x", "repo": "o/r", "issue": 1, "sha": "aaaaaaaaaaaaaaaa", "failed": ["tests"]}),
                   json!({"kind": "ci", "id": "y", "repo": "o/r", "issue": 1, "sha": "aaaaaaaaaaaaaaaa", "failed": ["tests"]})];
    let out = show(&records, &[state("o/r", vec![row(1, "merged", 2.0)], Value::Null)]);
    assert!(out.contains("#1 · entregue · US$ 2.00 (+1 sem custo)"), "{out}");
    assert!(out.contains("1 com custo parcial"), "{out}");
    assert_eq!(out.matches("aaaaaaaaaaaa: tests").count(), 1, "{out}");
    assert!(out.contains("revisão local:"), "{out}");
}

fn total_only_diary(out: &str) {
    assert!(out.contains("Custo conhecido (issues com diário): US$ 1.00"), "{out}");
}
```

- [ ] **Step 2: Fluxo** (`test-workflow.py`):

```python
    def usage(self, *args, rc=0):
        result = subprocess.run([BIN, "usage", *args], cwd=self.repo, env=self.env, text=True,
                                capture_output=True, timeout=45)
        self.assertEqual(result.returncode, rc, result.stdout+result.stderr)
        self.stderr = result.stderr
        return result.stdout

    def test_usage_report(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.invoke(provider, "--issue", "31", "--needs-review")
                out = self.usage()
                self.assertIn("pronta (merge não confirmado)", out)
                self.assertIn("revisão no PR", out)
                for phase in (("deliver (claude)", "review (claude)") if provider == "claude"
                              else ("planning (codex)", "implement (codex)", "review (codex)")):
                    self.assertIn(phase, out)
                (self.root/"merged").touch()
                self.assertIn("#31 · entregue", self.usage())
                if provider == "codex":
                    self.assertIn("1. demo", self.usage("--issue", "31"))
        self.setUp()
        self.assertIn("Sem registros para fixture/demo.", self.usage())
        # Duas execuções: o estado da primeira é arquivado e continua contando.
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertTrue(list(self.state.glob("fixture-demo-issue-31.*.json")))
        self.assertNotIn("sem detalhe", self.usage())
        self.usage("--issue", "x", rc=64)
        self.usage("sem-barra", rc=64)

    def test_usage_report_blocked_ci_and_bad_state(self):
        self.put("ci.json", json.dumps(dict(mode="never", runs={}, checks=[
            dict(name="tests", run=5, conclusion="FAILURE", annotations=["assert failed"])])))
        self.invoke("claude", "--issue", "31", "--needs-review")
        (self.state/"quebrado.json").write_text("{")
        out = self.usage()
        self.assertIn(": tests", out)
        self.assertIn("quebrado.json", self.stderr)
        self.setUp()
        (self.root/"reject-code").touch()
        self.invoke("codex", "--issue", "31")
        out = self.usage()
        self.assertIn("#31 · bloqueada", out)
        self.assertIn("Não entregues", out)
```

- [ ] **Step 3:** `cargo test -p autopilot-core report` e o `-k usage` → FAIL.
- [ ] **Step 4:** Implementar `report.rs`, `main.rs`.
- [ ] **Step 5:** `docs/uso.md`: seção "Custo por fase" com o comando, limites (SIGKILL não registra; Codex sem custo; Claude não separa planejamento), como ler a comparação e as condições de um experimento futuro (opt-in, mudança circunscrita com critérios verificáveis e checks configurados, revisão independente do SHA no PR mantida, fluxo arquitetural intacto).
- [ ] **Step 6:** Verificação completa das Global Constraints → tudo verde.
- [ ] **Step 7:** Commit `feat: autopilot usage relata custo e detecções por fase (#6)`.
