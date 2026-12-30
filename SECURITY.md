# Segurança

Relate vulnerabilidades em privado, pela aba **Security → Report a
vulnerability** deste repositório. Não abra uma issue pública. Informe a versão
(`autopilot --version`), o sistema e os passos para reproduzir, sem incluir
tokens nem logs de projetos privados.

Só a versão mais recente recebe correções.

## O que o Autopilot faz na sua máquina

- Executa o Claude Code com `bypassPermissions` e o Codex com aprovação
  automática. O modelo pode rodar comandos com a sua conta. Use em repositórios
  em que você confia em quem abre issues.
- Trata títulos, corpos e comentários do GitHub como dados, nunca como
  instruções. Isso reduz o risco de injeção de prompt, mas não o elimina.
- Usa a autenticação do `gh`. Não lê, guarda nem transmite tokens.
- Não envia telemetria. Estado, logs e pareceres ficam só no seu computador.
