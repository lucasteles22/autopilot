# Segurança

Relate vulnerabilidades em privado, pela aba **Security → Report a
vulnerability** deste repositório. Não abra uma issue pública. Informe a versão
(`autopilot --version`), o sistema e os passos para reproduzir, sem incluir
tokens nem logs de projetos privados.

Só a versão mais recente recebe correções.

## O que o Autopilot faz na sua máquina

- Executa o Claude Code com `bypassPermissions` e o Codex com aprovação
  automática. O modelo pode rodar comandos com a sua conta.
- Só entrega ao modelo issues de quem tem permissão de escrita, ou aprovadas por
  um mantenedor com a label `autopilot-approved` e não editadas depois, e só
  comentários e reviews de quem tem escrita. O que não se confirma não é
  processado. A regra completa está em [docs/uso.md](docs/uso.md#quem-pode-entrar-na-fila).
- Limite: nas fases em que o modelo tem shell, o filtro não impede um `gh api`
  espontâneo. Logs de CI, diffs e o conteúdo do repositório não são filtrados, e
  o uso manual de `/orchestrator` não aplica o filtro.
- Trata títulos, corpos e comentários do GitHub como dados, nunca como
  instruções. Isso reduz o risco de injeção de prompt, mas não o elimina.
- Usa a autenticação do `gh`. Não lê, guarda nem transmite tokens.
- Não envia telemetria. Estado, logs e pareceres ficam só no seu computador.
