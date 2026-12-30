//! Diagnóstico somente leitura do ambiente.
use std::fs;

use autopilot_core::json::int;
use autopilot_core::lock::Owner;
use autopilot_core::state::{current_files, Store, SCHEMA};
use autopilot_core::{assets, mem, proc, Res, Stop};
use serde_json::Value;

use crate::install::{inspect, Status, ALL};

fn first_line(program: &str) -> Option<String> {
    proc::which(program)?;
    let out = proc::cmd(program).arg("--version").timeout(20).output().ok()?;
    out.ok().then(|| out.stdout.lines().next().unwrap_or("").to_string())
}

pub fn cli(args: &[String]) -> Res<i32> {
    if !args.is_empty() {
        return Err(Stop::with(64, "uso: autopilot doctor"));
    }
    let mut failures = 0;
    let mut show = |ok: Option<bool>, what: &str, detail: String| {
        let mark = match ok {
            Some(true) => "ok",
            Some(false) => {
                failures += 1;
                "FALTA"
            }
            None => "aviso",
        };
        println!("{mark:<6} {what}: {detail}");
    };
    show(Some(true), "autopilot", format!("{} ({})", assets::VERSION, env!("AUTOPILOT_TARGET")));

    let gh = proc::gh_bin();
    for (program, label) in [("git", "Git"), (gh.as_str(), "GitHub CLI")] {
        let found = first_line(program);
        show(Some(found.is_some()), label, found.unwrap_or_else(|| "não encontrado no PATH".into()));
    }
    if proc::which(&gh).is_some() {
        let ok = proc::gh().args(["auth", "status", "--hostname", "github.com"]).timeout(30).output()?.ok();
        let detail = if ok { "autenticado em github.com" } else { "execute `gh auth login`" };
        show(Some(ok), "Autenticação", detail.into());
    }

    let mut usable = false;
    for harness in ALL {
        let found = first_line(&harness.binary());
        let files = inspect(harness)?;
        let absent = files.iter().all(|(_, s)| *s == Status::Missing);
        if found.is_none() && absent {
            show(None, harness.label(), "CLI não encontrada e entrada não instalada".into());
            continue;
        }
        let entry_ok = files.iter().all(|(_, s)| matches!(s, Status::Current | Status::Preexisting));
        usable |= found.is_some() && entry_ok;
        let present = found.is_some();
        let cli = found.unwrap_or_else(|| "CLI não encontrada no PATH".into());
        show(if present { Some(true) } else { None }, harness.label(), cli);
        for (path, status) in files {
            let (ok, detail) = match status {
                Status::Current => (Some(true), "instalado"),
                Status::Preexisting => (Some(true), "igual ao desta versão, mantido por você"),
                Status::Missing => (None, "não instalado"),
                Status::Outdated => (None, "de outra versão; execute `autopilot install`"),
                Status::Occupied => (None, "conteúdo que não é desta instalação, preservado"),
            };
            show(ok, "  entrada", format!("{} ({detail})", path.display()));
        }
    }
    if !usable {
        show(None, "Harness", "nenhum pronto; execute `autopilot install`".into());
    }

    let store = Store::from_env();
    let mut total = 0;
    for path in current_files(&store.dir) {
        let state = fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        // Outros JSON podem viver nesta pasta: só um estado tem fila.
        let Some(state) = state.filter(|s| s["queue"].is_array()) else { continue };
        total += 1;
        if int(&state["schema"]) != Some(SCHEMA) {
            show(
                None,
                "Estado",
                format!("{} usa o schema {}, esperado {SCHEMA}", path.display(), state["schema"]),
            );
        }
    }
    show(Some(true), "Estado", format!("{} ({total} arquivo(s))", store.dir.display()));
    let identity = Owner::process(std::process::id());
    let detail =
        identity.as_ref().map_or_else(|e| e.message.clone(), |_| "identidade do processo verificável".into());
    show(Some(identity.is_ok()), "Travas", detail);
    show(Some(true), "Memória", format!("{} MB disponíveis", mem::free_mb()));
    Ok(i32::from(failures > 0))
}
