# Issue #101 — Adicionar campo `telefone` ao cadastro de profissional

O formulário de cadastro coleta nome e e-mail. Precisamos também do telefone,
obrigatório, validado como número brasileiro (10 ou 11 dígitos), exibido na
página de perfil.

Critério de aceite: cadastrar sem telefone falha com mensagem de erro; cadastrar
com telefone válido persiste e exibe o número no perfil.
