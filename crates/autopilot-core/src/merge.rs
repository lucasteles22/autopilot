//! Porta determinística do merge: só com CI verde e aprovação no SHA atual.
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::ci::{self, env_u64};
use crate::json::{list, text};
use crate::lock::PhaseLock;
use crate::state::Store;
use crate::{platform, proc, Res, Stop};

pub struct Outcome {
    pub line: Value,
    /// 0 mesclado, 2 bloqueado, 4 conflito, 5 aprovação ausente ou vencida.
    pub code: i32,
}

fn loop_error(what: &str) -> Stop {
    Stop::new(format!("autopilot merge: {what} — erro do laço, não da issue"))
}

fn view(pr: &str, fields: &str, what: &str) -> Res<Value> {
    let out = proc::gh().args(["pr", "view", pr, "--json", fields]).output()?;
    serde_json::from_str(&out.stdout)
        .ok()
        .filter(|v: &Value| out.ok() && v.is_object())
        .ok_or_else(|| loop_error(what))
}

fn approved(pr: &Value) -> bool {
    list(pr, "statusCheckRollup").iter().any(|c| {
        c["__typename"] == "StatusContext" && c["context"] == "autopilot/review" && c["state"] == "SUCCESS"
    })
}

fn wait_ci(pr: &str) -> Res<Value> {
    // AUTOPILOT_CI troca a espera por um comando externo com o mesmo contrato.
    let Some(command) = std::env::var("AUTOPILOT_CI").ok().filter(|c| !c.is_empty()) else {
        return ci::wait(pr);
    };
    let out = proc::cmd(command).arg(pr).output()?;
    match out.code {
        0 => Ok(serde_json::from_str(&out.stdout).unwrap_or(Value::Null)),
        2 => {
            let mut result: Value = serde_json::from_str(&out.stdout).unwrap_or_else(|_| json!({}));
            result["ci"] = json!("red");
            Ok(result)
        }
        rc => Err(loop_error(&format!("autopilot ci falhou (rc={rc})"))),
    }
}

pub fn run(pr: &str, issue: &str) -> Res<Outcome> {
    let _lock = PhaseLock::acquire(&Store::from_env(), issue)?;
    let fields = "state,isDraft,headRefOid,headRefName,mergeable,statusCheckRollup,url";
    let failed = "'gh pr view' falhou";
    let info = view(pr, fields, failed)?;
    let (url, sha, branch) = (text(&info, "url"), text(&info, "headRefOid"), text(&info, "headRefName"));
    let end = |status: &str, reason: String, rescue: Option<PathBuf>, code: i32| {
        let reason = if reason.is_empty() { Value::Null } else { json!(reason) };
        let rescue = rescue.map(|r| r.display().to_string());
        Ok(Outcome {
            line: json!({"status": status, "pr": url, "sha": sha, "reason": reason, "rescue": rescue}),
            code,
        })
    };
    let blocked = |reason: String| end("blocked", reason, None, 2);
    let stale = |reason: String| end("stale", reason, None, 5);

    if info["state"] != "OPEN" {
        return blocked(format!("PR não está aberto (state={})", text(&info, "state")));
    }
    if info["isDraft"] != Value::Bool(false) {
        return blocked("PR é draft".into());
    }
    if !approved(&info) {
        return stale(format!("sem aprovação autopilot/review (SUCCESS) no SHA {sha}"));
    }

    let ci = wait_ci(pr).map_err(|e| {
        if e.interrupted() {
            e
        } else {
            loop_error(&format!("autopilot ci falhou: {e}"))
        }
    })?;
    if ci["ci"] == "red" {
        let names: Vec<_> = list(&ci, "failed").iter().filter_map(Value::as_str).collect();
        return blocked(format!("CI vermelho: {}", names.join(", ")));
    }
    // Um push durante a espera invalida a revisão.
    if text(&ci, "sha") != sha {
        return stale(format!(
            "SHA mudou durante a espera do CI ({sha} -> {}): commit não revisado",
            text(&ci, "sha")
        ));
    }

    let poll = Duration::from_secs(env_u64("AUTOPILOT_CI_POLL_S", 15));
    let mut mergeable = info["mergeable"].as_str().unwrap_or("UNKNOWN").to_string();
    let mut tries = 0;
    while mergeable == "UNKNOWN" && tries < 10 {
        tries += 1;
        platform::sleep(poll)?;
        mergeable = match view(pr, "mergeable", failed) {
            Ok(v) => v["mergeable"].as_str().filter(|m| !m.is_empty()).unwrap_or("UNKNOWN").to_string(),
            Err(e) if e.interrupted() => return Err(e),
            Err(_) => "UNKNOWN".into(),
        };
    }
    match mergeable.as_str() {
        "MERGEABLE" => {}
        "CONFLICTING" => return end("conflict", "PR em conflito com a base".into(), None, 4),
        other => return blocked(format!("mergeable={other} após {tries} consultas")),
    }

    let out = proc::gh()
        .args(["repo", "view", "--json", "squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed"])
        .output()?;
    if !out.ok() {
        return Err(loop_error("'gh repo view' falhou"));
    }
    let allowed: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    let methods = [
        ("squashMergeAllowed", "--squash"),
        ("mergeCommitAllowed", "--merge"),
        ("rebaseMergeAllowed", "--rebase"),
    ];
    let Some((_, method)) = methods.iter().find(|(key, _)| allowed[*key] == Value::Bool(true)) else {
        return blocked("nenhum método de merge permitido no repositório".into());
    };

    // O CI pode ter esperado meia hora: reconfere logo antes do merge.
    let again = view(pr, "headRefOid,statusCheckRollup", failed)?;
    if text(&again, "headRefOid") != sha || !approved(&again) {
        let new = again["headRefOid"].as_str().unwrap_or("?");
        return stale(format!("aprovação ou SHA mudou antes do merge ({sha} -> {new})"));
    }
    // --match-head-commit: o GitHub recusa se o SHA mudou depois da revisão.
    let merged = proc::gh()
        .args(["pr", "merge", pr, method, "--delete-branch=false", "--match-head-commit", sha])
        .output()?;
    let after = view(pr, "state,headRefOid", "'gh' inacessível após o merge")?;
    if after["state"] != "MERGED" {
        if text(&after, "headRefOid") != sha {
            let new = after["headRefOid"].as_str().unwrap_or("?");
            return stale(format!("SHA mudou durante o merge ({sha} -> {new})"));
        }
        if !merged.ok() {
            return blocked(format!(
                "merge recusado: {}",
                merged.stderr.trim_end_matches('\n').replace('\n', " ")
            ));
        }
        let state = after["state"].as_str().filter(|s| !s.is_empty()).unwrap_or("desconhecido");
        return blocked(format!("merge não confirmado (state={state})"));
    }

    // Daqui em diante o merge já aconteceu. Falhas de limpeza viram aviso.
    let mut warnings = Vec::new();
    close_issue(issue, url, &mut warnings)?;
    let rescue = clean_up(issue, branch, sha, &mut warnings)?;
    end("merged", warnings.join("; "), rescue, 0)
}

fn close_issue(issue: &str, url: &str, warnings: &mut Vec<String>) -> Res<()> {
    let out = proc::gh().args(["issue", "view", issue, "--json", "state"]).output()?;
    let state: Value = serde_json::from_str(&out.stdout).unwrap_or(Value::Null);
    if state["state"] == "OPEN" {
        let note = format!("Closed via {url}");
        if !proc::gh().args(["issue", "close", issue, "--comment", &note]).output()?.ok() {
            warnings.push(format!("não fechou a issue #{issue}"));
        }
    }
    Ok(())
}

/// Remove o worktree e a branch da issue, a partir do checkout principal.
/// Mudanças não commitadas são copiadas para o diretório de resgate antes.
fn clean_up(issue: &str, branch: &str, sha: &str, warnings: &mut Vec<String>) -> Res<Option<PathBuf>> {
    let listing = proc::git().args(["worktree", "list", "--porcelain"]).output()?.stdout;
    let trees = worktrees(&listing);
    let Some((main, _)) = trees.first().filter(|(p, _)| p.is_dir() && !branch.is_empty()) else {
        return Ok(None);
    };
    let git = |args: &[&str]| proc::git().args(args.iter().copied()).cwd(main).output();
    let reference = format!("refs/heads/{branch}");
    // O worktree principal nunca é removido.
    let tree =
        trees.iter().find(|(_, b)| *b == Some(reference.as_str())).map(|(p, _)| p).filter(|p| *p != main);
    let mut rescue = None;
    if let Some(tree) = tree.filter(|p| p.is_dir()) {
        let mut remove = true;
        let status = proc::git().args(["status", "--porcelain", "-uall"]).cwd(tree).output()?;
        if !status.stdout.trim().is_empty() {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let dir = rescue_base().join(format!("orchestrator-issue-{issue}-{stamp}"));
            if !save_uncommitted(tree, &dir)? {
                warnings.push(format!("resgate incompleto em {}; worktree mantido", dir.display()));
                remove = false;
            }
            rescue = Some(dir);
        }
        if remove {
            let gone = proc::git().args(["worktree", "remove", "--force"]).arg(tree).cwd(main).output()?;
            if !gone.ok() {
                warnings.push(format!("não removeu o worktree {}", tree.display()));
            }
        }
        git(&["worktree", "prune"])?;
    }
    if git(&["show-ref", "--verify", "--quiet", &reference])?.ok() {
        // Só apaga a branch sem commits locais fora do head mesclado.
        if git(&["rev-parse", &reference])?.line() != sha {
            warnings
                .push(format!("branch {branch} mantida: tem commits locais fora do head mergeado ({sha})"));
        } else if !git(&["branch", "-D", branch])?.ok() {
            warnings.push(format!("não apagou a branch {branch}"));
        }
    }
    Ok(rescue)
}

fn rescue_base() -> PathBuf {
    match std::env::var_os("AUTOPILOT_RESCUE_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => dir.into(),
        None if cfg!(windows) => std::env::temp_dir(),
        None => "/tmp".into(),
    }
}

fn save_uncommitted(tree: &Path, dir: &Path) -> Res<bool> {
    if std::fs::create_dir_all(dir).is_err() {
        return Ok(false);
    }
    // Saída direto em arquivo: o diff pode conter bytes que não são UTF-8.
    let file = |name: &str| std::fs::File::create(dir.join(name));
    let Ok((patch, names, errors)) =
        file("uncommitted.patch").and_then(|p| Ok((p, file("untracked.list")?, file("rescue.err")?)))
    else {
        return Ok(false);
    };
    let diff =
        proc::git().args(["diff", "HEAD", "--binary"]).cwd(tree).log(patch, errors.try_clone()?).output()?;
    let others = proc::git()
        .args(["ls-files", "--others", "--exclude-standard", "-z"])
        .cwd(tree)
        .log(names, errors)
        .output()?;
    if !diff.ok() || !others.ok() {
        return Ok(false);
    }
    let list = std::fs::read(dir.join("untracked.list"))?;
    let tar = proc::cmd("tar")
        .arg("-C")
        .arg(tree)
        .args(["--null", "-T", "-", "-czf"])
        .arg(dir.join("untracked.tar.gz"))
        .input(list)
        .output()?;
    if tar.ok() {
        let _ = std::fs::remove_file(dir.join("untracked.list"));
        let _ = std::fs::remove_file(dir.join("rescue.err"));
    }
    Ok(tar.ok())
}

/// Caminho e branch de cada worktree. O primeiro é o checkout principal.
pub fn worktrees(porcelain: &str) -> Vec<(PathBuf, Option<&str>)> {
    porcelain
        .split("\n\n")
        .filter_map(|entry| {
            let path = entry.lines().find_map(|l| l.strip_prefix("worktree "))?;
            Some((PathBuf::from(path), entry.lines().find_map(|l| l.strip_prefix("branch "))))
        })
        .collect()
}

/// Worktree da issue fora do checkout principal, pelo caminho ou pela branch.
pub(crate) fn issue_worktree(issue: i64) -> Res<Option<String>> {
    let listing = proc::git().args(["worktree", "list", "--porcelain"]).read()?;
    Ok(find_issue_worktree(&listing, issue).map(|path| path.display().to_string()))
}

fn find_issue_worktree(porcelain: &str, issue: i64) -> Option<PathBuf> {
    let pattern = Regex::new(&format!(r"/issue-{issue}(-|$)")).unwrap();
    let found = worktrees(porcelain).into_iter().skip(1).find(|(path, branch)| {
        pattern.is_match(&path.to_string_lossy()) || branch.is_some_and(|b| pattern.is_match(b))
    });
    found.map(|(path, _)| path)
}

pub fn cli(args: &[String]) -> Res<i32> {
    let (Some(pr), Some(issue)) = (args.first(), args.get(1)) else {
        return Err(Stop::with(64, "uso: autopilot merge <pr-url-ou-número> <issue>"));
    };
    if pr.is_empty() || issue.is_empty() {
        return Err(Stop::with(64, "uso: autopilot merge <pr-url-ou-número> <issue>"));
    }
    let outcome = run(pr, issue)?;
    println!("{}", outcome.line);
    Ok(outcome.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_worktree_matches_path_or_branch_and_skips_the_main_checkout() {
        let main = "worktree /x/issue-7-demo\nbranch refs/heads/main\n";
        assert_eq!(find_issue_worktree(main, 7), None);
        let by_branch = format!("{main}\nworktree /x/wt\nbranch refs/heads/issue-7-x\n");
        assert_eq!(find_issue_worktree(&by_branch, 7), Some(PathBuf::from("/x/wt")));
        let by_path = format!("{main}\nworktree /x/issue-7\ndetached\n");
        assert_eq!(find_issue_worktree(&by_path, 7), Some(PathBuf::from("/x/issue-7")));
        assert_eq!(find_issue_worktree(&by_branch, 70), None);
    }
}
