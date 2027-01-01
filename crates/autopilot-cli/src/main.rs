mod doctor;
mod install;
mod update;

use autopilot_core::{assets, ci, claude, controller, merge, platform, report, state, watch, Res, Stop};

const HELP: &str = "\
Autopilot: trabalha issues do GitHub até o merge com Claude Code ou Codex.

uso: autopilot <comando> [opções]

  install [claude|codex|all]    instala as entradas (pergunta, sem argumento)
          [--replace]           guarda em backup o que ocupa o destino e substitui
          [--dry-run]           mostra o que faria
  uninstall [claude|codex|all]  remove as entradas e restaura os backups
  update [--check] [--version vX.Y.Z] [--rollback]
                                atualiza o binário e as entradas instaladas
  doctor                        confere pré-requisitos, entradas e estado

  run --provider <claude|codex> [opções]
                                executa, retoma ou simula uma fila
  watch [--once] [--no-notify]  mostra o andamento ao vivo
  usage [dono/repo] [--issue N]  custo e detecções por fase

  state | phase | ci | merge    passos avulsos do controlador
";

/// Sinal numa fase avulsa sai 130, como no script original.
fn single(result: Res<i32>) -> Res<i32> {
    result.map_err(|e| if e.interrupted() { Stop::with(130, e.message) } else { e })
}

fn dispatch(args: &[String]) -> Res<i32> {
    let rest = args.get(1..).unwrap_or(&[]);
    match args.first().map_or("help", String::as_str) {
        "run" => controller::cli(rest),
        "watch" => watch::cli(rest),
        "state" => state::cli(rest),
        "usage" => report::cli(rest),
        "phase" => single(claude::cli(rest)),
        "ci" => single(ci::cli(rest)),
        "merge" => single(merge::cli(rest)),
        "install" => install::install(rest),
        "uninstall" => install::uninstall(rest),
        "update" => update::cli(rest),
        "doctor" => doctor::cli(rest),
        "version" | "--version" | "-V" => {
            println!("autopilot {}", assets::VERSION);
            Ok(0)
        }
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(0)
        }
        other => Err(Stop::with(64, format!("comando desconhecido: {other}\n\n{HELP}"))),
    }
}

fn main() {
    platform::install_signals();
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let code = dispatch(&args).unwrap_or_else(|stop| {
        eprintln!("{}", stop.message);
        stop.code
    });
    std::process::exit(code);
}
