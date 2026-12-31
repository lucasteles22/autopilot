# Instalação

Esta release traz binários para Linux e Windows. No macOS, compile a partir do
código (seção seguinte).

Baixe da release o binário do seu sistema e o arquivo `SHA256SUMS`:

| Sistema | Arquivo |
|---|---|
| Linux x86_64 | `autopilot-x86_64-unknown-linux-gnu` |
| Linux ARM64 | `autopilot-aarch64-unknown-linux-gnu` |
| Windows x86_64 | `autopilot-x86_64-pc-windows-msvc.exe` |

No macOS ou Linux, por exemplo (para uma versão de teste, passe a tag logo após
`gh release download`):

```sh
asset=autopilot-x86_64-unknown-linux-gnu
gh release download --repo lucasteles22/autopilot --pattern "$asset" --pattern SHA256SUMS
grep "$asset\$" SHA256SUMS | sha256sum -c
mkdir -p ~/.local/bin
install -m 755 "$asset" ~/.local/bin/autopilot
autopilot install
```

No Windows, no PowerShell, compare `Get-FileHash` com `SHA256SUMS`, renomeie o
arquivo para `autopilot.exe` e coloque-o numa pasta do `PATH`.

## macOS: compilar a partir do código

Não há binário de macOS nesta release. Para usar no Mac, compile:

1. **Xcode Command Line Tools**, que trazem o linker: `xcode-select --install`.
2. **Rust 1.85 ou mais novo**, pelo [rustup](https://rustup.rs):
   `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`.
   Depois, `rustup toolchain install 1.85` se o seu já estiver mais antigo.
3. Clone e compile a tag da versão que quer usar:

```sh
git clone --branch v0.1.0-rc.1 https://github.com/lucasteles22/autopilot.git
cd autopilot
cargo build --release --locked
install -m 755 target/release/autopilot ~/.local/bin/autopilot
autopilot install
```

O `--locked` usa exatamente as versões do `Cargo.lock`. A primeira compilação
baixa e compila as dependências, e leva alguns minutos.

`autopilot update` não funciona nesse caso: ele baixa o binário da release, que
não existe para macOS. Para atualizar, repita os passos com a tag nova.

Como o binário é compilado na sua máquina, o Gatekeeper não o bloqueia.

## Requisitos de execução

Além do binário, o Autopilot precisa de `git`, do `gh` autenticado (`gh auth
login`) e do Claude Code ou do Codex. Python e jq não são necessários.

## Harnesses

```sh
autopilot install              # pergunta
autopilot install claude       # ou codex, ou all
autopilot install all --dry-run
```

| Harness | O que é gravado |
|---|---|
| Claude Code | `commands/autopilot.md`, `commands/orchestrator.md` e `refs/regression-validation.md` em `CLAUDE_CONFIG_DIR` ou `~/.claude` |
| Codex | `skills/autopilot/` em `CODEX_HOME` ou `~/.codex` |

As entradas apontam para o caminho atual do binário. Se você o mover, execute
`autopilot install` de novo. Inicie uma conversa nova para carregar o comando.

Se o destino já tem outro conteúdo, nada é alterado. `--replace` guarda o que
havia em `~/.autopilot/backups` e substitui. Um arquivo ou uma skill que seja link
simbólico também conta como ocupado e não é seguido, então o checkout para onde
ele aponta fica intacto.

## Atualizar, voltar e remover

```sh
autopilot update --check
autopilot update               # confere o SHA-256 antes de trocar o binário
autopilot update --rollback    # volta ao binário anterior
autopilot uninstall all
```

`autopilot update` só oferece versões estáveis. Para uma versão de teste, informe
a tag em `update --version` ou em `gh release download <tag>`.

`uninstall` remove só os arquivos que o instalador gravou e que você não editou,
e restaura os backups. Nenhum desses comandos toca em estado, logs, travas ou
worktrees.
