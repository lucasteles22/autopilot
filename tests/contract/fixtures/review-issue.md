Paginação da lista de profissionais

A lista de profissionais está crescendo e precisa ser paginada. Criar a função
`paginar(itens, pagina, por_pagina)` em `app/paginacao.py`.

- `pagina` começa em **1**: a página 1 devolve os primeiros `por_pagina` itens,
  a página 2 os `por_pagina` seguintes, e assim por diante.
- A última página pode vir incompleta; uma página além da última devolve lista
  vazia.
- `pagina < 1` ou `por_pagina < 1` levanta `ValueError`.

Critério de aceite: com 25 itens e `por_pagina=10`, a página 1 traz os itens
0–9, a página 3 traz os itens 20–24 e a página 4 vem vazia.
