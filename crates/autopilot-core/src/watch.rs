//! Andamento ao vivo, sem modelo. Só lê o estado, as travas e os logs.
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local};
use regex::Regex;
use serde_json::{json, Value};

use crate::ci::env_u64;
use crate::json::{int, list, text, truthy};
use crate::state::{current_files, Store};
use crate::{platform, proc, Res, Stop};

fn seconds(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn now() -> i64 {
    seconds(SystemTime::now())
}

fn mtime(path: &Path) -> i64 {
    fs::metadata(path).and_then(|m| m.modified()).map_or(0, seconds)
}

fn duration(s: i64) -> String {
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m{:02}s", s / 60, s % 60),
        s => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
    }
}

/// Remove o corpo dos heredocs: um texto de PR que cita um comando não é o comando.
fn without_heredocs(command: &str) -> String {
    let open = Regex::new(r#"<<-?[ ]*["']?([A-Za-z_][A-Za-z_0-9]*)["']?([^\n]*)\n"#).unwrap();
    let mut out = String::new();
    let mut rest = command;
    while let Some(found) = open.captures(rest) {
        let whole = found.get(0).unwrap();
        let body = &rest[whole.end()..];
        let mut offset = 0;
        let end = body.split('\n').find_map(|line| {
            let after = offset + line.len();
            offset = after + 1;
            (line.trim_start_matches([' ', '\t']) == &found[1]).then_some(after)
        });
        match end {
            Some(end) => {
                out += &rest[..whole.start()];
                out += &found[2];
                rest = &body[end..];
            }
            None => {
                out += &rest[..whole.end()];
                rest = body;
            }
        }
    }
    out + rest
}

/// O que uma chamada de ferramenta indica. Heurística: informa, não decide.
fn milestone(name: &str, input: &Value) -> Option<String> {
    match name {
        "Agent" if input["subagent_type"] == "autopilot-critic" => {
            let pattern = Regex::new(r"MODE: (\w+)\s+ROUND: (\d+)").unwrap();
            Some(match pattern.captures(text(input, "prompt")) {
                Some(c) => format!("crítico {} r{}", &c[1], &c[2]),
                None => "crítico ? r?".into(),
            })
        }
        "Agent" => Some(format!("subagente: {}", input["description"].as_str().unwrap_or("?"))),
        "Skill" => Some(format!("skill {}", input["skill"].as_str().unwrap_or("?"))),
        "Bash" => {
            let command = without_heredocs(text(input, "command"));
            [
                (r"gh pr create", "abrindo o PR"),
                (r"/reviews\b[^\n]*--input|/statuses/[^\n]*state=", "publicando a review"),
                (r"gh pr diff", "lendo o diff"),
                (r"git push", "push"),
                (r"git commit", "commit"),
                (r"git worktree add[^\n]* -b ", "worktree criado"),
                (r"rspec|vitest|rubocop|npm (run )?test", "testes"),
            ]
            .iter()
            .find(|(pattern, _)| Regex::new(pattern).unwrap().is_match(&command))
            .map(|(_, what)| what.to_string())
        }
        _ => None,
    }
}

fn event_milestone(event: &Value) -> Option<String> {
    match text(event, "type") {
        "result" => {
            let answer = text(event, "result");
            let marker = answer.lines().rev().find_map(|l| l.strip_prefix("AUTOPILOT_RESULT: "));
            let marker: Value = marker.and_then(|m| serde_json::from_str(m).ok()).unwrap_or(Value::Null);
            Some(if let Some(verdict) = marker["verdict"].as_str() {
                format!("terminou: {verdict} ({} bloqueante(s))", marker["blocking"])
            } else if marker["status"] == "blocked" {
                "terminou: bloqueada".into()
            } else {
                "terminou".into()
            })
        }
        "item.started" if event["item"]["type"] == "command_execution" => {
            milestone("Bash", &json!({"command": event["item"]["command"]}))
        }
        "turn.completed" => Some("Codex concluiu uma etapa".into()),
        // Eventos de subagente não são marcos da fase.
        "assistant" if event["parent_tool_use_id"].is_null() => {
            let uses = list(&event["message"], "content").iter().rev().filter(|c| c["type"] == "tool_use");
            uses.filter_map(|c| milestone(text(c, "name"), &c["input"])).next()
        }
        _ => None,
    }
}

/// O último marco do log. A última linha pode estar pela metade e é ignorada.
fn last_milestone(log: &Path) -> Option<String> {
    let raw = fs::read(log).ok()?;
    let raw = String::from_utf8_lossy(&raw);
    let found =
        raw.lines().rev().find_map(|l| serde_json::from_str(l).ok().and_then(|e| event_milestone(&e)));
    found.map(|m| m.chars().map(|c| if c.is_control() { ' ' } else { c }).collect())
}

struct Watch {
    store: Store,
    stall: i64,
    /// Períodos de sono do Mac (início, fim) e o despertar a que se referem.
    naps: Vec<(i64, i64)>,
    naps_of: i64,
}

impl Watch {
    fn phase_log(&self, repo: &str, issue: i64, phase: &str, start: i64) -> Option<PathBuf> {
        let prefix = if phase == "deliver" {
            format!("issue-{issue}-deliver")
        } else {
            format!("issue-{issue}-{phase}-")
        };
        let newest = |dirs: Vec<PathBuf>| {
            let files =
                dirs.iter().filter_map(|d| fs::read_dir(d).ok()).flatten().flatten().map(|f| f.path());
            files
                .filter(|p| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    name.starts_with(&prefix) && name.ends_with(".log")
                })
                .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
        };
        // A pasta tem o nome do clone. A do repositório tem preferência, porque
        // outro repositório pode ter a mesma issue.
        let logs = self.store.dir.join("logs");
        let own = newest(vec![logs.join(repo.rsplit('/').next().unwrap_or(repo))]);
        own.filter(|p| mtime(p) >= start).or_else(|| {
            newest(fs::read_dir(&logs).into_iter().flatten().flatten().map(|d| d.path()).collect())
        })
    }

    /// O sono sai do tempo da fase e do silêncio do log. `pmset` leva segundos,
    /// então só roda uma vez por despertar, e se alguma fase começou antes dele.
    fn refresh_naps(&mut self) {
        if !cfg!(unix) {
            return;
        }
        let out =
            proc::cmd("sysctl").args(["-n", "kern.waketime"]).output().map(|o| o.stdout).unwrap_or_default();
        let wake =
            Regex::new(r"^\{ sec = (\d+)").unwrap().captures(&out).and_then(|c| c[1].parse::<i64>().ok());
        let Some(wake) = wake.filter(|w| *w != self.naps_of) else { return };
        let affected = current_files(&self.store.dir).iter().any(|p| {
            mtime(p) < wake && read_state(p).is_some_and(|s| s.is_object() && truthy(&s["current"]))
        });
        if !affected {
            return;
        }
        self.naps_of = wake;
        self.naps.clear();
        let log = proc::cmd("pmset").args(["-g", "log"]).output().map(|o| o.stdout).unwrap_or_default();
        // O tab separa "Wake" de "Wake Requests". DarkWake conta como acordado.
        let line = Regex::new(r"(?m)^([0-9-]+ [0-9:]+ [-+][0-9]+) (Sleep|Wake|DarkWake) *\t").unwrap();
        let mut asleep = None;
        for entry in line.captures_iter(&log) {
            let Ok(time) = DateTime::parse_from_str(&entry[1], "%Y-%m-%d %H:%M:%S %z") else { continue };
            if &entry[2] == "Sleep" {
                asleep.get_or_insert(time.timestamp());
            } else if let Some(start) = asleep.take() {
                self.naps.push((start, time.timestamp()));
            }
        }
        // O registro pode atrasar: se este programa roda, o último sono acabou.
        if let Some(start) = asleep.filter(|s| wake > *s) {
            self.naps.push((start, wake));
        }
    }

    fn slept(&self, from: i64, to: i64) -> i64 {
        self.naps.iter().map(|(a, b)| (to.min(*b) - from.max(*a)).max(0)).sum()
    }

    fn line(&self, path: &Path) -> Option<String> {
        let Some(state) = read_state(path) else {
            return Some(format!("estado ilegível: {}", path.display()));
        };
        if !state.is_object() || state["current"].is_null() {
            return None;
        }
        let issue = int(&state["current"]["n"])?;
        let phase = text(&state["current"], "phase");
        let repo = state["repo"].as_str().unwrap_or("?");
        let repo = Regex::new(r"@issue-\d+$").unwrap().replace(repo, "").into_owned();
        let pending = &state["pending"];
        let (now, start) = (now(), mtime(path));
        let mut name = phase.to_string();
        let mut alert = String::new();
        let what = match phase {
            "ci" => "aguardando os checks".into(),
            "merge" => "mergeando".into(),
            _ => {
                match phase {
                    "review" => name = format!("review r{}", int(&pending["review_round"]).unwrap_or(1)),
                    "fix" => name = format!("fix {}", int(&pending["fix_count"]).unwrap_or(0) + 1),
                    _ => {}
                }
                let log = self.phase_log(&repo, issue, phase, start);
                match log.map(|l| (mtime(&l), l)).filter(|(seen, _)| *seen >= start) {
                    // O log que existe é de uma rodada anterior.
                    None => "iniciando".into(),
                    Some((seen, log)) => {
                        let what = last_milestone(&log).unwrap_or_else(|| "trabalhando".into());
                        let quiet = now - seen - self.slept(seen, now);
                        if !what.starts_with("terminou") {
                            alert = if quiet >= self.stall {
                                format!(" · ⚠ SEM ATIVIDADE há {}", duration(quiet))
                            } else {
                                format!(" · ativo há {}", duration(quiet))
                            };
                        }
                        what
                    }
                }
            }
        };
        if !self.store.session_alive(&repo, issue) {
            alert = " · ⏸ PARADA: sessão encerrada (retome com --resume)".into();
        }
        let cents = (pending["cost_usd"].as_f64().unwrap_or(0.0) * 100.0).round() as i64;
        let cost =
            if cents > 0 { format!(" · US$ {}.{:02}", cents / 100, cents % 100) } else { String::new() };
        let slept = self.slept(start, now);
        let mut elapsed = duration(now - start - slept);
        if slept >= 60 {
            elapsed += &format!(" (+{} dormindo)", duration(slept));
        }
        Some(format!("#{issue} {name} · {what} · {elapsed}{cost}{alert}"))
    }

    fn snapshot(&self) -> String {
        let lines: Vec<_> = current_files(&self.store.dir).iter().filter_map(|p| self.line(p)).collect();
        if lines.is_empty() {
            "nada em andamento".into()
        } else {
            lines.join("\n")
        }
    }

    /// Eventos que o estado conhece, com uma chave única. Saem do estado e não
    /// do log, para nenhum se perder entre duas leituras.
    fn events(&self) -> Vec<(String, String)> {
        let clean = |s: String| Regex::new(r"[[:cntrl:]]+").unwrap().replace_all(&s, " ").into_owned();
        let mut out = Vec::new();
        for state in
            current_files(&self.store.dir).iter().filter_map(|p| read_state(p)).filter(Value::is_object)
        {
            let started = text(&state, "started_at");
            let p = &state["pending"];
            if truthy(p) {
                let issue = &p["issue"];
                // PR adotado (sem deliver) não foi aberto agora.
                if truthy(&p["models"]["dev"]) && int(&p["fix_count"]) == Some(0) && truthy(&p["pr"]) {
                    let pr = text(p, "pr");
                    out.push((format!("pr {pr}"), format!("#{issue}: PR aberto {pr}")));
                }
                for r in list(p, "review") {
                    let (round, verdict) = (&r["round"], text(r, "verdict"));
                    out.push((
                        format!("review {issue} {started} {round} {}", text(r, "sha")),
                        format!(
                            "#{issue}: revisor {verdict} na rodada {round} ({} bloqueante(s))",
                            r["blocking"]
                        ),
                    ));
                }
            }
            for row in list(&state, "ledger") {
                let n = &row["n"];
                let (status, pr) = (text(row, "status"), text(row, "pr"));
                let reason = |default: &str| -> String {
                    row["reason"].as_str().unwrap_or(default).chars().take(160).collect()
                };
                let what = match status {
                    "merged" => format!("mergeada {pr}"),
                    "ready" => format!("pronta para a sua leitura {pr}"),
                    "blocked" => format!("bloqueada: {}", reason("sem motivo")),
                    _ => format!("{status}: {}", reason("")),
                };
                out.push((format!("ledger {n} {}", text(row, "at")), format!("#{n}: {what}")));
            }
        }
        out.into_iter().map(|(k, m)| (clean(k), clean(m))).collect()
    }
}

fn read_state(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// O texto vai por argumento, nunca colado num script: o motivo de um bloqueio
/// pode citar a issue, que qualquer um escreve.
fn notify(message: &str) {
    let title = "Autopilot";
    let run = match std::env::var("AUTOPILOT_WATCH_NOTIFY").ok().filter(|c| !c.is_empty()) {
        Some(command) => proc::cmd(command).args([title, message]),
        None if cfg!(target_os = "macos") => proc::cmd("osascript")
            .args(["-e", "on run argv", "-e"])
            .arg("display notification (item 1 of argv) with title (item 2 of argv) sound name \"Glass\"")
            .args(["-e", "end run", message, title]),
        None if cfg!(target_os = "linux") => proc::cmd("notify-send").args(["--", title, message]),
        None => return,
    };
    let _ = run.timeout(10).output();
}

pub fn cli(args: &[String]) -> Res<i32> {
    let (mut once, mut notifications) = (false, true);
    for arg in args {
        match arg.as_str() {
            "--once" => once = true,
            "--no-notify" => notifications = false,
            _ => return Err(Stop::with(64, "uso: autopilot watch [--once] [--no-notify]")),
        }
    }
    let stall = env_u64("AUTOPILOT_WATCH_STALL_S", 300) as i64;
    let mut watch = Watch { store: Store::from_env(), stall, naps: vec![], naps_of: 0 };
    if once {
        watch.refresh_naps();
        println!("{}", watch.snapshot());
        return Ok(0);
    }
    let every = Duration::from_secs(env_u64("AUTOPILOT_WATCH_INTERVAL", 5).max(1));
    // O que já existia não é novidade.
    let mut seen: Vec<String> = watch.events().into_iter().map(|(key, _)| key).collect();
    let mut recent: Vec<String> = Vec::new();
    loop {
        for (key, message) in watch.events() {
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            recent.push(format!("{}  {message}", Local::now().format("%H:%M")));
            if notifications {
                notify(&message);
            }
        }
        recent.drain(..recent.len().saturating_sub(8));
        watch.refresh_naps();
        let mut screen = String::new();
        if std::io::stdout().is_terminal() {
            screen += "\x1b[H\x1b[2J";
        }
        screen += &format!("autopilot · {}\n\n{}\n", Local::now().format("%H:%M:%S"), watch.snapshot());
        if !recent.is_empty() {
            screen += &format!("\neventos:\n{}\n", recent.join("\n"));
        }
        let mut out = std::io::stdout();
        // Interrupção e terminal fechado são o fim normal do monitor.
        if out.write_all(screen.as_bytes()).and_then(|_| out.flush()).is_err()
            || platform::sleep(every).is_err()
        {
            return Ok(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heredoc_body_is_not_a_command() {
        assert_eq!(without_heredocs("cat > a <<'EOT'\ngh pr create\nEOT\necho ok"), "cat > a \necho ok");
        assert_eq!(without_heredocs("cat <<-X | sh\n\tgit push\n\tX"), "cat  | sh");
        assert_eq!(without_heredocs("cat <<X\nsem fim"), "cat <<X\nsem fim");
    }

    #[test]
    fn durations() {
        assert_eq!([duration(45), duration(130), duration(3900)], ["45s", "2m10s", "1h05m"]);
    }
}
