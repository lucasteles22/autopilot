# Instalação

Baixe da release o binário do seu sistema e o arquivo `SHA256SUMS`:

| Sistema | Arquivo |
|---|---|
| macOS Apple Silicon | `autopilot-aarch64-apple-darwin` |
| macOS Intel | `autopilot-x86_64-apple-darwin` |
| Linux x86_64 | `autopilot-x86_64-unknown-linux-gnu` |
| Linux ARM64 | `autopilot-aarch64-unknown-linux-gnu` |
| Windows x86_64 | `autopilot-x86_64-pc-windows-msvc.exe` |

No macOS ou Linux, por exemplo (para uma versão de teste, passe a tag logo após
`gh release download`):

```sh
asset=autopilot-aarch64-apple-darwin
gh release download --repo lucasteles22/autopilot --pattern "$asset" --pattern SHA256SUMS
grep "$asset\$" SHA256SUMS | shasum -a 256 -c     # no Linux: sha256sum -c
mkdir -p ~/.local/bin
install -m 755 "$asset" ~/.local/bin/autopilot
autopilot install
```

No Windows, no PowerShell, compare `Get-FileHash` com `SHA256SUMS`, renomeie o
arquivo para `autopilot.exe` e coloque-o numa pasta do `PATH`.

Os binários do macOS não têm assinatura da Apple nem notarização. Um arquivo
baixado pelo navegador é bloqueado pelo Gatekeeper. Pelo `gh` ou `curl` isso não
acontece. Se precisar, confira o checksum e execute
`xattr -d com.apple.quarantine autopilot`.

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
