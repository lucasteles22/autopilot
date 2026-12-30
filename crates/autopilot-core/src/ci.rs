//! Espera o CI do PR terminar e devolve o veredito.
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::json::{list, text};
use crate::{platform, proc, Res, Stop};

pub fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// Checks ainda em curso e os que falharam. O status do próprio revisor fica
/// de fora: um REVISE não pode fazer o CI parecer vermelho.
fn tally(pr: &Value) -> (usize, usize, Vec<String>) {
    let name = |c: &Value| c["name"].as_str().or(c["context"].as_str()).unwrap_or("?").to_string();
    let checks: Vec<_> =
        list(pr, "statusCheckRollup").iter().filter(|c| name(c) != "autopilot/review").collect();
    let mut pending = 0;
    let mut failed = Vec::new();
    for check in &checks {
        let context = check["__typename"] == "StatusContext";
        let (running, success) = if context {
            let state = text(check, "state");
            (matches!(state, "PENDING" | "EXPECTED"), state == "SUCCESS")
        } else {
            let conclusion = text(check, "conclusion");
            (check["status"] != "COMPLETED", matches!(conclusion, "SUCCESS" | "SKIPPED" | "NEUTRAL"))
        };
        if running {
            pending += 1;
        } else if !success {
            failed.push(name(check));
        }
    }
    (checks.len(), pending, failed)
}

/// `{"sha","ci":"green|red|none","failed":[...]}`. Tempo esgotado e falha do
/// `gh` são erros do laço, nunca bloqueio da issue.
pub fn wait(pr: &str) -> Res<Value> {
    let limit = env_u64("AUTOPILOT_CI_TIMEOUT", 1800);
    let none_after = env_u64("AUTOPILOT_CI_NONE_S", 90);
    let poll = Duration::from_secs(env_u64("AUTOPILOT_CI_POLL_S", 15));
    let start = Instant::now();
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
        let verdict = |ci: &str| json!({"sha": info["headRefOid"], "ci": ci, "failed": failed});
        let elapsed = start.elapsed().as_secs();
        if total == 0 {
            if elapsed >= none_after {
                return Ok(verdict("none"));
            }
        } else if pending == 0 {
            return Ok(verdict(if failed.is_empty() { "green" } else { "red" }));
        }
        if elapsed >= limit {
            return Err(Stop::new(format!(
                "autopilot ci: timeout de {limit}s esperando o CI — erro do laço, não da issue"
            )));
        }
        platform::sleep(poll)?;
    }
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
