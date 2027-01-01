//! Diário das chamadas de modelo e extração de dados dos logs.

use crate::claude::critic_rounds;
use crate::codex::unique;
use crate::json::{dumps, flat, int, list, text};
use crate::state::{now, slug, Store};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

/// Teto do parecer da revisão local guardado no diário, em caracteres.
const REPORT_LIMIT: usize = 16000;

/// Segundos por consulta ao GitHub feita só para o diário ou o relatório: a
/// fase já foi paga e não pode ficar presa nela.
pub fn gh_timeout() -> u64 {
    crate::ci::env_u64("AUTOPILOT_DIARY_TIMEOUT", 15)
}

/// Identidade do estado que despachou a chamada.
#[derive(Clone, Debug)]
pub struct Run {
    pub key: String,
    pub started_at: String,
}

/// Classe da chamada: vale a primeira regra.
pub fn outcome(interrupted: bool, failed: bool, verdict: Option<&str>, blocked: bool) -> String {
    match verdict {
        _ if interrupted => "interrupted",
        _ if failed => "error",
        Some(verdict) => verdict,
        None if blocked => "blocked",
        None => "ok",
    }
    .to_string()
}

/// Campo `run` da linha; nulo na fase avulsa, que não tem ledger.
pub fn run_value(run: Option<&Run>) -> Value {
    run.map_or(Value::Null, |run| json!({"key": run.key, "started_at": run.started_at}))
}

pub fn path(store: &Store, repo: &str) -> PathBuf {
    store.dir.join("usage").join(format!("{}.jsonl", slug(repo)))
}

/// Acrescenta `id` e `at` se faltarem e `repo`; erro vira aviso em stderr.
pub fn append(store: &Store, repo: &str, mut record: Value) {
    let path = path(store, repo);
    if let Value::Object(map) = &mut record {
        map.entry("id").or_insert_with(|| unique().into());
        map.entry("at").or_insert_with(|| now().into());
        map.insert("repo".into(), repo.into());
    }
    let line = dumps(&record) + "\n";
    let written = std::fs::create_dir_all(store.dir.join("usage"))
        .and_then(|_| std::fs::OpenOptions::new().read(true).append(true).create(true).open(&path))
        .and_then(|mut file| {
            // Depois de um corte, o registro não pode colar na linha incompleta.
            let mut last = *b"\n";
            if file.seek(SeekFrom::End(0))? > 0 {
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            let start = if last == *b"\n" { "" } else { "\n" };
            // Uma única escrita por linha: a fila e um `--issue` gravam no mesmo arquivo.
            file.write_all(format!("{start}{line}").as_bytes())
        });
    if let Err(error) = written {
        eprintln!("autopilot: diário de uso não gravado em {}: {error}", path.display());
    }
}

/// Registros deste repo (campo `repo`, sem distinguir `id` repetido) e linhas ilegíveis.
pub fn read(store: &Store, repo: &str) -> (Vec<Value>, usize) {
    let path = path(store, repo);
    let bytes = std::fs::read(&path).unwrap_or_else(|error| {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("autopilot: diário de uso ilegível em {}: {error}", path.display());
        }
        Vec::new()
    });
    let mut records = Vec::new();
    let mut skipped = 0;
    // Por linha: um corte no meio de um caractere não derruba o arquivo inteiro.
    for line in String::from_utf8_lossy(&bytes).lines().filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str::<Value>(line) {
            Ok(record) if record.is_object() => {
                if record["repo"] == repo {
                    records.push(record);
                }
            }
            _ => skipped += 1,
        }
    }
    (records, skipped)
}

/// Um evento por linha; linha ilegível é ignorada.
pub fn events(raw: &str) -> Vec<Value> {
    raw.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn tokens(input: i64, cached: i64, output: i64) -> Value {
    json!({"input": input, "cached": cached, "output": output})
}

/// Campo de cache ausente vale 0; os demais são obrigatórios.
fn cache(usage: &Value, key: &str) -> Option<i64> {
    if usage[key].is_null() {
        Some(0)
    } else {
        int(&usage[key])
    }
}

/// Soma coluna a coluna; `None` sem parcelas, com campo desconhecido ou estouro.
fn add(parts: impl Iterator<Item = Option<[i64; 3]>>) -> Option<Value> {
    let mut sum: Option<[i64; 3]> = None;
    for part in parts {
        let (total, part) = (sum.unwrap_or_default(), part?);
        sum = Some([
            total[0].checked_add(part[0])?,
            total[1].checked_add(part[1])?,
            total[2].checked_add(part[2])?,
        ]);
    }
    sum.map(|[input, cached, output]| tokens(input, cached, output))
}

/// (cost_usd, tokens) do último `result`; nulos sem ele.
pub fn claude_totals(events: &[Value]) -> (Value, Value) {
    let Some(result) = events.iter().rev().find(|e| e["type"] == "result") else {
        return (Value::Null, Value::Null);
    };
    let sum = result["modelUsage"].as_object().and_then(|models| {
        add(models.values().map(|m| {
            let cached = cache(m, "cacheReadInputTokens")?;
            let input = int(&m["inputTokens"])?
                .checked_add(cached)?
                .checked_add(cache(m, "cacheCreationInputTokens")?)?;
            Some([input, cached, int(&m["outputTokens"])?])
        }))
    });
    (result["total_cost_usd"].clone(), sum.unwrap_or(Value::Null))
}

/// Soma dos `turn.completed`; nulo sem nenhum.
pub fn codex_tokens(chunk: &str) -> Value {
    let events = events(chunk);
    let turns = events.iter().filter(|e| e["type"] == "turn.completed").map(|turn| {
        let usage = &turn["usage"];
        Some([
            int(&usage["input_tokens"])?,
            cache(usage, "cached_input_tokens")?,
            int(&usage["output_tokens"])?,
        ])
    });
    add(turns).unwrap_or(Value::Null)
}

pub fn is_local_review(description: &str) -> bool {
    let d = description.to_lowercase();
    if d.contains("re-review") || d.starts_with("review") || d.starts_with("revis") {
        return true;
    }
    let words: Vec<_> = d.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let Some(at) = words.iter().position(|w| w.starts_with("review") || w.starts_with("revis")) else {
        return false;
    };
    // Palavra inteira: `implementation` é o objeto da revisão, não uma correção.
    let fix = |w: &str| matches!(w, "fix" | "fixes" | "fixing");
    let act = |w: &&str| {
        fix(w)
            || matches!(*w, "apply" | "address" | "implement")
            || w.starts_with("corrig")
            || w.starts_with("corrij")
    };
    // Corrigir achados: o verbo vem antes de "review", ou "fix" logo depois.
    !words[..at].iter().any(act) && !words.get(at + 1).is_some_and(|w| fix(w))
}

/// Crítico e revisões locais despachados numa sessão Claude.
pub fn subagents(raw: &str) -> Value {
    let events = events(raw);
    // Só as linhas legíveis: `critic_rounds` descarta o log inteiro com uma linha ruim.
    let clean: String = events.iter().map(|e| e.to_string() + "\n").collect();
    let rounds = critic_rounds(&clean);
    let mut rounds = rounds.as_array().into_iter().flatten();
    let blocks = |kind: &'static str| {
        events.iter().filter(move |e| e["type"] == kind).flat_map(|e| list(&e["message"], "content"))
    };
    let mut out = Vec::new();
    for call in blocks("assistant") {
        if call["type"] != "tool_use" || !matches!(text(call, "name"), "Agent" | "Task") {
            continue;
        }
        let input = &call["input"];
        let critic = input["subagent_type"] == "autopilot-critic";
        if !critic && !is_local_review(text(input, "description")) {
            continue;
        }
        let notices = || {
            events.iter().filter(|e| {
                e["type"] == "system" && e["subtype"] == "task_notification" && e["tool_use_id"] == call["id"]
            })
        };
        let usage = notices().rev().map(|e| &e["usage"]).find(|u| u.is_object());
        let usage = usage.unwrap_or(&Value::Null);
        let mut item = Map::new();
        item.insert("kind".into(), if critic { "critic" } else { "local-review" }.into());
        item.insert("description".into(), input["description"].clone());
        item.insert("duration_ms".into(), usage["duration_ms"].clone());
        item.insert("tokens_total".into(), usage["total_tokens"].clone());
        if critic {
            let round = rounds.next().unwrap_or(&Value::Null);
            item.insert("verdict".into(), round["verdict"].clone());
            item.insert("findings".into(), round["findings"].clone());
            // Sem parecer, os bloqueantes são desconhecidos, não zero.
            let blocking = if round["verdict"].is_null() { &Value::Null } else { &round["blocking"] };
            item.insert("blocking".into(), blocking.clone());
        } else {
            let summary = notices().rev().map(|e| text(e, "summary")).find(|s| !s.is_empty());
            let report = summary.map(str::to_string).or_else(|| {
                blocks("user")
                    .filter(|c| c["type"] == "tool_result" && c["tool_use_id"] == call["id"])
                    .map(|c| flat(&c["content"]))
                    .find(|t| !t.is_empty() && !t.starts_with("Async agent launched"))
            });
            if let Some((cut, _)) = report.as_deref().and_then(|r| r.char_indices().nth(REPORT_LIMIT)) {
                item.insert("report".into(), report.as_deref().map(|r| &r[..cut]).into());
                item.insert("truncated".into(), true.into());
            } else {
                item.insert("report".into(), report.into());
            }
        }
        out.push(Value::Object(item));
    }
    out.into()
}

/// Itens da seção `### Achados`; `None` quando ela não existe.
pub fn findings(body: &str) -> Option<Vec<String>> {
    let mut lines = body.lines();
    lines.find(|l| l.trim_end() == "### Achados")?;
    let section: Vec<_> = lines.take_while(|l| !l.starts_with("### ")).collect();
    let marker = Regex::new(r"^(\d+[.)]|[-*])\s").unwrap();
    let mut items: Vec<String> = Vec::new();
    // Antes do primeiro marcador, cada parágrafo é um item.
    let (mut marked, mut open) = (false, false);
    for line in section {
        if marker.is_match(line) {
            items.push(line.to_string());
            (marked, open) = (true, true);
        } else if !marked && line.trim().is_empty() {
            open = false;
        } else if open {
            let item = items.last_mut().expect("há um item aberto");
            item.push('\n');
            item.push_str(line);
        } else {
            items.push(line.to_string());
            open = true;
        }
    }
    Some(items.iter().map(|i| i.trim_end().to_string()).collect())
}

/// Parecer `VERDICT: X` + linhas `- `: veredito, achados e bloqueantes.
pub fn verdict_lines(text: &str) -> Option<(String, Vec<String>, i64)> {
    let mut lines = text.lines();
    let verdict = lines.next()?.strip_prefix("VERDICT: ")?;
    if !matches!(verdict, "APPROVED" | "REVISE" | "REJECT") {
        return None;
    }
    let found: Vec<String> = lines.filter(|l| l.starts_with("- ")).map(str::to_string).collect();
    let blocking = found.iter().filter(|l| !l.starts_with("- (nota)")).count() as i64;
    Some((verdict.to_string(), found, blocking))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn jsonl(events: &[Value]) -> String {
        events.iter().map(|e| e.to_string() + "\n").collect()
    }

    #[test]
    fn local_review_rule() {
        for yes in [
            "Re-review Task 1 fix round 1",
            "Review the fix commit",
            "Revisão final da branch",
            "Final code review",
            "Final implementation review",
            "Code review of Task 2 implementation",
            "Final review of entire implementation",
            "Final review of the bug fix",
        ] {
            assert!(is_local_review(yes), "{yes}");
        }
        for no in [
            "Fix final review findings",
            "Final-review fix wave",
            "Implement Task 2",
            "Address code review comments",
            "Corrigir achados da revisão",
            "Task 2 review fixes",
        ] {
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
            call(
                "a",
                "Agent",
                json!({"description": "Critic review of spec", "subagent_type": "autopilot-critic",
                                      "prompt": "MODE: spec\nROUND: 1/3"}),
            ),
            done("a", "VERDICT: REVISE\n- Escopo: demais.", 100),
            call(
                "b",
                "Agent",
                json!({"description": "Final code review", "subagent_type": "general-purpose"}),
            ),
            done("b", &"x".repeat(17000), 200),
            call("c", "Bash", json!({"description": "Show diff for review range", "command": "git diff"})),
        ]);
        let subs = subagents(&raw);
        assert_eq!(subs.as_array().unwrap().len(), 2);
        assert_eq!(
            (&subs[0]["kind"], &subs[0]["verdict"], &subs[0]["blocking"]),
            (&json!("critic"), &json!("REVISE"), &json!(1))
        );
        assert_eq!(
            (&subs[1]["kind"], &subs[1]["tokens_total"], &subs[1]["duration_ms"]),
            (&json!("local-review"), &json!(200), &json!(1000))
        );
        assert_eq!(subs[1]["report"].as_str().unwrap().chars().count(), 16000);
        assert_eq!(subs[1]["truncated"], true);
    }

    #[test]
    fn findings_reads_every_shape() {
        let body = |section: &str| {
            format!("**Veredito: REVISE**\n\n### Achados\n{section}\n\n### O que foi conferido\ntudo")
        };
        assert_eq!(
            findings(&body("1. **a.rs:3** quebra\n   no limite\n2. (nota) b")).unwrap(),
            ["1. **a.rs:3** quebra\n   no limite", "2. (nota) b"]
        );
        assert_eq!(findings(&body("- um\n- dois")).unwrap(), ["- um", "- dois"]);
        assert_eq!(
            findings(&body("O limite está errado em a.rs:3.\n\nFalta teste.")).unwrap(),
            ["O limite está errado em a.rs:3.", "Falta teste."]
        );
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

    #[test]
    fn outcome_takes_the_first_rule() {
        assert_eq!(outcome(true, true, Some("APPROVED"), true), "interrupted");
        assert_eq!(outcome(false, true, Some("APPROVED"), true), "error");
        assert_eq!(outcome(false, false, Some("REVISE"), true), "REVISE");
        assert_eq!(outcome(false, false, None, true), "blocked");
        assert_eq!(outcome(false, false, None, false), "ok");
    }

    #[test]
    fn verdict_lines_counts_blocking() {
        let (verdict, found, blocking) =
            verdict_lines("VERDICT: REVISE\n- A: x.\nsolto\n- (nota) B: y.").unwrap();
        assert_eq!((verdict.as_str(), found.len(), blocking), ("REVISE", 2, 1));
        assert_eq!(verdict_lines("VERDICT: TALVEZ\n- A: x."), None);
        assert_eq!(verdict_lines("sem parecer"), None);
    }

    #[test]
    fn subagents_survive_noisy_log() {
        let critic = call("a", "Task", json!({"subagent_type": "autopilot-critic"}));
        let local = call("b", "Agent", json!({"description": "Review Task 1"}));
        let result = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "b", "content": [{"type": "text", "text": "ok"}]}]}});
        let subs = subagents(&format!("aviso\n{}", jsonl(&[critic, local, result])));
        assert_eq!((&subs[0]["kind"], &subs[0]["blocking"]), (&json!("critic"), &Value::Null));
        assert_eq!((&subs[1]["report"], &subs[1]["tokens_total"]), (&json!("ok"), &Value::Null));
    }

    #[test]
    fn missing_token_field_is_unknown() {
        let claude = |usage: Value| claude_totals(&[json!({"type": "result", "modelUsage": {"a": usage}})]).1;
        assert_eq!(claude(json!({"inputTokens": 1, "outputTokens": 2})), tokens(1, 0, 2));
        assert_eq!(claude(json!({"inputTokens": 1})), Value::Null);
        assert_eq!(claude(json!({"inputTokens": "1", "outputTokens": 2})), Value::Null);
        assert_eq!(
            claude(json!({"inputTokens": 1, "outputTokens": 2, "cacheReadInputTokens": "x"})),
            Value::Null
        );
        let codex = |turn: Value| codex_tokens(&turn.to_string());
        let full = json!({"type": "turn.completed", "usage": {"input_tokens": 1, "output_tokens": 2}});
        assert_eq!(codex(full), tokens(1, 0, 2));
        assert_eq!(codex(json!({"type": "turn.completed", "usage": {"output_tokens": 2}})), Value::Null);
        assert_eq!(codex(json!({"type": "turn.completed"})), Value::Null);
    }

    #[test]
    fn token_overflow_is_unknown() {
        let max = json!({"inputTokens": i64::MAX, "outputTokens": 1});
        let done = json!({"type": "result", "modelUsage": {"a": max.clone(), "b": max}});
        assert_eq!(claude_totals(&[done]).1, Value::Null);
        let turn = json!({"type": "turn.completed", "usage": {"input_tokens": i64::MAX, "output_tokens": 1}});
        assert_eq!(codex_tokens(&format!("{turn}\n{turn}\n")), Value::Null);
    }

    #[test]
    fn append_after_truncated_line() {
        let dir = std::env::temp_dir().join(format!("autopilot-usage-{}", crate::codex::unique()));
        let store = Store { dir: dir.clone() };
        std::fs::create_dir_all(dir.join("usage")).unwrap();
        std::fs::write(path(&store, "a/b"), "{cortada").unwrap();
        append(&store, "a/b", json!({"kind": "call"}));
        let (records, skipped) = read(&store, "a/b");
        assert_eq!((records.len(), skipped), (1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn findings_keeps_paragraphs_before_first_marker() {
        let body = "### Achados\nSolto em a.rs:3\nsegue.\n\nOutro.\n1. um\n\n   mais\n- dois";
        assert_eq!(
            findings(body).unwrap(),
            ["Solto em a.rs:3\nsegue.", "Outro.", "1. um\n\n   mais", "- dois"]
        );
    }
}
