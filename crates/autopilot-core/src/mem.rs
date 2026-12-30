//! Memória disponível antes e durante uma fase.
use std::collections::HashMap;
use std::fmt::Write as _;

use regex::Regex;

use crate::proc::probe;
use crate::{platform, Res, Stop};

/// MB que dá para usar sem depender de swap cheio.
///
/// No macOS, liberar uma página inativa suja exige escrevê-la no swap. Por isso
/// `inactive` só conta até o swap livre. Sem swap criado (boot limpo) o teto é
/// o disco, onde o sistema cria swap sob demanda. Linux e Windows informam a
/// memória disponível diretamente.
pub fn free_mb() -> u64 {
    let set = |v: &str| std::env::var(v).is_ok_and(|v| !v.is_empty());
    if set("AUTOPILOT_FREE_MB_CMD") {
        return probe("AUTOPILOT_FREE_MB_CMD", &["true"]).trim().parse().unwrap_or(0);
    }
    if !cfg!(target_os = "macos") && !set("AUTOPILOT_VMSTAT_CMD") {
        return platform::available_mb().unwrap_or(0);
    }
    let swap = probe("AUTOPILOT_SWAP_CMD", &["sysctl", "vm.swapusage"]);
    let swap_mb = |field: &str| {
        let pattern = Regex::new(&format!(r"{field} = (\d+)[.,]\d*M")).unwrap();
        pattern.captures(&swap).and_then(|c| c[1].parse::<u64>().ok()).unwrap_or(0)
    };
    let ceiling = if swap_mb("total") == 0 {
        let disk = probe("AUTOPILOT_DISK_CMD", &["df", "-m", "/private/var/vm"]);
        let row = disk.lines().nth(1).unwrap_or("");
        row.split_whitespace().nth(3).and_then(|v| v.parse().ok()).unwrap_or(0)
    } else {
        swap_mb("free")
    };
    let stats = probe("AUTOPILOT_VMSTAT_CMD", &["vm_stat"]);
    let value = |pattern: &str| {
        let found = Regex::new(pattern).unwrap().captures(&stats).and_then(|c| c[1].parse::<f64>().ok());
        found.unwrap_or(0.0)
    };
    let page = match value(r"page size of (\d+)") {
        0.0 => 4096.0,
        size => size,
    } / 1_048_576.0;
    let pages = |name: &str| value(&format!(r"Pages {name}:\s+(\d+)"));
    let hard = (pages("free") + pages("speculative") + pages("purgeable")) * page;
    (hard + (pages("inactive") * page).min(ceiling as f64)) as u64
}

/// Três maiores consumidores, somados por aplicativo: um navegador se espalha
/// em dezenas de processos e nenhum parece grande sozinho.
pub fn top() -> String {
    if cfg!(windows) && std::env::var_os("AUTOPILOT_PS_CMD").is_none() {
        return String::new();
    }
    let listing = probe("AUTOPILOT_PS_CMD", &["ps", "-Ao", "rss=,comm="]);
    let app = Regex::new(r"/([^/]+)\.app/").unwrap();
    let mut usage: HashMap<String, u64> = HashMap::new();
    for line in listing.lines() {
        let Some((rss, path)) = line.trim_start().split_once(char::is_whitespace) else { continue };
        let Ok(rss) = rss.parse::<u64>() else { continue };
        let name = match app.captures(path) {
            Some(c) => c[1].to_string(),
            None => path.trim().rsplit('/').next().unwrap_or("").to_string(),
        };
        *usage.entry(name).or_default() += rss;
    }
    let mut rows: Vec<_> = usage.into_iter().map(|(name, rss)| (rss / 1024, name)).collect();
    rows.sort_by(|a, b| b.cmp(a));
    rows.truncate(3);
    rows.iter().fold(String::new(), |mut out, (mb, name)| {
        let short: String = if name.chars().count() > 26 {
            name.chars().take(25).chain(['…']).collect()
        } else {
            name.clone()
        };
        let _ = writeln!(out, "  {short:<26} {mb:>5} MB");
        out
    })
}

/// Resume as amostras gravadas durante uma fase. O mínimo é o pico de uso.
pub fn peak(path: &str) -> Res<String> {
    let text = std::fs::read_to_string(path)
        .map_err(|_| Stop::with(64, "uso: autopilot phase --mem-peak <arquivo.mem>"))?;
    let samples: Vec<u64> =
        text.lines().filter_map(|l| l.split('\t').nth(1)).map(|v| v.trim().parse().unwrap_or(0)).collect();
    let (Some(first), Some(min), Some(max)) = (samples.first(), samples.iter().min(), samples.iter().max())
    else {
        return Err(Stop::with(1, "arquivo sem amostras"));
    };
    Ok(format!(
        "amostras: {}\ninício:   {first} MB\nmínimo:   {min} MB   <- pico de uso da fase\nmáximo:   {max} MB",
        samples.len()
    ))
}
