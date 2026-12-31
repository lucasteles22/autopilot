# Ordenação da fila por labels: plano de implementação

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Montar uma fila nova ordenada por labels de prioridade e esforço, sem notas do modelo.

**Architecture:** Um módulo `order` lê `.autopilot.json` e ordena candidatas. O controlador o consulta só ao montar fila nova. O guia das entradas ensina o harness a não pontuar.

**Tech Stack:** Rust 1.85 (MSRV), `serde_json`, sem dependência nova.

**Spec:** `docs/specs/2026-12-31-ordenar-por-labels-design.md`

## Global Constraints

- Sem dependências novas; compila com Rust 1.85.
- O schema 2 do estado não muda.
- O modo `score` não muda, inclusive a saída de `--candidates` e `--dry-run`.
- Erro de configuração: código 3, citando o arquivo. Argumento inválido: código 2.
- Números dos mapas: 1 a 1000000.

## Review Focus

- `.autopilot.json` que não é um objeto (`[]`, `null`): erro, não `score`.
- Issue com duas labels sinônimas (mesmo número): não é conflito.
- Label na issue com caixa diferente da configurada: casa.
- `--order` com valor desconhecido ou sem valor: código 2.
- Comando executado de uma subpasta do repositório: o arquivo da raiz vale.

---

### Task 1: Módulo `order` e controlador

**Files:**
- Create: `crates/autopilot-core/src/order.rs`
- Modify: `crates/autopilot-core/src/lib.rs`, `crates/autopilot-core/src/controller.rs`

**Interfaces:**
- Produces:
  - `pub enum Mode { Score, Labels }` (`Clone, Copy, Debug, PartialEq`), `Mode::parse(&str) -> Option<Mode>` para `"score"`/`"labels"`.
  - `pub const FILE: &str = ".autopilot.json";`
  - `pub struct LabelOrder`
  - `pub fn load(flag: Option<Mode>, root: &Path) -> Res<Option<LabelOrder>>`: `Some` só no modo labels; com `Some(Mode::Score)` não lê o arquivo.
  - `LabelOrder::rank(&self, issues: &[Value]) -> Vec<Value>`: itens `{n, priority, effort, priority_labels, effort_labels, why}` ordenados por (priority, effort, n). `*_labels` traz os nomes como estão na issue.
  - `Args.order: Option<Mode>`, flag `--order` (também `--order=x`).

- [ ] **Step 1: Testes em `order.rs`** (helper `issue(n, &[labels])`; config `{"order":"labels","priority":{"P0":1,"P1":2},"effort":{"S":1,"M":2,"L":3,"small":1}}`)
  - `ties_break_by_effort_then_number`: entradas 9[P1,S], 8[P0,M], 7[P0,M], 10[P0,S] → ordem `10,7,8,9`; a mesma entrada invertida dá o mesmo resultado.
  - `missing_goes_last_and_conflict_takes_worst`: `[]` → priority 3, effort 4, why `prioridade 3 (sem label: vai para o fim); esforço 4 (sem label: vai para o fim)`; `[P0,P1]` → priority 2, `prioridade 2 (conflito entre P0, P1: vale o pior)`.
  - `synonyms_and_case`: `[p0, S, small]` → priority 1, effort 1, why `prioridade 1 (p0); esforço 1 (S, small)`.
  - `load_modes` (diretório temporário): sem arquivo → `None`; sem arquivo com `Some(Labels)` → erro; `order` omitido → `None`, e `Some`com a flag; arquivo inválido com `Some(Score)` → `None`.
  - `invalid_configs`: cada um é `Err` com código 3 e mensagem contendo `.autopilot.json`: `x`, `[]`, `null`, `{"ordem":"labels"}`, `{"order":"x"}`, `{"order":"labels"}`, `{"order":"labels","priority":{},"effort":{"S":1}}`, `{"priority":{"a":0}}`, `{"priority":{"a":1000001}}`, `{"priority":{"a":"1"}}`, `{"priority":{"a":1,"A":2}}`, `{"priority":[]}`.
  - Em `controller.rs::argument_combinations`: ok `--provider claude --order labels`, `--provider codex --order=score --candidates`; erro 2 `--provider claude --order x`, `--order` sem valor, `--order labels --issue 3`, `--order labels --resume`.

- [ ] **Step 2:** `cargo test --locked -p autopilot-core` → falha de compilação (módulo ausente).
- [ ] **Step 3:** Implementar `order.rs`. Comparação com `to_lowercase()`.
- [ ] **Step 4:** Ligar no `controller.rs`, no ramo `None` de `prepare`:
  - Raiz: `git rev-parse --show-toplevel`; falha do git é erro.
  - `order::load` antes de listar issues. Se `Some` e `args.candidates`, imprimir `{"order": "labels"}` e retornar `Ok(false)`.
  - Se `Some`, `queue = labels.rank(&issues)` sem tocar no stdin; senão o fluxo atual.
  - No `--dry-run` em modo labels, acrescentar `simulation["order"] = "labels"`.
  - `invalid |= args.order.is_some() && (single || args.resume)`; atualizar `USAGE` com `[--order labels|score]`.
- [ ] **Step 5:** `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked` → passa.
- [ ] **Step 6:** Commit `feat: ordenar a fila por labels de prioridade e esforço`.

### Task 2: Testes de fluxo, guia das entradas e documentação

**Files:**
- Modify: `tests/contract/test-workflow.py`, `refs/autopilot-entry.md`, `docs/uso.md`, `harnesses/codex/SKILL.md` (só se o texto próprio listar flags)

**Interfaces:**
- Consumes: flag `--order`, saída `{"order": "labels"}` e campos da fila da Task 1.

- [ ] **Step 1: Testes de fluxo** (arquivo `.autopilot.json` no `self.repo`, knob `labels` da fixture)
  - `test_label_order_previews_without_scores`, nos dois provedores: `--candidates` → `{"order": "labels"}`; `--dry-run` sem stdin com labels `["P0","P1"]` → `order == "labels"`, `priority == 2`, `effort` do ausente, `priority_labels == ["P0","P1"]`, `effort_labels == []`, `why` com `conflito` e `sem label`; a #32 (`needs-human` na fixture) fica fora de `queue`; executado também de uma subpasta; `--candidates --order score` devolve `[31]`; sem estado criado e `events` vazio.
  - `test_label_order_runs_without_stdin`: `--max 1 --needs-review` sem stdin → ledger `ready`; depois de corromper o arquivo, `--resume` sai 0.
- [ ] **Step 2:** `tests/contract/run-all.sh` → passa.
- [ ] **Step 3: Guia e docs**, conforme a seção "Entradas e documentação" do spec. No guia: aceitar `--order labels|score`; repassá-lo a `--candidates`; resposta `{"order": "labels"}` → executar com as flags originais, sem pontuar e sem stdin. Em `docs/uso.md`: linha na tabela e seção "Ordem da fila" com o exemplo de JSON, a tabela de regras e a recomendação de versionar o arquivo.
- [ ] **Step 4:** Mesmos comandos da Task 1 Step 5 mais `tests/contract/run-all.sh` → passa.
- [ ] **Step 5:** Commit `docs: modo de ordenação por labels nas entradas e no uso`.
