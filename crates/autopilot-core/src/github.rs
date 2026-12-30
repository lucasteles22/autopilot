//! Origin, issues e PRs, sempre pela CLI `gh`.
use regex::Regex;
use serde_json::Value;

use crate::json::{str_field, text};
use crate::{proc, Res, Stop};

/// `owner/repo` do origin, se for GitHub.
pub fn origin_repo() -> Option<String> {
    let out = proc::git().args(["remote", "get-url", "origin"]).output().ok().filter(|o| o.ok())?;
    parse_origin(out.line())
}

pub fn parse_origin(url: &str) -> Option<String> {
    let rest = ["git@github.com:", "ssh://git@github.com/"]
        .iter()
        .find_map(|p| url.strip_prefix(p))
        .or_else(|| {
            let rest = url.strip_prefix("https://")?;
            let rest = match rest.split_once('@') {
                Some((user, tail)) if !user.contains('/') => tail,
                _ => rest,
            };
            rest.strip_prefix("github.com/")
        })?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/') && !rest.contains(':'))
        .then(|| rest.to_string())
}

pub fn valid_repo(repo: &str) -> bool {
    Regex::new(r"^[\w.-]+/[\w.-]+$").unwrap().is_match(repo)
}

pub fn labels(issue: &Value) -> Vec<&str> {
    crate::json::list(issue, "labels").iter().filter_map(|l| l["name"].as_str()).collect()
}

/// O PR é desta issue? O nome da branch decide. Sem ele, vale a menção no corpo.
pub fn related(pr: &Value, issue: i64) -> bool {
    if let Some(m) = Regex::new(r"^issue-(\d+)-").unwrap().captures(text(pr, "headRefName")) {
        return m[1].parse() == Ok(issue);
    }
    Regex::new(&format!(r"(?:^|[^\w/])#{issue}\b")).unwrap().is_match(text(pr, "body"))
}

pub fn pr_info(repo: &str, issue: i64, url: &str) -> Res<Value> {
    let expected = format!(r"(?i)^https://github\.com/{}/pull/[1-9]\d*$", regex::escape(repo));
    if !Regex::new(&expected).unwrap().is_match(url) {
        return Err(Stop::new("PR fora do repositório da execução."));
    }
    let fields = "state,isDraft,url,body,headRefName,headRefOid,statusCheckRollup,isCrossRepository";
    let pr = proc::gh().args(["pr", "view", url, "--json", fields]).json()?;
    if pr["isCrossRepository"] != Value::Bool(false)
        || !related(&pr, issue)
        || !str_field(&pr, "url")?.eq_ignore_ascii_case(url)
    {
        return Err(Stop::new(format!("PR incompatível com a issue #{issue}.")));
    }
    Ok(pr)
}

/// Aprovação do revisor independente no SHA que a resposta descreve.
pub fn approved(pr: &Value) -> bool {
    crate::json::list(pr, "statusCheckRollup")
        .iter()
        .any(|c| c["context"] == "autopilot/review" && c["state"] == "SUCCESS")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn origin_forms() {
        for url in [
            "https://github.com/dono/app.git",
            "https://github.com/dono/app",
            "https://token@github.com/dono/app/",
            "git@github.com:dono/app.git",
            "ssh://git@github.com/dono/app.git",
        ] {
            assert_eq!(parse_origin(url).as_deref(), Some("dono/app"), "{url}");
        }
        for url in [
            "https://gitlab.com/a/b.git",
            "git@gitlab.com:a/b",
            "/tmp/a/b",
            "https://github.com/a",
            "https://github.com/a/b/c",
        ] {
            assert_eq!(parse_origin(url), None, "{url}");
        }
    }

    #[test]
    fn related_prefers_branch_over_body() {
        assert!(related(&json!({"headRefName": "issue-31-x", "body": "Closes #9"}), 31));
        assert!(!related(&json!({"headRefName": "issue-9-x", "body": "Closes #31"}), 31));
        assert!(related(&json!({"headRefName": "b", "body": "Closes #31."}), 31));
        assert!(!related(&json!({"headRefName": "b", "body": "org/app#31 e #310"}), 31));
        assert!(!related(&json!({"headRefName": "b", "body": null}), 31));
    }
}
