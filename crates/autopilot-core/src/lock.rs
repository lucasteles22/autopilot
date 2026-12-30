//! Travas por recurso: um diretório (criação atômica) cujo dono é um processo.
//!
//! Vivo o dono, ninguém mais entra. Morto, a trava expira. O arquivo `owner`
//! tem o formato do controlador antigo, então as duas versões se respeitam.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::state::{now, slug, Store};
use crate::{platform, Res, Stop};

#[derive(Debug, Clone, PartialEq)]
pub struct Owner {
    pub pid: String,
    pub start: String,
}

#[derive(Default)]
struct Record {
    pid: String,
    start: String,
    session: String,
    since: String,
}

impl Record {
    fn read(dir: &Path) -> Self {
        let text = fs::read_to_string(dir.join("owner")).unwrap_or_default();
        let mut parts = text.lines().next().unwrap_or("").split('\t').map(str::to_string);
        let mut next = || parts.next().unwrap_or_default();
        Self { pid: next(), start: next(), session: next(), since: next() }
    }

    fn belongs_to(&self, owner: &Owner) -> bool {
        self.pid == owner.pid && self.start == owner.start
    }
}

impl Owner {
    pub fn process(pid: u32) -> Res<Self> {
        let start = platform::process_start(pid).ok_or_else(|| {
            Stop::with(69, "não foi possível verificar o processo dono; travas preservadas")
        })?;
        Ok(Self { pid: pid.to_string(), start })
    }

    /// AUTOPILOT_OWNER_PID, ou a sessão acima deste processo.
    pub fn current() -> Res<Self> {
        let want =
            std::env::var("AUTOPILOT_OWNER_SEARCH").ok().filter(|v| !v.is_empty()).unwrap_or("claude".into());
        let pid = match std::env::var("AUTOPILOT_OWNER_PID").ok().filter(|v| !v.is_empty()) {
            Some(pid) => pid.parse().ok(),
            None => platform::ancestor(&want),
        };
        let pid = pid.ok_or_else(|| {
            Stop::with(69, format!("não achei o processo {want} dono desta execução; nada travado"))
        })?;
        Self::process(pid)
    }
}

/// `fila` ou `issue-N`.
pub fn valid_resource(resource: &str) -> bool {
    resource == "fila"
        || resource
            .strip_prefix("issue-")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Store {
    pub fn lock_dir(&self, repo: &str) -> PathBuf {
        self.dir.join("locks").join(slug(repo))
    }

    pub fn lock(&self, owner: &Owner, repo: &str, resource: &str) -> Res<()> {
        let parent = self.lock_dir(repo);
        let dir = parent.join(resource);
        fs::create_dir_all(&parent)?;
        let mut tries = 0;
        loop {
            match fs::create_dir(&dir) {
                Ok(()) => {
                    let session = std::env::var("CLAUDE_CODE_SESSION_ID").ok().filter(|s| !s.is_empty());
                    let line = format!(
                        "{}\t{}\t{}\t{}\n",
                        owner.pid,
                        owner.start,
                        session.as_deref().unwrap_or("-"),
                        now()
                    );
                    fs::write(dir.join("owner.tmp"), line)?;
                    fs::rename(dir.join("owner.tmp"), dir.join("owner"))?;
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(Stop::new(format!("{}: {e}", dir.display()))),
            }
            tries += 1;
            let held = Record::read(&dir);
            if held.pid.is_empty() {
                // Criado e ainda sem dono: outra sessão no meio do `lock`.
                if tries < 5 {
                    platform::sleep(Duration::from_secs(1))?;
                    continue;
                }
                return Err(Stop::with(
                    75,
                    format!("trava sem dono verificável em {}; nada alterado", dir.display()),
                ));
            }
            if held.belongs_to(owner) {
                return Ok(());
            }
            if platform::owner_alive(&held.pid, &held.start) {
                return Err(Stop::with(
                    75,
                    format!(
                        "{resource} de {repo} está em uso por outra sessão: pid {}, sessão {}, desde {}\n\
                         Se tem certeza de que ela não está rodando: autopilot state unlock {repo} {resource} --force",
                        held.pid, held.session, held.since
                    ),
                ));
            }
            if tries >= 20 {
                return Err(Stop::with(75, format!("não consegui tomar a trava órfã {}", dir.display())));
            }
            // Sem este mutex, duas sessões tomariam a órfã juntas e a segunda
            // apagaria a trava nova da primeira.
            let mutex = parent.join(format!("{resource}.takeover"));
            if fs::create_dir(&mutex).is_ok() {
                let again = Record::read(&dir);
                if again.pid == held.pid && again.start == held.start {
                    let _ = fs::remove_dir_all(&dir);
                    eprintln!("trava órfã de {resource} (pid {}, morto) tomada", held.pid);
                }
                let _ = fs::remove_dir(&mutex);
            } else {
                platform::sleep(Duration::from_secs(1))?;
            }
        }
    }

    pub fn holds(&self, owner: &Owner, repo: &str, resource: &str) -> bool {
        Record::read(&self.lock_dir(repo).join(resource)).belongs_to(owner)
    }

    /// Solta a trava se é de `owner` ou de um processo morto.
    pub fn unlock(&self, owner: &Owner, repo: &str, resource: &str) -> Res<()> {
        let dir = self.lock_dir(repo).join(resource);
        if !dir.is_dir() {
            return Ok(());
        }
        let held = Record::read(&dir);
        if held.belongs_to(owner) || !platform::owner_alive(&held.pid, &held.start) {
            fs::remove_dir_all(&dir)?;
            return Ok(());
        }
        Err(Stop::with(
            75,
            format!("{resource} de {repo} é de outra sessão viva (pid {}); nada solto", held.pid),
        ))
    }

    pub fn unlock_force(&self, repo: &str, resource: &str) -> Res<()> {
        let dir = self.lock_dir(repo).join(resource);
        if dir.is_dir() {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    /// Solta somente as travas deste dono, sem coletar as órfãs.
    pub fn unlock_mine(&self, owner: &Owner, repo: &str) -> Res<()> {
        let Ok(entries) = fs::read_dir(self.lock_dir(repo)) else { return Ok(()) };
        for path in entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            if path.extension().is_some_and(|e| e == "takeover") {
                continue;
            }
            if Record::read(&path).belongs_to(owner) {
                fs::remove_dir_all(&path)?;
            }
        }
        Ok(())
    }

    /// A sessão que trabalha a issue está viva? Sem dono verificável, não está.
    pub fn session_alive(&self, repo: &str, issue: i64) -> bool {
        let held = Record::read(&self.lock_dir(repo).join(format!("issue-{issue}")));
        let Some(current) = held.pid.parse().ok().and_then(platform::process_start) else { return false };
        // Aqui o horário precisa existir: um registro sem ele não prova nada.
        if cfg!(unix) && held.start.matches(':').count() < 2 {
            return false;
        }
        platform::same_start(&current, &held.start)
    }
}

/// Trava da issue durante UMA fase avulsa. Se a sessão já a segura (o caso do
/// laço), nada muda. Fora de um repositório GitHub não há trava.
pub struct PhaseLock(Option<(Store, Owner, String, String)>);

impl PhaseLock {
    pub fn acquire(store: &Store, issue: &str) -> Res<Self> {
        let Some(repo) = crate::github::origin_repo() else { return Ok(Self(None)) };
        let resource = format!("issue-{issue}");
        if Owner::current().is_ok_and(|owner| store.holds(&owner, &repo, &resource)) {
            return Ok(Self(None));
        }
        let owner = Owner::process(std::process::id())
            .map_err(|e| Stop::new(format!("não consegui travar a #{issue} (rc={}): {e}", e.code)))?;
        store.lock(&owner, &repo, &resource).map_err(|e| match e.code {
            75 => Stop::with(
                75,
                format!(
                    "{e}\na #{issue} está com outra sessão do autopilot; esta fase não rodou. \
                     Não rode fases à mão numa issue que um laço está trabalhando."
                ),
            ),
            _ if e.interrupted() => e,
            rc => Stop::new(format!("não consegui travar a #{issue} (rc={rc}): {e}")),
        })?;
        Ok(Self(Some((store.clone(), owner, repo, resource))))
    }
}

impl Drop for PhaseLock {
    fn drop(&mut self) {
        if let Some((store, owner, repo, resource)) = &self.0 {
            let _ = store.unlock(owner, repo, resource);
        }
    }
}
