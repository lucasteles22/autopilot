//! Subprocessos com grupo próprio, tempo máximo e cancelamento.
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::{platform, Res, Stop};

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub timed_out: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// `false` quando o processo nem chegou a ser disparado: o 127 de
    /// [`Run::output`] traz o motivo em stderr.
    pub fn launched(&self) -> bool {
        self.code != 127 || self.stderr.is_empty()
    }

    /// stdout sem as quebras finais, como `$(...)` no shell.
    pub fn line(&self) -> &str {
        self.stdout.trim_end_matches(['\n', '\r'])
    }
}

#[derive(Default)]
pub struct Run {
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
    input: Option<Vec<u8>>,
    files: Option<(File, File)>,
    timeout: Option<Duration>,
    set: Vec<(String, String)>,
    unset: Vec<String>,
}

pub fn cmd(program: impl Into<OsString>) -> Run {
    Run { args: vec![program.into()], ..Default::default() }
}

/// Binário do GitHub, trocável por AUTOPILOT_GH.
pub fn gh_bin() -> String {
    std::env::var("AUTOPILOT_GH").unwrap_or_else(|_| "gh".into())
}

pub fn gh() -> Run {
    cmd(gh_bin())
}

pub fn git() -> Run {
    cmd("git")
}

impl Run {
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<A: Into<OsString>>(mut self, args: impl IntoIterator<Item = A>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, dir: impl AsRef<Path>) -> Self {
        self.cwd = Some(dir.as_ref().to_path_buf());
        self
    }

    pub fn input(mut self, data: impl Into<Vec<u8>>) -> Self {
        self.input = Some(data.into());
        self
    }

    /// Grava stdout e stderr em arquivos separados. Fundi-los corrompe o JSONL.
    pub fn log(mut self, out: File, err: File) -> Self {
        self.files = Some((out, err));
        self
    }

    pub fn timeout(mut self, seconds: u64) -> Self {
        self.timeout = Some(Duration::from_secs(seconds));
        self
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.set.push((key.into(), value.into()));
        self
    }

    pub fn env_remove(mut self, key: &str) -> Self {
        self.unset.push(key.into());
        self
    }

    pub fn name(&self) -> String {
        self.args[0].to_string_lossy().into_owned()
    }

    /// Executa e devolve qualquer código. `Err` significa cancelamento. Um
    /// binário que não inicia vira 127, como no shell.
    pub fn output(mut self) -> Res<Output> {
        platform::check_cancelled()?;
        let mut command = Command::new(resolve(&self.args[0]));
        command.args(&self.args[1..]);
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        for key in &self.unset {
            command.env_remove(key);
        }
        command.envs(self.set.iter().map(|(k, v)| (k, v)));
        command.stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() });
        let piped = self.files.is_none();
        match self.files.take() {
            Some((out, err)) => command.stdout(out).stderr(err),
            None => command.stdout(Stdio::piped()).stderr(Stdio::piped()),
        };
        platform::detach(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                let stderr = format!("não foi possível executar {}: {e}", self.name());
                return Ok(Output { stdout: String::new(), stderr, code: 127, timed_out: false });
            }
        };
        if let (Some(mut pipe), Some(data)) = (child.stdin.take(), self.input.take()) {
            // Um filho que não lê a entrada não é erro: vale o código de saída.
            thread::spawn(move || drop(pipe.write_all(&data)));
        }
        let readers = piped.then(|| {
            let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
            (thread::spawn(move || slurp(&mut out)), thread::spawn(move || slurp(&mut err)))
        });

        let deadline = self.timeout.map(|t| Instant::now() + t);
        let mut pause = Duration::from_millis(1);
        let mut status = None;
        let mut timed_out = false;
        loop {
            if status.is_none() {
                status = child.try_wait()?;
            }
            if status.is_some() && readers.as_ref().is_none_or(|(a, b)| a.is_finished() && b.is_finished()) {
                break;
            }
            if let Err(stop) = platform::check_cancelled() {
                // Os filhos morrem antes de a trava ser solta.
                platform::kill_tree(&mut child);
                return Err(stop);
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                platform::kill_tree(&mut child);
                timed_out = true;
                break;
            }
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(40));
        }
        let (stdout, stderr) = match readers {
            Some((a, b)) if !timed_out => (a.join().unwrap_or_default(), b.join().unwrap_or_default()),
            _ => Default::default(),
        };
        let code = if timed_out { 142 } else { status.map_or(1, exit_code) };
        Ok(Output { stdout, stderr, code, timed_out })
    }

    /// Aceita só os códigos previstos. Qualquer outro é erro do laço.
    pub fn allow(self, allowed: &[i32]) -> Res<(String, i32)> {
        let name = self.name();
        let out = self.output()?;
        if !allowed.contains(&out.code) {
            let detail = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
            return Err(Stop::new(format!("{name} ({}): {detail}", out.code)));
        }
        if !out.stderr.trim().is_empty() {
            eprintln!("{}", out.stderr.trim());
        }
        Ok((out.stdout.trim().to_string(), out.code))
    }

    pub fn read(self) -> Res<String> {
        Ok(self.allow(&[0])?.0)
    }

    pub fn json(self) -> Res<serde_json::Value> {
        Ok(serde_json::from_str(&self.read()?)?)
    }
}

fn slurp(pipe: &mut impl Read) -> String {
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(unix)]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

#[cfg(not(unix))]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

/// Localiza um executável no PATH. No Windows considera PATHEXT, porque CLIs
/// instaladas pelo npm são arquivos `.cmd`.
pub fn which(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
            .split(';')
            .map(str::to_lowercase)
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|path| path.is_file() && executable(path))
    })
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    true
}

fn resolve(program: &OsString) -> OsString {
    if cfg!(windows) {
        if let Some(path) = program.to_str().and_then(which) {
            return path.into_os_string();
        }
    }
    program.clone()
}

/// Comando de diagnóstico substituível por variável de ambiente (contrato do
/// script original, usado nos testes). A variável é uma linha de shell.
pub fn probe(variable: &str, default: &[&str]) -> String {
    let out = match std::env::var(variable).ok().filter(|v| !v.is_empty()) {
        Some(line) => cmd("sh").args(["-c", &line]).output(),
        None => cmd(default[0]).args(default[1..].iter().copied()).output(),
    };
    out.map(|o| o.stdout).unwrap_or_default()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn missing_binary_is_127() {
        assert_eq!(cmd("autopilot-nao-existe").output().unwrap().code, 127);
    }

    #[test]
    fn timeout_kills_the_whole_group() {
        let start = Instant::now();
        // O neto herda o pipe: sem matar o grupo, a leitura esperaria por ele.
        let out = cmd("sh").args(["-c", "sleep 20 & sleep 20"]).timeout(1).output().unwrap();
        assert!(out.timed_out);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn unexpected_code_reports_stderr() {
        let stop = cmd("sh").args(["-c", "echo motivo >&2; exit 9"]).read().unwrap_err();
        assert_eq!(stop.code, 3);
        assert!(stop.message.contains("(9)") && stop.message.contains("motivo"));
    }

    #[test]
    fn input_reaches_the_child() {
        assert_eq!(cmd("cat").input("olá").read().unwrap(), "olá");
    }
}
