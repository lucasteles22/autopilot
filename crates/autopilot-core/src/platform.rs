//! O que muda entre macOS, Linux e Windows: processos, sinais e memória.
use std::process::{Child, Command};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use crate::{Res, Stop};

static SIGNAL: AtomicI32 = AtomicI32::new(0);

/// Erro de interrupção, se um sinal chegou. As travas são soltas por quem as pegou.
pub fn check_cancelled() -> Res<()> {
    match SIGNAL.load(Ordering::SeqCst) {
        0 => Ok(()),
        s => Err(Stop::with(128 + s, format!("Execução interrompida por sinal {s}."))),
    }
}

/// Espera que termina cedo se um sinal chegar.
pub fn sleep(total: Duration) -> Res<()> {
    let end = Instant::now() + total;
    loop {
        check_cancelled()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// Junta os espaços do horário de início, que é parte da identidade da trava.
    fn squeeze(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    extern "C" fn on_signal(signal: libc::c_int) {
        let _ = SIGNAL.compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub fn install_signals() {
        for signal in [libc::SIGINT, libc::SIGHUP, libc::SIGTERM] {
            unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
        }
    }

    pub fn private_umask() {
        unsafe { libc::umask(0o077) };
    }

    /// O filho lidera a própria sessão, para que o cancelamento alcance os netos.
    pub fn detach(command: &mut Command) {
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
    }

    pub fn kill_tree(child: &mut Child) {
        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        let _ = child.wait();
    }

    fn ps(fields: &str, pid: u32) -> Option<String> {
        let out = Command::new("ps").args(["-o", fields, "-p", &pid.to_string()]).output().ok()?;
        let text = squeeze(&String::from_utf8_lossy(&out.stdout));
        (!text.is_empty()).then_some(text)
    }

    /// `ps -o lstart=`, o mesmo texto que as travas do controlador antigo guardam.
    pub fn process_start(pid: u32) -> Option<String> {
        ps("lstart=", pid)
    }

    /// Falso só com prova de morte. EPERM e falhas de inspeção preservam a trava.
    pub fn may_be_alive(pid: u32) -> bool {
        let rc = unsafe { libc::kill(pid as i32, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }

    /// Mesmo processo? Claude e Codex podem herdar idiomas diferentes para dia e mês.
    pub fn same_start(current: &str, recorded: &str) -> bool {
        if current == recorded || recorded.matches(':').count() < 2 {
            return true;
        }
        let digits = |s: &str| s.chars().filter(|c| c.is_ascii_digit() || *c == ':').collect::<String>();
        digits(current) == digits(recorded)
    }

    /// Processo de nome `want` acima deste: a sessão que chamou o comando.
    pub fn ancestor(want: &str) -> Option<u32> {
        let mut pid = std::process::id();
        for _ in 0..40 {
            let line = ps("ppid=,comm=", pid)?;
            let mut parts = line.split(' ');
            let parent: u32 = parts.next()?.parse().ok()?;
            if parts.next().unwrap_or("").rsplit('/').next() == Some(want) {
                return Some(pid);
            }
            if parent <= 1 {
                return None;
            }
            pid = parent;
        }
        None
    }

    pub fn available_mb() -> Option<u64> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = info.lines().find(|l| l.starts_with("MemAvailable:"))?;
        Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? / 1024)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, FILETIME};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, CREATE_NEW_PROCESS_GROUP,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    const STILL_ACTIVE: u32 = 259;

    unsafe extern "system" fn on_control(event: u32) -> i32 {
        // Ctrl-C equivale a SIGINT, o fechamento do console a SIGTERM.
        let signal = if event == 0 { 2 } else { 15 };
        let _ = SIGNAL.compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst);
        1
    }

    pub fn install_signals() {
        unsafe { SetConsoleCtrlHandler(Some(on_control), 1) };
    }

    pub fn private_umask() {}

    pub fn detach(command: &mut Command) {
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }

    pub fn kill_tree(child: &mut Child) {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).output();
        let _ = child.kill();
        let _ = child.wait();
    }

    pub fn process_start(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut created, mut a, mut b, mut c) = (zero, zero, zero, zero);
            let mut code = 0;
            let ok = GetProcessTimes(handle, &mut created, &mut a, &mut b, &mut c) != 0
                && GetExitCodeProcess(handle, &mut code) != 0
                && code == STILL_ACTIVE;
            CloseHandle(handle);
            let ticks = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            ok.then_some(format!("filetime {ticks}"))
        }
    }

    pub fn may_be_alive(pid: u32) -> bool {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return GetLastError() != ERROR_INVALID_PARAMETER;
            }
            let mut code = 0;
            let known = GetExitCodeProcess(handle, &mut code) != 0;
            CloseHandle(handle);
            !known || code == STILL_ACTIVE
        }
    }

    pub fn same_start(current: &str, recorded: &str) -> bool {
        current == recorded
    }

    /// Sem `ps`, quem usa subcomandos avulsos informa AUTOPILOT_OWNER_PID.
    pub fn ancestor(_want: &str) -> Option<u32> {
        None
    }

    pub fn available_mb() -> Option<u64> {
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullAvailPhys / (1024 * 1024))
        }
    }
}

pub use imp::*;

/// A trava registrada com este PID e horário ainda pode ter dono vivo?
pub fn owner_alive(pid: &str, start: &str) -> bool {
    let Some(pid) = pid.parse::<u32>().ok().filter(|p| *p > 0) else { return true };
    if start.is_empty() {
        return true;
    }
    match process_start(pid) {
        Some(current) => same_start(&current, start),
        None => may_be_alive(pid),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn start_time_ignores_language_but_not_the_clock() {
        assert!(same_start("Wed Dec 23 10:20:30 2026", "qua 23 dez 10:20:30 2026"));
        assert!(!same_start("Wed Dec 23 10:20:30 2026", "Wed Dec 23 10:20:31 2026"));
    }

    #[test]
    fn unknown_owner_is_preserved() {
        assert!(owner_alive("", "x"));
        assert!(owner_alive("abc", "x"));
        assert!(owner_alive("1", ""));
    }
}
