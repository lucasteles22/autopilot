//! Arquivo de estado do Autopilot (schema 2): fila, passo pendente e ledger.
//! Este módulo é o único que escreve nesse arquivo.
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::json::{int, list, num, truthy};
use crate::lock::{valid_resource, Owner};
use crate::{Res, Stop};

pub const SCHEMA: i64 = 2;

const USAGE: &str = "uso:
  autopilot state path     <owner/repo>
  autopilot state init     [--reset] <owner/repo> <queue-json>
  autopilot state next     <owner/repo>
  autopilot state phase    <owner/repo> <issue> <fase>
  autopilot state pending  <owner/repo> [pending-json]
  autopilot state record   <owner/repo> <result-json>
  autopilot state failures <owner/repo>
  autopilot state envcost  <owner/repo> [usd]
  autopilot state summary  <owner/repo>
  autopilot state active   <owner/repo> [--except <chave>]
  autopilot state lock     <owner/repo> <fila|issue-N>
  autopilot state unlock   <owner/repo> <fila|issue-N> [--force]
  autopilot state unlock   <owner/repo> --mine
  autopilot state holds    <owner/repo> <fila|issue-N>   (0 = desta sessão)
  autopilot state repo                                    (owner/repo do origin)

<owner/repo> é a chave do estado. A execução `--issue N` usa a chave
<owner/repo>@issue-<N>, que vira um arquivo próprio.";

pub fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Tudo fora de [A-Za-z0-9._-] vira hífen (por byte, como o `tr` original), o
/// que impede um nome de repositório de escapar do diretório de estado.
pub fn slug(key: &str) -> String {
    key.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"._-".contains(&b) { b as char } else { '-' })
        .collect()
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn bad(message: impl Into<String>) -> Stop {
    Stop::with(65, message)
}

/// Escreve ao lado e renomeia: uma interrupção nunca deixa o arquivo pela metade.
pub fn write_atomic(path: &Path, text: &str) -> Res<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".tmp.{}", std::process::id()));
    let temp = PathBuf::from(name);
    let result = fs::write(&temp, text).and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    Ok(result?)
}

/// Estados correntes do diretório. Os arquivados (`<nome>.<horário>.json`) ficam
/// de fora.
pub fn current_files(dir: &Path) -> Vec<PathBuf> {
    let archived = regex::Regex::new(r"\.\d{8}T\d.*Z.*\.json$").unwrap();
    let mut paths: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            p.is_file() && name.ends_with(".json") && !archived.is_match(&name)
        })
        .collect();
    paths.sort();
    paths
}

#[derive(Clone, Debug)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// O diretório continua em ~/.claude/state/autopilot para os dois harnesses.
    pub fn from_env() -> Self {
        let dir = std::env::var_os("AUTOPILOT_STATE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
        Self { dir: dir.unwrap_or_else(|| home().join(".claude/state/autopilot")) }
    }

    pub fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{}.json", slug(key)))
    }

    pub fn load(&self, key: &str) -> Res<Value> {
        let path = self.path(key);
        if !path.is_file() {
            return Err(Stop::with(66, format!("sem estado para {key} ({})", path.display())));
        }
        let state: Value = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(Value::is_object)
            .unwrap_or(Value::Null);
        if int(&state["schema"]) != Some(SCHEMA) {
            let found = if truthy(&state["schema"]) { state["schema"].to_string() } else { "0".into() };
            return Err(Stop::with(
                67,
                format!("schema incompatível: esperado {SCHEMA}, encontrado {found} em {}", path.display()),
            ));
        }
        Ok(state)
    }

    fn save(&self, key: &str, state: &Value) -> Res<()> {
        write_atomic(&self.path(key), &format!("{}\n", serde_json::to_string_pretty(state)?))
    }

    fn queue<'a>(&self, key: &str, state: &'a Value) -> Res<&'a Vec<Value>> {
        state["queue"]
            .as_array()
            .ok_or_else(|| bad(format!("queue não é um array em {}; nada gravado", self.path(key).display())))
    }

    fn archive(&self, key: &str, why: &str) -> Res<()> {
        let from = self.path(key);
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let base = slug(key);
        let mut to = self.dir.join(format!("{base}.{stamp}.json"));
        let mut i = 1;
        while to.exists() {
            to = self.dir.join(format!("{base}.{stamp}-{i}.json"));
            i += 1;
        }
        fs::rename(&from, &to)?;
        let entries = fs::read_to_string(&to)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map_or("?".into(), |v| list(&v, "ledger").len().to_string());
        eprintln!("estado de {key} arquivado em {} ({why}; {entries} entradas no ledger)", to.display());
        Ok(())
    }

    pub fn init(&self, key: &str, queue: &str, reset: bool) -> Res<()> {
        let queue: Vec<Value> =
            serde_json::from_str(queue).map_err(|_| bad("queue precisa ser um array JSON"))?;
        // Sem `n` inteiro, `next` relataria "fila vazia" sobre uma fila cheia.
        let mut seen = Vec::new();
        let mut repeated = Vec::new();
        for (i, item) in queue.iter().enumerate() {
            let n = int(&item["n"])
                .ok_or_else(|| bad(format!("elemento {i} da fila não tem `n` inteiro: {item}")))?;
            if seen.contains(&n) && !repeated.contains(&n) {
                repeated.push(n);
            }
            seen.push(n);
        }
        if !repeated.is_empty() {
            repeated.sort_unstable();
            let all: Vec<_> = repeated.iter().map(i64::to_string).collect();
            return Err(bad(format!("fila tem `n` repetido: {}", all.join(", "))));
        }

        let path = self.path(key);
        if path.is_file() {
            if reset {
                self.archive(key, "--reset")?;
            } else {
                self.guard_pending(key, &path)?;
            }
        }
        fs::create_dir_all(&self.dir)?;
        self.save(
            key,
            &json!({"schema": SCHEMA, "repo": key, "started_at": now(), "queue": queue, "current": null,
                    "ledger": [], "consecutive_failures": 0, "environment_cost_usd": 0, "pending": null}),
        )
    }

    /// `init` recusa trabalho pendente e arquiva uma fila já concluída.
    fn guard_pending(&self, key: &str, path: &Path) -> Res<()> {
        let at = path.display();
        let hint = "Inspecione o arquivo, ou use `init --reset` para descartá-lo conscientemente.";
        let old = fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(Value::is_object)
            .ok_or_else(|| {
                bad(format!(
                    "estado existente em {at} é ilegível (não é um objeto JSON); nada foi escrito.\n{hint}"
                ))
            })?;
        let left = old["queue"].as_array().map(Vec::len).ok_or_else(|| {
            bad(format!(
                "estado existente em {at} não tem uma fila legível (`.queue` não é array); nada foi escrito.\n{hint}"
            ))
        })?;
        if left > 0 {
            let exit = if int(&old["schema"]) == Some(SCHEMA) {
                "Use --resume para continuar essa noite, ou `init --reset` para descartá-la.".to_string()
            } else {
                let schema = if truthy(&old["schema"]) { old["schema"].to_string() } else { "0".into() };
                format!(
                    "O schema é {schema}, incompatível com {SCHEMA}: `--resume` sairia 67. \
                     Aqui `init --reset` é a única saída."
                )
            };
            return Err(bad(format!(
                "estado de {key} tem {left} issue(s) pendentes na fila ({at}); nada foi escrito.\n{exit}"
            )));
        }
        if !list(&old, "ledger").is_empty() {
            self.archive(key, "noite anterior concluída (fila vazia)")?;
        }
        Ok(())
    }

    /// Cabeça da fila. `None` é o fim normal. Uma cabeça malformada é erro 65.
    pub fn next(&self, key: &str) -> Res<Option<i64>> {
        let state = self.load(key)?;
        match self.queue(key, &state)?.first() {
            None => Ok(None),
            Some(head) => int(&head["n"]).map(Some).ok_or_else(|| {
                bad(format!("cabeça da fila sem `n` inteiro em {}: {head}", self.path(key).display()))
            }),
        }
    }

    pub fn phase(&self, key: &str, issue: i64, phase: &str) -> Res<()> {
        let mut state = self.load(key)?;
        state["current"] = json!({"n": issue, "phase": phase});
        self.save(key, &state)
    }

    pub fn pending(&self, key: &str) -> Res<Value> {
        Ok(self.load(key)?["pending"].take())
    }

    /// Passo em que a cabeça da fila está parada. Só o que foi concluído
    /// sobrevive: uma fase interrompida no meio é refeita.
    pub fn set_pending(&self, key: &str, raw: &str) -> Res<()> {
        let mut state = self.load(key)?;
        let p: Value = serde_json::from_str(raw)
            .map_err(|_| bad(format!("pending inválido (JSON inválido) em: [{raw}]")))?;
        if let Some(why) = pending_problem(&p) {
            return Err(bad(format!("pending inválido ({why}) em: [{raw}]")));
        }
        let issue = int(&p["issue"]).unwrap_or_default();
        // Um pendente de outra issue herdaria PR e custo alheios.
        let head = state["queue"].get(0).and_then(|h| int(&h["n"]));
        if head != Some(issue) {
            return Err(bad(format!(
                "pending de #{issue} mas a cabeça da fila é #{}; nada gravado",
                head.map_or("vazia".into(), |n| n.to_string())
            )));
        }
        let or = |key: &str, default: Value| if truthy(&p[key]) { p[key].clone() } else { default };
        let mut row = json!({
            "n": issue, "issue": issue, "pr": p["pr"], "cost_usd": p["cost_usd"], "step": p["step"],
            "review_round": p["review_round"], "fix_count": p["fix_count"],
            "review": or("review", json!([])), "critic": or("critic", json!([])), "models": or("models", Value::Null),
        });
        if p["planning"].is_string() {
            row["planning"] = p["planning"].clone();
        }
        if p["reruns"].is_array() {
            row["reruns"] = p["reruns"].clone();
        }
        state["pending"] = row;
        self.save(key, &state)
    }

    /// Tira a issue da fila e grava o resultado no ledger.
    pub fn record(&self, key: &str, raw: &str) -> Res<()> {
        let mut state = self.load(key)?;
        let r: Value = serde_json::from_str(raw).ok().filter(Value::is_object).unwrap_or(Value::Null);
        let status = r["status"].as_str().unwrap_or("");
        if !["merged", "blocked", "skipped", "ready"].contains(&status) {
            return Err(bad(format!("status inválido: [{status}]; use merged, blocked, skipped ou ready")));
        }
        let issue =
            int(&r["issue"]).ok_or_else(|| bad(format!("issue ausente, nula ou não inteira em: [{raw}]")))?;
        // Tipos conferidos aqui: um valor errado só quebraria no resumo final.
        if !(r["cost_usd"].is_null() || r["cost_usd"].is_number()) {
            return Err(bad(format!("cost_usd precisa ser número em: [{raw}]")));
        }
        let array = |k: &str| r[k].is_null() || r[k].is_array();
        let fixes = r["fixes"].is_null() || int(&r["fixes"]).is_some_and(|n| n >= 0);
        if !(array("review") && fixes && (r["models"].is_null() || r["models"].is_object())) {
            return Err(bad(format!(
                "review precisa ser array, fixes inteiro >= 0 e models objeto em: [{raw}]"
            )));
        }
        if !array("critic") {
            return Err(bad(format!("critic precisa ser array em: [{raw}]")));
        }

        if !array("reruns") {
            return Err(bad(format!("reruns precisa ser array em: [{raw}]")));
        }

        let queue = self.queue(key, &state)?;
        let kept: Vec<Value> = queue.iter().filter(|i| int(&i["n"]) != Some(issue)).cloned().collect();
        let (before, after) = (queue.len(), kept.len());
        if before == after {
            return Err(bad(format!("issue {issue} não está na fila de {key}; nada gravado")));
        }
        // Cada registro drena exatamente uma issue. Outra conta giraria o laço para sempre.
        if after + 1 != before {
            return Err(bad(format!(
                "invariante violada ao registrar #{issue}: fila tinha {before} e ficaria com {after} \
                 (esperado {}); nada gravado",
                before - 1
            )));
        }

        let or = |k: &str, default: Value| if truthy(&r[k]) { r[k].clone() } else { default };
        let mut row = json!({
            "n": issue, "status": status, "pr": or("pr", Value::Null), "reason": or("reason", Value::Null),
            "worktree": or("worktree", Value::Null), "cost_usd": or("cost_usd", json!(0)),
            "review": or("review", json!([])), "fixes": or("fixes", json!(0)), "models": or("models", Value::Null),
            "critic": or("critic", Value::Null), "at": now(),
        });
        if r["planning"].is_string() {
            row["planning"] = r["planning"].clone();
            row["needs_review"] = or("needs_review", json!(false));
        }
        if r["reruns"].is_array() {
            row["reruns"] = r["reruns"].clone();
        }
        match state["ledger"].as_array_mut() {
            Some(ledger) => ledger.push(row),
            None => state["ledger"] = json!([row]),
        }
        state["queue"] = Value::Array(kept);
        state["current"] = Value::Null;
        state["pending"] = Value::Null;
        state["consecutive_failures"] = match status {
            "merged" | "ready" => json!(0),
            "skipped" => state["consecutive_failures"].clone(),
            _ => json!(int(&state["consecutive_failures"]).unwrap_or(0) + 1),
        };
        self.save(key, &state)?;

        // A issue saiu da fila: solta a trava dela, mas só se é desta sessão.
        if let Ok(owner) = Owner::current() {
            let repo = key.rsplit_once("@issue-").map_or(key, |(repo, _)| repo);
            let resource = format!("issue-{issue}");
            if self.holds(&owner, repo, &resource) {
                self.unlock(&owner, repo, &resource)?;
            }
        }
        Ok(())
    }

    pub fn failures(&self, key: &str) -> Res<i64> {
        Ok(int(&self.load(key)?["consecutive_failures"]).unwrap_or(0))
    }

    pub fn environment_cost(&self, key: &str) -> Res<Value> {
        let state = self.load(key)?;
        Ok(if truthy(&state["environment_cost_usd"]) {
            state["environment_cost_usd"].clone()
        } else {
            json!(0)
        })
    }

    /// Custo real que não corresponde a resultado de issue no ledger.
    pub fn add_environment_cost(&self, key: &str, usd: &str) -> Res<()> {
        let mut state = self.load(key)?;
        let plain = usd.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        let value = usd.parse::<f64>().ok().filter(|_| plain && !usd.is_empty());
        let value = value.ok_or_else(|| bad(format!("envcost precisa de um número em USD: [{usd}]")))?;
        state["environment_cost_usd"] = num(state["environment_cost_usd"].as_f64().unwrap_or(0.0) + value);
        self.save(key, &state)
    }

    pub fn summary(&self, key: &str) -> Res<String> {
        let state = self.load(key)?;
        let ledger = list(&state, "ledger");
        let show = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        let cents = |v: f64| num((v * 100.0).round() / 100.0).to_string();
        let mut out = Vec::new();
        for row in ledger {
            let what = ["pr", "reason"].iter().map(|k| &row[*k]).find(|v| truthy(v)).map_or("-".into(), show);
            let codex = truthy(&row["models"]["codex"]);
            let cost = if codex {
                "Codex (USD indisponível)".into()
            } else {
                format!("${}", dollars(&row["cost_usd"]))
            };
            let mut line = format!("#{}\t{}\t{what}\t{cost}", row["n"], show(&row["status"]));
            let verdicts: Vec<_> =
                list(row, "critic").iter().map(|c| c["verdict"].as_str().unwrap_or("?")).collect();
            if !verdicts.is_empty() {
                line += &format!("\tcritic: {}", verdicts.join(">"));
            }
            let fixes = int(&row["fixes"]).unwrap_or(0);
            out.push(format!("{line}\trodadas: {} · fixes: {fixes}", list(row, "review").len()));
        }
        out.push(String::new());

        let count = |status: &str| ledger.iter().filter(|r| r["status"] == status).count();
        let environment = state["environment_cost_usd"].as_f64().unwrap_or(0.0);
        let known: f64 = ledger.iter().filter_map(|r| r["cost_usd"].as_f64()).sum();
        let mut totals = format!("{} entregues, {} bloqueadas, ", count("merged"), count("blocked"));
        if count("skipped") > 0 {
            totals += &format!("{} puladas, ", count("skipped"));
        }
        if count("ready") > 0 {
            totals += &format!("{} aguardando sua leitura, ", count("ready"));
        }
        out.push(format!("{totals}${}", cents(known + environment)));
        if ledger.iter().any(|r| truthy(&r["models"]["codex"])) {
            out.push("Total em USD inclui apenas custos conhecidos. Uso do Codex nos logs JSONL.".into());
        }
        let critic: Vec<_> = ledger.iter().flat_map(|r| list(r, "critic")).collect();
        if !critic.is_empty() {
            let of = |v: &str| critic.iter().filter(|c| c["verdict"] == v).count();
            let silent = critic.iter().filter(|c| c["verdict"].is_null()).count();
            let tail = if silent > 0 { format!(", {silent} sem veredito") } else { String::new() };
            let (a, b, c) = (of("APPROVED"), of("REVISE"), of("REJECT"));
            out.push(format!("crítico: {a} APPROVED, {b} REVISE, {c} REJECT{tail}"));
        }
        if environment > 0.0 {
            out.push(format!("  dos quais ${} sem resultado de issue no ledger", cents(environment)));
        }
        let kept: Vec<_> = ledger.iter().filter(|r| !r["worktree"].is_null()).collect();
        if !kept.is_empty() {
            out.push("Worktrees preservados para inspeção:".into());
            out.extend(kept.iter().map(|r| format!("  #{}  {}", r["n"], show(&r["worktree"]))));
        }
        Ok(out.join("\n"))
    }

    /// Issues em andamento em qualquer estado ativo do repositório. Na fila
    /// normal contam só a corrente e a pendente: o resto congelado depois de um
    /// `--max` prenderia um `--issue` à toa.
    pub fn active(&self, repo: &str, except: Option<&str>) -> Vec<i64> {
        let base = slug(repo);
        let main = format!("{base}.json");
        let skip = except.map(|key| self.path(key));
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let single = name
                .strip_prefix(&format!("{base}-issue-"))
                .and_then(|r| r.strip_suffix(".json"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !(single || name == main) || skip.as_deref() == Some(&entry.path()) {
                continue;
            }
            let state =
                fs::read_to_string(entry.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
            let Some(state) = state.filter(Value::is_object) else {
                eprintln!("aviso: estado ilegível ignorado: {}", entry.path().display());
                continue;
            };
            if single {
                found.extend(list(&state, "queue").iter().filter_map(|i| int(&i["n"])));
            }
            found.extend(int(&state["current"]["n"]));
            found.extend(int(&state["pending"]["issue"]));
        }
        found.sort_unstable();
        found.dedup();
        found
    }
}

fn dollars(v: &Value) -> String {
    v.as_f64().map_or_else(|| v.to_string(), |f| num(f).to_string())
}

fn pending_problem(p: &Value) -> Option<&'static str> {
    let within = |key: &str, low: i64, high: i64| int(&p[key]).is_some_and(|n| (low..=high).contains(&n));
    let array = |key: &str| !truthy(&p[key]) || p[key].is_array();
    if !p.is_object() {
        Some("precisa ser um objeto JSON")
    } else if int(&p["issue"]).is_none() {
        Some("issue ausente ou não inteira")
    } else if p["pr"].as_str().unwrap_or("").is_empty() {
        Some("pr precisa ser string não vazia")
    } else if !p["cost_usd"].is_number() {
        Some("cost_usd precisa ser número")
    } else if !p["step"].is_string() {
        Some("step precisa ser string")
    } else if !["ci", "review", "fix", "merge"].contains(&p["step"].as_str().unwrap_or("")) {
        Some("step precisa ser ci, review, fix ou merge")
    } else if !within("review_round", 1, 3) {
        Some("review_round precisa ser inteiro de 1 a 3")
    } else if !within("fix_count", 0, 5) {
        Some("fix_count precisa ser inteiro de 0 a 5")
    } else if !array("review") {
        Some("review precisa ser array")
    } else if list(p, "review").iter().any(|r| !r.is_object()) {
        Some("review precisa conter objetos")
    } else if !array("critic") {
        Some("critic precisa ser array")
    } else if !array("reruns") || list(p, "reruns").iter().any(|r| !r.is_object()) {
        Some("reruns precisa ser array de objetos")
    } else if truthy(&p["models"]) && !p["models"].is_object() {
        Some("models precisa ser objeto")
    } else {
        None
    }
}

/// `autopilot state ...`, com os argumentos e códigos do script original.
pub fn cli(args: &[String]) -> Res<i32> {
    let usage = || Stop::with(64, USAGE);
    let store = Store::from_env();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let resource = |r: &str| if valid_resource(r) { Ok(()) } else { Err(usage()) };
    match args.as_slice() {
        ["path", key] => println!("{}", store.path(key).display()),
        ["init", rest @ ..] => {
            let reset = rest.contains(&"--reset");
            let positional: Vec<_> = rest.iter().filter(|a| **a != "--reset").collect();
            let [key, queue] = positional.as_slice() else { return Err(usage()) };
            store.init(key, queue, reset)?;
        }
        ["next", key] => match store.next(key)? {
            Some(n) => println!("{n}"),
            None => return Ok(1),
        },
        ["phase", key, issue, phase] => {
            store.phase(key, issue.parse().map_err(|_| usage())?, phase)?;
        }
        ["pending", key] => println!("{}", store.pending(key)?),
        ["pending", key, raw] => store.set_pending(key, raw)?,
        ["record", key, raw] => store.record(key, raw)?,
        ["failures", key] => println!("{}", store.failures(key)?),
        ["envcost", key] => println!("{}", store.environment_cost(key)?),
        ["envcost", key, usd] => store.add_environment_cost(key, usd)?,
        ["summary", key] => println!("{}", store.summary(key)?),
        ["active", repo] => print_all(store.active(repo, None)),
        ["active", repo, "--except", key] | ["active", "--except", key, repo] => {
            print_all(store.active(repo, Some(key)));
        }
        ["lock", repo, r] => {
            resource(r)?;
            store.lock(&Owner::current()?, repo, r)?;
        }
        ["unlock", repo, "--mine"] => store.unlock_mine(&Owner::current()?, repo)?,
        ["unlock", repo, r] => {
            resource(r)?;
            store.unlock(&Owner::current()?, repo, r)?;
        }
        ["unlock", repo, r, "--force"] => {
            resource(r)?;
            store.unlock_force(repo, r)?;
        }
        ["holds", repo, r] => {
            resource(r)?;
            return Ok(if Owner::current().is_ok_and(|o| store.holds(&o, repo, r)) { 0 } else { 1 });
        }
        ["repo"] => match crate::github::origin_repo() {
            Some(repo) => println!("{repo}"),
            None => return Ok(1),
        },
        _ => return Err(usage()),
    }
    Ok(0)
}

fn print_all(numbers: Vec<i64>) {
    numbers.iter().for_each(|n| println!("{n}"));
}
