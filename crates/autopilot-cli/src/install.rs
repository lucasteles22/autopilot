//! Instala as entradas dos harnesses sem tocar no que o usuário já tem.
//!
//! Só arquivos gravados por este instalador, e ainda intactos, são atualizados
//! ou removidos. O resto é preservado, ou movido para backup com `--replace`.
use std::collections::BTreeMap;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use autopilot_core::json::{list, text};
use autopilot_core::planning::hex;
use autopilot_core::state::{home, write_atomic};
use autopilot_core::{assets, claude, proc, Res, Stop};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Harness {
    Claude,
    Codex,
}

pub const ALL: [Harness; 2] = [Harness::Claude, Harness::Codex];

/// Um arquivo da entrada. `unit` é o caminho que pertence inteiro ao Autopilot:
/// o próprio arquivo no Claude, o diretório da skill no Codex.
struct Item {
    unit: PathBuf,
    path: PathBuf,
    content: String,
}

impl Harness {
    pub fn id(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
        }
    }

    pub fn binary(self) -> String {
        let (variable, default) = match self {
            Harness::Claude => ("AUTOPILOT_CLAUDE", "claude"),
            Harness::Codex => ("AUTOPILOT_CODEX", "codex"),
        };
        std::env::var(variable).unwrap_or_else(|_| default.into())
    }

    pub fn root(self) -> PathBuf {
        match self {
            Harness::Claude => claude::config_dir(),
            Harness::Codex => {
                let set = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty());
                set.map(PathBuf::from).unwrap_or_else(|| home().join(".codex"))
            }
        }
    }

    fn items(self, root: &Path, command: &str) -> Vec<Item> {
        let dir =
            if root == home().join(".claude") { "~/.claude".into() } else { root.display().to_string() };
        let render = |template: &str| {
            template
                .replace("{{GUIDE}}", assets::ENTRY_GUIDE.trim_end())
                .replace("{{AUTOPILOT}}", command)
                .replace("{{CLAUDE_DIR}}", &dir)
        };
        let file = |path: PathBuf, template| Item { unit: path.clone(), path, content: render(template) };
        match self {
            Harness::Claude => vec![
                file(root.join("commands/autopilot.md"), assets::CLAUDE_ENTRY),
                file(root.join("commands/orchestrator.md"), assets::ORCHESTRATOR),
                file(root.join("refs/regression-validation.md"), assets::REGRESSION),
            ],
            Harness::Codex => {
                let unit = root.join("skills/autopilot");
                let skill = |name: &str, template| Item {
                    unit: unit.clone(),
                    path: unit.join(name),
                    content: render(template),
                };
                vec![skill("SKILL.md", assets::CODEX_SKILL), skill("agents/openai.yaml", assets::CODEX_AGENT)]
            }
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Registro do que foi instalado, fora do estado e das pastas dos harnesses.
fn data_dir() -> PathBuf {
    let set = std::env::var_os("AUTOPILOT_HOME").filter(|v| !v.is_empty());
    set.map(PathBuf::from).unwrap_or_else(|| home().join(".autopilot"))
}

/// Uma instalação: harness, diretório de configuração, arquivos e backups.
#[derive(Clone)]
struct Entry {
    harness: Harness,
    root: PathBuf,
    version: String,
    files: BTreeMap<PathBuf, String>,
    backups: BTreeMap<PathBuf, PathBuf>,
}

struct Manifest(Vec<Entry>);

impl Manifest {
    fn path() -> PathBuf {
        data_dir().join("installed.json")
    }

    fn load() -> Res<Self> {
        let path = Self::path();
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self(vec![])),
            Err(e) => return Err(Stop::new(format!("{}: {e}", path.display()))),
        };
        let bad =
            || Stop::new(format!("Registro de instalação ilegível, nada foi alterado: {}", path.display()));
        let value: Value = serde_json::from_str(&raw).map_err(|_| bad())?;
        if value["schema"] != 1 {
            return Err(bad());
        }
        let mut entries = Vec::new();
        for e in list(&value, "installs") {
            let harness = ALL.into_iter().find(|h| h.id() == text(e, "harness")).ok_or_else(bad)?;
            let pairs = |k: &str| -> Vec<(PathBuf, String)> {
                let map = e[k].as_object().into_iter().flatten();
                map.map(|(k, v)| (k.into(), v.as_str().unwrap_or("").into())).collect()
            };
            entries.push(Entry {
                harness,
                root: text(e, "root").into(),
                version: text(e, "version").into(),
                files: pairs("files").into_iter().collect(),
                backups: pairs("backups").into_iter().map(|(k, v)| (k, v.into())).collect(),
            });
        }
        Ok(Self(entries))
    }

    fn save(&self) -> Res<()> {
        fs::create_dir_all(data_dir())?;
        let show = |p: &Path| p.display().to_string();
        let installs: Vec<Value> = self
            .0
            .iter()
            .map(|e| {
                let files: BTreeMap<_, _> = e.files.iter().map(|(k, v)| (show(k), v.clone())).collect();
                let backups: BTreeMap<_, _> = e.backups.iter().map(|(k, v)| (show(k), show(v))).collect();
                json!({"harness": e.harness.id(), "root": show(&e.root), "version": e.version,
                       "files": files, "backups": backups})
            })
            .collect();
        write_atomic(
            &Self::path(),
            &serde_json::to_string_pretty(&json!({"schema": 1, "installs": installs}))?,
        )
    }

    fn find(&self, harness: Harness, root: &Path) -> Option<&Entry> {
        self.0.iter().find(|e| e.harness == harness && e.root == root)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Status {
    Missing,
    /// Gravado por este instalador e igual ao desta versão.
    Current,
    /// Já tinha exatamente este conteúdo. Continua sendo do usuário.
    Preexisting,
    /// Gravado por este instalador numa versão anterior e intacto.
    Outdated,
    /// Conteúdo desconhecido, ou alterado depois da instalação.
    Occupied,
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
}

fn status(item: &Item, entry: Option<&Entry>) -> Status {
    let managed = |path: &Path| entry.is_some_and(|e| e.files.contains_key(path));
    // Um link nunca é seguido: ele pode apontar para um checkout do usuário.
    if is_link(&item.unit) || is_link(&item.path) {
        return Status::Occupied;
    }
    if item.unit != item.path && exists(&item.unit) {
        let ours =
            item.unit.is_dir() && entry.is_some_and(|e| e.files.keys().any(|f| f.starts_with(&item.unit)));
        let empty = fs::read_dir(&item.unit).is_ok_and(|mut d| d.next().is_none());
        let same = fs::read(&item.path).is_ok_and(|c| c == item.content.as_bytes());
        if !ours && !empty && !same {
            return Status::Occupied;
        }
    }
    if !exists(&item.path) {
        return Status::Missing;
    }
    let Ok(current) = fs::read(&item.path) else { return Status::Occupied };
    if current == item.content.as_bytes() {
        return if managed(&item.path) { Status::Current } else { Status::Preexisting };
    }
    match entry.and_then(|e| e.files.get(&item.path)) {
        Some(recorded) if *recorded == digest(&current) => Status::Outdated,
        _ => Status::Occupied,
    }
}

/// Situação de cada arquivo, para o `doctor`.
pub fn inspect(harness: Harness) -> Res<Vec<(PathBuf, Status)>> {
    let root = harness.root();
    let manifest = Manifest::load()?;
    let entry = manifest.find(harness, &root);
    let items = harness.items(&root, &command_path()?);
    Ok(items.into_iter().map(|i| (i.path.clone(), status(&i, entry))).collect())
}

fn command_path() -> Res<String> {
    let path = std::env::current_exe()?.display().to_string();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:\\~".contains(c);
    Ok(match path.chars().all(plain) {
        true => path,
        false if cfg!(windows) => format!("\"{path}\""),
        false => format!("'{}'", path.replace('\'', r"'\''")),
    })
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let kind = from.symlink_metadata()?.file_type();
    if kind.is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(fs::read_link(from)?, to);
        #[cfg(windows)]
        {
            let target = fs::read_link(from)?;
            return if from.is_dir() {
                std::os::windows::fs::symlink_dir(target, to)
            } else {
                std::os::windows::fs::symlink_file(target, to)
            };
        }
    }
    if kind.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    fs::copy(from, to).map(drop)
}

/// Remove o caminho em si. Um link é desvinculado, sem tocar no destino.
fn remove(path: &Path) -> std::io::Result<()> {
    let kind = path.symlink_metadata()?.file_type();
    if kind.is_symlink() {
        #[cfg(windows)]
        if path.is_dir() {
            return fs::remove_dir(path);
        }
        return fs::remove_file(path);
    }
    if kind.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Mudanças desta execução, desfeitas em ordem inversa se algo falhar.
#[derive(Default)]
struct Journal(Vec<Undo>);

enum Undo {
    Created(PathBuf),
    CreatedDir(PathBuf),
    Rewritten(PathBuf, Vec<u8>),
    Moved { path: PathBuf, backup: PathBuf },
}

impl Journal {
    fn make_dirs(&mut self, dir: &Path) -> Res<()> {
        if dir.is_dir() {
            return Ok(());
        }
        if let Some(parent) = dir.parent() {
            self.make_dirs(parent)?;
        }
        fs::create_dir(dir).map_err(|e| Stop::new(format!("{}: {e}", dir.display())))?;
        self.0.push(Undo::CreatedDir(dir.into()));
        Ok(())
    }

    fn write(&mut self, path: &Path, content: &str) -> Res<()> {
        self.make_dirs(path.parent().unwrap_or(Path::new(".")))?;
        let undo = match fs::read(path) {
            Ok(old) => Undo::Rewritten(path.into(), old),
            Err(_) => Undo::Created(path.into()),
        };
        write_atomic(path, content).map_err(|e| Stop::new(format!("{}: {e}", path.display())))?;
        self.0.push(undo);
        Ok(())
    }

    fn set_aside(&mut self, path: &Path, backup: &Path) -> Res<()> {
        fs::create_dir_all(backup.parent().unwrap_or(Path::new(".")))?;
        copy_tree(path, backup).map_err(|e| Stop::new(format!("backup de {}: {e}", path.display())))?;
        self.0.push(Undo::Moved { path: path.into(), backup: backup.into() });
        Ok(remove(path)?)
    }

    fn roll_back(self) {
        for undo in self.0.into_iter().rev() {
            let result = match &undo {
                Undo::Created(path) => fs::remove_file(path),
                Undo::CreatedDir(path) => fs::remove_dir(path),
                Undo::Rewritten(path, old) => fs::write(path, old),
                Undo::Moved { path, backup } => {
                    if exists(path) {
                        let _ = remove(path);
                    }
                    copy_tree(backup, path)
                }
            };
            if let Err(e) = result {
                let (Undo::Created(p)
                | Undo::CreatedDir(p)
                | Undo::Rewritten(p, _)
                | Undo::Moved { path: p, .. }) = &undo;
                eprintln!("aviso: não foi possível desfazer {}: {e}", p.display());
            }
        }
    }
}

fn find_harness(name: &str) -> Option<Vec<Harness>> {
    match name {
        "all" | "todos" => Some(ALL.to_vec()),
        _ => ALL.into_iter().find(|h| h.id() == name).map(|h| vec![h]),
    }
}

/// "1", "2", "1 2", "claude,codex" ou "todos".
fn parse_choice(line: &str) -> Option<Vec<Harness>> {
    let mut chosen = Vec::new();
    for word in line.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let found = match word.parse::<usize>() {
            Ok(n) => vec![*ALL.get(n.checked_sub(1)?)?],
            Err(_) => find_harness(&word.to_lowercase())?,
        };
        found.into_iter().for_each(|h| {
            if !chosen.contains(&h) {
                chosen.push(h);
            }
        });
    }
    (!chosen.is_empty()).then_some(chosen)
}

fn choose() -> Res<Vec<Harness>> {
    if !std::io::stdin().is_terminal() {
        return Err(Stop::with(64, "Sem terminal para perguntar. Use: autopilot install <claude|codex|all>"));
    }
    println!("Harnesses disponíveis:");
    for (i, harness) in ALL.into_iter().enumerate() {
        let found =
            if proc::which(&harness.binary()).is_some() { "CLI encontrada" } else { "CLI não encontrada" };
        println!("  {}) {:<12} {} ({found})", i + 1, harness.label(), harness.root().display());
    }
    for _ in 0..3 {
        print!("Quais instalar? [1, 2 ou todos] ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            break;
        }
        match parse_choice(&line) {
            Some(chosen) => return Ok(chosen),
            None => println!("Não entendi. Responda 1, 2, \"1 2\" ou todos."),
        }
    }
    Err(Stop::with(64, "Nenhum harness escolhido. Nada foi alterado."))
}

pub fn install(args: &[String]) -> Res<i32> {
    let (mut replace, mut dry, mut refresh) = (false, false, false);
    let mut chosen: Vec<Harness> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--replace" => replace = true,
            "--dry-run" => dry = true,
            "--refresh" => refresh = true,
            name => chosen.extend(find_harness(name).ok_or_else(|| {
                Stop::with(64, format!("argumento inválido: {name}\nuso: autopilot install [claude|codex|all] [--replace] [--dry-run]"))
            })?),
        }
    }
    let mut manifest = Manifest::load()?;
    let command = command_path()?;
    if refresh {
        return refresh_all(manifest, &command);
    }
    if chosen.is_empty() {
        chosen = choose()?;
    }
    chosen.sort_by_key(|h| h.id());
    chosen.dedup();

    // Decide tudo antes de escrever: um destino ocupado recusa a instalação inteira.
    let mut plan = Vec::new();
    let mut occupied: Vec<PathBuf> = Vec::new();
    for harness in &chosen {
        let root = harness.root();
        let entry = manifest.find(*harness, &root);
        for item in harness.items(&root, &command) {
            let status = status(&item, entry);
            if status == Status::Occupied {
                // Num diretório nosso, só o arquivo alterado sai do caminho.
                let whole = item.unit != item.path
                    && (is_link(&item.unit)
                        || !entry.is_some_and(|e| e.files.keys().any(|f| f.starts_with(&item.unit))));
                let target = if whole { item.unit.clone() } else { item.path.clone() };
                if !occupied.contains(&target) {
                    occupied.push(target);
                }
            }
            plan.push((*harness, item, status));
        }
    }
    if !occupied.is_empty() && !replace {
        let all: Vec<_> = occupied.iter().map(|p| format!("  {}", describe(p))).collect();
        return Err(Stop::with(
            1,
            format!(
                "Destino já ocupado, nada foi alterado:\n{}\n\
                 Use --replace para guardar um backup e substituir. `autopilot uninstall` o restaura.",
                all.join("\n")
            ),
        ));
    }

    for path in &occupied {
        println!("backup     {}", describe(path));
    }
    for (_, item, status) in &plan {
        let what = match status {
            Status::Current | Status::Preexisting => "igual",
            Status::Outdated => "atualizar",
            Status::Missing | Status::Occupied => "gravar",
        };
        println!("{what:<10} {}", item.path.display());
    }
    if dry {
        println!("Simulação: nada foi alterado.");
        return Ok(0);
    }

    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
    let backups = data_dir().join("backups").join(stamp);
    let mut journal = Journal::default();
    let result = apply(&mut manifest, &mut journal, &plan, &occupied, &backups);
    if let Err(e) = result {
        journal.roll_back();
        return Err(Stop::new(format!("Instalação desfeita: {e}")));
    }
    for harness in &chosen {
        println!("{} pronto. Inicie uma conversa nova para carregar o comando.", harness.label());
    }
    warn_requirements(&chosen);
    Ok(0)
}

fn describe(path: &Path) -> String {
    match fs::read_link(path) {
        Ok(target) => format!("{} -> {}", path.display(), target.display()),
        Err(_) => path.display().to_string(),
    }
}

fn apply(
    manifest: &mut Manifest,
    journal: &mut Journal,
    plan: &[(Harness, Item, Status)],
    occupied: &[PathBuf],
    backups: &Path,
) -> Res<()> {
    let mut saved = BTreeMap::new();
    for (i, path) in occupied.iter().enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let backup = backups.join(format!("{i}-{name}"));
        journal.set_aside(path, &backup)?;
        saved.insert(path.clone(), backup);
    }
    let mut harnesses: Vec<Harness> = plan.iter().map(|(h, ..)| *h).collect();
    harnesses.dedup();
    for harness in harnesses {
        let root = harness.root();
        let mut entry = manifest.find(harness, &root).cloned().unwrap_or(Entry {
            harness,
            root: root.clone(),
            version: String::new(),
            files: BTreeMap::new(),
            backups: BTreeMap::new(),
        });
        entry.version = assets::VERSION.into();
        for (_, item, status) in plan.iter().filter(|(h, ..)| *h == harness) {
            match status {
                Status::Current | Status::Preexisting => continue,
                Status::Missing | Status::Outdated | Status::Occupied => {
                    journal.write(&item.path, &item.content)?
                }
            }
            entry.files.insert(item.path.clone(), digest(item.content.as_bytes()));
        }
        for (path, backup) in saved.iter().filter(|(p, _)| p.starts_with(&root)) {
            // O primeiro backup é o conteúdo de antes do Autopilot: vale esse.
            entry.backups.entry(path.clone()).or_insert_with(|| backup.clone());
        }
        manifest.0.retain(|e| !(e.harness == harness && e.root == root));
        manifest.0.push(entry);
    }
    manifest.save()
}

/// Depois de um `update`: regrava as entradas intactas de cada instalação.
fn refresh_all(mut manifest: Manifest, command: &str) -> Res<i32> {
    let mut journal = Journal::default();
    let mut entries = manifest.0.clone();
    let result = (|| {
        for entry in &mut entries {
            for item in entry.harness.items(&entry.root, command) {
                match status(&item, Some(entry)) {
                    Status::Current | Status::Preexisting => {}
                    Status::Occupied => println!("alterado por você, preservado: {}", item.path.display()),
                    Status::Missing | Status::Outdated => {
                        journal.write(&item.path, &item.content)?;
                        entry.files.insert(item.path.clone(), digest(item.content.as_bytes()));
                        println!("atualizado {}", item.path.display());
                    }
                }
            }
            entry.version = assets::VERSION.into();
        }
        manifest.0 = entries;
        manifest.save()
    })();
    if let Err(e) = result {
        journal.roll_back();
        return Err(e);
    }
    Ok(0)
}

pub fn uninstall(args: &[String]) -> Res<i32> {
    let usage = || Stop::with(64, "uso: autopilot uninstall <claude|codex|all>");
    let [name] = args else { return Err(usage()) };
    let chosen = find_harness(name).ok_or_else(usage)?;
    let mut manifest = Manifest::load()?;
    let mut pending = false;
    for harness in chosen {
        let root = harness.root();
        let Some(mut entry) = manifest.find(harness, &root).cloned() else {
            println!("{}: nada instalado em {}.", harness.label(), root.display());
            continue;
        };
        for (path, recorded) in std::mem::take(&mut entry.files) {
            // Do arquivo até a unidade. A pasta logo abaixo da raiz (commands/,
            // skills/) pode ser um link do usuário, como já era na instalação.
            let through_link = path.ancestors().take_while(|p| p.parent() != Some(&root)).any(is_link);
            let intact = !through_link && fs::read(&path).is_ok_and(|c| digest(&c) == recorded);
            if intact {
                fs::remove_file(&path)?;
                println!("removido   {}", path.display());
                // Só diretórios vazios da própria skill. commands/ e skills/ ficam.
                let unit = root.join("skills/autopilot");
                for dir in path.ancestors().skip(1).take_while(|d| d.starts_with(&unit)) {
                    let _ = fs::remove_dir(dir);
                }
            } else if exists(&path) {
                println!("alterado por você, preservado: {}", path.display());
            }
        }
        for (path, backup) in std::mem::take(&mut entry.backups) {
            if exists(&path) {
                println!("backup mantido em {} (destino ocupado: {})", backup.display(), path.display());
                entry.backups.insert(path, backup);
            } else {
                copy_tree(&backup, &path)?;
                println!("restaurado {}", describe(&path));
            }
        }
        manifest.0.retain(|e| !(e.harness == harness && e.root == root));
        if !entry.backups.is_empty() {
            pending = true;
            manifest.0.push(entry);
        }
        manifest.save()?;
    }
    println!("Estado, logs, travas e worktrees não foram alterados.");
    Ok(i32::from(pending))
}

fn warn_requirements(chosen: &[Harness]) {
    let mut needed = vec![("git".to_string(), "Git"), (proc::gh_bin(), "GitHub CLI")];
    needed.extend(chosen.iter().map(|h| (h.binary(), h.label())));
    for (binary, label) in needed {
        if proc::which(&binary).is_none() {
            println!("falta: {label} ({binary}) não está no PATH.");
        }
    }
    println!("Confira a autenticação e o ambiente com `autopilot doctor`.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices() {
        use Harness::*;
        assert_eq!(parse_choice("1\n"), Some(vec![Claude]));
        assert_eq!(parse_choice("2, 1"), Some(vec![Codex, Claude]));
        assert_eq!(parse_choice("Todos"), Some(vec![Claude, Codex]));
        assert_eq!(parse_choice("codex codex"), Some(vec![Codex]));
        for bad in ["", "0", "3", "1 x"] {
            assert_eq!(parse_choice(bad), None, "{bad}");
        }
    }

    #[test]
    fn rendered_entries_have_no_placeholders() {
        for harness in ALL {
            for item in harness.items(Path::new("/tmp/cfg"), "/opt/autopilot") {
                assert!(!item.content.contains("{{"), "{}", item.path.display());
            }
        }
    }
}
