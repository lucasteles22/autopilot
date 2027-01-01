//! Executor Claude: uma fase do `/orchestrator` em modo headless.
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::ci::{self, env_u64};
use crate::json::{dumps, int, list, num, stream, text};
use crate::lock::PhaseLock;
use crate::state::{home, Store};
use crate::{assets, github, mem, merge, platform, proc, trust, usage, Res, Stop};

const USAGE: &str =
    "uso: autopilot phase <issue> deliver  |  autopilot phase <issue> fix [pr]  |  autopilot phase <issue> review <pr> <rodada>";
const REVIEW_DENIED: &str = "Edit,Write,NotebookEdit,Agent,Bash(git push:*),Bash(git commit:*),Bash(git checkout:*),Bash(git switch:*),Bash(git reset:*),Bash(gh pr merge:*),Bash(gh issue view:*)";

/// Resultado de uma fase. `Blocked` é propriedade da issue. Erros do laço são `Stop`.
enum Halt {
    Blocked {
        reason: String,
        cost: Value,
        worktree: Option<String>,
    },
    /// Bloqueio antes de chamar o modelo: o log em disco, se houver, é de outra fase.
    Refused {
        reason: String,
        worktree: Option<String>,
    },
    Stop(Stop),
}

impl From<Stop> for Halt {
    fn from(stop: Stop) -> Self {
        Halt::Stop(stop)
    }
}

impl From<std::io::Error> for Halt {
    fn from(e: std::io::Error) -> Self {
        Halt::Stop(e.into())
    }
}

fn blocked<T>(reason: String, cost: &Value, worktree: Option<String>) -> Result<T, Halt> {
    Err(Halt::Blocked { reason, cost: cost.clone(), worktree })
}

fn env(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

struct Phase<'a> {
    issue: &'a str,
    name: &'a str,
    pr: &'a str,
    round: &'a str,
    model: String,
    top: PathBuf,
    log: PathBuf,
    store: &'a Store,
    run: Option<&'a usage::Run>,
}

/// O que a linha do diário precisa e só se sabe antes de disparar o modelo.
struct Call {
    repo: Option<String>,
    seconds: u64,
    /// Código de saída; `None` se o cancelamento chegou antes.
    code: Option<i32>,
    /// Só na revisão: URL do PR, SHA e ids das reviews já publicadas.
    target: Option<(String, String, Vec<Value>)>,
}

/// O PR sob revisão.
struct Target {
    repo: String,
    url: String,
    sha: String,
}

/// Executa a fase e devolve a linha de resultado, com `status` ok ou blocked.
pub fn run(issue: &str, name: &str, pr: &str, round: &str, run: Option<&usage::Run>) -> Res<Value> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let url =
        |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b":/._-".contains(&b));
    let valid = match name {
        "deliver" => true,
        "fix" => pr.is_empty() || url(pr),
        "review" => url(pr) && digits(round),
        _ => false,
    };
    if !valid || !digits(issue) {
        return Err(Stop::with(64, USAGE));
    }
    let store = Store::from_env();
    let _lock = PhaseLock::acquire(&store, issue)?;

    let top = proc::git().args(["rev-parse", "--show-toplevel"]).output()?;
    let top = if top.ok() { PathBuf::from(top.line()) } else { std::env::current_dir()? };
    let dir = store.dir.join("logs").join(top.file_name().unwrap_or_default());
    fs::create_dir_all(&dir)?;
    // Um log por despacho: um nome fixo apagaria a evidência da rodada anterior.
    let log = match name {
        "review" => dir.join(format!("issue-{issue}-review-r{round}.log")),
        "fix" => (1..)
            .map(|k| dir.join(format!("issue-{issue}-fix-{k}.log")))
            .find(|p| !p.exists())
            .expect("há sempre um índice livre"),
        _ => dir.join(format!("issue-{issue}-{name}.log")),
    };
    let review = env("AUTOPILOT_REVIEW_MODEL", "opus");
    let model = if name == "review" { review } else { env("AUTOPILOT_DEV_MODEL", "sonnet") };
    let phase = Phase { issue, name, pr, round, model, top, log, store: &store, run };
    match phase.execute() {
        Ok(line) => Ok(line),
        Err(Halt::Stop(stop)) => Err(stop),
        Err(Halt::Blocked { reason, cost, worktree }) => {
            Ok(phase.blocked_line(reason, cost, worktree, &read_log(&phase.log)))
        }
        Err(Halt::Refused { reason, worktree }) => Ok(phase.blocked_line(reason, json!(0), worktree, "")),
    }
}

fn read_log(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned()
}

/// `<log><sufixo>`, ao lado do log da fase.
fn beside(log: &Path, suffix: &str) -> PathBuf {
    let mut name = log.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

impl Phase<'_> {
    fn number(&self) -> Value {
        json!(self.issue.parse::<i64>().unwrap_or(0))
    }

    fn log_name(&self) -> String {
        self.log.display().to_string()
    }

    /// O erro não é da issue: nada é registrado e ela segue no topo da fila.
    fn loop_error(&self, what: &str, hint: &str) -> Stop {
        Stop::new(format!(
            "{what}\nIsso é erro do laço, não da issue: nada foi registrado e a #{} segue no topo da fila.{hint}",
            self.issue
        ))
    }

    fn blocked_line(&self, reason: String, cost: Value, worktree: Option<String>, raw: &str) -> Value {
        let mut line = json!({
            "issue": self.number(), "phase": self.name, "status": "blocked", "pr": null, "reason": reason,
            "worktree": worktree, "model": self.model, "cost_usd": cost, "log": self.log_name(),
        });
        // O revisor não despacha crítico.
        if self.name != "review" {
            line["critic"] = critic_rounds(raw);
        }
        line
    }

    /// Falha ao consultar o GitHub é erro do laço. Interrupção mantém o código.
    fn unread(&self, stop: Stop) -> Stop {
        if stop.interrupted() {
            return stop;
        }
        self.loop_error(&format!("não consegui montar o contexto da fase: {stop}"), "")
    }

    /// A issue filtrada, ou a recusa. Nada de terceiros chega ao modelo.
    fn issue_context(&self) -> Result<Value, Halt> {
        let number: i64 =
            self.issue.parse().map_err(|_| Stop::with(64, format!("Issue inválida: {}", self.issue)))?;
        trust::issue_context(number).map_err(|e| self.unread(e))?.map_err(|reason| Halt::Refused {
            reason: trust::refusal(number, &reason),
            worktree: self.worktree(),
        })
    }

    /// O único PR aberto da issue, para o `fix` avulso, que não recebe a URL.
    fn open_pr(&self) -> Result<String, Halt> {
        let fields = "url,headRefName,body,isCrossRepository";
        let prs = proc::gh()
            .args(["pr", "list", "--state", "open", "--limit", "1000", "--json", fields])
            .json()
            .map_err(|e| self.unread(e))?;
        let number = self.number().as_i64().unwrap_or(0);
        let prs = prs.as_array().map(Vec::as_slice).unwrap_or_default();
        // PR de fork pode citar a issue sem ser a entrega dela.
        let ours = |pr: &&Value| pr["isCrossRepository"] == false && github::related(pr, number);
        let found: Vec<_> = prs.iter().filter(ours).collect();
        match found.as_slice() {
            [pr] => Ok(text(pr, "url").to_string()),
            _ => Err(Halt::Refused {
                reason: format!(
                    "a fase fix precisa de exatamente um PR aberto da #{number}, e há {}",
                    found.len()
                ),
                worktree: self.worktree(),
            }),
        }
    }

    /// Grava o contexto filtrado ao lado do log e devolve o caminho e o PR.
    /// `checks` só existe na fase `fix`.
    fn write_context(&self, issue: &Value, pr: Option<&str>, checks: Option<Value>) -> Res<(PathBuf, Value)> {
        let pr = match pr {
            Some(url) => trust::pr_context(url).map_err(|e| self.unread(e))?,
            None => Value::Null,
        };
        let path = beside(&self.log, ".context.json");
        let mut context = json!({"issue": issue, "pr": pr});
        if let Some(checks) = checks {
            context["ci"] = checks;
        }
        fs::write(&path, dumps(&context))?;
        Ok((path, context["pr"].take()))
    }

    fn execute(&self) -> Result<Value, Halt> {
        let review = self.name == "review";
        let agents = if review { None } else { Some(self.critic_agent()?) };
        // A rubrica é conferida antes de consultar o GitHub.
        if review {
            self.system_prompt()?;
        }
        let issue = self.issue_context()?;
        let mut sha = String::new();
        let mut target_seen = None;
        let (prompt, context) = match self.name {
            "deliver" => (format!("/orchestrator {}", self.issue), self.write_context(&issue, None, None)?.0),
            "fix" => {
                let url = if self.pr.is_empty() { self.open_pr()? } else { self.pr.to_string() };
                let repo = github::origin_repo().unwrap_or_default();
                let checks = ci::evidence(&repo, &url)?;
                let (context, _) = self.write_context(&issue, Some(&url), Some(checks))?;
                (format!("/orchestrator {} --address-review", self.issue), context)
            }
            _ => {
                let target = self.review_target()?;
                let (context, pr) = self.write_context(&issue, Some(&target.url), None)?;
                let known = list(&pr, "reviews").iter().map(|r| r["id"].clone()).collect();
                target_seen = Some((target.url.clone(), target.sha.clone(), known));
                let prompt = self.review_prompt(&target, &issue, &context);
                sha = target.sha;
                (prompt, context)
            }
        };
        let system = self.system_prompt()?;
        self.wait_for_memory()?;
        let settings = self.settings()?;

        let mut run = proc::cmd(env("AUTOPILOT_CLAUDE", "claude"))
            .args(["-p", &prompt, "--output-format", "stream-json", "--verbose"])
            .args(["--permission-mode", "bypassPermissions", "--model", &self.model, "--settings"])
            .arg(&settings)
            .args(["--strict-mcp-config", "--append-system-prompt-file"])
            .arg(&system);
        run = match &agents {
            // A issue vem do arquivo de contexto, já sem comentários de terceiros.
            Some(agents) => run.args(["--disallowedTools", "Bash(gh issue view:*)", "--agents", agents]),
            // O revisor só lê: sem escrita, subagente ou git/gh que publique.
            None => run.args(["--disallowedTools", REVIEW_DENIED]),
        };
        let limit = if review {
            env_u64("AUTOPILOT_REVIEW_TIMEOUT", 1800)
        } else {
            env_u64("AUTOPILOT_PHASE_TIMEOUT", 10800)
        };
        // Antes do modelo: depois do cancelamento nenhum subprocesso novo roda.
        let repo = github::origin_repo();
        let sampler = Sampler::start(&self.log);
        // O teto de 600s do CLI para tarefas em segundo plano cortava a fase no
        // meio de uma crítica. Quem limita o tempo é `limit`.
        let run = run
            .env("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS", "0")
            .env("AUTOPILOT_CONTEXT_FILE", &context.display().to_string())
            .timeout(limit)
            .log(File::create(&self.log)?, File::create(beside(&self.log, ".err"))?);
        platform::check_cancelled()?;
        let started = Instant::now();
        let out = run.output();
        drop(sampler);
        let seconds = started.elapsed().as_secs();
        // 127 com stderr: o processo nem chegou a ser disparado.
        let launched = !matches!(&out, Ok(o) if o.code == 127 && !o.stderr.is_empty());
        let code = out.as_ref().ok().map(|o| o.code);
        let line = out.map_err(Halt::from).and_then(|out| self.settle(out.code, limit, &sha));
        if launched {
            self.record(Call { repo, seconds, code, target: target_seen }, &line);
        }
        line
    }

    /// A linha da fase, a partir do que o modelo deixou no log.
    fn settle(&self, code: i32, limit: u64, sha: &str) -> Result<Value, Halt> {
        let zero = json!(0);
        let review = self.name == "review";
        let log = self.log_name();
        let raw = read_log(&self.log);
        let events = stream(&raw);
        if code == 142 || code == 14 {
            let head = format!("timeout de {limit}s excedido na fase {}", self.name);
            return match evidence(&raw, &events) {
                Some(e) => blocked(format!("{head}; custo em dólar não é recuperável (o evento final nunca chegou a existir), mas a transcrição parcial tem {e}; ver {log}"), &zero, None),
                None => blocked(format!("{head}; ver {log}"), &zero, None),
            };
        }
        let result = events.iter().flatten().rev().find(|e| e["type"] == "result");
        let cost = result.and_then(|r| r["total_cost_usd"].as_f64()).filter(|c| *c >= 0.0).map_or(zero, num);
        let last = result.or(events.as_ref().and_then(|e| e.last()));
        // Só o evento final conta: um 429 que o CLI repetiu sozinho não descarta
        // uma fase que deu certo.
        if last.is_some_and(|e| {
            int(&e["api_error_status"]) == Some(429) || e["api_error"] == "usage_limit_reached"
        }) {
            return Err(self.usage_limit(&cost).into());
        }
        if code != 0 {
            return blocked(format!("claude terminou com código {code}; ver {log}"), &cost, None);
        }
        if events.is_none() {
            return blocked(format!("log não é JSONL válido; ver {log} (e {log}.err)"), &cost, None);
        }
        let answer = match result.map(|r| &r["result"]) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null | Value::Bool(false)) | None => String::new(),
            Some(other) => other.to_string(),
        };
        if answer.trim_end_matches('\n').is_empty() {
            if let Some(e) = evidence(&raw, &events) {
                return blocked(format!("sub-execução morreu sem emitir o evento final; transcrição parcial com {e}; ver {log}"), &cost, None);
            }
        }
        // Vale a última ocorrência: o modelo pode citar o formato antes de emitir.
        let marker = answer.lines().rev().find_map(|l| l.strip_prefix("AUTOPILOT_RESULT: ")).unwrap_or("");
        if marker.is_empty() {
            return self.missing_marker(result, &answer, &cost);
        }
        let marker: Value = serde_json::from_str(marker).unwrap_or(Value::Null);
        if review {
            self.review_line(&marker, sha, &cost)
        } else {
            self.work_line(&marker, &raw, &cost)
        }
    }

    /// Uma linha no diário por processo disparado. Nunca muda o resultado.
    fn record(&self, call: Call, line: &Result<Value, Halt>) {
        let Some(repo) = call.repo else { return };
        let raw = read_log(&self.log);
        let (cost, tokens) = usage::claude_totals(&usage::events(&raw));
        let answered = stream(&raw).is_some_and(|events| {
            let result = events.iter().rev().find(|e| e["type"] == "result");
            result.is_some_and(|r| {
                !matches!(&r["result"], Value::Null | Value::Bool(false)) && r["result"] != ""
            })
        });
        let (interrupted, stopped, blocked, verdict) = match line {
            Ok(line) => (false, false, line["status"] == "blocked", line["verdict"].as_str()),
            Err(Halt::Stop(stop)) => (stop.interrupted(), true, false, None),
            Err(_) => (false, false, true, None),
        };
        let failed = stopped || call.code != Some(0) || !answered;
        let mut record = json!({
            "kind": "call", "issue": self.number(), "phase": self.name, "stage": self.name,
            "provider": "claude", "model": self.model, "duration_s": call.seconds,
            "result": usage::outcome(interrupted, failed, verdict, blocked), "cost_usd": cost,
            "tokens": tokens, "log": self.log_name(), "run": usage::run_value(self.run), "counted": !stopped,
        });
        if self.name != "review" {
            record["subagents"] = usage::subagents(&raw);
        }
        if let Some((url, sha, known)) = call.target {
            record["pr"] = json!(url);
            record["url"] = json!(url);
            record["sha"] = json!(sha);
            if let (Ok(line), Some(_)) = (line, verdict) {
                record["blocking"] = line["blocking"].clone();
                if let Some(found) = published_findings(&repo, &url, &sha, &known) {
                    record["findings"] = json!(found);
                }
            }
        }
        usage::append(self.store, &repo, record);
    }

    fn critic_agent(&self) -> Result<String, Halt> {
        // --append-system-prompt não é herdado por subagentes: a rubrica do
        // crítico vira o system prompt de um agente próprio.
        let prompt = match assets::refs_override() {
            Some(dir) => {
                let path = dir.join("autopilot-critic.md");
                match fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(_) => {
                        let reason =
                            format!("não consegui montar o agente crítico a partir de {}", path.display());
                        return blocked(reason, &json!(0), None);
                    }
                }
            }
            None => assets::rubric("critic")?,
        };
        let model = env("AUTOPILOT_CRITIC_MODEL", &env("AUTOPILOT_REVIEW_MODEL", "opus"));
        Ok(json!({"autopilot-critic": {
            "description": "Critica um spec ou plano, com poder de veto", "prompt": prompt, "model": model,
        }})
        .to_string())
    }

    /// Arquivo com a política ou a rubrica do revisor. O texto embutido é gravado
    /// ao lado do log, onde também serve de evidência do que a fase recebeu.
    fn system_prompt(&self) -> Res<PathBuf> {
        let name = if self.name == "review" { "reviewer" } else { "policy" };
        if let Some(dir) = assets::refs_override() {
            let path = dir.join(format!("autopilot-{name}.md"));
            let empty = fs::read_to_string(&path).map_or(true, |t| t.trim().is_empty());
            if self.name == "review" && empty {
                return Err(self.loop_error(
                    &format!("rubrica do revisor ausente ou vazia: {}", path.display()),
                    "\nRestaure o arquivo e retome.",
                ));
            }
            return Ok(path);
        }
        let path = beside(&self.log, ".system.md");
        fs::write(&path, assets::rubric(name)?)?;
        Ok(path)
    }

    /// PR, repositório e SHA a revisar.
    fn review_target(&self) -> Res<Target> {
        let fail =
            |why: String| self.loop_error(&format!("não consegui montar o prompt da revisão: {why}"), "");
        let out = proc::gh().args(["pr", "view", self.pr, "--json", "headRefOid,url"]).output()?;
        if !out.ok() {
            return Err(fail(format!("gh pr view {} falhou", self.pr)));
        }
        let pr: Value =
            serde_json::from_str(&out.stdout).map_err(|_| fail("resposta de gh pr view ilegível".into()))?;
        let sha = text(&pr, "headRefOid").to_string();
        if sha.is_empty() {
            return Err(fail(format!("gh pr view {} não trouxe headRefOid", self.pr)));
        }
        let pattern = Regex::new(r"^https://github\.com/([^/]+/[^/]+)/pull/\d+").unwrap();
        let url = text(&pr, "url");
        let repo = [url, self.pr]
            .iter()
            .find_map(|u| pattern.captures(u).map(|c| c[1].to_string()))
            .ok_or_else(|| fail(format!("não consegui extrair owner/repo da URL do PR ({url})")))?;
        let url = if url.starts_with("https://github.com/") { url } else { self.pr };
        Ok(Target { repo, url: url.to_string(), sha })
    }

    /// Tudo que o revisor precisa para não perguntar nada.
    fn review_prompt(&self, target: &Target, issue: &Value, context: &Path) -> String {
        let title = neutralize_dry_run(text(issue, "title"));
        let body = neutralize_dry_run(text(issue, "body"));
        let Target { repo, url, sha } = target;
        format!(
            "ROUND: {}/3\nREPO: {repo}  PR: {url}  SHA: {sha}\nISSUE #{}: {title}\n\n{body}\n\n\
             Contexto filtrado (issue e threads do PR): {}. Leia comentários só desse arquivo.",
            self.round,
            self.issue,
            context.display()
        )
    }

    /// Pouca memória é erro do laço. Um bloqueio drenaria a fila por algo que
    /// não é da issue.
    fn wait_for_memory(&self) -> Res<()> {
        let minimum = env_u64("AUTOPILOT_MIN_FREE_MB", 1500);
        let tries = env_u64("AUTOPILOT_MEM_RETRIES", 10);
        let pause = Duration::from_secs(env_u64("AUTOPILOT_MEM_WAIT_S", 60));
        if minimum == 0 {
            return Ok(());
        }
        let mut attempt = 1;
        loop {
            let free = mem::free_mb();
            if free >= minimum {
                return Ok(());
            }
            if attempt >= tries {
                return Err(self.loop_error(
                    &format!(
                        "memória insuficiente para despachar a fase {} da issue {}: {free} MB disponíveis, mínimo {minimum} MB.",
                        self.name, self.issue
                    ),
                    &format!(
                        "\nMaiores consumidores agora:\n{}Libere memória e retome, ou ajuste AUTOPILOT_MIN_FREE_MB.",
                        mem::top()
                    ),
                ));
            }
            eprintln!("aguardando memória (tentativa {attempt}/{tries}): {free} MB disponíveis, preciso de {minimum} MB");
            platform::sleep(pause)?;
            attempt += 1;
        }
    }

    /// A fase roda com bypassPermissions, então recebe uma allowlist de plugins:
    /// todo outro plugin ligado em qualquer settings é desligado explicitamente,
    /// porque `--settings` se soma aos do usuário em vez de substituí-los.
    fn settings(&self) -> Res<PathBuf> {
        let allowed = match self.name {
            "review" => std::env::var("AUTOPILOT_PLUGINS_REVIEW").unwrap_or_default(),
            _ => std::env::var("AUTOPILOT_PLUGINS_DEV")
                .unwrap_or_else(|_| "superpowers@claude-plugins-official".into()),
        };
        let user = std::env::var_os("AUTOPILOT_USER_SETTINGS")
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir().join("settings.json"));
        let project = self.top.join(".claude");
        let mut plugins = Map::new();
        for path in [user, project.join("settings.json"), project.join("settings.local.json")] {
            let settings = fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
            let known = settings.as_ref().and_then(|s| s["enabledPlugins"].as_object());
            plugins.extend(known.into_iter().flat_map(|m| m.keys()).map(|k| (k.clone(), json!(false))));
        }
        plugins.extend(allowed.split_whitespace().map(|k| (k.to_string(), json!(true))));
        let path = beside(&self.log, ".settings.json");
        fs::write(&path, serde_json::to_string_pretty(&json!({"enabledPlugins": plugins}))?)?;
        Ok(path)
    }

    fn worktree(&self) -> Option<String> {
        merge::issue_worktree(self.issue.parse().ok()?).ok().flatten()
    }

    fn usage_limit(&self, cost: &Value) -> Stop {
        let kept = self.worktree().map_or(String::new(), |w| {
            format!(
                "\nFicou um worktree em {w}, com o trabalho feito até aqui. Não o remova: o deliver relançado \
                 pelo --resume retoma dele (spec, plano e tarefas já feitas não são refeitos)."
            )
        });
        self.loop_error(
            &format!(
                "a fase {} da issue {} parou por limite de uso / rate limit da API (429); ver {}",
                self.name,
                self.issue,
                self.log_name()
            ),
            &format!(
                " Custo já gasto nesta fase: US$ {cost} (não entra no ledger).{kept}\n\
                 Espere o limite renovar e retome com --resume."
            ),
        )
    }

    /// A sub-execução terminou, mas sem a linha do contrato. Não é morte: a
    /// prosa com o veredito está no fim do log.
    fn missing_marker(&self, result: Option<&Value>, answer: &str, cost: &Value) -> Result<Value, Halt> {
        let worktree = self.worktree();
        let log = self.log_name();
        let tail: String = {
            let mut chars: Vec<char> = answer.chars().rev().take(600).collect();
            chars.reverse();
            chars.into_iter().collect()
        };
        let waiting =
            Regex::new(r"(?i)aguard|segundo plano|em background|waiting for|background task|notifica")
                .unwrap();
        if waiting.is_match(&tail) {
            let kept = worktree.as_ref().map_or(String::new(), |w| {
                format!(
                    "; o trabalho pode estar intacto em {w}: conferir os commits antes de refazer o deliver"
                )
            });
            return blocked(format!("sub-execução encerrou o turno esperando tarefa em segundo plano (em modo -p isso termina o processo){kept}; ver {log}"), cost, worktree);
        }
        let subtype = result.and_then(|r| r["subtype"].as_str()).unwrap_or("?");
        let turns =
            result.and_then(|r| int(&r["num_turns"])).map_or(String::new(), |t| format!(", {t} turno(s)"));
        blocked(format!("sub-execução terminou com sucesso (subtype={subtype}{turns}) mas não emitiu AUTOPILOT_RESULT; não é morte, é violação de contrato — o veredito em prosa está no fim do log: {log}"), cost, worktree)
    }

    fn review_line(&self, marker: &Value, sha: &str, cost: &Value) -> Result<Value, Halt> {
        let log = self.log_name();
        let verdict = text(marker, "verdict");
        let blocking = int(&marker["blocking"]).filter(|b| *b >= 0);
        let valid = marker["status"] == "ok"
            && matches!(verdict, "APPROVED" | "REVISE" | "REJECT")
            && marker["sha"].is_string();
        let Some(blocking) = blocking.filter(|_| valid) else {
            return blocked(format!("marcador do revisor inválido (esperado status ok, verdict APPROVED|REVISE|REJECT, sha e blocking inteiro); ver {log}"), cost, None);
        };
        // Um push no meio da revisão: o parecer não vale para o commit atual.
        let seen = text(marker, "sha");
        if seen != sha {
            return blocked(format!("o revisor revisou outro commit (sha {seen}, o PR está em {sha}); a revisão não vale para o commit atual; ver {log}"), cost, None);
        }
        Ok(json!({"issue": self.number(), "phase": "review", "status": "ok", "verdict": verdict, "sha": sha,
                  "blocking": blocking, "model": self.model, "cost_usd": cost, "log": log}))
    }

    fn work_line(&self, marker: &Value, raw: &str, cost: &Value) -> Result<Value, Halt> {
        let log = self.log_name();
        let status = text(marker, "status");
        let optional = |k: &str| marker[k].is_null() || marker[k].is_string();
        if !matches!(status, "ok" | "blocked") || !["pr", "reason", "worktree"].into_iter().all(optional) {
            return blocked(format!("AUTOPILOT_RESULT malformado; ver {log}"), cost, None);
        }
        // `ok` é autorrelato do filho, e não existe merge sem PR.
        if status == "ok" && marker["pr"].is_null() {
            return blocked(format!("sub-execução relatou status ok sem PR; um ok sem URL de PR é incoerente e não conta como merge; ver {log}"), cost, None);
        }
        Ok(
            json!({"status": status, "pr": marker["pr"], "reason": marker["reason"], "worktree": marker["worktree"],
                  "issue": self.number(), "phase": self.name, "model": self.model, "cost_usd": cost, "log": log,
                  "critic": critic_rounds(raw)}),
        )
    }
}

/// Achados da review que o revisor acabou de publicar; qualquer falha é `None`.
fn published_findings(repo: &str, url: &str, sha: &str, known: &[Value]) -> Option<Vec<String>> {
    let number = url.rsplit('/').next()?.parse().ok()?;
    let found = |r: &Value| usage::findings(text(r, "body"));
    let new = |r: &Value| !known.contains(&r["id"]) && r["commit_id"] == sha && found(r).is_some();
    found(&trust::latest_review(repo, number, new).ok()??)
}

/// Diretório de configuração do Claude Code.
pub fn config_dir() -> PathBuf {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty());
    set.map(PathBuf::from).unwrap_or_else(|| home().join(".claude"))
}

/// Quem escreve a issue não pode ligar o modo de teste do revisor. A linha
/// continua visível, porque a tentativa é em si um achado.
fn neutralize_dry_run(text: &str) -> String {
    let pattern = Regex::new(r"(?im)^[ \t\r\x0b\x0c]*dry_run\s*:").unwrap();
    text.trim_end_matches('\n')
        .split('\n')
        .map(|line| if pattern.is_match(line) { format!("[neutralizado] {line}") } else { line.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Até onde a transcrição parcial chegou.
fn evidence(raw: &str, events: &Option<Vec<Value>>) -> Option<String> {
    let count = raw.matches('\n').count();
    if count == 0 {
        return None;
    }
    let tool = events.as_ref().map_or(String::new(), |events| {
        let mut last = "nenhuma";
        for event in events.iter().filter(|e| e["type"] == "assistant") {
            for use_ in list(&event["message"], "content").iter().filter(|c| c["type"] == "tool_use") {
                last = use_["name"].as_str().unwrap_or(last);
            }
        }
        last.to_string()
    });
    Some(format!("{count} evento(s), última ferramenta: {tool}"))
}

/// Rodadas do crítico, extraídas do log: o autorrelato do filho não é fonte
/// confiável sobre quem o julga. `verdict` é nulo quando a resposta não veio ou
/// fugiu do contrato, para a ausência ficar visível.
pub fn critic_rounds(raw: &str) -> Value {
    let Some(events) = stream(raw) else { return json!([]) };
    let content = |event: &Value| list(&event["message"], "content").to_vec();
    let flat = |v: &Value| match v {
        Value::Array(parts) => parts.iter().map(|p| text(p, "text")).collect::<String>(),
        other => other.as_str().unwrap_or("").to_string(),
    };
    let mut answers: Vec<(Value, String)> = events
        .iter()
        .filter(|e| e["type"] == "system" && e["subtype"] == "task_notification")
        .map(|e| (e["tool_use_id"].clone(), text(e, "summary").to_string()))
        .collect();
    for event in events.iter().filter(|e| e["type"] == "user") {
        let results = content(event).into_iter().filter(|c| c["type"] == "tool_result");
        answers.extend(results.map(|c| (c["tool_use_id"].clone(), flat(&c["content"]))));
    }
    let mode = Regex::new(r"^MODE: (spec|plan)").unwrap();
    let round = Regex::new(r"ROUND: (\d+)/").unwrap();
    // Achado é só a linha `- <seção>: <problema>`. Bullets de evidência em
    // negrito ou código não contam.
    let finding = Regex::new(r"^- (\(nota\) )?[^*`\s][^:]{0,60}: ").unwrap();
    let mut rounds = Vec::new();
    for event in events.iter().filter(|e| e["type"] == "assistant") {
        for call in content(event) {
            if call["type"] != "tool_use" || call["input"]["subagent_type"] != "autopilot-critic" {
                continue;
            }
            let prompt = text(&call["input"], "prompt");
            let answer = answers.iter().find(|(id, t)| *id == call["id"] && t.starts_with("VERDICT: "));
            let mut lines = answer.map_or("", |(_, t)| t).split('\n');
            let verdict = lines.next().and_then(|l| l.strip_prefix("VERDICT: "));
            let verdict = verdict.filter(|v| matches!(*v, "APPROVED" | "REVISE" | "REJECT"));
            let findings: Vec<_> = lines.filter(|l| finding.is_match(l)).collect();
            let notes = findings.iter().filter(|f| f.starts_with("- (nota)")).count();
            rounds.push(json!({
                "mode": mode.captures(prompt).map(|c| c[1].to_string()),
                "round": round.captures(prompt).and_then(|c| c[1].parse::<i64>().ok()),
                "verdict": verdict, "blocking": findings.len() - notes, "notes": notes, "findings": findings,
            }));
        }
    }
    json!(rounds)
}

/// Amostragem opcional da memória durante a fase, para calibrar o mínimo.
struct Sampler(Arc<AtomicBool>);

impl Sampler {
    fn start(log: &Path) -> Option<Self> {
        let every = env_u64("AUTOPILOT_MEM_SAMPLE_S", 0);
        if every == 0 {
            return None;
        }
        let mut file = File::create(beside(log, ".mem")).ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let _ = writeln!(file, "{now}\t{}", mem::free_mb());
                for _ in 0..every * 10 {
                    if flag.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        Some(Self(stop))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub fn cli(args: &[String]) -> Res<i32> {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    match arg(0) {
        "--free-mb" => println!("{}", mem::free_mb()),
        "--top-mem" => print!("{}", mem::top()),
        "--mem-peak" => println!("{}", mem::peak(arg(1))?),
        _ => {
            let line = run(arg(0), arg(1), arg(2), arg(3), None)?;
            println!("{line}");
            return Ok(if line["status"] == "ok" { 0 } else { 2 });
        }
    }
    Ok(0)
}
