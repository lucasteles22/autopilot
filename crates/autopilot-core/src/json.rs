//! Leitura tolerante de JSON e serialização idêntica à do controlador Python.
use crate::{Res, Stop};
use serde_json::ser::{Formatter, Serializer};
use serde_json::{Map, Value};
use std::io;

struct PythonStyle;

impl Formatter for PythonStyle {
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        if first {
            Ok(())
        } else {
            w.write_all(b", ")
        }
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

/// `json.dumps(value, ensure_ascii=False)`. O hash da issue em `contexto.json`
/// depende destes bytes, e um planejamento iniciado no Python precisa retomar aqui.
pub fn dumps(value: &Value) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    value
        .serialize(&mut Serializer::with_formatter(&mut out, PythonStyle))
        .expect("serializar em memória não falha");
    String::from_utf8(out).expect("serde_json produz UTF-8")
}

/// `sort_keys=True`, em todos os níveis.
pub fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&map[k]))).collect())
        }
        other => other.clone(),
    }
}

/// Inteiro JSON, aceitando 31.0 como o jq aceitava.
pub fn int(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| f as i64))
}

/// Número sem a parte decimal supérflua (3, não 3.0).
pub fn num(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

/// Verdade segundo o jq: só `null` e `false` são falsos.
/// Texto de um `tool_result`: string ou lista de blocos.
pub fn flat(content: &Value) -> String {
    match content {
        Value::Array(parts) => parts.iter().map(|p| text(p, "text")).collect(),
        other => other.as_str().unwrap_or("").to_string(),
    }
}

pub fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false))
}

pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

pub fn field<'a>(value: &'a Value, key: &str) -> Res<&'a Value> {
    value.get(key).ok_or_else(|| Stop::new(format!("Campo ausente na resposta: {key}")))
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Res<&'a str> {
    field(value, key)?.as_str().ok_or_else(|| Stop::new(format!("Campo não textual na resposta: {key}")))
}

pub fn object(text: &str) -> Res<Map<String, Value>> {
    match serde_json::from_str(text)? {
        Value::Object(map) => Ok(map),
        _ => Err(Stop::new("O modelo deve retornar um objeto JSON.")),
    }
}

/// Todos os valores de um JSONL, ou `None` se algum trecho não for JSON.
pub fn stream(text: &str) -> Option<Vec<Value>> {
    serde_json::Deserializer::from_str(text).into_iter().collect::<Result<_, _>>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_matches_python_bytes() {
        // Vetor gerado com json.dumps(v, ensure_ascii=False, sort_keys=True).
        let v = json!({"title": "Correção \"x\"", "number": 31, "body": "a\nb\t\u{1}\u{7f}/é", "comments": [{"z": null, "a": [1, 2.5, true]}], "e": {}, "l": []});
        assert_eq!(
            dumps(&sorted(&v)),
            "{\"body\": \"a\\nb\\t\\u0001\u{7f}/é\", \"comments\": [{\"a\": [1, 2.5, true], \"z\": null}], \"e\": {}, \"l\": [], \"number\": 31, \"title\": \"Correção \\\"x\\\"\"}"
        );
    }

    #[test]
    fn stream_rejects_noise() {
        assert_eq!(stream("{\"a\":1}\n{\"a\":2}\n").unwrap().len(), 2);
        assert!(stream("aviso\n{}").is_none());
        assert_eq!(stream("").unwrap().len(), 0);
    }
}
