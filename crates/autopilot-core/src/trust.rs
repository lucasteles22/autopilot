//! Quem pode dar texto ao modelo: só quem escreve no repositório, ou o que um mantenedor aprovou.
use std::cell::RefCell;
use std::collections::HashMap;

use regex::Regex;
use serde_json::{json, Value};

use crate::json::{int, list, text};
use crate::{github, proc, usage, Res, Stop};

/// Label com que um mantenedor aprova a issue de quem não tem escrita.
pub const LABEL: &str = "autopilot-approved";

const EDITED_QUERY: &str = "query=query($owner:String!,$name:String!,$number:Int!){\
    repository(owner:$owner,name:$name){issue(number:$number){lastEditedAt}}}";

/// Resultado de uma conferência concluída. Consulta que falha é `Err`: não confirmado.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Trusted,
    Untrusted(String),
}

/// Cache login -> tem escrita, válido só nesta instância.
#[derive(Default)]
pub struct Trust {
    writers: RefCell<HashMap<String, bool>>,
    /// Segundos por consulta de permissão; `None` no fluxo principal.
    timeout: Option<u64>,
}

impl Trust {
    pub fn can_write(&self, login: &str) -> Res<bool> {
        if !plain_login(login) {
            return Ok(false);
        }
        if let Some(&known) = self.writers.borrow().get(login) {
            return Ok(known);
        }
        let path = format!("repos/{{owner}}/{{repo}}/collaborators/{login}/permission");
        let mut query = proc::gh().args(["api", &path]);
        if let Some(seconds) = self.timeout {
            query = query.timeout(seconds);
        }
        let out = query.output()?;
        let writes = permission(out.ok(), &out.stdout, &out.stderr)
            .map_err(|e| Stop::new(format!("Permissão de {login} não confirmada: {e}")))?;
        self.writers.borrow_mut().insert(login.to_string(), writes);
        Ok(writes)
    }

    /// `issue` precisa de number, author{login} e labels[{name}], lidos ANTES desta chamada.
    pub fn check(&self, issue: &Value) -> Res<Verdict> {
        let number = int(&issue["number"]).ok_or_else(|| Stop::new("Issue sem número."))?;
        let author = author_login(issue, "author");
        if let Some(login) = author {
            if self.can_write(login)? {
                return Ok(Verdict::Trusted);
            }
        }
        if !github::labels(issue).contains(&LABEL) {
            let author = author.unwrap_or("ausente");
            return Ok(Verdict::Untrusted(format!(
                "autor {author} sem permissão de escrita e sem a label {LABEL}"
            )));
        }
        let path = format!("repos/{{owner}}/{{repo}}/issues/{number}/events");
        let events = pages(&proc::gh().args(["api", &path, "--paginate"]).read()?)?;
        let actor = match approval(&events, last_edited(number)?.as_deref()) {
            Ok(actor) => actor,
            Err(reason) => return Ok(Verdict::Untrusted(reason)),
        };
        if !self.can_write(&actor)? {
            return Ok(Verdict::Untrusted(format!(
                "a label {LABEL} foi aplicada por {actor}, sem permissão de escrita"
            )));
        }
        Ok(Verdict::Trusted)
    }

    /// Só os itens de quem tem escrita. Falha de consulta nunca omite em silêncio.
    fn written_by_writers(&self, items: &[Value], key: &str) -> Res<Vec<Value>> {
        let mut kept = Vec::new();
        for item in items {
            if let Some(login) = author_login(item, key) {
                if self.can_write(login)? {
                    kept.push(item.clone());
                }
            }
        }
        Ok(kept)
    }
}

/// Lê a issue, confere e devolve `{number,title,body,comments}` só com
/// comentários de quem tem escrita. `Err(motivo)` interno = issue não confiável.
pub fn issue_context(issue: i64) -> Res<Result<Value, String>> {
    let fields = "number,title,body,comments,author,labels";
    let mut details = proc::gh().args(["issue", "view", &issue.to_string(), "--json", fields]).json()?;
    let trust = Trust::default();
    if let Verdict::Untrusted(reason) = trust.check(&details)? {
        return Ok(Err(reason));
    }
    let comments = trust.written_by_writers(list(&details, "comments"), "author")?;
    let map = details.as_object_mut().ok_or_else(|| Stop::new("Issue em formato inesperado."))?;
    // `shift_remove` preserva a ordem dos campos, da qual depende o hash do planejamento.
    map.shift_remove("author");
    map.shift_remove("labels");
    map.insert("comments".into(), Value::Array(comments));
    Ok(Ok(details))
}

/// `{url, review_comments, reviews, comments}`: objetos REST crus, filtrados por `user.login`.
pub fn pr_context(url: &str) -> Res<Value> {
    let number: u64 = url
        .rsplit('/')
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| Stop::new(format!("URL de PR inválida: {url}")))?;
    let trust = Trust::default();
    let read = |path: String| -> Res<Vec<Value>> {
        let items = pages(&proc::gh().args(["api", &path, "--paginate"]).read()?)?;
        trust.written_by_writers(&items, "user")
    };
    let repo = "repos/{owner}/{repo}";
    Ok(json!({
        "url": url,
        "review_comments": read(format!("{repo}/pulls/{number}/comments"))?,
        "reviews": read(format!("{repo}/pulls/{number}/reviews"))?,
        "comments": read(format!("{repo}/issues/{number}/comments"))?,
    }))
}

/// A última review de `repo#number` que passa em `wanted` e é de quem tem
/// escrita, o mesmo filtro de `pr_context`. Só o diário a usa: tem tempo máximo.
pub fn latest_review(repo: &str, number: u64, wanted: impl Fn(&Value) -> bool) -> Res<Option<Value>> {
    let path = format!("repos/{repo}/pulls/{number}/reviews");
    let seconds = usage::gh_timeout();
    let query = proc::gh().args(["api", &path, "--paginate"]).timeout(seconds);
    let mut items = pages(&query.read()?)?;
    // Filtra antes: só consulta a permissão de quem importa.
    items.retain(|item| wanted(item));
    let trust = Trust { timeout: Some(seconds), ..Default::default() };
    Ok(trust.written_by_writers(&items, "user")?.pop())
}

/// Como aprovar, para mensagens de erro.
pub fn refusal(issue: i64, reason: &str) -> String {
    format!(
        "#{issue} não é confiável: {reason}. Para aprovar, crie a label `{LABEL}` se ela não existir \
         e peça a um mantenedor que a aplique; se o motivo for edição, remova a label e aplique de novo."
    )
}

fn plain_login(login: &str) -> bool {
    Regex::new(r"^[A-Za-z0-9_-]+$").unwrap().is_match(login)
}

fn permission(ok: bool, stdout: &str, stderr: &str) -> Res<bool> {
    if !ok {
        // Bot ou conta que não é usuário. Qualquer outro 404 pode ser falta de acesso do token.
        if stderr.contains("is not a user") && stderr.contains("HTTP 404") {
            return Ok(false);
        }
        return Err(Stop::new(stderr.trim()));
    }
    let answer: Value = serde_json::from_str(stdout)?;
    let level = crate::json::str_field(&answer, "permission")?;
    Ok(matches!(level, "admin" | "maintain" | "write"))
}

fn author_login<'a>(item: &'a Value, key: &str) -> Option<&'a str> {
    item[key]["login"].as_str()
}

/// Quem aplicou a label por último, se nada foi editado desde então.
fn approval(events: &[Value], edited: Option<&str>) -> Result<String, String> {
    let label = events
        .iter()
        .rfind(|e| e["event"] == "labeled" && e["label"]["name"] == LABEL)
        .ok_or_else(|| format!("sem evento de aplicação da label {LABEL}"))?;
    // Horários ISO 8601 em UTC, no mesmo formato: a ordem textual é a cronológica.
    let at = text(label, "created_at");
    let actor = author_login(label, "actor").filter(|_| !at.is_empty());
    let actor = actor.ok_or_else(|| format!("evento da label {LABEL} sem autor ou horário"))?;
    let renamed = events
        .iter()
        .filter(|e| e["event"] == "renamed")
        .any(|e| e["created_at"].as_str().is_none_or(|when| when >= at));
    if renamed {
        return Err(format!("edição do título depois da label {LABEL}"));
    }
    if edited.is_some_and(|when| when >= at) {
        return Err(format!("edição do corpo depois da label {LABEL}"));
    }
    Ok(actor.to_string())
}

/// `lastEditedAt` do corpo, que os eventos da API REST não registram.
fn last_edited(issue: i64) -> Res<Option<String>> {
    let number = format!("number={issue}");
    let answer = proc::gh()
        .args(["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}", "-F", &number])
        .args(["-f", EDITED_QUERY])
        .json()?;
    match answer["data"]["repository"]["issue"].get("lastEditedAt") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(when)) => Ok(Some(when.clone())),
        _ => Err(Stop::new(format!("Edições da issue #{issue} não confirmadas."))),
    }
}

/// Os itens de todas as páginas: `--paginate` concatena um array por página.
fn pages(raw: &str) -> Res<Vec<Value>> {
    let mut items = Vec::new();
    for page in serde_json::Deserializer::from_str(raw).into_iter::<Vec<Value>>() {
        items.extend(page?);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn labeled(actor: &str, at: &str) -> Value {
        json!({"event": "labeled", "label": {"name": LABEL}, "actor": {"login": actor}, "created_at": at})
    }
    fn renamed(at: &str) -> Value {
        json!({"event": "renamed", "created_at": at})
    }
    const T1: &str = "2026-01-01T00:00:01Z";
    const T2: &str = "2026-01-01T00:00:02Z";
    const T3: &str = "2026-01-01T00:00:03Z";

    #[test]
    fn approval_needs_the_latest_label_after_every_edit() {
        assert!(approval(&[], None).is_err());
        let other =
            json!({"event": "labeled", "label": {"name": "bug"}, "actor": {"login": "a"}, "created_at": T3});
        assert!(approval(std::slice::from_ref(&other), None).is_err());
        assert_eq!(approval(&[labeled("a", T1), labeled("b", T2), other], None).unwrap(), "b");
        assert!(approval(&[labeled("a", T1), renamed(T2)], None).is_err());
        assert!(approval(&[labeled("a", T1)], Some(T2)).is_err());
        assert!(approval(&[labeled("a", T2)], Some(T2)).is_err());
        assert!(approval(&[labeled("a", T2), renamed(T2)], None).is_err());
        assert_eq!(approval(&[labeled("a", T1), renamed(T2), labeled("a", T3)], Some(T2)).unwrap(), "a");
    }

    #[test]
    fn permission_separates_no_access_from_unconfirmed() {
        for yes in ["admin", "maintain", "write"] {
            assert!(permission(true, &json!({"permission": yes}).to_string(), "").unwrap(), "{yes}");
        }
        for no in ["read", "triage", "none"] {
            assert!(!permission(true, &json!({"permission": no}).to_string(), "").unwrap(), "{no}");
        }
        assert!(!permission(false, "", "gh: x is not a user (HTTP 404)").unwrap());
        assert!(permission(false, "", "gh: Not Found (HTTP 404)").is_err());
        assert!(permission(false, "", "gh: Server Error (HTTP 500)").is_err());
        assert!(permission(true, "{}", "").is_err());
    }

    #[test]
    fn odd_logins_and_deleted_authors_have_no_access() {
        assert!(plain_login("maria-1"));
        // Enterprise Managed Users: `nome_empresa`.
        assert!(plain_login("maria_acme"));
        for bad in ["", "x[bot]", "../..", "a/b", "a b"] {
            assert!(!plain_login(bad), "{bad}");
        }
        assert_eq!(author_login(&json!({"author": null}), "author"), None);
        assert_eq!(author_login(&json!({"user": {"login": "a"}}), "user"), Some("a"));
    }

    #[test]
    fn pages_are_read_in_full() {
        assert_eq!(pages(r#"[{"a":1}][{"a":2}]"#).unwrap(), [json!({"a": 1}), json!({"a": 2})]);
        assert!(pages("[{").is_err());
    }
}
