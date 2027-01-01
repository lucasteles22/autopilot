//! Controlador do laço. O PID desta execução é o dono das travas.
use std::io::{IsTerminal, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::ci::{Target, Triage};
use crate::github::{approved, labels, origin_repo, pr_info, related, valid_repo};
use crate::json::{dumps, field, int, list, num, str_field, text, truthy};
use crate::lock::Owner;
use crate::order::{self, Mode};
use crate::planning::{retry_material, seed_retry};
use crate::state::Store;
use crate::trust::{self, Trust, Verdict};
use crate::{ci, claude, codex, merge, platform, proc, usage, Res, Stop};

const EXCLUDED: [&str; 6] = ["blocked", "wontfix", "question", "epic", "duplicate", "needs-human"];
const REVIEWS: i64 = 3;
const FIXES: i64 = 5;
const FAILURES: i64 = 3;
/// O que `Trust::check` lê da issue.
const TRUST_FIELDS: &str = "number,author,labels";

const USAGE: &str = "uso: autopilot run --provider <claude|codex> [--issue N] [--max N] [--label X]
                     [--needs-review] [--dry-run] [--resume] [--reset]
                     [--candidates] [--retry-planning] [--order labels|score]";

#[derive(Default, Debug)]
pub struct Args {
    pub codex: bool,
    pub issue: Option<i64>,
    pub max: Option<i64>,
    pub label: Option<String>,
    pub needs_review: bool,
    pub dry_run: bool,
    pub resume: bool,
    pub reset: bool,
    pub candidates: bool,
    pub retry_planning: bool,
    pub order: Option<Mode>,
}

impl Args {
    pub fn parse(raw: &[String]) -> Res<Self> {
        let fail = |why: &str| Stop::with(2, format!("{USAGE}\nautopilot run: {why}"));
        let mut args = Self::default();
        let mut provider = None;
        let mut raw = raw.iter();
        while let Some(item) = raw.next() {
            let (flag, inline) = match item.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
                _ => (item.as_str(), None),
            };
            let switch = match flag {
                "--needs-review" => Some(&mut args.needs_review),
                "--dry-run" => Some(&mut args.dry_run),
                "--resume" => Some(&mut args.resume),
                "--reset" => Some(&mut args.reset),
                "--candidates" => Some(&mut args.candidates),
                "--retry-planning" => Some(&mut args.retry_planning),
                _ => None,
            };
            if let Some(switch) = switch {
                if inline.is_some() {
                    return Err(fail(&format!("{flag} não recebe valor")));
                }
                *switch = true;
                continue;
            }
            if !["--provider", "--issue", "--max", "--label", "--order"].contains(&flag) {
                return Err(fail(&format!("argumento não reconhecido: {item}")));
            }
            let value = inline
                .or_else(|| raw.next().filter(|v| !v.starts_with("--")).cloned())
                .ok_or_else(|| fail(&format!("{flag} precisa de um valor")))?;
            let number = || value.parse::<i64>().map_err(|_| fail(&format!("{flag} precisa de um inteiro")));
            match flag {
                "--provider" => provider = Some(value),
                "--issue" => args.issue = Some(number()?),
                "--max" => args.max = Some(number()?),
                "--order" => {
                    let mode = Mode::parse(&value);
                    args.order = Some(mode.ok_or_else(|| fail("--order precisa ser labels ou score"))?);
                }
                _ => args.label = Some(value),
            }
        }
        args.codex = match provider.as_deref() {
            Some("codex") => true,
            Some("claude") => false,
            _ => return Err(fail("--provider precisa ser claude ou codex")),
        };
        let labelled = args.label.as_ref().is_some_and(|l| !l.is_empty());
        let single = args.issue.is_some();
        let invalid = args.issue.is_some_and(|n| n < 1)
            || single && (labelled || args.max.is_some() || args.candidates)
            || args.max.is_some_and(|n| n < 1)
            || args.resume && (args.dry_run || args.reset || args.candidates || labelled)
            || args.order.is_some() && (single || args.resume)
            || args.retry_planning && (!args.codex || !single || args.resume || args.reset);
        if invalid {
            return Err(fail("Combinação inválida de argumentos."));
        }
        args.label = args.label.filter(|l| !l.is_empty());
        Ok(args)
    }

    fn provider(&self) -> &'static str {
        if self.codex {
            "codex"
        } else {
            "claude"
        }
    }
}

/// Issues com branch ou worktree neste checkout.
fn local_issues() -> Res<Vec<i64>> {
    let branches = proc::git().args(["branch", "--format=%(refname:short)", "--list", "issue-*"]).read()?;
    let trees = proc::git().args(["worktree", "list", "--porcelain"]).read()?;
    let pattern = Regex::new(r"(?m)(?:^|/)issue-(\d+)(?:-|$)").unwrap();
    let all = format!("{branches}\n{trees}");
    Ok(pattern.captures_iter(&all).filter_map(|c| c[1].parse().ok()).collect())
}

fn open_prs() -> Res<Vec<Value>> {
    let fields = "url,headRefName,body,isDraft,headRefOid";
    let prs =
        proc::gh().args(["pr", "list", "--state", "open", "--limit", "1000", "--json", fields]).json()?;
    Ok(prs.as_array().cloned().unwrap_or_default())
}

fn view_issue(issue: i64, fields: &str) -> Res<Value> {
    proc::gh().args(["issue", "view", &issue.to_string(), "--json", fields]).json()
}

fn excluded(issue: &Value) -> bool {
    !list(issue, "assignees").is_empty() || labels(issue).iter().any(|l| EXCLUDED.contains(l))
}

fn candidates(store: &Store, repo: &str, label: Option<&str>) -> Res<Vec<Value>> {
    let fields = "number,title,body,labels,assignees,author";
    let issues =
        proc::gh().args(["issue", "list", "--state", "open", "--limit", "200", "--json", fields]).json()?;
    let mut busy = local_issues()?;
    busy.extend(store.active(repo, Some(repo)));
    let prs = open_prs()?;
    let free = |issue: &&Value| {
        let n = int(&issue["number"]).unwrap_or(0);
        !excluded(issue)
            && label.is_none_or(|l| labels(issue).contains(&l))
            && !busy.contains(&n)
            && !prs.iter().any(|pr| related(pr, n))
    };
    let trust = Trust::default();
    let mut found = Vec::new();
    for issue in issues.as_array().into_iter().flatten().filter(free) {
        let reason = match trust.check(issue) {
            Ok(Verdict::Trusted) => {
                found.push(issue.clone());
                continue;
            }
            Ok(Verdict::Untrusted(reason)) => reason,
            Err(e) if e.interrupted() => return Err(e),
            Err(e) => e.to_string(),
        };
        eprintln!("#{} fora da fila: {reason}", issue["number"]);
    }
    Ok(found)
}

/// Raiz do checkout, onde mora a configuração do repositório.
fn checkout_root() -> Res<String> {
    let out = proc::git().args(["rev-parse", "--show-toplevel"]).output()?;
    if !out.ok() {
        return Err(Stop::new(format!("Raiz do checkout não encontrada: {}", out.stderr.trim())));
    }
    Ok(out.line().to_string())
}

/// Linha do ledger de uma issue encerrada com o trabalho descrito em `job`.
fn row(job: &Job, status: &str, reason: Option<String>, worktree: Value, manual: bool) -> Value {
    let mut row = job.value();
    row["status"] = json!(status);
    row["reason"] = json!(reason);
    row["fixes"] = json!(job.fixes);
    row["worktree"] = worktree;
    row["needs_review"] = json!(manual);
    row
}

/// Ordena por ganho sobre esforço, depois menor esforço e menor número. As
/// notas precisam cobrir exatamente os candidatos atuais.
fn rank(issues: &[Value], scores: &Value) -> Res<Vec<Value>> {
    let mut expected: Vec<i64> = issues.iter().filter_map(|i| int(&i["number"])).collect();
    let scores = scores.as_array().filter(|s| s.len() == expected.len()).ok_or_else(|| {
        Stop::new("Candidatos mudaram ou notas incompletas. Consulte --candidates novamente.")
    })?;
    let mut rows = Vec::new();
    for s in scores {
        let grade = |k: &str| s[k].as_i64().filter(|v| (1..=5).contains(v));
        let position = s["n"].as_i64().and_then(|n| expected.iter().position(|e| *e == n));
        let why = Some(text(s, "why")).filter(|w| !w.trim().is_empty());
        let (Some(position), Some(gain), Some(effort), Some(why)) =
            (position, grade("gain"), grade("effort"), why)
        else {
            return Err(Stop::new("Notas inválidas ou desatualizadas. Consulte --candidates novamente."));
        };
        let n = expected.remove(position);
        let score = gain as f64 / effort as f64;
        rows.push((
            score,
            effort,
            n,
            json!({"n": n, "gain": gain, "effort": effort, "why": why, "score": score}),
        ));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    Ok(rows.into_iter().map(|r| r.3).collect())
}

/// PR aberto que esta execução pode adotar.
fn select_pr(repo: &str, issue: i64, resume: bool) -> Res<Option<Value>> {
    if view_issue(issue, "state")?["state"] != "OPEN" {
        return Err(Stop::new(format!("Issue #{issue} fechada.")));
    }
    let found: Vec<_> = open_prs()?.into_iter().filter(|p| related(p, issue)).collect();
    if found.len() > 1 {
        let urls: Vec<_> = found.iter().map(|p| text(p, "url")).collect();
        return Err(Stop::new(format!("Mais de um PR: {}", urls.join(", "))));
    }
    if let Some(pr) = found.first() {
        let pr = pr_info(repo, issue, str_field(pr, "url")?)?;
        if pr["isDraft"] == Value::Bool(true) && !resume {
            return Err(Stop::new(format!("PR em rascunho: {}", text(&pr, "url"))));
        }
        return Ok(Some(pr));
    }
    if !resume && local_issues()?.contains(&issue) {
        return Err(Stop::new(format!("Branch ou worktree existente sem PR para #{issue}.")));
    }
    Ok(None)
}

/// Uma issue em andamento, na forma do `pending` do schema 2.
struct Job {
    issue: i64,
    step: String,
    pr: Option<String>,
    cost: f64,
    models: Map<String, Value>,
    review: Vec<Value>,
    critic: Vec<Value>,
    round: i64,
    fixes: i64,
    planning: Option<String>,
    /// Repetições de CI: `{"sha","run","jobs","names","requested"}`.
    reruns: Vec<Value>,
}

impl Job {
    fn new(issue: i64, pending: &Value) -> Res<Self> {
        if pending.is_null() {
            return Ok(Self {
                issue,
                step: "deliver".into(),
                pr: None,
                cost: 0.0,
                models: Map::new(),
                review: vec![],
                critic: vec![],
                round: 1,
                fixes: 0,
                planning: None,
                reruns: vec![],
            });
        }
        if int(&pending["issue"]) != Some(issue) {
            return Err(Stop::new("Issue pendente incompatível com a fila."));
        }
        let integer = |k: &str| int(&pending[k]).ok_or_else(|| Stop::new(format!("Pendente sem {k}.")));
        Ok(Self {
            issue,
            step: str_field(pending, "step")?.into(),
            pr: pending["pr"].as_str().map(str::to_string),
            cost: pending["cost_usd"].as_f64().unwrap_or(0.0),
            models: pending["models"].as_object().cloned().unwrap_or_default(),
            review: list(pending, "review").to_vec(),
            critic: list(pending, "critic").to_vec(),
            round: integer("review_round")?,
            fixes: integer("fix_count")?,
            planning: pending["planning"].as_str().map(str::to_string),
            reruns: list(pending, "reruns").to_vec(),
        })
    }

    fn value(&self) -> Value {
        let mut v = json!({
            "issue": self.issue, "step": self.step, "pr": self.pr, "cost_usd": num(self.cost), "models": self.models,
            "review": self.review, "critic": self.critic, "review_round": self.round, "fix_count": self.fixes,
        });
        if let Some(planning) = &self.planning {
            v["planning"] = json!(planning);
        }
        if !self.reruns.is_empty() {
            v["reruns"] = json!(self.reruns);
        }
        v
    }

    fn url(&self) -> Res<&str> {
        self.pr.as_deref().ok_or_else(|| Stop::new("Passo de retomada sem PR."))
    }
}

/// Desfecho de um pedido de repetição.
enum Rerun {
    Accepted,
    /// Recusado, mas a execução andou por fora. Motivo se o tempo estourar.
    Moved(String),
    /// Motivo de bloqueio.
    Refused(String),
}

/// Identifica o estado no diário. Leitura só para o diário: falha não para a fase.
fn started_at(store: &Store, key: &str) -> String {
    store.load(key).map(|state| text(&state, "started_at").to_string()).unwrap_or_default()
}

struct Loop<'a> {
    args: &'a Args,
    store: &'a Store,
    owner: &'a Owner,
    repo: &'a str,
    key: &'a str,
}

impl Loop<'_> {
    fn save(&self, job: &mut Job, step: &str) -> Res<()> {
        job.step = step.into();
        self.store.set_pending(self.key, &dumps(&job.value()))
    }

    fn phase(&self, job: &Job, attempt: &str) -> Res<Value> {
        let pr = job.pr.as_deref().unwrap_or("");
        let started_at = started_at(self.store, self.key);
        let run = usage::Run { key: self.key.into(), started_at };
        if self.args.codex {
            let step = codex::Step {
                repo: self.repo,
                issue: job.issue,
                name: &job.step,
                pr,
                round: job.round,
                attempt,
                run: &run,
            };
            return codex::run(self.store, &step);
        }
        let pr = if matches!(job.step.as_str(), "review" | "fix") { pr } else { "" };
        let round = if job.step == "review" { job.round.to_string() } else { String::new() };
        claude::run(&job.issue.to_string(), &job.step, pr, &round, Some(&run))
    }

    /// Espera o CI e grava o passo seguinte. Falha de infraestrutura é repetida
    /// aqui, sem modelo nem push. `Some` é o motivo de bloqueio.
    fn ci(&self, job: &mut Job) -> Res<Option<String>> {
        let limit = Duration::from_secs(ci::env_u64("AUTOPILOT_CI_TIMEOUT", 1800));
        let interval = Duration::from_secs(ci::env_u64("AUTOPILOT_CI_POLL_S", 15));
        let blocked = |issue: i64, why: String| Ok(Some(format!("{why} e rode --issue {issue}.")));
        let mut waiting = None;
        // Execuções esperadas sem registro, como uma repetição feita à mão.
        let mut watched: Vec<Value> = Vec::new();
        loop {
            platform::check_cancelled()?;
            let (verdict, info, running) = ci::poll(job.url()?)?;
            let sha = text(&info, "headRefOid");
            // Só um check em curso ou um pedido aceito renova o prazo.
            if running {
                waiting = None;
            }
            let why = if verdict["ci"] == "red" {
                match ci::triage(self.repo, &info, &job.reruns)? {
                    Triage::Fix => {
                        let red = json!({"kind": "ci", "issue": job.issue, "sha": sha, "failed": verdict["failed"]});
                        usage::append(self.store, self.repo, red);
                        self.save(job, "fix")?;
                        return Ok(None);
                    }
                    Triage::Stop(why) => return blocked(job.issue, why),
                    Triage::Wait(why, targets) => {
                        for target in &targets {
                            if !watched.iter().any(|w| ci::rerun_record(w, sha, target.run)) {
                                watched.push(ci::new_record(sha, target));
                            }
                        }
                        why
                    }
                    Triage::Rerun(targets) => {
                        let (mut accepted, mut moved) = (false, None);
                        for target in &targets {
                            match self.rerun(job, sha, target)? {
                                Rerun::Accepted => accepted = true,
                                Rerun::Moved(why) => moved = Some(why),
                                Rerun::Refused(why) => return blocked(job.issue, why),
                            }
                        }
                        if accepted {
                            waiting = None;
                        }
                        let Some(why) = moved else { continue };
                        why
                    }
                }
            } else {
                let mut known = job.reruns.clone();
                let same = |a: &Value, b: &Value| a["sha"] == b["sha"] && a["run"] == b["run"];
                known.extend(watched.iter().filter(|w| !job.reruns.iter().any(|r| same(r, w))).cloned());
                let Some(why) = ci::unsettled(self.repo, sha, verdict["ci"] == "green", &known)? else {
                    self.save(job, "review")?;
                    return Ok(None);
                };
                why
            };
            if waiting.get_or_insert_with(Instant::now).elapsed() >= limit {
                return blocked(job.issue, why);
            }
            platform::sleep(interval)?;
        }
    }

    /// Repete os jobs falhos de uma execução. O registro é gravado antes do
    /// comando, para que a retomada não repita duas vezes.
    fn rerun(&self, job: &mut Job, sha: &str, target: &Target) -> Res<Rerun> {
        let run = target.run;
        let record = ci::new_record(sha, target);
        let at = match job.reruns.iter().position(|r| ci::rerun_record(r, sha, run)) {
            // A triagem não pede de novo; um registro confirmado nunca é sobrescrito.
            Some(at) if job.reruns[at]["requested"] == true => {
                return Err(Stop::new(format!("Repetição da execução {run} já pedida.")));
            }
            Some(at) => {
                job.reruns[at] = record;
                at
            }
            None => {
                job.reruns.push(record);
                job.reruns.len() - 1
            }
        };
        self.save(job, "ci")?;
        let out =
            proc::gh().args(["run", "rerun", &run.to_string(), "--failed", "--repo", self.repo]).output()?;
        if !out.ok() {
            let error = out.stderr.trim().replace(['\r', '\n'], " ");
            let failed = format!("gh run rerun {run} falhou ({}): {error}", out.code);
            let state = ci::run_info(self.repo, run).map_err(|e| {
                if e.interrupted() {
                    return e;
                }
                Stop::new(format!("{failed}. A releitura da execução também falhou: {e}"))
            })?;
            let reason = |what: String| {
                ci::infra_reason(ci::FAILURE, self.repo, sha, std::slice::from_ref(target), &what)
            };
            // A execução andou por fora: a triagem decide com o estado novo.
            if int(&state["run_attempt"]).is_some_and(|n| n > 1) || state["status"] != "completed" {
                let what = format!("e o GitHub recusou a repetição ({error}), sem desfecho no tempo limite");
                return Ok(Rerun::Moved(reason(what)));
            }
            // O `gh` diz "cannot be rerun" para qualquer 403, inclusive o de limite de uso.
            let limited = error.to_lowercase().contains("rate limit");
            if !limited && (error.contains("HTTP 403") || error.contains("cannot be rerun")) {
                return Ok(Rerun::Refused(reason(format!("e o GitHub recusou a repetição ({error})"))));
            }
            return Err(Stop::new(failed));
        }
        job.reruns[at]["requested"] = json!(true);
        self.save(job, "ci")?;
        let note = format!("autopilot: rerun de infraestrutura — {} (run {run})", target.names.join(", "));
        println!("{note}");
        // Melhor esforço: o registro local e o `run_attempt` já impedem repetir de novo.
        let _ = proc::gh().args(["pr", "comment", job.url()?, "--body", &note]).output()?;
        Ok(Rerun::Accepted)
    }

    /// deliver → ci → review → fix… → merge, gravando o passo ao concluir o anterior.
    fn cycle(
        &self,
        issue: i64,
        pending: &Value,
        adopt: Option<Value>,
        manual: bool,
        attempt: &str,
    ) -> Res<Value> {
        let mut job = Job::new(issue, pending)?;
        let finish = |job: &Job, status: &str, reason: Option<String>, worktree: Value| {
            Ok(row(job, status, reason, worktree, manual))
        };
        let end = |job: &Job, status: &str, reason: String| finish(job, status, Some(reason), Value::Null);
        if let Some(pr) = adopt {
            job.pr = Some(str_field(&pr, "url")?.into());
            self.save(&mut job, if approved(&pr) { "merge" } else { "ci" })?;
        }

        loop {
            platform::check_cancelled()?;
            let step = job.step.clone();
            if origin_repo().as_deref() != Some(self.repo) {
                return Err(Stop::new("Origin mudou durante a execução."));
            }
            if !self.store.holds(self.owner, self.repo, &format!("issue-{issue}")) {
                return Err(Stop::new("A trava da issue não pertence mais a esta execução."));
            }
            if !["deliver", "ci", "fix", "review", "merge"].contains(&step.as_str()) {
                return Err(Stop::new("Passo de retomada inválido."));
            }
            let mut pr = Value::Null;
            if step != "deliver" {
                pr = pr_info(self.repo, issue, job.url()?)?;
                match text(&pr, "state") {
                    "MERGED" => return end(&job, "merged", "Merge externo, worktree preservado.".into()),
                    "OPEN" => {}
                    _ => return end(&job, "blocked", "PR fechado sem merge.".into()),
                }
                if pr["isDraft"] == Value::Bool(true) {
                    return end(&job, "ready", "PR em rascunho, aguarda decisões humanas.".into());
                }
            }
            if step == "fix" && job.fixes >= FIXES {
                return end(&job, "blocked", format!("Teto de {FIXES} correções atingido."));
            }
            self.store.phase(self.key, issue, &step)?;
            println!("#{issue} · {step} · {}", self.args.provider());

            match step.as_str() {
                "ci" => {
                    if let Some(why) = self.ci(&mut job)? {
                        return end(&job, "blocked", why);
                    }
                }
                "merge" => {
                    let wanted = labels(&view_issue(issue, "labels")?).contains(&"needs-human-review");
                    let conflict = if manual || wanted {
                        if approved(&pr) {
                            let why = if manual { "--needs-review" } else { "needs-human-review" };
                            let note = format!(
                                "autopilot: aprovado em {}. Aguarda leitura humana ({why}). Depois de ler, execute --issue {issue}.",
                                text(&pr, "headRefOid")
                            );
                            let url = job.url()?;
                            proc::gh()
                                .args(["pr", "comment", url, "--body-file", "-"])
                                .input(note.clone())
                                .read()?;
                            return end(&job, "ready", note);
                        }
                        false
                    } else {
                        let outcome = merge::run(job.url()?, &issue.to_string())?;
                        let line = &outcome.line;
                        if matches!(outcome.code, 0 | 2) {
                            let notes: Vec<_> =
                                ["reason", "rescue"].iter().filter_map(|k| line[*k].as_str()).collect();
                            let note = Some(notes.join(" ")).filter(|n| !n.is_empty());
                            return finish(&job, text(line, "status"), note, Value::Null);
                        }
                        outcome.code == 4
                    };
                    if conflict {
                        self.save(&mut job, "fix")?;
                    } else if job.round >= REVIEWS {
                        return end(&job, "blocked", "Aprovação vencida na última rodada.".into());
                    } else {
                        job.round += 1;
                        self.save(&mut job, "ci")?;
                    }
                }
                _ => {
                    let r = self.phase(&job, attempt)?;
                    if self.args.codex {
                        job.models.insert("codex".into(), json!(true));
                    }
                    job.cost += r["cost_usd"].as_f64().unwrap_or(0.0);
                    let role = if step == "review" { "review" } else { "dev" };
                    job.models.insert(role.into(), field(&r, "model")?.clone());
                    job.critic.extend_from_slice(list(&r, "critic"));
                    if let Some(url) = r["pr"].as_str().filter(|u| !u.is_empty()) {
                        if job.pr.as_deref().is_some_and(|current| current != url) {
                            return Err(Stop::new("Fase devolveu um PR diferente."));
                        }
                        job.pr = Some(url.into());
                    }
                    if let Some(planning) = r["planning"].as_str() {
                        job.planning = Some(planning.into());
                    }
                    if r["status"] == "blocked" {
                        let reason = r["reason"].as_str().map(str::to_string);
                        return finish(&job, "blocked", reason, r["worktree"].clone());
                    }
                    if r["status"] != "ok" || job.pr.is_none() {
                        return Err(Stop::new("Fase sem resultado válido."));
                    }
                    if step != "review" {
                        if step == "fix" {
                            job.fixes += 1;
                        }
                        self.save(&mut job, "ci")?;
                        continue;
                    }
                    let verdict = str_field(&r, "verdict")?;
                    let blocking = codex::blocking(&r)?;
                    job.review.push(json!({"round": job.round, "verdict": verdict, "sha": field(&r, "sha")?,
                                           "blocking": blocking}));
                    if verdict == "APPROVED" && blocking == 0 {
                        self.save(&mut job, "merge")?;
                    } else if verdict == "REVISE" && job.round < REVIEWS {
                        job.round += 1;
                        self.save(&mut job, "fix")?;
                    } else {
                        let round = job.round;
                        return end(&job, "blocked", format!("Revisor {verdict} na rodada {round}."));
                    }
                }
            }
        }
    }

    fn skip(&self, issue: i64, reason: &str) -> Res<()> {
        let row = json!({"issue": issue, "status": "skipped", "reason": reason});
        self.store.record(self.key, &row.to_string())
    }

    /// Prepara a fila. `false` encerra sem laço (simulação, consulta ou fila vazia).
    fn prepare(&self, adopt: &mut Option<Value>) -> Res<bool> {
        let (args, store) = (self.args, self.store);
        let mut retry = None;
        let mut by_labels = false;
        let mut queue = match args.issue {
            Some(issue) => {
                // Antes de tocar em PR, estado ou worktree.
                if let Verdict::Untrusted(reason) =
                    Trust::default().check(&view_issue(issue, TRUST_FIELDS)?)?
                {
                    return Err(Stop::new(trust::refusal(issue, &reason)));
                }
                *adopt = select_pr(self.repo, issue, args.retry_planning)?;
                if args.retry_planning {
                    if adopt.is_some() {
                        return Err(Stop::new("Já há PR aberto. Retome pela adoção do PR."));
                    }
                    retry = Some((issue, retry_material(store, self.repo, issue, self.key)?));
                }
                vec![json!({"n": issue, "gain": 0, "effort": 0, "score": 0, "why": "--issue"})]
            }
            None => {
                let labelled = match args.order {
                    Some(Mode::Score) => None,
                    flag => order::load(flag, Path::new(&checkout_root()?))?,
                };
                by_labels = labelled.is_some();
                // Sem títulos nem corpos: o harness não tem o que pontuar.
                if by_labels && args.candidates {
                    println!("{}", dumps(&json!({"order": "labels"})));
                    return Ok(false);
                }
                let issues = candidates(store, self.repo, args.label.as_deref())?;
                if args.candidates {
                    println!("{}", dumps(&Value::Array(issues)));
                    return Ok(false);
                }
                if issues.is_empty() {
                    println!("Nenhuma issue elegível.");
                    return Ok(false);
                }
                match labelled {
                    Some(order) => order.rank(&issues),
                    None => {
                        let mut input = std::io::stdin();
                        if input.is_terminal() {
                            return Err(Stop::new("Consulte --candidates e envie as notas JSON via stdin."));
                        }
                        let mut scores = String::new();
                        input.read_to_string(&mut scores)?;
                        rank(&issues, &serde_json::from_str(&scores)?)?
                    }
                }
            }
        };
        let inherited = retry.as_ref().is_some_and(|(_, m)| truthy(&m["needs_review"]));
        let needs_review = args.needs_review || inherited;
        if args.dry_run {
            let mut simulation = json!({"queue": queue, "adopt": adopt.as_ref().map(|p| p["url"].clone())});
            if by_labels {
                simulation["order"] = json!("labels");
            }
            if let Some((_, material)) = &retry {
                simulation["retry_worktree"] = material["worktree"].clone();
                simulation["retry_source"] = material["source"].clone();
                simulation["needs_review"] = json!(needs_review);
            }
            println!("{}", dumps(&simulation));
            return Ok(false);
        }
        for row in &mut queue {
            row["needs_review"] = json!(needs_review);
            if args.codex {
                row["codex_attempt"] = json!(codex::unique());
            }
        }
        if let Some((issue, material)) = &retry {
            seed_retry(store, self.repo, *issue, text(&queue[0], "codex_attempt"), material)?;
        }
        store.init(self.key, &dumps(&Value::Array(queue)), args.reset)?;
        Ok(true)
    }

    fn run(&self) -> Res<()> {
        let (args, store, key) = (self.args, self.store, self.key);
        let mut adopt = None;
        if !args.resume && !self.prepare(&mut adopt)? {
            return Ok(());
        }
        let mut count = 0;
        let mut why = "fila vazia".to_string();
        loop {
            platform::check_cancelled()?;
            let Some(issue) = store.next(key)? else {
                if args.resume && count == 0 {
                    println!("A execução anterior já terminou.");
                    return Ok(());
                }
                break;
            };
            if issue < 1 || args.issue.is_some_and(|n| n != issue) {
                return Err(Stop::new("Número incompatível com a chave de estado."));
            }
            let pending = store.pending(key)?;
            match store.lock(self.owner, self.repo, &format!("issue-{issue}")) {
                Ok(()) => {}
                Err(e) if e.code == 75 => {
                    if !pending.is_null() || args.issue.is_some() {
                        return Err(Stop::with(75, format!("Outra sessão trabalha na issue pendente.\n{e}")));
                    }
                    self.skip(issue, "Em uso.")?;
                    continue;
                }
                Err(e) => return Err(e),
            }
            // Reconferida a cada despacho: a fila pode ter sido congelada há horas. Falha na
            // consulta é erro retomável e mantém a issue na fila.
            let verdict = Trust::default().check(&view_issue(issue, TRUST_FIELDS)?)?;
            let state = store.load(key)?;
            let head = &state["queue"][0];
            let manual = args.needs_review || truthy(&head["needs_review"]);
            let current = int(&state["current"]["n"]) == Some(issue);
            let result = if let Verdict::Untrusted(reason) = verdict {
                if args.issue.is_some() {
                    return Err(Stop::new(trust::refusal(issue, &reason)));
                }
                if pending.is_null() && !current {
                    self.skip(issue, &reason)?;
                    continue;
                }
                // Trabalho iniciado fica de pé e registrado, sem passar por nenhum passo.
                let job = Job::new(issue, &pending)?;
                row(&job, "blocked", Some(reason), json!(merge::issue_worktree(issue)?), manual)
            } else {
                if pending.is_null() && adopt.is_none() {
                    if current {
                        adopt = select_pr(self.repo, issue, true)?;
                    } else if args.issue.is_none() {
                        // Outra execução pode ter concluído esta issue após a fila congelar.
                        let now = view_issue(issue, "state,labels,assignees")?;
                        let taken = now["state"] != "OPEN"
                            || excluded(&now)
                            || local_issues()?.contains(&issue)
                            || open_prs()?.iter().any(|pr| related(pr, issue));
                        if taken {
                            self.skip(issue, "Deixou de ser elegível.")?;
                            continue;
                        }
                    }
                }
                let attempt = Some(text(head, "codex_attempt")).filter(|a| !a.is_empty());
                let attempt = attempt.unwrap_or_else(|| text(&state, "started_at"));
                self.cycle(issue, &pending, adopt.take(), manual, attempt)?
            };
            store.record(key, &dumps(&result))?;
            count += 1;
            if let Some(reason) = result["reason"].as_str().filter(|r| !r.is_empty()) {
                println!("#{issue} · {reason}");
            }
            if store.failures(key)? >= FAILURES {
                why = format!("{FAILURES} falhas consecutivas");
                break;
            }
            if args.max.is_some_and(|max| count >= max) {
                why = "--max atingido".into();
                break;
            }
        }
        println!("{}", store.summary(key)?.trim());
        println!("{why}");
        Ok(())
    }
}

/// `autopilot run`. Chame antes de criar threads: ajusta o ambiente do processo.
pub fn cli(raw: &[String]) -> Res<i32> {
    let args = Args::parse(raw)?;
    match execute(&args) {
        Ok(()) => Ok(0),
        Err(mut stop) => {
            // Fora dos códigos do contrato, tudo é erro retomável do laço.
            if !matches!(stop.code, 65 | 66 | 67 | 69 | 75) && !stop.interrupted() {
                stop.code = 3;
            }
            stop.message = format!("Autopilot interrompido: {}", stop.message);
            Err(stop)
        }
    }
}

fn execute(args: &Args) -> Res<()> {
    platform::private_umask();
    std::env::set_var("AUTOPILOT_OWNER_PID", std::process::id().to_string());
    let store = Store::from_env();
    let repo = origin_repo().filter(|r| valid_repo(r)).ok_or_else(|| Stop::new("Origin GitHub inválido."))?;
    std::env::set_var("GH_REPO", format!("github.com/{repo}"));
    std::env::set_var("GH_HOST", "github.com");
    let auth = proc::gh().args(["auth", "status", "--hostname", "github.com"]).output()?;
    if !auth.ok() {
        return Err(Stop::new(format!(
            "gh auth status falhou (rc={}). Verifique o acesso a github.com e a autenticação neste ambiente.",
            auth.code
        )));
    }
    let resource = args.issue.map_or("fila".to_string(), |n| format!("issue-{n}"));
    let key = args.issue.map_or(repo.clone(), |n| format!("{repo}@issue-{n}"));
    let simulated = args.dry_run || args.candidates;
    if args.dry_run && args.issue.is_some() && store.lock_dir(&repo).join(&resource).exists() {
        return Err(Stop::with(75, "Há uma trava da issue. Simulação não altera travas."));
    }
    // Uma simulação não pega trava, então dispensa a identidade verificada.
    let owner = match Owner::process(std::process::id()) {
        Ok(owner) => owner,
        Err(_) if simulated => Owner { pid: String::new(), start: String::new() },
        Err(e) => return Err(e),
    };
    let work = Loop { args, store: &store, owner: &owner, repo: &repo, key: &key };
    if simulated {
        return work.run();
    }
    store.lock(&owner, &repo, &resource)?;
    let result = work.run();
    let released = store.unlock_mine(&owner, &repo);
    result.and(released)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_state_does_not_fail_the_diary_identity() {
        let dir = std::env::temp_dir().join(format!("autopilot-started-{}", crate::codex::unique()));
        let store = crate::state::Store { dir: dir.clone() };
        assert_eq!(super::started_at(&store, "o/r"), "");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn parse(line: &str) -> Res<Args> {
        Args::parse(&line.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    fn score(n: i64, gain: i64, effort: i64) -> Value {
        json!({"n": n, "gain": gain, "effort": effort, "why": "demo"})
    }

    #[test]
    fn rank_orders_and_rejects_stale_scores() {
        let issues: Vec<_> = [9, 8, 7, 10].iter().map(|n| json!({"number": n})).collect();
        let scores = [score(9, 4, 4), score(8, 2, 2), score(7, 2, 2), score(10, 3, 1)];
        let ranked = rank(&issues, &json!(scores)).unwrap();
        let order: Vec<_> = ranked.iter().map(|r| r["n"].as_i64().unwrap()).collect();
        assert_eq!(order, [10, 7, 8, 9]);
        assert!(rank(&issues, &json!([scores[0], scores[1], scores[2], scores[0]])).is_err());
        assert!(rank(&issues, &json!(scores[..3])).is_err());
        assert!(rank(&[json!({"number": 1})], &json!([score(1, 6, 1)])).is_err());
        assert!(
            rank(&[json!({"number": 1})], &json!([{"n": 1, "gain": 1.5, "effort": 1, "why": "x"}])).is_err()
        );
        assert!(
            rank(&[json!({"number": 1})], &json!([{"n": 1, "gain": 1, "effort": 1, "why": " "}])).is_err()
        );
    }

    #[test]
    fn argument_combinations() {
        for ok in [
            "--provider claude",
            "--provider=codex --issue 31 --retry-planning --dry-run",
            "--provider codex --issue=31 --resume",
            "--provider claude --label bug --max 2",
            "--provider claude --order labels",
            "--provider codex --order=score --candidates",
        ] {
            assert!(parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "--provider outro",
            "--provider claude --issue 0",
            "--provider claude --issue x",
            "--provider claude --issue 3 --max 1",
            "--provider claude --max 0",
            "--provider claude --resume --dry-run",
            "--provider claude --issue 3 --retry-planning",
            "--provider codex --retry-planning",
            "--provider claude --dry",
            "--provider claude --issue",
            "--provider claude extra",
            "--provider claude --order x",
            "--provider claude --order",
            "--provider claude --order labels --issue 3",
            "--provider claude --order labels --resume",
        ] {
            assert_eq!(parse(bad).unwrap_err().code, 2, "{bad}");
        }
    }
}
