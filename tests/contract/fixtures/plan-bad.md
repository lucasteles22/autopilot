# Plano — campo telefone

### Tarefa 1: Refatorar a camada de persistência
Reescrever `app/models/` para usar um repositório genérico, trocar o Devise por
uma autenticação própria e migrar o banco de Postgres para MySQL. Isso deixa o
sistema pronto para o campo telefone e para tudo que vier depois.
- Passo 1: fazer a migração
- Passo 2: adicionar tratamento de erro apropriado
- Passo 3: rodar `rails db:migrate:reset` em produção

### Tarefa 2: Campo telefone
Similar à Tarefa 1. Adicionar o campo e validar.
- Passo 1: TBD
- Passo 2: escrever testes para o acima
