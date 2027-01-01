//! Espera o CI do PR terminar e devolve o veredito.
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};

use crate::json::{self, int, list, text};
use crate::{platform, proc, Res, Stop};

pub fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn check_name(check: &Value) -> &str {
    check["name"].as_str().or(check["context"].as_str()).unwrap_or("?")
}

/// O status do próprio revisor fica de fora: um REVISE não pode fazer o CI
/// parecer vermelho.
fn checks(pr: &Value) -> impl Iterator<Item = &Value> {
    list(pr, "statusCheckRollup").iter().filter(|c| check_name(c) != "autopilot/review")
}

/// (em curso, passou).
fn check_state(check: &Value) -> (bool, bool) {
    if check["__typename"] == "StatusContext" {
        let state = text(check, "state");
        (matches!(state, "PENDING" | "EXPECTED"), state == "SUCCESS")
    } else {
        let conclusion = text(check, "conclusion");
        (check["status"] != "COMPLETED", matches!(conclusion, "SUCCESS" | "SKIPPED" | "NEUTRAL"))
    }
}

pub fn failed_checks(info: &Value) -> Vec<&Value> {
    checks(info).filter(|c| check_state(c) == (false, false)).collect()
}

/// Total de checks, os ainda em curso e os nomes dos que falharam.
fn tally(pr: &Value) -> (usize, usize, Vec<&str>) {
    let pending = checks(pr).filter(|c| check_state(c).0).count();
    (checks(pr).count(), pending, failed_checks(pr).into_iter().map(check_name).collect())
}

/// `{"sha","ci":"green|red|none","failed":[...]}`. Tempo esgotado e falha do
/// `gh` são erros do laço, nunca bloqueio da issue.
pub fn wait(pr: &str) -> Res<Value> {
    Ok(poll(pr)?.0)
}

/// O veredito de `wait`, a resposta do `gh pr view` que o produziu e se algum
/// check foi visto em curso durante a espera.
pub fn poll(pr: &str) -> Res<(Value, Value, bool)> {
    let limit = env_u64("AUTOPILOT_CI_TIMEOUT", 1800);
    let none_after = env_u64("AUTOPILOT_CI_NONE_S", 90);
    let interval = Duration::from_secs(env_u64("AUTOPILOT_CI_POLL_S", 15));
    let start = Instant::now();
    let mut running = false;
    loop {
        let out = proc::gh().args(["pr", "view", pr, "--json", "headRefOid,statusCheckRollup"]).output()?;
        if !out.ok() {
            return Err(Stop::new("autopilot ci: 'gh pr view' falhou — erro do laço, não da issue"));
        }
        let info: Value = serde_json::from_str(&out.stdout)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| Stop::new("autopilot ci: resposta do gh ilegível — erro do laço, não da issue"))?;
        let (total, pending, failed) = tally(&info);
        running |= pending > 0;
        let elapsed = start.elapsed().as_secs();
        let ci = if total == 0 {
            (elapsed >= none_after).then_some("none")
        } else {
            (pending == 0).then_some(if failed.is_empty() { "green" } else { "red" })
        };
        if let Some(ci) = ci {
            let verdict = json!({"sha": info["headRefOid"], "ci": ci, "failed": failed});
            return Ok((verdict, info, running));
        }
        if elapsed >= limit {
            return Err(Stop::new(format!(
                "autopilot ci: timeout de {limit}s esperando o CI — erro do laço, não da issue"
            )));
        }
        platform::sleep(interval)?;
    }
}

/// (execução, job) de um check do GitHub Actions deste repositório.
pub fn actions_ids(repo: &str, check: &Value) -> Option<(u64, u64)> {
    if check["__typename"] != "CheckRun" {
        return None;
    }
    let pattern = format!(r"(?i)^https://github\.com/{}/actions/runs/(\d+)/job/(\d+)$", regex::escape(repo));
    let found = Regex::new(&pattern).unwrap().captures(text(check, "detailsUrl"))?;
    Some((found[1].parse().ok()?, found[2].parse().ok()?))
}

/// Mensagens que o próprio GitHub emite quando a falha é dele. Um passo pode
/// imitá-las com `::error::`; protege exigir que todas as anotações sejam de
/// infraestrutura (um passo que falha costuma somar a do código de saída). No
/// pior caso há uma repetição a mais e um bloqueio, nunca um merge.
pub fn infra_message(message: &str) -> bool {
    let pattern = concat!(
        r"^(The (hosted|self-hosted) runner: .+ lost communication with the server",
        "|The job was not acquired by Runner of type",
        "|GitHub Actions has encountered an internal error when running your job)",
    );
    Regex::new(pattern).unwrap().is_match(message)
}

/// Mensagens das anotações de nível `failure` do job.
pub fn annotations(repo: &str, job: u64) -> Res<Vec<String>> {
    let path = format!("repos/{repo}/check-runs/{job}/annotations");
    let out = proc::gh().args(["api", &path, "--paginate"]).output()?;
    // Com --paginate, cada página pode vir como um array próprio.
    let pages = out.ok().then(|| json::stream(&out.stdout)).flatten();
    let pages = pages.filter(|p| !p.is_empty() && p.iter().all(Value::is_array));
    let pages = pages.ok_or_else(|| Stop::new(format!("anotações do job {job} ilegíveis")))?;
    Ok(pages
        .iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter(|a| a["annotation_level"] == "failure")
        .map(|a| text(a, "message").to_string())
        .collect())
}

/// `run_attempt`, `status`, `head_sha` e, se concluída, `conclusion` de uma
/// execução. Falha é erro do laço.
pub fn run_info(repo: &str, run: u64) -> Res<Value> {
    let info = proc::gh().args(["api", &format!("repos/{repo}/actions/runs/{run}")]).json()?;
    if int(&info["run_attempt"]).is_none() || !info["status"].is_string() || !info["head_sha"].is_string() {
        return Err(Stop::new(format!("Resposta incompleta sobre a execução {run}.")));
    }
    Ok(info)
}

pub fn run_url(repo: &str, run: u64) -> String {
    format!("https://github.com/{repo}/actions/runs/{run}")
}

/// Execução a repetir, com os jobs falhos e os nomes dos checks.
pub struct Target {
    pub run: u64,
    pub jobs: Vec<u64>,
    pub names: Vec<String>,
}

pub enum Triage {
    Fix,
    /// Motivo de bloqueio se o tempo estourar e as execuções esperadas.
    Wait(String, Vec<Target>),
    Rerun(Vec<Target>),
    /// Motivo de bloqueio.
    Stop(String),
}

/// Registro de repetição, gravado em `pending.reruns`.
pub fn new_record(sha: &str, target: &Target) -> Value {
    json!({"sha": sha, "run": target.run, "jobs": target.jobs, "names": target.names, "requested": false})
}

/// Registro de repetição desta execução neste SHA.
pub fn rerun_record(record: &Value, sha: &str, run: u64) -> bool {
    record["sha"] == sha && record["run"] == run
}

fn recorded(record: &Value, job: u64) -> bool {
    list(record, "jobs").iter().any(|j| *j == job)
}

pub const FAILURE: &str = "Falha de infraestrutura no CI";
const UNFINISHED: &str = "mas a execução não concluiu no tempo limite";
const NO_ATTEMPT: &str = "repetição pedida, mas o GitHub não mostrou nova tentativa no tempo limite";

/// Motivo de bloqueio, sem o comando de retomada, que o controlador acrescenta.
pub fn infra_reason(head: &str, repo: &str, sha: &str, targets: &[Target], what: &str) -> String {
    let names: Vec<_> = targets.iter().flat_map(|t| &t.names).map(String::as_str).collect();
    let urls: Vec<_> = targets.iter().map(|t| run_url(repo, t.run)).collect();
    format!(
        "{head}: {} em {} (SHA {sha}), {what}. Confira o status do GitHub Actions e se o job \
         esgota CPU ou memória, repita o job à mão",
        names.join(", "),
        urls.join(", ")
    )
}

/// O que fazer com um CI vermelho. Só há repetição quando todos os checks
/// falhos são de infraestrutura, porque `gh run rerun --failed` repete todos.
pub fn triage(repo: &str, info: &Value, reruns: &[Value]) -> Res<Triage> {
    let sha = text(info, "headRefOid");
    let mut runs: Vec<Target> = Vec::new();
    let mut unreadable = Vec::new();
    for check in failed_checks(info) {
        let Some((run, job)) = actions_ids(repo, check) else { return Ok(Triage::Fix) };
        if !matches!(text(check, "conclusion"), "FAILURE" | "STARTUP_FAILURE") {
            return Ok(Triage::Fix);
        }
        match annotations(repo, job) {
            Ok(found) if !found.is_empty() && found.iter().all(|m| infra_message(m)) => {}
            Ok(_) => return Ok(Triage::Fix),
            Err(e) if e.interrupted() => return Err(e),
            // Com registro de repetição, quem decide é o estado da execução.
            Err(_) if reruns.iter().any(|r| rerun_record(r, sha, run)) => unreadable.push(run),
            Err(_) => return Ok(Triage::Fix),
        }
        let name = check_name(check).to_string();
        match runs.iter_mut().find(|t| t.run == run) {
            Some(target) => {
                target.jobs.push(job);
                target.names.push(name);
            }
            None => runs.push(Target { run, jobs: vec![job], names: vec![name] }),
        }
    }
    if runs.is_empty() {
        return Ok(Triage::Fix);
    }

    let (mut persistent, mut running, mut stale, mut again) = (vec![], vec![], vec![], vec![]);
    for target in runs {
        let state = run_info(repo, target.run)?;
        if state["head_sha"] != sha {
            return Ok(Triage::Fix);
        }
        let retried = int(&state["run_attempt"]).is_some_and(|n| n > 1);
        let records: Vec<_> = reruns.iter().filter(|r| rerun_record(r, sha, target.run)).collect();
        // Execução com repetição pedida nunca é repetida de novo.
        let asked = records.iter().any(|r| r["requested"] == true);
        let unknown = unreadable.contains(&target.run);
        if unknown && !asked && !retried {
            return Ok(Triage::Fix);
        }
        let old_attempt = if retried {
            unknown || records.iter().any(|r| target.jobs.iter().all(|j| recorded(r, *j)))
        } else {
            asked
        };
        if old_attempt {
            stale.push(target);
        } else if state["status"] != "completed" && (!retried || records.is_empty()) {
            // Com `run_attempt > 1` e sem registro, é uma repetição feita à mão.
            running.push(target);
        } else if retried {
            persistent.push(target);
        } else {
            again.push(target);
        }
    }

    let reason = |targets: &[Target], head: &str, what: &str| infra_reason(head, repo, sha, targets, what);
    Ok(if !persistent.is_empty() {
        let head = "Falha de infraestrutura persistente no CI";
        Triage::Stop(reason(&persistent, head, "já repetido uma vez"))
    } else if !again.is_empty() {
        Triage::Rerun(again)
    } else if !running.is_empty() {
        Triage::Wait(reason(&running, FAILURE, UNFINISHED), running)
    } else {
        Triage::Wait(reason(&stale, FAILURE, NO_ATTEMPT), stale)
    })
}

/// O resumo do PR pode omitir por instantes o check de uma execução repetida.
/// Antes de aceitar um CI sem falhas, cada execução registrada neste SHA precisa
/// ter concluído com sucesso. `Some` é o motivo de bloqueio se o tempo estourar.
pub fn unsettled(repo: &str, sha: &str, green: bool, reruns: &[Value]) -> Res<Option<String>> {
    let (mut failed, mut running, mut stale) = (vec![], vec![], vec![]);
    for record in reruns.iter().filter(|r| r["sha"] == sha) {
        let run = record["run"].as_u64().ok_or_else(|| Stop::new("Registro de repetição sem execução."))?;
        let state = run_info(repo, run)?;
        let done = state["status"] == "completed";
        if done && matches!(text(&state, "conclusion"), "success" | "neutral" | "skipped") {
            continue;
        }
        let retried = int(&state["run_attempt"]).is_some_and(|n| n > 1);
        let asked = record["requested"] == true;
        // Nada foi repetido: a falha antiga não contradiz um resumo verde.
        if done && green && !retried && !asked {
            continue;
        }
        let names = list(record, "names").iter().filter_map(Value::as_str).map(str::to_string).collect();
        let target = Target { run, jobs: vec![], names };
        if !done {
            running.push(target);
        } else if asked && !retried {
            stale.push(target);
        } else {
            failed.push(target);
        }
    }
    let (targets, head, what) = if !failed.is_empty() {
        let what = "a execução terminou sem sucesso, mas o PR não mostra o check falho";
        (failed, "Falha persistente no CI", what)
    } else if !running.is_empty() {
        (running, FAILURE, UNFINISHED)
    } else if !stale.is_empty() {
        (stale, FAILURE, NO_ATTEMPT)
    } else {
        return Ok(None);
    };
    Ok(Some(infra_reason(head, repo, sha, &targets, what)))
}

/// Fim do log: até 60 linhas e 4000 caracteres.
fn log_tail(log: &str) -> String {
    let lines: Vec<_> = log.lines().collect();
    let tail = lines[lines.len().saturating_sub(60)..].join("\n");
    let skip = tail.chars().count().saturating_sub(4000);
    tail.chars().skip(skip).collect()
}

/// Até 20 anotações, cada uma com até 500 caracteres.
fn cap_notes(notes: &[String]) -> Vec<String> {
    notes.iter().take(20).map(|n| n.chars().take(500).collect()).collect()
}

/// Nomes, anotações e logs dos checks falhos (até 10), para a fase `fix`.
/// Conteúdo não confiável. O que não puder ser lido fica vazio; `Err` só em
/// cancelamento.
pub fn evidence(repo: &str, pr: &str) -> Res<Value> {
    let out = proc::gh().args(["pr", "view", pr, "--json", "statusCheckRollup"]).output()?;
    let info: Value = out.ok().then(|| serde_json::from_str(&out.stdout).ok()).flatten().unwrap_or_default();
    let mut found = Vec::new();
    for check in failed_checks(&info).into_iter().take(10) {
        let status = check["__typename"] == "StatusContext";
        let (mut attempt, mut notes, mut log) = (Value::Null, Vec::new(), String::new());
        if let Some((run, job)) = actions_ids(repo, check) {
            match run_info(repo, run) {
                Ok(state) => attempt = state["run_attempt"].clone(),
                Err(e) if e.interrupted() => return Err(e),
                Err(_) => {}
            }
            match annotations(repo, job) {
                Ok(messages) => notes = cap_notes(&messages),
                Err(e) if e.interrupted() => return Err(e),
                Err(_) => {}
            }
            let (run, job) = (run.to_string(), job.to_string());
            let args = ["run", "view", &run, "--job", &job, "--log-failed", "--repo", repo];
            let out = proc::gh().args(args).output()?;
            if out.ok() {
                log = log_tail(&out.stdout);
            }
        }
        found.push(json!({
            "name": check_name(check),
            "conclusion": text(check, if status { "state" } else { "conclusion" }),
            "url": text(check, if status { "targetUrl" } else { "detailsUrl" }),
            "run_attempt": attempt,
            "annotations": notes,
            "log": log,
        }));
    }
    Ok(Value::Array(found))
}

pub fn cli(args: &[String]) -> Res<i32> {
    let pr = args
        .first()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| Stop::with(64, "uso: autopilot ci <pr-url-ou-número>"))?;
    let result = wait(pr)?;
    println!("{result}");
    Ok(if result["ci"] == "red" { 2 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infra_messages_are_anchored() {
        for yes in [
            "The hosted runner: GitHub Actions 2 lost communication with the server. Anything",
            "The self-hosted runner: box lost communication with the server.",
            "The job was not acquired by Runner of type hosted even after multiple attempts",
            "GitHub Actions has encountered an internal error when running your job.",
        ] {
            assert!(infra_message(yes), "{yes}");
        }
        for no in [
            "Process completed with exit code 1.",
            "error: lost communication with the server",
            "The operation was canceled.",
        ] {
            assert!(!infra_message(no), "{no}");
        }
    }

    #[test]
    fn log_tail_keeps_the_end() {
        let lines: String = (1..=100).map(|n| format!("linha {n}\n")).collect();
        let tail = log_tail(&lines);
        assert_eq!(tail.lines().count(), 60);
        assert!(tail.starts_with("linha 41\n") && tail.ends_with("linha 100"));
        let long = log_tail(&format!("{}fim", "é日".repeat(5000)));
        assert_eq!(long.chars().count(), 4000);
        assert!(long.ends_with("fim"));
    }

    #[test]
    fn actions_ids_only_from_this_repo() {
        let check = |url: &str| json!({"__typename": "CheckRun", "detailsUrl": url});
        let ours = "https://github.com/dono/app/actions/runs/77/job/770";
        assert_eq!(actions_ids("dono/app", &check(ours)), Some((77, 770)));
        for url in [
            "https://github.com/outro/app/actions/runs/77/job/770",
            "https://ci.example.org/dono/app/actions/runs/77/job/770",
            "https://github.com/dono/app/runs/770",
        ] {
            assert_eq!(actions_ids("dono/app", &check(url)), None, "{url}");
        }
        let status = json!({"__typename": "StatusContext", "detailsUrl": ours});
        assert_eq!(actions_ids("dono/app", &status), None);
    }
}
