# Autopilot

Trabalha as issues de um repositório GitHub até o merge, usando o Claude Code ou
o Codex. Para cada issue, o Autopilot planeja, implementa, abre o PR, espera o
CI, pede uma revisão independente, corrige e faz o merge. Um único binário
controla os dois harnesses, com o mesmo estado e as mesmas travas.

```sh
autopilot install          # escolhe Claude Code, Codex ou ambos
autopilot doctor           # confere o que falta
```

Depois, dentro do projeto, use `/autopilot --dry-run` no Claude Code ou
`$autopilot --dry-run` no Codex para simular a fila.

> Uma execução real cria commits, publica PRs e pode fazer merge. Comece com
> `--issue N --needs-review`, que para antes do merge.

## Requisitos

- `git`
- [`gh`](https://cli.github.com) autenticado
- Claude Code ou Codex

Rust, Python e jq não são necessários para usar o binário de Linux ou Windows.
No macOS, compilar exige Rust 1.85 ou mais novo, além das Xcode Command Line
Tools: veja [instalação](docs/instalacao.md#macos-compilar-a-partir-do-código).

| Sistema | Arquitetura | Situação |
|---|---|---|
| macOS | Apple Silicon e Intel | suportado, compilado a partir do código (Rust 1.85+) |
| Linux (glibc 2.35 ou mais nova) | x86_64 e ARM64 | suportado, binário na release |
| Windows | x86_64 | experimental, binário na release, veja as [limitações](docs/uso.md#windows) |

## Documentação

- [Instalação, atualização e remoção](docs/instalacao.md)
- [Uso, retomada e configuração](docs/uso.md)
- [Migração do dotfiles-claude-code e proveniência](docs/migracao.md)
- [Como contribuir](CONTRIBUTING.md) e [segurança](SECURITY.md)

## Compilar

```sh
cargo build --release      # target/release/autopilot
```

Licença [MIT](LICENSE).
