//! Relatório de custo e detecções por fase.
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use serde_json::Value;

use crate::github::{origin_repo, valid_repo};
use crate::json::{int, list, text, truthy};
use crate::state::{Store, SCHEMA};
use crate::{platform, proc, usage, Res, Stop};

const USAGE: &str = "uso: autopilot usage [dono/repo] [--issue N]";

/// Soma só o que se conhece; o desconhecido é contado, nunca vira zero.
#[derive(Clone, Copy, Default)]
struct Cost {
    usd: f64,
    known: bool,
    unknown: usize,
}

impl Cost {
    fn add(&mut self, usd: Option<f64>) {
        match usd {
            Some(usd) => {
                self.usd += usd;
                self.known = true;
            }
            None => self.unknown += 1,
        }
    }

    fn merge(&mut self, other: Cost) {
        self.usd += other.usd;
        self.known |= other.known;
        self.unknown += other.unknown;
    }

    fn show(self) -> String {
        match self {
            Cost { known: false, .. } => "indisponível".into(),
            Cost { usd, unknown: 0, .. } => format!("US$ {usd:.2}"),
            Cost { usd, unknown, .. } => format!("US$ {usd:.2} (+{unknown} sem custo)"),
        }
    }
}

/// O que um estado (`repo` + `started_at`) diz de uma issue.
#[derive(Default)]
struct Pair<'a> {
    rows: Vec<&'a Value>,
    pending: Vec<&'a Value>,
}

impl<'a> Pair<'a> {
    fn entries(&self) -> impl Iterator<Item = &&'a Value> {
        self.rows.iter().chain(&self.pending)
    }

    /// Linha do ledger; sem ela, o pendente.
    fn cost(&self) -> Option<f64> {
        let source = if self.rows.is_empty() { &self.pending } else { &self.rows };
        source.iter().filter_map(|r| r["cost_usd"].as_f64()).reduce(f64::max)
    }

    fn any(&self, field: impl Fn(&Value) -> bool) -> bool {
        self.entries().any(|r| field(r))
    }

    fn ran_models(&self) -> bool {
        self.any(|r| r["models"].as_object().is_some_and(|m| !m.is_empty()))
    }

    fn used_codex(&self) -> bool {
        self.any(|r| truthy(&r["models"]["codex"]))
    }

    /// Rodou modelo e o estado não tem o custo.
    fn unpriced(&self) -> bool {
        self.ran_models() && self.cost().is_none_or(|usd| usd <= 0.005)
    }
}

#[derive(Default)]
struct Issue<'a> {
    calls: Vec<&'a Value>,
    ci: Vec<&'a Value>,
    pairs: BTreeMap<(&'a str, &'a str), Pair<'a>>,
}

impl Issue<'_> {
    fn logged(&self) -> bool {
        !self.calls.is_empty() || !self.ci.is_empty()
    }

    fn status(&self, merged: &dyn Fn(&str) -> bool) -> &'static str {
        let rows = || self.pairs.values().flat_map(|p| &p.rows);
        let entries = || self.pairs.values().flat_map(Pair::entries);
        if rows().any(|r| r["status"] == "merged")
            || entries().filter_map(|r| r["pr"].as_str()).collect::<HashSet<_>>().into_iter().any(merged)
        {
            return "entregue";
        }
        // `skipped` só vale quando não há outra linha.
        let last = rows().max_by_key(|r| (r["status"] != "skipped", text(r, "at")));
        match last.map(|r| text(r, "status")) {
            Some("ready") => "pronta (merge não confirmado)",
            Some("blocked") => "bloqueada",
            Some("skipped") => "pulada",
            _ if !self.calls.is_empty() && self.calls.iter().all(|c| c["run"].is_null()) => "avulsa",
            _ => "em andamento",
        }
    }

    /// Custo das issues com diário e a parte que só o ledger conhece.
    fn cost(&self) -> (Cost, f64) {
        let mut total = Cost::default();
        for call in &self.calls {
            total.add(call["cost_usd"].as_f64());
        }
        let mut missing = 0.0;
        for ((key, started_at), pair) in &self.pairs {
            let ours: Vec<_> = self
                .calls
                .iter()
                .filter(|c| c["run"]["key"] == *key && c["run"]["started_at"] == *started_at)
                .collect();
            let logged: f64 =
                ours.iter().filter(|c| c["counted"] == true).filter_map(|c| c["cost_usd"].as_f64()).sum();
            let left = pair.cost().unwrap_or(0.0) - logged;
            if left > 0.005 {
                missing += left;
            }
            if ours.is_empty() && (pair.unpriced() || pair.used_codex()) {
                total.unknown += 1;
            }
        }
        if missing > 0.0 {
            total.add(Some(missing));
        }
        (total, missing)
    }

    /// Issue sem diário: vale o ledger, e o Codex não informa USD.
    fn ledger_cost(&self) -> Cost {
        let mut total = Cost::default();
        for pair in self.pairs.values() {
            if pair.unpriced() {
                total.add(None);
                continue;
            }
            total.add(pair.cost());
            // O custo do Codex não está no valor somado.
            if pair.used_codex() {
                total.add(None);
            }
        }
        total
    }
}

fn collect<'a>(records: &'a [Value], states: &'a [Value]) -> BTreeMap<i64, Issue<'a>> {
    let mut issues: BTreeMap<i64, Issue> = BTreeMap::new();
    let (mut ids, mut reds) = (HashSet::new(), HashSet::new());
    for record in records {
        if record["id"].as_str().is_some_and(|id| !ids.insert(id)) {
            continue;
        }
        let Some(n) = int(&record["issue"]) else { continue };
        if record["kind"] == "call" {
            issues.entry(n).or_default().calls.push(record);
        } else if record["kind"] == "ci" && reds.insert((n, text(record, "sha"))) {
            issues.entry(n).or_default().ci.push(record);
        }
    }
    for state in states {
        let id = (text(state, "repo"), text(state, "started_at"));
        for row in list(state, "ledger") {
            if let Some(n) = int(&row["n"]) {
                issues.entry(n).or_default().pairs.entry(id).or_default().rows.push(row);
            }
        }
        let pending = &state["pending"];
        if let Some(n) = int(&pending["issue"]) {
            issues.entry(n).or_default().pairs.entry(id).or_default().pending.push(pending);
        }
    }
    issues
}

fn short(sha: &str) -> String {
    sha.chars().take(12).collect()
}

fn tokens(calls: &[&Value]) -> String {
    let (mut sum, mut known, mut unknown) = ([0i64; 3], 0, 0);
    for call in calls {
        let t = &call["tokens"];
        match (int(&t["input"]), int(&t["cached"]), int(&t["output"])) {
            (Some(input), Some(cached), Some(output)) => {
                for (total, part) in sum.iter_mut().zip([input, cached, output]) {
                    *total = total.saturating_add(part);
                }
                known += 1;
            }
            _ => unknown += 1,
        }
    }
    if known == 0 {
        return "tokens: indisponíveis".into();
    }
    let [input, cached, output] = sum;
    let partial = if unknown > 0 { format!(" (+{unknown} sem tokens)") } else { String::new() };
    format!("tokens: entrada {input} (cache {cached}), saída {output}{partial}")
}

fn subagents<'a>(calls: &[&'a Value], kind: &'a str) -> impl Iterator<Item = &'a Value> {
    let all: Vec<&Value> = calls.iter().flat_map(|c| list(c, "subagents")).collect();
    all.into_iter().filter(move |s| s["kind"] == kind)
}

/// Uma linha por `(stage, provider)`, na ordem em que apareceram.
fn phases(out: &mut String, calls: &[&Value], detail: bool) {
    let mut groups: Vec<((&str, &str), Vec<&Value>)> = Vec::new();
    for call in calls {
        let key = (text(call, "stage"), text(call, "provider"));
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(group) => group.1.push(call),
            None => groups.push((key, vec![call])),
        }
    }
    for ((stage, provider), calls) in groups {
        let mut results: Vec<(&str, usize)> = Vec::new();
        let mut cost = Cost::default();
        for call in &calls {
            let result = text(call, "result");
            match results.iter_mut().find(|r| r.0 == result) {
                Some(found) => found.1 += 1,
                None => results.push((result, 1)),
            }
            cost.add(call["cost_usd"].as_f64());
        }
        let results: Vec<_> = results.iter().map(|(name, n)| format!("{name} {n}")).collect();
        let seconds: i64 = calls.iter().filter_map(|c| int(&c["duration_s"])).sum();
        let _ = writeln!(
            out,
            "  {stage} ({provider}): {} chamada(s) · {seconds}s · {} · {} · {}",
            calls.len(),
            results.join(", "),
            tokens(&calls),
            cost.show()
        );
        for (kind, name) in [("critic", "crítico"), ("local-review", "revisão local")] {
            let found: Vec<_> = subagents(&calls, kind).collect();
            if found.is_empty() {
                continue;
            }
            // Um valor ausente torna a soma desconhecida.
            let sum = |key: &str| found.iter().map(|s| int(&s[key])).sum::<Option<i64>>();
            let time =
                sum("duration_ms").map_or("duração indisponível".into(), |ms| format!("{}s", ms / 1000));
            let used = sum("tokens_total").map_or("tokens indisponíveis".into(), |t| format!("{t} tokens"));
            let _ = writeln!(
                out,
                "    subagente {name}: {} · {time} · {used} · custo incluído na fase, indisponível em separado",
                found.len()
            );
        }
        if detail {
            for call in &calls {
                let _ = writeln!(out, "    log: {}", text(call, "log"));
            }
        }
    }
}

/// Texto livre (achado ou parecer) recuado sob a sua detecção.
fn quote(out: &mut String, body: &str) {
    for line in body.lines() {
        let _ = writeln!(out, "      {line}");
    }
}

fn quote_findings(out: &mut String, source: &Value) {
    for finding in list(source, "findings").iter().filter_map(Value::as_str) {
        quote(out, finding);
    }
}

fn local_review(out: &mut String, calls: &[&Value], detail: bool) {
    out.push_str("  revisão local:");
    let codex: Vec<_> = calls.iter().filter(|c| c["stage"] == "local-review").collect();
    let claude: Vec<_> = subagents(calls, "local-review").collect();
    if codex.is_empty() && claude.is_empty() {
        out.push_str(" sem registro\n");
        return;
    }
    out.push('\n');
    for call in codex {
        let count = int(&call["blocking"]).map_or("sem contagem".into(), |n| format!("{n} bloqueante(s)"));
        let _ = writeln!(out, "    codex: {}, {count}", text(call, "result"));
        if detail {
            quote_findings(out, call);
        }
    }
    if !claude.is_empty() {
        let _ = writeln!(out, "    claude: {} parecer(es), sem contagem", claude.len());
        if detail {
            for review in &claude {
                let Some(report) = review["report"].as_str() else { continue };
                quote(out, report);
                if review["truncated"] == true {
                    quote(out, "[parecer cortado]");
                }
            }
        }
    }
}

/// Uma detecção da revisão no PR e o que o diário acrescenta a ela.
struct Review<'a> {
    verdict: &'a str,
    sha: &'a str,
    line: String,
    extra: String,
    /// Já casada com um registro do diário.
    logged: bool,
}

impl<'a> Review<'a> {
    fn new(source: &'a Value, verdict: &'a str, lead: &str, tail: &str) -> Self {
        let count = int(&source["blocking"]).map_or("?".into(), |n| n.to_string());
        let sha = text(source, "sha");
        let line = format!("    {lead}{verdict}, {count} bloqueante(s), {}{tail}\n", short(sha));
        Review { verdict, sha, line, extra: String::new(), logged: false }
    }
}

/// Rodadas do ledger mais as revisões que só o diário tem (a fase avulsa não
/// grava rodada); os achados ficam sob a revisão que os produziu.
fn pr_review(out: &mut String, issue: &Issue, detail: bool) {
    let mut reviews: Vec<Review> = Vec::new();
    for entry in issue.pairs.values().flat_map(Pair::entries) {
        for source in list(entry, "review") {
            let lead = format!("rodada {} ", source["round"]);
            let review = Review::new(source, text(source, "verdict"), &lead, "");
            if !reviews.iter().any(|r| r.line == review.line) {
                reviews.push(review);
            }
        }
    }
    for call in issue.calls.iter().filter(|c| c["stage"] == "review") {
        let verdict = text(call, "result");
        if !matches!(verdict, "APPROVED" | "REVISE" | "REJECT") {
            continue;
        }
        let sha = text(call, "sha");
        // Sem `run` a chamada não passou pela fila: não é rodada do ledger.
        let found = reviews
            .iter()
            .position(|r| !call["run"].is_null() && !r.logged && r.verdict == verdict && r.sha == sha);
        let index = found.unwrap_or_else(|| {
            reviews.push(Review::new(call, verdict, "", " (sem rodada no ledger)"));
            reviews.len() - 1
        });
        let review = &mut reviews[index];
        review.logged = true;
        if call["findings"].is_null() {
            let _ = writeln!(review.extra, "      achados indisponíveis ({})", text(call, "url"));
        } else if detail {
            quote_findings(&mut review.extra, call);
        }
    }
    let body: String = reviews.iter().flat_map(|r| [r.line.as_str(), r.extra.as_str()]).collect();
    let empty = if body.is_empty() { " sem registro" } else { "" };
    let _ = write!(out, "  revisão no PR:{empty}\n{body}");
}

pub fn render(
    records: &[Value],
    skipped: usize,
    states: &[Value],
    merged: &dyn Fn(&str) -> bool,
    only: Option<i64>,
) -> String {
    let issues = collect(records, states);
    let wanted = |n: &i64| only.is_none_or(|o| o == *n);
    let detail = only.is_some();
    let mut out = String::new();

    let (mut total, mut delivered) = (Cost::default(), Cost::default());
    let (mut priced, mut partial, mut unpriced) = (0, 0, 0);
    let (mut ready, mut open) = ((0, Cost::default()), (0, Cost::default()));
    for (n, issue) in issues.iter().filter(|(n, i)| wanted(n) && i.logged()) {
        let status = issue.status(merged);
        let (cost, missing) = issue.cost();
        let _ = writeln!(out, "#{n} · {status} · {}", cost.show());
        phases(&mut out, &issue.calls, detail);
        if missing > 0.0 {
            let _ = writeln!(out, "  sem detalhe (ledger): US$ {missing:.2}");
        }
        local_review(&mut out, &issue.calls, detail);
        if issue.ci.is_empty() {
            out.push_str("  CI: nenhum registro\n");
        } else {
            out.push_str("  CI:\n");
            for red in &issue.ci {
                let failed: Vec<_> = list(red, "failed").iter().filter_map(Value::as_str).collect();
                let _ = writeln!(out, "    {}: {}", short(text(red, "sha")), failed.join(", "));
            }
        }
        pr_review(&mut out, issue, detail);
        out.push('\n');

        total.merge(cost);
        match status {
            "entregue" if cost.known => {
                delivered.merge(cost);
                priced += 1;
                partial += usize::from(cost.unknown > 0);
            }
            "entregue" => unpriced += 1,
            "pronta (merge não confirmado)" => {
                ready.0 += 1;
                ready.1.merge(cost);
            }
            _ => {
                open.0 += 1;
                open.1.merge(cost);
            }
        }
    }

    if !detail {
        let average = if priced > 0 {
            format!("US$ {:.2}", delivered.usd / priced as f64)
        } else {
            "indisponível".into()
        };
        let sum = |(n, cost): (usize, Cost)| {
            if n == 0 {
                "0 issue(s)".into()
            } else {
                format!("{n} issue(s), {}", cost.show())
            }
        };
        let _ = writeln!(out, "Custo conhecido (issues com diário): {}", total.show());
        let _ = writeln!(
            out,
            "Média por issue entregue: {average} ({priced} entregue(s) com custo; {partial} com custo parcial; \
             {unpriced} sem custo, fora da média)"
        );
        let _ = writeln!(out, "Prontas não confirmadas: {}", sum(ready));
        let _ = writeln!(out, "Não entregues: {}", sum(open));
    }

    let mut subtotal = Cost::default();
    let mut header = false;
    for (n, issue) in issues.iter().filter(|(n, i)| wanted(n) && !i.logged()) {
        if !header {
            out.push_str("\nSó no ledger (sem registro no diário)\n");
            header = true;
        }
        let cost = issue.ledger_cost();
        subtotal.merge(cost);
        let _ = writeln!(out, "#{n} · {} · {}", issue.status(merged), cost.show());
        out.push_str("  revisão local: sem registro\n  CI: sem registro\n");
        pr_review(&mut out, issue, detail);
    }
    if header && !detail {
        let _ = writeln!(out, "Subtotal só no ledger: {}", subtotal.show());
    }

    if let Some(n) = only.filter(|n| !issues.contains_key(n)) {
        let _ = writeln!(out, "Sem registro para a issue {n}.");
    }
    out.push_str("\nClaude não separa planejamento e implementação.\n");
    out.push_str("CI verde, falha de infraestrutura e CI não alcançado não geram registro.\n");
    if skipped > 0 {
        let _ = writeln!(out, "{skipped} linha(s) ilegível(is) pulada(s)");
    }
    // Achados e nomes de check vêm de fora: nada de sequência de terminal.
    out.chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect()
}

/// Estados atuais, arquivados e de `--issue` deste repo.
fn states(store: &Store, repo: &str) -> Vec<Value> {
    let mut paths: Vec<_> = std::fs::read_dir(&store.dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    let single = format!("{repo}@issue-");
    paths
        .iter()
        .filter_map(|path| {
            let state = std::fs::read_to_string(path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .filter(Value::is_object);
            if state.is_none() {
                eprintln!("aviso: estado ilegível ignorado: {}", path.display());
            }
            state
        })
        .filter(|s| int(&s["schema"]) == Some(SCHEMA))
        .filter(|s| text(s, "repo") == repo || text(s, "repo").starts_with(&single))
        .collect()
}

fn merged(url: &str) -> Res<bool> {
    let query = proc::gh().args(["pr", "view", url, "--json", "state"]).timeout(usage::gh_timeout());
    Ok(query.json()?["state"] == "MERGED")
}

/// `autopilot usage [dono/repo] [--issue N]`.
pub fn cli(args: &[String]) -> Res<i32> {
    let fail = || Stop::with(64, USAGE);
    let (mut repo, mut only) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let (flag, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(f, v)| (f, Some(v)));
        if flag == "--issue" && only.is_none() {
            let value = inline.or_else(|| args.next().map(String::as_str));
            let n = value.and_then(|v| v.parse::<i64>().ok()).filter(|n| *n > 0);
            only = Some(n.ok_or_else(fail)?);
        } else if !arg.starts_with('-') && repo.is_none() {
            repo = Some(arg.clone());
        } else {
            return Err(fail());
        }
    }
    let repo = repo.or_else(origin_repo).filter(|r| valid_repo(r)).ok_or_else(fail)?;
    let store = Store::from_env();
    let (records, skipped) = usage::read(&store, &repo);
    let states = states(&store, &repo);
    if records.is_empty() && states.is_empty() && skipped == 0 && only.is_none() {
        println!("Sem registros para {repo}.");
    } else {
        let failed = Cell::new(0);
        let merged = |url: &str| {
            merged(url).unwrap_or_else(|_| {
                failed.set(failed.get() + 1);
                false
            })
        };
        let report = render(&records, skipped, &states, &merged, only);
        // Interrompido, as consultas restantes falham: o relatório sairia errado.
        platform::check_cancelled()?;
        if failed.get() > 0 {
            eprintln!(
                "aviso: {} consulta(s) de PR falharam; entregas podem faltar no relatório",
                failed.get()
            );
        }
        print!("{report}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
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
        let out = show(
            &[call("a", 1, "o/r", Value::Null, true)],
            &[state("o/r", vec![row(1, "blocked", 0.0)], Value::Null)],
        );
        assert!(out.contains("#1 · bloqueada · indisponível"), "{out}");
        assert!(!out.contains("US$ 0.00"), "{out}");
    }

    #[test]
    fn average_mixes_claude_and_codex_and_counts_blocked() {
        let mut codex = call("c", 2, "o/r", Value::Null, true);
        codex["provider"] = json!("codex");
        let records =
            [call("a", 1, "o/r", json!(1.0), true), call("b", 1, "o/r@issue-1", json!(3.0), true), codex];
        let states = [
            state("o/r", vec![row(1, "blocked", 1.0), row(2, "merged", 0.0)], Value::Null),
            state("o/r@issue-1", vec![row(1, "merged", 3.0)], Value::Null),
        ];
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
        let pending =
            json!({"issue": 6, "n": 6, "cost_usd": 5.0, "models": {"dev": "m"}, "review": [], "pr": null});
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
        assert!(
            out.contains("Só no ledger (sem registro no diário)") && out.contains("#7 · entregue · US$ 2.00"),
            "{out}"
        );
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
        let records = [
            call("a", 1, "o/r", json!(2.0), true),
            call("b", 1, "o/r", Value::Null, true),
            json!({"kind": "ci", "id": "x", "repo": "o/r", "issue": 1, "sha": "aaaaaaaaaaaaaaaa", "failed": ["tests"]}),
            json!({"kind": "ci", "id": "y", "repo": "o/r", "issue": 1, "sha": "aaaaaaaaaaaaaaaa", "failed": ["tests"]}),
        ];
        let out = show(&records, &[state("o/r", vec![row(1, "merged", 2.0)], Value::Null)]);
        assert!(out.contains("#1 · entregue · US$ 2.00 (+1 sem custo)"), "{out}");
        assert!(out.contains("1 com custo parcial"), "{out}");
        assert_eq!(out.matches("aaaaaaaaaaaa: tests").count(), 1, "{out}");
        assert!(out.contains("revisão local:"), "{out}");
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let ci = json!({"kind": "ci", "id": "x", "repo": "o/r", "issue": 1, "sha": "a", "failed": ["te\u{1b}[2Jsts\u{7}"]});
        let out = show(&[ci], &[]);
        assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
        assert!(out.contains("a: te [2Jsts "), "{out:?}");
    }

    #[test]
    fn ledger_only_cost_that_ran_models_is_never_zero() {
        let out = show(&[], &[state("o/r", vec![row(1, "blocked", 0.0)], Value::Null)]);
        assert!(out.contains("#1 · bloqueada · indisponível"), "{out}");
        assert!(!out.contains("US$ 0.00"), "{out}");
        let mut mixed = row(2, "merged", 3.0);
        mixed["models"] = json!({"codex": "m"});
        let out = show(&[], &[state("o/r", vec![mixed], Value::Null)]);
        assert!(out.contains("#2 · entregue · US$ 3.00 (+1 sem custo)"), "{out}");
    }

    #[test]
    fn a_later_skipped_row_hides_nothing() {
        let mut skipped = row(1, "skipped", 0.0);
        skipped["at"] = json!("2027-01-02T00:00:00Z");
        skipped["models"] = json!({});
        let states = [
            state("o/r", vec![row(1, "blocked", 1.0)], Value::Null),
            state("o/r@issue-1", vec![skipped.clone()], Value::Null),
        ];
        let out = show(&[], &states);
        assert!(out.contains("#1 · bloqueada"), "{out}");
        let out = show(&[], &[state("o/r", vec![skipped], Value::Null)]);
        assert!(out.contains("#1 · pulada"), "{out}");
    }

    #[test]
    fn claude_cost_fully_in_the_ledger_is_not_partial() {
        let states = [
            state("o/r", vec![row(1, "merged", 1.0)], Value::Null),
            state("o/r@issue-1", vec![row(1, "blocked", 2.0)], Value::Null),
        ];
        let out = show(&[call("a", 1, "o/r", json!(1.0), true)], &states);
        assert!(out.contains("#1 · entregue · US$ 3.00\n"), "{out}");
        let mut codex = row(1, "blocked", 2.0);
        codex["models"] = json!({"codex": "m"});
        let states = [states[0].clone(), state("o/r@issue-1", vec![codex], Value::Null)];
        let out = show(&[call("a", 1, "o/r", json!(1.0), true)], &states);
        assert!(out.contains("#1 · entregue · US$ 3.00 (+1 sem custo)"), "{out}");
    }

    #[test]
    fn truncated_local_review_is_marked() {
        let mut deliver = call("a", 1, "o/r", json!(1.0), true);
        deliver["subagents"] = json!([{"kind": "local-review", "report": "parecer", "truncated": true}]);
        let out = render(&[deliver], 0, &[], &|_| false, Some(1));
        assert!(out.contains("parecer\n      [parecer cortado]"), "{out}");
    }

    fn review(id: &str, run: &str, verdict: &str, sha: &str, finding: &str) -> Value {
        let mut record = call(id, 1, run, json!(1.0), false);
        record["stage"] = json!("review");
        record["result"] = json!(verdict);
        record["blocking"] = json!(2);
        record["sha"] = json!(sha);
        record["findings"] = json!([finding]);
        record
    }

    #[test]
    fn standalone_review_is_a_detection() {
        let mut alone = review("a", "o/r", "REVISE", "aaaaaaaaaaaaaaaa", "1. quebra");
        alone["run"] = Value::Null;
        let out = show(std::slice::from_ref(&alone), &[]);
        assert!(
            out.contains(
                "revisão no PR:\n    REVISE, 2 bloqueante(s), aaaaaaaaaaaa (sem rodada no ledger)\n"
            ),
            "{out}"
        );
        let out = render(&[alone], 0, &[], &|_| false, Some(1));
        assert!(out.contains("(sem rodada no ledger)\n      1. quebra\n"), "{out}");
    }

    #[test]
    fn findings_stay_under_their_round() {
        let mut done = row(1, "merged", 2.0);
        done["review"] = json!([
            {"round": 1, "verdict": "REVISE", "blocking": 2, "sha": "aaaaaaaaaaaaaaaa"},
            {"round": 2, "verdict": "APPROVED", "blocking": 0, "sha": "bbbbbbbbbbbbbbbb"},
        ]);
        let records = [
            review("a", "o/r", "REVISE", "aaaaaaaaaaaaaaaa", "1. quebra"),
            review("b", "o/r", "APPROVED", "bbbbbbbbbbbbbbbb", "1. (nota) nome"),
        ];
        let out = render(&records, 0, &[state("o/r", vec![done], Value::Null)], &|_| false, Some(1));
        assert!(
            out.contains(
                "    rodada 1 REVISE, 2 bloqueante(s), aaaaaaaaaaaa\n      1. quebra\n    \
                 rodada 2 APPROVED, 0 bloqueante(s), bbbbbbbbbbbb\n      1. (nota) nome\n"
            ),
            "{out}"
        );
        assert!(!out.contains("sem rodada no ledger"), "{out}");
    }

    fn total_only_diary(out: &str) {
        assert!(out.contains("Custo conhecido (issues com diário): US$ 1.00"), "{out}");
    }
}
