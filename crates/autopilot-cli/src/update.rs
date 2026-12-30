//! Atualiza o binário a partir da GitHub Release e regrava as entradas.
//!
//! O download usa `gh`, que o fluxo já exige e que autentica em repositório
//! privado. O binário anterior fica ao lado, para `--rollback`.
use std::fs;
use std::path::{Path, PathBuf};

use autopilot_core::codex::unique;
use autopilot_core::json::text;
use autopilot_core::planning::hex;
use autopilot_core::{assets, proc, Res, Stop};
use semver::Version;
use sha2::{Digest, Sha256};

const REPOSITORY: &str = "lucasteles22/autopilot";
const SUMS: &str = "SHA256SUMS";

/// Nome do binário na release, por alvo de compilação.
pub fn asset() -> String {
    format!("autopilot-{}{}", env!("AUTOPILOT_TARGET"), std::env::consts::EXE_SUFFIX)
}

fn version(tag: &str) -> Option<Version> {
    Version::parse(tag.trim_start_matches('v')).ok()
}

/// Há o que instalar? Só um `--version` explícito volta a uma versão anterior.
fn offers(current: &Version, latest: &Version, explicit: bool) -> bool {
    let order = latest.cmp_precedence(current);
    order.is_gt() || (explicit && order.is_lt())
}

fn beside(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        let _ = fs::remove_file(&self.0);
    }
}

pub fn cli(args: &[String]) -> Res<i32> {
    let usage = || Stop::with(64, "uso: autopilot update [--check] [--version vX.Y.Z] [--rollback]");
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (check, wanted) = match args.as_slice() {
        [] => (false, None),
        ["--check"] => (true, None),
        ["--version", tag] if version(tag).is_some() => {
            (false, Some(format!("v{}", tag.trim_start_matches('v'))))
        }
        ["--rollback"] => return rollback(&exe),
        _ => return Err(usage()),
    };
    let repository = std::env::var("AUTOPILOT_REPO").unwrap_or_else(|_| REPOSITORY.into());
    let mut view = proc::gh().args(["release", "view"]);
    if let Some(tag) = &wanted {
        view = view.arg(tag);
    }
    let release = view.args(["--repo", &repository, "--json", "tagName"]).json()?;
    let tag = text(&release, "tagName").to_string();
    let latest =
        version(&tag).ok_or_else(|| Stop::new(format!("Versão da release não reconhecida: {tag}")))?;
    let current = version(assets::VERSION).expect("a versão do pacote é SemVer");
    if !offers(&current, &latest, wanted.is_some()) {
        println!("autopilot {} já é a versão mais recente.", assets::VERSION);
        return Ok(0);
    }
    println!("autopilot {} -> {tag}", assets::VERSION);
    if check {
        return Ok(0);
    }

    let temp = Cleanup(std::env::temp_dir().join(format!("autopilot-update-{}", unique())));
    fs::create_dir_all(&temp.0)?;
    let name = asset();
    proc::gh()
        .args([
            "release",
            "download",
            &tag,
            "--repo",
            &repository,
            "--pattern",
            &name,
            "--pattern",
            SUMS,
            "--dir",
        ])
        .arg(&temp.0)
        .read()?;
    let bytes = fs::read(temp.0.join(&name))
        .map_err(|_| Stop::new(format!("A release {tag} não tem binário para este sistema ({name}).")))?;
    let sums = fs::read_to_string(temp.0.join(SUMS))
        .map_err(|_| Stop::new(format!("A release {tag} não tem {SUMS}. Nada foi alterado.")))?;
    verify(&bytes, &name, &sums)?;

    // Grava no mesmo diretório para que a troca seja um rename.
    let new = Cleanup(beside(&exe, ".new"));
    fs::write(&new.0, &bytes).map_err(|e| Stop::new(format!("{}: {e}", new.0.display())))?;
    executable(&new.0)?;
    let reported = proc::cmd(&new.0).arg("--version").timeout(30).output()?;
    if reported.line() != format!("autopilot {}", tag.trim_start_matches('v')) {
        return Err(Stop::new(
            "O binário baixado não executa ou não informa a versão esperada. Nada foi alterado.",
        ));
    }
    let old = beside(&exe, ".old");
    swap(&exe, &new.0, &old)?;
    if let Err(e) = refresh(&exe) {
        let failed = beside(&exe, ".failed");
        swap(&exe, &old, &failed)?;
        let _ = fs::remove_file(failed);
        return Err(Stop::new(format!("Atualização desfeita: {e}")));
    }
    println!("Atualizado para {tag}. Para voltar: autopilot update --rollback");
    Ok(0)
}

fn verify(bytes: &[u8], name: &str, sums: &str) -> Res<()> {
    let expected = sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start_matches([' ', '*']) == name).then_some(sum)
    });
    match expected {
        Some(sum) if sum.eq_ignore_ascii_case(&hex(&Sha256::digest(bytes))) => Ok(()),
        Some(_) => Err(Stop::new(format!("SHA-256 de {name} não confere. Nada foi alterado."))),
        None => Err(Stop::new(format!("{SUMS} não lista {name}. Nada foi alterado."))),
    }
}

/// `exe` vai para `aside` e `next` assume o lugar. Desfaz se o segundo passo falhar.
fn swap(exe: &Path, next: &Path, aside: &Path) -> Res<()> {
    let _ = fs::remove_file(aside);
    fs::rename(exe, aside)?;
    if let Err(e) = fs::rename(next, exe) {
        fs::rename(aside, exe)?;
        return Err(e.into());
    }
    Ok(())
}

fn refresh(exe: &Path) -> Res<()> {
    let out = proc::cmd(exe).args(["install", "--refresh"]).read()?;
    if !out.is_empty() {
        println!("{out}");
    }
    Ok(())
}

fn rollback(exe: &Path) -> Res<i32> {
    let old = beside(exe, ".old");
    if !old.is_file() {
        return Err(Stop::new("Não há versão anterior guardada."));
    }
    let aside = beside(exe, ".swap");
    swap(exe, &old, &aside)?;
    fs::rename(&aside, &old)?;
    refresh(exe)?;
    println!("Voltou para {}.", proc::cmd(exe).arg("--version").read()?);
    Ok(0)
}

#[cfg(unix)]
fn executable(path: &Path) -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(fs::set_permissions(path, fs::Permissions::from_mode(0o755))?)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> Res<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!(version("v1.2"), None);
        assert_eq!(version("latest"), None);
    }

    fn v(tag: &str) -> Version {
        version(tag).unwrap()
    }

    #[test]
    fn prereleases_follow_semver_precedence() {
        let ordered = ["v0.1.0-rc.1", "v0.1.0-rc.2", "v0.1.0-rc.10", "v0.1.0"];
        for pair in ordered.windows(2) {
            assert!(offers(&v(pair[0]), &v(pair[1]), false), "{pair:?}");
            assert!(!offers(&v(pair[1]), &v(pair[0]), false), "{pair:?}");
        }
    }

    #[test]
    fn only_an_explicit_version_goes_back() {
        assert!(offers(&v("0.1.0-rc.1"), &v("v0.1.0"), true));
        assert!(offers(&v("0.1.0"), &v("v0.1.0-rc.2"), true));
        assert!(!offers(&v("0.1.0"), &v("v0.1.0-rc.2"), false));
        assert!(!offers(&v("0.1.0-rc.1"), &v("v0.1.0-rc.1"), true));
        assert!(!offers(&v("0.1.0"), &v("v0.1.0+build.2"), true));
    }

    #[test]
    fn checksum_must_match_the_exact_file() {
        let sum = hex(&Sha256::digest(b"abc"));
        assert!(verify(b"abc", "a", &format!("{sum}  a\n")).is_ok());
        assert!(verify(b"abc", "a", &format!("{sum} *a\n")).is_ok());
        assert!(verify(b"abd", "a", &format!("{sum}  a\n")).is_err());
        assert!(verify(b"abc", "a", &format!("{sum}  a.exe\n")).is_err());
    }
}
