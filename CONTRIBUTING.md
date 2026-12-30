# Como contribuir

Abra uma issue antes de mudanças grandes. Para rodar tudo o que o CI roda:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
tests/contract/run-all.sh     # precisa de git, jq e Python 3
```

As suítes em `tests/contract` vieram do controlador original em shell e Python.
Elas chamam o binário e definem o comportamento compatível: códigos de saída,
formato do estado, travas e linhas JSON. Python e jq são usados só ali.

Regras do projeto:

- Mudança de fluxo precisa passar nos dois harnesses, em `test-workflow.py`.
- O estado é compartilhado com versões antigas. Não mude o schema, os nomes de
  fases ou o formato das travas sem leitura do formato anterior.
- Prompts e rubricas ficam em `refs/` e `harnesses/` e são embutidos no binário.
- Fixtures só com dados sintéticos. Nunca inclua logs, issues ou diffs reais.

Ao contribuir, você concorda em licenciar a contribuição sob a licença do projeto
e em seguir o [código de conduta](CODE_OF_CONDUCT.md).
