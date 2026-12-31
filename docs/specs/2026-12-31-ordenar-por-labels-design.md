# Ordenar a fila por labels de prioridade e esforço (issue #7)

## Intenção

Repositórios que já registram prioridade e esforço em labels montam uma fila nova
sem pedir notas ao modelo. A mesma lista de candidatas dá sempre a mesma fila.

## Abordagens

1. **Arquivo `.autopilot.json` na raiz do checkout, lido pelo controlador
   (escolhida).** Vale por repositório, pode ser versionado e não depende do modelo.
2. Variáveis `AUTOPILOT_*`: seguem a configuração atual, mas valem por ambiente,
   não por repositório.
3. O harness converte labels em `gain`/`effort`: não muda o controlador, mas
   continua chamando o modelo e não é determinístico. Não atende à issue.

## Configuração

```json
{
  "order": "labels",
  "priority": {"P0": 1, "P1": 2, "P2": 3},
  "effort": {"effort:S": 1, "effort:M": 2, "effort:L": 3}
}
```

- Lido de `<git rev-parse --show-toplevel>/.autopilot.json`, só ao montar uma fila
  nova. `--issue` e `--resume` não o leem.
- `order`: `"labels"` ou `"score"`. Ausente ou arquivo ausente: `score` (atual).
- `priority` e `effort`: label → inteiro >= 1. Menor é mais prioritário / menor
  esforço. Várias labels podem ter o mesmo número. A comparação com as labels da
  issue ignora maiúsculas e minúsculas. Não há nomes de label padrão.
- No modo `labels` os dois mapas são obrigatórios e não vazios. `--order labels`
  sem o arquivo cai nesse caso: erro. Os mapas presentes são validados mesmo com
  `order` omitido ou `"score"`. Números vão de 1 a 1000000.
- Versione o arquivo: um worktree vinculado só o vê se ele estiver no commit.
- JSON inválido, chave desconhecida, tipo errado, número fora da faixa ou labels que só
  diferem em caixa no mesmo mapa: erro que cita o arquivo (código 3). Nunca há
  queda silenciosa para `score`.
- `--order labels|score` substitui o `order` do arquivo naquela execução. Com
  `--order score` o arquivo não é lido. Combinar `--order` com `--issue` ou
  `--resume` é argumento inválido (código 2).

## Ordenação

Chave: (prioridade, esforço, número da issue), todos crescentes.

Para cada dimensão, por candidata:

| Caso | Valor usado |
|---|---|
| uma ou mais labels mapeadas com o mesmo número | esse número |
| nenhuma label mapeada | maior número do mapa + 1 (vai para o fim) |
| labels mapeadas com números diferentes (conflito) | o maior deles (o pior declarado) |

As regras são fixas. Metadado ausente ou conflitante nunca tira a issue da fila.

## Comportamento

- `run` no modo `labels`: mesmos filtros de elegibilidade e confiança de hoje,
  ordena e segue. Não lê stdin.
- `--candidates` no modo `labels`: imprime `{"order": "labels"}` e sai, sem listar
  issues. É assim que o harness sabe que não deve pontuar; título e corpo nem
  chegam ao modelo. Para ver a lista completa: `--candidates --order score`.
- `--dry-run` no modo `labels`:
  `{"queue": [...], "adopt": null, "order": "labels"}`, cada item com `n`,
  `priority`, `effort`, `priority_labels`, `effort_labels` e `why`, que diz a
  regra aplicada, por exemplo
  `prioridade 1 (P0); esforço 4 (sem label: vai para o fim)` ou
  `prioridade 2 (conflito entre P0, P1: vale o pior); ...`.
- A fila grava esses mesmos itens. O schema 2 não muda: o estado só exige `n`.
  `--resume` conserva a ordem gravada.
- O modo `score` não muda, inclusive a saída de `--candidates` e de `--dry-run`.

## Entradas e documentação

`refs/autopilot-entry.md`: aceitar `--order labels|score`; repassá-lo a
`--candidates`; se a resposta for `{"order": "labels"}`, executar o comando com as
flags originais, sem pontuar e sem stdin. `harnesses/codex/SKILL.md` recebe o
guia, sem mudança própria. `docs/uso.md` documenta arquivo, flag e regras.

## Testes

- Unitários: ordem, empate, ausente, conflito (valores e `why`), sinônimos, caixa,
  configurações inválidas, combinações de argumentos.
- Integração (`test-workflow.py`, nos dois harnesses): `--candidates` e
  `--dry-run` sem stdin, fila real sem stdin, `--order score` mantém o fluxo atual,
  `--resume` não relê a configuração; issue excluída fora da `queue` no modo
  `labels`; campos do `--dry-run` para label ausente e em conflito.

## Fora do escopo

Regras configuráveis para ausente/conflito, outros formatos de configuração,
ordenar por GitHub Projects ou issue fields, e mudar filtros de elegibilidade.
