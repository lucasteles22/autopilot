# Versões de teste (rc) no release e no `update` (issue #2)

## Intenção

Publicar `v0.1.0-rc.1` para validar os cinco builds antes da `v0.1.0`, sem que a
versão de teste chegue a quem roda `autopilot update`.

## Abordagens para comparar versões

1. **Crate `semver`** (escolhida): `Version::parse` e `cmp_precedence` já
   implementam a precedência do SemVer. Custa uma dependência pequena.
2. Comparador próprio em `update.rs`: sem dependência, mas reimplementa as
   regras de identificadores numéricos e alfanuméricos.

## Mudanças

### `.github/workflows/release.yml`

- Novo job inicial `version`: faz checkout, lê a versão em
  `[workspace.package]` do `Cargo.toml` (sem compilar) e falha se a tag não for
  `v<versão>`, com mensagem que mostra a tag e a versão. `ci` passa a ter
  `needs: version`; `build` já depende de `ci`, então nada compila antes.
- `publish`: passa `--prerelease` ao `gh release create` quando a tag, sem os
  metadados de build (`+...`), contém `-`. Sem sufixo, release normal.

### `crates/autopilot-cli/src/update.rs`

- `version()` passa a devolver `semver::Version` (aceita `X.Y.Z` e pré-release,
  com ou sem `v`). `1.2` e `latest` continuam recusados.
- A decisão "há o que instalar?" vira uma função pura, `offers(current, latest,
  explicit)`: falso se a precedência for igual; sem `--version`, só verdadeiro
  se `latest` for maior; com `--version`, verdadeiro para qualquer diferença
  (mantém o downgrade explícito).
- Sem `--version`, a release continua vindo de `gh release view`, que devolve a
  "Latest" do GitHub e nunca uma pré-release. Quem garante isso é o
  `--prerelease` da publicação. Antes, o `update` também recusava uma tag com
  sufixo; essa segunda barreira deixa de existir, e uma rc publicada à mão sem
  `--prerelease` seria oferecida a todos.

### Versão

`Cargo.toml` e `Cargo.lock` em `0.1.0-rc.1`. O `Cargo.lock` também ganha
`semver`.

### Documentação

Uma frase em `docs/instalacao.md` (que também é usado nas notas da release):
`autopilot update` só oferece versões estáveis; para uma versão de teste,
informe a tag em `update --version` ou em `gh release download <tag>`.

Enquanto só existirem releases rc, não há "Latest" e `autopilot update` sem
`--version` termina com o erro do `gh`. É o esperado.

## Testes

- Unidade: ordem `0.1.0-rc.1 < 0.1.0-rc.2 < 0.1.0-rc.10 < 0.1.0`; `offers` de
  rc para estável (com e sem `--version`), sem downgrade implícito.
- "Sem `--version` ignora pré-releases" se apoia no `gh release view`, sem
  cobertura automatizada.
- Integração existente (`tests/install.rs`) passa a exercitar `update` num
  binário `0.1.0-rc.1`; acrescentar o caso `update --version` de uma rc,
  com uma versão que o pacote nunca terá (`v98.0.0-rc.2`) e o `gh` falso
  respondendo a tag pedida. Os testes de unidade usam versões
  literais, para não dependerem da versão atual do pacote.
- Os trechos de shell do workflow são executados localmente com tags certas e
  erradas (`v0.1.0-rc.1` passa como pré-release; `v0.1.0-rc1` falha na
  conferência; `v0.1.0`, com o `Cargo.toml` em `0.1.0`, passa como release
  normal); o workflow em si só roda numa tag real.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
  e `tests/contract/run-all.sh`.

## Fora do escopo

Criar tag ou release; assinatura para macOS.
