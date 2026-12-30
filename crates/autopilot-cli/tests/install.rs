//! Instalação, atualização e remoção em HOME temporário, com o binário real.
#![cfg(unix)]
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Um teste por vez. Com testes em paralelo, o `fork` de um herda o executável que
/// outro ainda está gravando, e no Linux executá-lo falha com ETXTBSY.
static SERIAL: Mutex<()> = Mutex::new(());

struct Sandbox {
    root: PathBuf,
    codex: Option<PathBuf>,
    _serial: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new() -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|failed| failed.into_inner());
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name =
            format!("autopilot-install-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("home")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        Self { root: fs::canonicalize(root).unwrap(), codex: None, _serial: serial }
    }

    fn home(&self, path: &str) -> PathBuf {
        self.root.join("home").join(path)
    }

    fn command(&self, binary: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(binary);
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home(""))
            .env("PATH", format!("{}:/usr/bin:/bin", self.root.join("bin").display()))
            .env("AUTOPILOT_GH", self.root.join("bin/gh"));
        if let Some(codex) = &self.codex {
            command.env("CODEX_HOME", codex);
        }
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(Path::new(env!("CARGO_BIN_EXE_autopilot")), args).output().unwrap()
    }

    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}\n{}{}", text(&out.stdout), text(&out.stderr));
        text(&out.stdout)
    }

    fn write(&self, path: &str, content: &str) -> PathBuf {
        let path = self.home(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn script(&self, path: PathBuf, content: &str) {
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Todos os arquivos e links abaixo de um diretório, com o conteúdo.
fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_symlink() {
            out.insert(path.clone(), format!("-> {}", fs::read_link(&path).unwrap().display()));
        } else if path.is_dir() {
            out.insert(path.clone(), "dir".into());
            out.extend(tree(&path));
        } else {
            out.insert(path.clone(), text(&fs::read(&path).unwrap()));
        }
    }
    out
}

const CLAUDE: [&str; 3] = [
    ".claude/commands/autopilot.md",
    ".claude/commands/orchestrator.md",
    ".claude/refs/regression-validation.md",
];
const CODEX: [&str; 2] = [".codex/skills/autopilot/SKILL.md", ".codex/skills/autopilot/agents/openai.yaml"];

#[test]
fn installs_and_removes_both_harnesses() {
    let s = Sandbox::new();
    s.write(".claude/commands/meu.md", "meu");
    s.write(".claude/state/autopilot/o-r.json", "{}");
    let before = tree(&s.home(".claude"));
    s.ok(&["install", "all"]);
    for file in CLAUDE.iter().chain(&CODEX) {
        assert!(s.home(file).is_file(), "{file}");
    }
    let entry = fs::read_to_string(s.home(CLAUDE[0])).unwrap();
    assert!(entry.contains(env!("CARGO_BIN_EXE_autopilot")) && entry.contains("run --provider claude"));
    let installed = tree(&s.home(""));
    s.ok(&["install", "all"]);
    assert_eq!(installed, tree(&s.home("")), "reinstalar não muda nada");
    s.ok(&["uninstall", "all"]);
    let mut after = tree(&s.home(".claude"));
    after.remove(&s.home(".claude/refs"));
    assert_eq!(before, after);
    assert!(!s.home(".codex/skills/autopilot").exists());
}

#[test]
fn single_harness_and_custom_codex_home() {
    let mut s = Sandbox::new();
    s.codex = Some(s.root.join("outro codex"));
    s.ok(&["install", "codex"]);
    assert!(s.root.join("outro codex/skills/autopilot/SKILL.md").is_file());
    assert!(!s.home(".codex").exists() && !s.home(".claude").exists());
}

#[test]
fn occupied_destination_changes_nothing() {
    let s = Sandbox::new();
    s.write(CLAUDE[1], "meu orchestrator");
    s.write(".codex/skills/autopilot/outra.md", "outra skill");
    let before = tree(&s.root);
    let out = s.run(&["install", "all"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("orchestrator.md") && text(&out.stderr).contains("skills/autopilot"));
    assert_eq!(before, tree(&s.root));
    s.ok(&["install", "all", "--replace", "--dry-run"]);
    assert_eq!(before, tree(&s.root));
}

#[test]
fn replace_backs_up_and_uninstall_restores() {
    let s = Sandbox::new();
    s.write(CLAUDE[1], "meu orchestrator");
    s.write(".codex/skills/autopilot/outra.md", "outra skill");
    let (claude, codex) = (tree(&s.home(".claude/commands")), tree(&s.home(".codex")));
    s.ok(&["install", "all", "--replace"]);
    assert!(!s.home(".codex/skills/autopilot/outra.md").exists());
    s.ok(&["uninstall", "all"]);
    assert_eq!(claude, tree(&s.home(".claude/commands")));
    assert_eq!(codex, tree(&s.home(".codex")));
}

#[test]
fn links_are_never_written_through() {
    let s = Sandbox::new();
    // Como numa instalação feita a partir de um checkout.
    let checkout = s.write("dev/checkout/SKILL.md", "do checkout");
    fs::create_dir_all(s.home(".codex/skills")).unwrap();
    symlink(checkout.parent().unwrap(), s.home(".codex/skills/autopilot")).unwrap();
    assert_eq!(s.run(&["install", "codex"]).status.code(), Some(1));
    s.ok(&["install", "codex", "--replace"]);
    assert!(!fs::symlink_metadata(s.home(".codex/skills/autopilot")).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&checkout).unwrap(), "do checkout");
    s.ok(&["uninstall", "codex"]);
    assert_eq!(fs::read_link(s.home(".codex/skills/autopilot")).unwrap(), checkout.parent().unwrap());
}

#[test]
fn linked_parent_directory_is_cleaned_up() {
    let s = Sandbox::new();
    // `commands/` inteiro vindo de um repositório de dotfiles.
    s.write("dotfiles/commands/meu.md", "meu");
    fs::create_dir_all(s.home(".claude")).unwrap();
    symlink(s.home("dotfiles/commands"), s.home(".claude/commands")).unwrap();
    let before = tree(&s.home("dotfiles"));
    s.ok(&["install", "claude"]);
    s.ok(&["uninstall", "claude"]);
    assert_eq!(before, tree(&s.home("dotfiles")));
    assert!(s.home(".claude/commands").is_symlink());
}

#[test]
fn user_edits_and_identical_files_survive() {
    let s = Sandbox::new();
    s.ok(&["install", "claude"]);
    let original = fs::read_to_string(s.home(CLAUDE[2])).unwrap();
    s.ok(&["uninstall", "claude"]);
    // Igual ao instalado, mas já era do usuário: não é apagado.
    s.write(CLAUDE[2], &original);
    s.ok(&["install", "claude"]);
    s.write(CLAUDE[1], "editado depois");
    assert_eq!(s.run(&["install", "claude"]).status.code(), Some(1));
    s.ok(&["uninstall", "claude"]);
    assert_eq!(fs::read_to_string(s.home(CLAUDE[2])).unwrap(), original);
    assert_eq!(fs::read_to_string(s.home(CLAUDE[1])).unwrap(), "editado depois");
    assert!(!s.home(CLAUDE[0]).exists());
}

#[test]
fn failure_midway_rolls_back() {
    let s = Sandbox::new();
    s.write(CLAUDE[0], "comando antigo");
    fs::create_dir_all(s.home(".codex/skills")).unwrap();
    let before = tree(&s.home(""));
    fs::set_permissions(s.home(".codex/skills"), fs::Permissions::from_mode(0o555)).unwrap();
    let out = s.run(&["install", "all", "--replace"]);
    fs::set_permissions(s.home(".codex/skills"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let mut after = tree(&s.home(""));
    after.retain(|path, _| !path.starts_with(s.home(".autopilot")));
    assert_eq!(before, after);
    assert!(!s.home(".autopilot/installed.json").exists());
}

#[test]
fn asks_only_on_a_terminal() {
    let s = Sandbox::new();
    let out = s.run(&["install"]);
    assert_eq!(out.status.code(), Some(64));
    assert!(tree(&s.home("")).is_empty());
}

#[test]
fn doctor_reports_missing_tools_without_writing() {
    let s = Sandbox::new();
    let out = s.run(&["doctor"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("FALTA  GitHub CLI"), "{}", text(&out.stdout));
    assert!(tree(&s.home("")).is_empty());
}

#[test]
fn doctor_flags_only_current_states() {
    let s = Sandbox::new();
    s.write(".claude/state/autopilot/o-r.20260101T000000Z.json", r#"{"schema":1,"queue":[]}"#);
    s.write(".claude/state/autopilot/o-r.json", r#"{"schema":2,"queue":[]}"#);
    assert!(!text(&s.run(&["doctor"]).stdout).contains("schema"));
    s.write(".claude/state/autopilot/o-x.json", r#"{"schema":1,"queue":[]}"#);
    assert!(text(&s.run(&["doctor"]).stdout).contains("o-x.json usa o schema 1"));
}

/// Release falsa: `gh release download` copia arquivos de uma pasta local.
struct Release {
    sandbox: Sandbox,
    exe: PathBuf,
}

impl Release {
    fn new(tag: &str, asset: &[u8], tamper: bool) -> Self {
        let sandbox = Sandbox::new();
        let exe = sandbox.root.join("app/autopilot");
        let files = sandbox.root.join("release");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(&files).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_autopilot"), &exe).unwrap();
        let doctor = text(&sandbox.command(&exe, &["doctor"]).output().unwrap().stdout);
        let target = doctor.split('(').nth(1).unwrap().split(')').next().unwrap();
        let name = format!("autopilot-{target}");
        fs::write(files.join(&name), asset).unwrap();
        let sum = Command::new("shasum").args(["-a", "256", &name]).current_dir(&files).output().unwrap();
        fs::write(files.join("SHA256SUMS"), sum.stdout).unwrap();
        if tamper {
            fs::write(files.join(&name), "adulterado").unwrap();
        }
        sandbox.script(
            sandbox.root.join("bin/gh"),
            &format!(
                "#!/bin/sh\ncase \"$2\" in\nview) case \"$3\" in --repo) t='{tag}' ;; *) t=\"$3\" ;; esac\n\
                 echo \"{{\\\"tagName\\\":\\\"$t\\\"}}\" ;;\n\
                 download) while [ $# -gt 1 ]; do shift; done; cp '{}'/* \"$1\" ;;\nesac\n",
                files.display()
            ),
        );
        Self { sandbox, exe }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.sandbox.command(&self.exe, args).output().unwrap()
    }

    fn version(&self) -> String {
        text(&self.run(&["--version"]).stdout).trim().to_string()
    }
}

const CURRENT: &str = concat!("autopilot ", env!("CARGO_PKG_VERSION"));

#[test]
fn update_swaps_and_rolls_back() {
    let next = b"#!/bin/sh\n[ \"$1\" = --version ] && echo autopilot 99.0.0\nexit 0\n";
    let release = Release::new("v99.0.0", next, false);
    assert!(release.run(&["update", "--check"]).status.success());
    assert_eq!(release.version(), CURRENT);
    let out = release.run(&["update"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(release.version(), "autopilot 99.0.0");
    // A versão nova é um script: o binário guardado é quem sabe voltar.
    fs::rename(release.exe.with_extension("old"), &release.exe).unwrap();
    assert_eq!(release.version(), CURRENT);
}

#[test]
fn rollback_returns_to_the_previous_binary() {
    let release = Release::new("v99.0.0", b"", false);
    let previous = "#!/bin/sh\n[ \"$1\" = --version ] && echo autopilot 0.0.9\nexit 0\n";
    release.sandbox.script(release.exe.with_extension("old"), previous);
    let out = release.run(&["update", "--rollback"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(release.version(), "autopilot 0.0.9");
    assert!(release.exe.with_extension("old").is_file());
}

#[test]
fn update_refuses_bad_downloads() {
    let good = b"#!/bin/sh\n[ \"$1\" = --version ] && echo autopilot 99.0.0\nexit 0\n";
    // Adulterado, versão errada e entradas que não regravam.
    let failing = b"#!/bin/sh\n[ \"$1\" = --version ] && echo autopilot 99.0.0 && exit 0\nexit 1\n";
    let cases: [(&[u8], bool, &str); 3] = [
        (good, true, "SHA-256"),
        (b"#!/bin/sh\necho outro\n", false, "esperada"),
        (failing, false, "desfeita"),
    ];
    for (asset, tamper, message) in cases {
        let release = Release::new("v99.0.0", asset, tamper);
        let out = release.run(&["update"]);
        assert_eq!(out.status.code(), Some(3), "{message}");
        assert!(text(&out.stderr).contains(message), "{}", text(&out.stderr));
        assert_eq!(release.version(), CURRENT);
        let left: Vec<_> = fs::read_dir(release.exe.parent().unwrap()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "sobras: {left:?}");
    }
}

#[test]
fn update_is_a_no_op_on_the_latest_version() {
    let release = Release::new(concat!("v", env!("CARGO_PKG_VERSION")), b"", false);
    assert!(text(&release.run(&["update"]).stdout).contains("mais recente"));
}

#[test]
fn update_installs_an_explicit_release_candidate() {
    let next = b"#!/bin/sh\n[ \"$1\" = --version ] && echo autopilot 98.0.0-rc.2\nexit 0\n";
    // A "Latest" é outra: só a tag pedida leva à rc. A versão é uma que o
    // pacote nunca terá, para o teste sempre passar pela troca.
    let release = Release::new("v99.0.0", next, false);
    let out = release.run(&["update", "--version", "v98.0.0-rc.2"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(release.version(), "autopilot 98.0.0-rc.2");
}

#[test]
fn refresh_moves_entries_to_the_new_binary_path() {
    let release = Release::new("v99.0.0", b"", false);
    release.sandbox.ok(&["install", "all"]);
    let edited = release.sandbox.write(CLAUDE[1], "meu");
    assert!(release.run(&["install", "--refresh"]).status.success());
    let entry = fs::read_to_string(release.sandbox.home(CLAUDE[0])).unwrap();
    assert!(entry.contains(release.exe.to_str().unwrap()));
    assert_eq!(fs::read_to_string(edited).unwrap(), "meu");
}
