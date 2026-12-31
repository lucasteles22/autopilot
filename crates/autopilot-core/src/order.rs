//! Ordem de uma fila nova pelas labels de prioridade e esforço, configurada em `.autopilot.json`.
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::github::labels;
use crate::json::int;
use crate::{Res, Stop};

pub const FILE: &str = ".autopilot.json";
const MAX: i64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Score,
    Labels,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "score" => Some(Self::Score),
            "labels" => Some(Self::Labels),
            _ => None,
        }
    }
}

/// Label em minúsculas -> posição. Menor vem antes.
type Ranks = HashMap<String, i64>;

#[derive(Debug)]
pub struct LabelOrder {
    priority: Ranks,
    effort: Ranks,
}

/// Configuração de `root`, só quando a fila deve ser ordenada por labels. `flag` vence o arquivo.
pub fn load(flag: Option<Mode>, root: &Path) -> Res<Option<LabelOrder>> {
    if flag == Some(Mode::Score) {
        return Ok(None);
    }
    let path = root.join(FILE);
    let fail = |why: String| Stop::new(format!("{}: {why}", path.display()));
    let config = match std::fs::read_to_string(&path) {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err(fail("precisa ser um objeto JSON".into())),
            Err(e) => return Err(fail(format!("JSON inválido: {e}"))),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(fail(e.to_string())),
    };
    if let Some(key) = config.keys().find(|k| !["order", "priority", "effort"].contains(&k.as_str())) {
        return Err(fail(format!("chave desconhecida: {key}")));
    }
    let mode = match config.get("order") {
        None => Mode::Score,
        Some(value) => value
            .as_str()
            .and_then(Mode::parse)
            .ok_or_else(|| fail("`order` precisa ser \"labels\" ou \"score\"".into()))?,
    };
    let priority = ranks(&config, "priority").map_err(fail)?;
    let effort = ranks(&config, "effort").map_err(fail)?;
    if flag.unwrap_or(mode) == Mode::Score {
        return Ok(None);
    }
    if priority.is_empty() || effort.is_empty() {
        return Err(fail("o modo labels exige `priority` e `effort` não vazios".into()));
    }
    Ok(Some(LabelOrder { priority, effort }))
}

fn ranks(config: &Map<String, Value>, key: &str) -> Result<Ranks, String> {
    let Some(value) = config.get(key) else { return Ok(Ranks::new()) };
    let map = value.as_object().ok_or_else(|| format!("`{key}` precisa ser um objeto"))?;
    let mut ranks = Ranks::new();
    for (label, rank) in map {
        let rank = int(rank)
            .filter(|r| (1..=MAX).contains(r))
            .ok_or_else(|| format!("`{key}.{label}` precisa ser um inteiro de 1 a {MAX}"))?;
        if ranks.insert(label.to_lowercase(), rank).is_some() {
            return Err(format!("`{key}` repete a label {label}"));
        }
    }
    Ok(ranks)
}

/// Valor de uma dimensão, as labels que o definiram e a regra aplicada.
fn pick<'a>(ranks: &Ranks, names: &[&'a str]) -> (i64, Vec<&'a str>, String) {
    let found: Vec<(&str, i64)> =
        names.iter().filter_map(|n| ranks.get(&n.to_lowercase()).map(|r| (*n, *r))).collect();
    let used: Vec<_> = found.iter().map(|f| f.0).collect();
    let list = used.join(", ");
    let Some(worst) = found.iter().map(|f| f.1).max() else {
        let last = ranks.values().max().copied().unwrap_or(0) + 1;
        return (last, used, "sem label: vai para o fim".into());
    };
    let rule =
        if found.iter().any(|f| f.1 != worst) { format!("conflito entre {list}: vale o pior") } else { list };
    (worst, used, rule)
}

impl LabelOrder {
    /// Ordena por prioridade, depois menor esforço e menor número.
    pub fn rank(&self, issues: &[Value]) -> Vec<Value> {
        let mut rows: Vec<_> = issues
            .iter()
            .filter_map(|issue| {
                let n = int(&issue["number"])?;
                let names = labels(issue);
                let (priority, priority_labels, first) = pick(&self.priority, &names);
                let (effort, effort_labels, second) = pick(&self.effort, &names);
                let why = format!("prioridade {priority} ({first}); esforço {effort} ({second})");
                let row = json!({"n": n, "priority": priority, "effort": effort,
                    "priority_labels": priority_labels, "effort_labels": effort_labels, "why": why});
                Some(((priority, effort, n), row))
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|r| r.1).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const CONFIG: &str =
        r#"{"order":"labels","priority":{"P0":1,"P1":2},"effort":{"S":1,"M":2,"L":3,"small":1}}"#;

    fn issue(n: i64, names: &[&str]) -> Value {
        json!({"number": n, "labels": names.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()})
    }

    /// Diretório temporário exclusivo da chamada, removido ao sair de escopo.
    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(config: Option<&str>) -> Dir {
        // Os testes rodam em paralelo: o PID sozinho não separa as chamadas.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("autopilot-order-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(config) = config {
            std::fs::write(dir.join(FILE), config).unwrap();
        }
        Dir(dir)
    }

    fn order() -> LabelOrder {
        load(None, &dir(Some(CONFIG)).0).unwrap().unwrap()
    }

    #[test]
    fn ties_break_by_effort_then_number() {
        let mut issues = vec![
            issue(9, &["P1", "S"]),
            issue(8, &["P0", "M"]),
            issue(7, &["P0", "M"]),
            issue(10, &["P0", "S"]),
        ];
        let order = order();
        let ranked = order.rank(&issues);
        let numbers: Vec<_> = ranked.iter().map(|r| r["n"].as_i64().unwrap()).collect();
        assert_eq!(numbers, [10, 7, 8, 9]);
        issues.reverse();
        assert_eq!(order.rank(&issues), ranked);
    }

    #[test]
    fn missing_goes_last_and_conflict_takes_worst() {
        let order = order();
        let none = &order.rank(&[issue(1, &["bug"])])[0];
        assert_eq!((&none["priority"], &none["effort"]), (&json!(3), &json!(4)));
        assert_eq!(
            none["why"],
            "prioridade 3 (sem label: vai para o fim); esforço 4 (sem label: vai para o fim)"
        );
        assert_eq!(none["priority_labels"], json!([]));
        let conflict = &order.rank(&[issue(2, &["P0", "P1", "M"])])[0];
        assert_eq!(conflict["priority"], 2);
        assert_eq!(conflict["priority_labels"], json!(["P0", "P1"]));
        assert_eq!(conflict["why"], "prioridade 2 (conflito entre P0, P1: vale o pior); esforço 2 (M)");
    }

    #[test]
    fn synonyms_and_case() {
        let row = &order().rank(&[issue(1, &["p0", "S", "small"])])[0];
        assert_eq!((&row["priority"], &row["effort"]), (&json!(1), &json!(1)));
        assert_eq!(row["why"], "prioridade 1 (p0); esforço 1 (S, small)");
    }

    #[test]
    fn load_modes() {
        let absent = dir(None);
        assert!(load(None, &absent.0).unwrap().is_none());
        assert_eq!(load(Some(Mode::Labels), &absent.0).unwrap_err().code, 3);
        let optional = dir(Some(r#"{"priority":{"a":1},"effort":{"b":1}}"#));
        assert!(load(None, &optional.0).unwrap().is_none());
        assert!(load(Some(Mode::Labels), &optional.0).unwrap().is_some());
        assert!(load(Some(Mode::Score), &dir(Some("x")).0).unwrap().is_none());
        // Ilegível não é ausente.
        let unreadable = dir(None);
        std::fs::create_dir(unreadable.0.join(FILE)).unwrap();
        assert!(load(None, &unreadable.0).is_err());
    }

    #[test]
    fn invalid_configs() {
        for bad in [
            "x",
            "[]",
            "null",
            r#"{"ordem":"labels"}"#,
            r#"{"order":"x"}"#,
            r#"{"order":"labels"}"#,
            r#"{"order":"labels","priority":{},"effort":{"S":1}}"#,
            r#"{"priority":{"a":0}}"#,
            r#"{"priority":{"a":1000001}}"#,
            r#"{"priority":{"a":"1"}}"#,
            r#"{"priority":{"a":1,"A":2}}"#,
            r#"{"priority":[]}"#,
        ] {
            let error = load(None, &dir(Some(bad)).0).unwrap_err();
            assert_eq!(error.code, 3, "{bad}");
            assert!(error.message.contains(FILE), "{bad}: {error}");
            assert!(!error.message.contains("modelo"), "{bad}: {error}");
        }
    }
}
