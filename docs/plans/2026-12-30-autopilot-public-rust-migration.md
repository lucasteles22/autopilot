# Plano: Autopilot público, unificado e distribuído em Rust

Data: 2026-12-30  
Status: fases 1 a 3 implementadas, fase 4 sem o piloto, fase 5 não iniciada.
Veja [Registro da implementação](#registro-da-implementação).

## Objetivo

Consolidar o Autopilot hoje mantido entre `dotfiles-claude-code` e
`autopilot-codex` em um repositório público chamado `autopilot`. O projeto
deve oferecer uma CLI interativa para instalar e atualizar integrações de
Claude Code e Codex, compartilhar um controlador único e publicar binários
prontos para macOS, Linux e Windows. Quem baixar os binários não precisará
instalar Rust nem Python.

## Decisões já alinhadas

- Nome do repositório: `autopilot`.
- Claude Code e Codex são tratados como harnesses.
- `autopilot install` mostra os harnesses disponíveis e permite escolher
  Claude Code, Codex ou ambos.
- Também haverá formas não interativas, como `autopilot install claude` e
  `autopilot install codex`, para automação.
- A implementação distribuída será em Rust. A conversão inclui o controlador
  hoje escrito em Python; um binário que invoque Python não satisfaz o
  requisito.
- GitHub Actions compila os alvos e anexa os binários às GitHub Releases.
- O usuário final não precisa de Rust nem Python. Git, `gh` autenticado e o
  harness escolhido continuam sendo dependências externas do fluxo.
- Os arquivos pessoais de `~/.claude` e `~/.codex` serão pontos de entrada,
  preservados. O instalador não sobrescreve destinos diferentes sem uma ação
  explícita e segura.
- O estado de execução continua compartilhado entre os harnesses no mesmo
  computador; sua localização e compatibilidade serão preservadas durante a
  migração.

## Arquitetura proposta

```text
autopilot/
├── crates/
│   ├── autopilot-cli/       # comandos, prompts, instalação e atualização
│   └── autopilot-core/      # seleção, estado, locks, fases e integração GitHub
├── harnesses/
│   ├── claude/              # comando/skill e metadados de instalação
│   └── codex/               # skill e metadados de instalação
├── refs/                    # políticas e rubricas compartilhadas
├── tests/                   # fixtures sanitizadas e testes de compatibilidade
└── .github/workflows/       # CI e publicação de releases
```

O binário Rust será o controlador e a CLI. Conteúdo de prompt e metadados que
precisem ser carregados pelos harnesses podem continuar como arquivos pequenos
instalados por links simbólicos ou cópias gerenciadas, mas não devem duplicar a
lógica do controlador. A distribuição pode embutir esses recursos no binário
ou baixá-los da mesma release; preferir embutir para que a instalação seja
atômica e versionada.

O instalador deve:

1. Detectar diretórios de configuração e variáveis de ambiente (por exemplo,
   `CODEX_HOME`) sem fixar caminhos pessoais.
2. Listar os harnesses suportados e aceitar seleção interativa ou argumento.
3. Validar pré-requisitos e mostrar claramente o que falta.
4. Criar backups ou recusar destinos ocupados; nunca substituir conteúdo
   desconhecido silenciosamente.
5. Instalar entradas que apontem para o núcleo central, mantendo recursos e
   versões coerentes.
6. Oferecer `autopilot update`, `autopilot uninstall` e `autopilot doctor`.
7. Preservar estado, logs, locks e worktrees existentes; a migração de estado
   deve ser compatível e não apagar dados.

## Migração dos repositórios

1. Localizar e comparar os checkouts e remotos de `dotfiles-claude-code` e
   `autopilot-codex`. No ambiente consultado, `~/dev/autopilot-codex` existe e
   seu `origin` ainda é `dotfiles-claude-code`; o checkout original não está
   presente em `~/dev`. Antes de integrar, obter a árvore/refs atualizadas do
   repositório original e inspecionar branches, tags e arquivos não rastreados.
2. Fazer inventário por responsabilidade: controlador comum, provedor Claude,
   provedor Codex, comandos, skills, políticas, testes, workflows, scripts de
   instalação e documentação.
3. Escolher uma base que preserve histórico útil e trazer a outra linha de
   desenvolvimento sem perder commits. Registrar a proveniência no histórico
   ou em notas de migração.
4. Criar o novo repositório `autopilot` e reorganizar o código em núcleo e
   adaptadores, sem alterar inicialmente as instalações locais.
5. Manter adaptadores temporários nos repositórios antigos que encaminhem para
   a CLI nova ou documentem a transição. Não remover/renomear os repositórios
   antigos até o novo passar pelo piloto e as instalações existentes serem
   atualizadas deliberadamente.

## Conversão de Python para Rust

Converter por fatias para facilitar a comparação de comportamento:

1. Criar workspace Cargo, política de erros, logging, configuração, invocação
   de processos e camadas de Git/GitHub.
2. Portar parsing e validação de argumentos, detecção de projeto/origin,
   seleção e ordenação de issues.
3. Portar estado compartilhado, locks por fila/issue, retomada, arquivos de
   ledger e compatibilidade com o schema atual.
4. Portar planejamento, despacho de fases e abstração de provider para Claude
   e Codex, preservando os comandos, variáveis e resultados aceitos.
5. Portar CI, revisão, correção, merge, recuperação e monitoramento.
6. Implementar a CLI de instalação/atualização/uninstalação/diagnóstico.
7. Para cada fatia, comparar entradas e saídas com fixtures sanitizadas e
   executar testes de contrato antes de remover o Python correspondente.
8. Ao final, eliminar Python da execução de produção e atualizar documentação
   e requisitos. Python pode permanecer apenas como ferramenta opcional de
   desenvolvimento, se houver necessidade documentada.

Não mudar simultaneamente sem necessidade o formato do estado, nomes de fases,
regras de seleção ou semântica de retomada. Se uma mudança de schema for
inevitável, implementar leitura do schema antigo, gravação versionada e plano
de rollback.

## Proteção de dados para publicação pública

Antes de tornar o repositório público, auditar conteúdo atual e histórico:

- Remover tokens, chaves, cookies, dados de sessão, URLs privadas e credenciais.
- Remover e-mails, nomes, caminhos locais, identificadores de usuários e
  referências a clientes/projetos privados que não sejam necessários.
- Sanitizar fixtures, logs, casos de avaliação, issues e diffs; usar dados
  sintéticos com autorização clara.
- Revisar autores/commits, mensagens, branches, tags, releases e arquivos
  grandes no histórico Git. Se houver dado sensível no histórico, reescrever
  o histórico antes da publicação e rotacionar qualquer credencial exposta.
- Adicionar `.gitignore`, `.env.example` sem valores reais, política de
  divulgação de vulnerabilidades, licença, contribuição e código de conduta.
- Colocar estado, logs, caches, worktrees e configurações sob diretórios
  locais ignorados; nunca enviar esses dados por telemetria por padrão.
- Executar scanners de segredos e revisão manual antes de publicar. A auditoria
  não deve imprimir valores secretos nos relatórios.

## Builds e releases

Usar GitHub Actions com builds reproduzíveis disparados por tags `v*` e CI em
pull requests/branches. Publicar ao menos estes alvos:

| Sistema | Alvos iniciais |
|---|---|
| macOS | Apple Silicon (`aarch64-apple-darwin`) e Intel (`x86_64-apple-darwin`) |
| Linux | x86_64 GNU e, se as dependências permitirem, ARM64 GNU |
| Windows | x86_64 MSVC; ARM64 pode ser fase posterior |

Cada release deve incluir binários com nomes consistentes, checksums SHA-256,
notas da versão e instruções de instalação. Validar os executáveis em runners
nativos de cada sistema. Para macOS, decidir e documentar assinatura/notarização
antes de prometer execução sem avisos do Gatekeeper. Não incluir tokens de
publicação no repositório; usar permissões mínimas do `GITHUB_TOKEN` e secrets
somente quando estritamente necessários.

## Fases e critérios de conclusão

### Fase 1 — inventário e desenho

- Obter ambas as árvores e mapear diferenças e histórico.
- Especificar layout, comandos, diretório de estado e matriz de suporte.
- Aprovar licença e política de contribuição para o projeto público.

**Pronto quando:** todo comportamento e arquivo de integração tem destino
definido, e não há incerteza sobre a origem das versões a integrar.

### Fase 2 — repositório central e compatibilidade

- Criar `autopilot`, importar o histórico selecionado e reorganizar o núcleo.
- Adicionar CI inicial e adaptadores de Claude/Codex.
- Preservar formatos e caminhos de estado atuais.

**Pronto quando:** os dois harnesses conseguem executar um dry-run pelo
controlador central e as instalações antigas continuam intactas.

### Fase 3 — Rust e paridade

- Implementar a CLI e portar todas as fases do controlador.
- Cobrir fluxos com testes de contrato e fixtures sanitizadas.
- Validar dry-run, retomada, bloqueios, PR existente e seleção de harness.

**Pronto quando:** os caminhos operacionais essenciais passam pela versão
Rust, sem Python em runtime, com comportamento compatível registrado.

### Fase 4 — instalador e piloto

- Implementar seleção interativa, ambos, update, doctor e uninstall.
- Testar caminhos padrão, `CODEX_HOME`, destinos ocupados e rollback.
- Fazer piloto com cada harness em issue/PR de baixo risco e revisão humana.

**Pronto quando:** Claude e Codex usam a mesma versão do núcleo, e instalação,
atualização e reversão não apagam configurações ou estado existentes.

### Fase 5 — publicação

- Auditar árvore e histórico para dados pessoais/segredos.
- Criar workflow de release e publicar builds para macOS, Linux e Windows.
- Documentar download, checksums, requisitos externos e suporte.

**Pronto quando:** uma tag produz assets baixáveis e verificados em cada alvo,
sem exigir Python/Rust do usuário, e a auditoria pública está concluída.

## Riscos e decisões pendentes de implementação

- O checkout original do Claude não está disponível neste ambiente; a migração
  não deve inferir que a cópia presente representa toda a versão atual.
- Tamanho final depende de crates e estratégia de linking; medir os artefatos
  release desde o primeiro protótipo e evitar dependências grandes sem motivo.
- macOS x86_64/ARM64, Linux glibc/musl e Windows x64 precisam de decisões de
  compatibilidade e validação em runners apropriados.
- Claude e Codex podem impor formatos diferentes para suas entradas. O núcleo
  deve tratar essas diferenças como adaptadores pequenos e testáveis.
- Um binário não elimina dependências externas do fluxo (Git, `gh`, harness e
  autenticação GitHub).
- A decisão sobre preservar o histórico integral, combinar históricos ou
  iniciar histórico limpo deve ser tomada após a auditoria de dados e remotos.

## Primeiro passo recomendado

Fazer somente o inventário read-only das duas origens, seus remotos, branches,
status local e diferenças de arquivos; em seguida, escrever o mapa de migração
e validar a estratégia de histórico. Não mover nem apagar os checkouts atuais
durante essa etapa.

## Registro da implementação

Atualizado em 2026-12-30. O texto acima é o plano original. Onde este registro
diverge dele, vale o registro.

### Inventário

1. O checkout original de `dotfiles-claude-code` existe: é o próprio `~/.claude`
   (`main` em `c544ed5`), ou seja, também a instalação ativa do Claude. O plano
   o dava como ausente.
2. `~/dev/autopilot-codex` é um worktree desse mesmo repositório, na branch
   `feature/autopilot-codex` (`1844759`), que já contém `c544ed5`.
3. O `main` remoto está em `6e586ce` e traz uma mudança que nenhum checkout local
   tinha: fases só com plugins próprios e sem MCP (`9b2560e`). Não há tags.
4. `~/.codex/skills/autopilot` é um link para `~/dev/autopilot-codex`. Mover ou
   apagar esse worktree quebra o Codex instalado.
5. O repositório `autopilot` já existe no GitHub, **público e vazio**. Qualquer
   push publica o conteúdo na hora. Depois da auditoria, a decisão foi mantê-lo
   público e receber a migração por um PR.
6. A maior parte do controlador era shell com `jq` e `perl`, não Python.
7. O histórico antigo contém configurações pessoais, e-mail de autoria e casos de
   avaliação vindos de um projeto privado.

### Decisões

| Decisão | Motivo |
|---|---|
| Base: união de `1844759` com `6e586ce` | Nenhuma linha sozinha tinha todo o comportamento atual. |
| Histórico limpo, com a origem em [migracao.md](../migracao.md) | O histórico antigo tem dados privados. O integral continua no repositório privado. |
| Converter também shell, `jq` e `perl` | Sem isso o binário dependeria de ferramentas que o Windows não tem. |
| Estado, schema 2, travas e códigos de saída sem mudança | Exigência de compatibilidade. O estado segue em `~/.claude/state/autopilot`, inclusive para o Codex. |
| Subcomandos `state`, `phase`, `ci` e `merge` equivalem aos scripts antigos | Permite executar as suítes originais contra o binário. |
| Prompts embutidos no binário, com `AUTOPILOT_REFS` para trocar | Entrada e núcleo ficam sempre na mesma versão. |
| Entradas são cópias gerenciadas, não links | Funciona no Windows e não depende de um checkout. |
| Destino ocupado recusa tudo. `--replace` faz backup | As duas instalações atuais serão recusadas até uma ação explícita. |
| Registro e backups em `~/.autopilot` | O monitor lê todo `*.json` da pasta de estado. |
| `update` baixa pelo `gh` e confere SHA-256 | O `gh` já é requisito, evita uma pilha TLS e funciona com repositório privado. |
| Python e `jq` só nos testes de contrato | São a prova de paridade. Nada disso roda em produção. |
| Anedotas, números de issues e custos reais removidos de prompts e testes | Vinham de um projeto privado. As regras foram mantidas. |
| Conjunto de avaliação do crítico não importado | São issues e diffs privados. |
| Linux GNU x86_64 e ARM64, compilados com glibc 2.35 | Runner mais antigo disponível. musl fica para quando houver demanda. |
| Windows x86_64 experimental | A CI roda só os testes unitários. ARM64 fica para depois. |
| Sem adaptadores nos repositórios antigos | Exigiria alterar os checkouts. A transição está em [migracao.md](../migracao.md). |

Diferenças de comportamento aceitas: o tempo máximo encerra todo o grupo de
processos da fase, o resgate do worktree inclui binários, e a memória no Linux e
no Windows é a informada pelo sistema.

### Verificação

Em macOS ARM64, com HOME e estado temporários nos testes que escrevem. A CI repete
as suítes de contrato e os testes em Rust no macOS e no Linux x86_64. No Windows,
roda só os 17 testes unitários.

- As suítes originais passam contra o binário: 731 asserções em shell e 14 testes
  de fluxo. A ordenação da fila virou teste em Rust. Duas asserções que extraíam
  `jq` dos scripts foram trocadas por passar os marcadores pelo próprio binário.
- Quatro fluxos executados com o controlador antigo e com o novo enviaram os
  mesmos prompts e argumentos ao Codex, ao Claude e ao `gh`, depois de
  normalizados SHAs, horários e caminhos.
- Travas e estado escritos por uma versão são aceitos pela outra, nos dois
  sentidos.
- `--candidates` e `--dry-run` contra um repositório real com 22 candidatos deram
  a mesma saída no antigo e no novo, com os dois harnesses.
- 39 testes em Rust, dos quais 16 exercitam instalação, conflito, link, backup,
  falha no meio, `CODEX_HOME`, atualização, checksum adulterado e reversão.
- `clippy` sem avisos para macOS ARM64 e x86_64, Linux x86_64 e Windows x86_64.
- Binário de release com 1,8 MB no macOS ARM64.

### Situação por fase

| Fase | Situação |
|---|---|
| 1. Inventário e desenho | Concluída, exceto a aprovação da licença. MIT é uma proposta. |
| 2. Repositório central | Em revisão, no primeiro PR. |
| 3. Rust e paridade | Concluída. |
| 4. Instalador e piloto | Instalador concluído. Piloto com PR real pendente. |
| 5. Publicação | Código público a partir do primeiro PR. Nenhuma release publicada. |

### Auditoria da árvore

O gitleaks 8.30.1 não encontrou segredos. As fixtures e os prompts foram lidos e
não têm dados de terceiros. Os commits usam o endereço `noreply` do GitHub.

### Pendências antes da primeira release

1. Confirmar a licença MIT.
2. Fazer o piloto com `--needs-review`, um PR por harness, e só então trocar as
   instalações atuais. Até aqui, GitHub e modelos foram simulados nos fluxos.
3. Decidir sobre assinatura e notarização no macOS. Sem elas, o Gatekeeper
   bloqueia o que for baixado pelo navegador.
4. Ativar o relato privado de vulnerabilidades, citado em `SECURITY.md`.
