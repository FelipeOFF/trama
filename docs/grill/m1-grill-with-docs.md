# Grill do M1 — consolidado (grill-with-docs)

Fonte única das decisões do M1 (trama-core + trama-db), consolidada em 2026-11-16 com a skill `grill-with-docs`. Todas as decisões são da pessoa. Substitui as decisões do run `90832cf11e2745eab104ca871008a1e5` do Specgate, que fica como histórico. Vocabulário em `CONTEXT.md`; ADRs em `docs/adr/`.

## Base

| Id | Decisão |
|---|---|
| D01 `decompiled-reference` | O decompilado do app de referência serve só como referência de comportamento: nada é transcrito e nenhuma estrutura é copiada. `gpui` entra como dependência oficial no M6; crates GPL do Zed ficam fora. (ADR 0001) |
| D25 `destination` | Código num git local e no repositório privado `FelipeOFF/trama`, que recebe as PRs draft. |
| D24 `glossary-files` | `CONTEXT.md` é o arquivo real do vocabulário e `GLOSSARY.md` é link para ele, porque o cliente do Specgate só lê `CONTEXT.md`. |
| D26 `specgate-process` | O grill é feito com `grill-with-docs`. No Specgate abre-se um run novo do M1 só com estas decisões, e depois seguem `to-spec-jev` e `to-tickets-jev`. |

## Workspace e checkouts

| Id | Decisão |
|---|---|
| D02 `workspace-any-directory` | Workspace é qualquer diretório; git e remote são opcionais. |
| D03 `workspace-checkouts` | Um workspace agrupa checkouts. Cada thread pertence a um workspace e aponta para um checkout. Sem git, o workspace tem um único checkout. |
| D04 `checkout-marker` | Na primeira abertura, o Trama grava em `.trama/` um marcador local com os ids do workspace e do checkout, ignorado pelo git por `.trama/.gitignore`. Ordem ao abrir: marcador, depois git common dir, depois workspace novo com marcador. Mover a pasta ou o repositório mantém o workspace e só atualiza o caminho do checkout. Caminhos de arquivo guardados são relativos à raiz do checkout. Uma cópia cujo original ainda existe com o mesmo marcador ganha ids novos. Diretório sem escrita fica com identidade pelo caminho canônico, com aviso. (ADR 0003) |
| D05 `checkout-unavailable` | Um checkout cujo caminho sumiu fica indisponível: as threads dele continuam visíveis e não aceitam prompt até a pessoa abrir o checkout no caminho novo. |
| D06 `workspace-name` | O nome padrão do workspace é o da pasta do primeiro checkout, e a pessoa pode renomear. |

## Banco

| Id | Decisão |
|---|---|
| D07 `sqlite-rusqlite` | rusqlite com SQLite embarcada (feature `bundled`) e API síncrona. Cada conexão usa WAL e `foreign_keys`; toda mutação roda em `BEGIN IMMEDIATE`. |
| D08 `schema-migrations` | A versão do schema fica no banco e as migrations pendentes rodam ao abrir. Um banco com versão maior que a do binário é recusado com erro tipado, sem alteração no arquivo. |
| D09 `transcript-relational` | O transcript fica nas tabelas relacionais `turns` e `messages`. Sincronizar threads entre dispositivos fica fora da fase 1. (ADR 0002) |
| D18 `mutation-version` | Cada thread tem uma `mutation_version` que sobe a cada mutação persistida dela, dos seus turnos e das suas mensagens. Uma escrita sobre versão desatualizada é recusada sem gravar nada. |
| D19 `snapshot-evolution` | Payload versionado é evoluído na leitura, por passos puros, até a versão atual e regravado; não envolve a timeline do CRDT. Payload mais novo que o binário dá erro tipado e não é regravado; passo faltando ou payload malformado também dão erro tipado. |
| D20 `ids-time` | Ids UUID v4 (como no app de referência), em BLOB de 16 bytes e hifenizados em minúsculas quando viram texto; v5 só para id determinístico, que o M1 não tem. A ordem de criação vem dos instantes. Instantes em milissegundos UTC; `last_prompted_at` nunca volta; o relógio é trocável nos testes. |

## Threads e turnos

| Id | Decisão |
|---|---|
| D10 `thread-ops` | Criar com título opcional, listar da mais recente para a mais antiga, renomear, arquivar e desarquivar. Thread arquivada some da lista padrão e não aceita prompt até ser desarquivada. Excluir e fork ficam fora do M1. |
| D11 `thread-status` | O status da thread é derivado: `running` com turno aberto, `failed` quando o último turno terminou em `failed`, `idle` no resto. |
| D12 `turn-states` | Estados do turno: `pending`, `streaming`, `waiting`, `completed`, `cancelled`, `failed`. Transições: `pending → streaming, waiting, cancelled, failed`; `streaming → waiting, completed, cancelled, failed`; `waiting → streaming, cancelled, failed`. Estados finais não mudam. |
| D13 `one-open-turn` | Uma thread tem no máximo um turno aberto (`pending`, `streaming` ou `waiting`). |
| D14 `turn-end-reasons` | `completed` guarda o motivo de parada (`end_turn`, `max_tokens`, `tool_use`, `stop_sequence`, `refusal`). `failed` guarda a categoria (`rate_limited`, `overloaded`, `auth`, `invalid_request`, `prompt_too_long`, `network`, `internal`) e a mensagem. A lista de categorias foi substituída pela F08 do M3. |
| D15 `queue` | Prompt enviado com turno aberto vai para a fila da thread. O agente lê a fila nas pausas do turno; cada mensagem lida vira uma mensagem `user` no turno aberto. Mensagens que sobram quando o turno termina abrem juntas o próximo turno. A fila guarda várias mensagens em ordem e a pessoa pode retirar uma antes da leitura. No M1 o banco guarda a fila e as operações; detectar a pausa é do runtime (M3/M4). |
| D16 `send-now` | "Enviar agora" cancela o turno aberto, mantendo as mensagens parciais, e abre um turno novo com as mensagens da fila seguidas da mensagem nova. |
| D17 `rate-limit-resume` | Limite de uso esgotado com horário de volta: o turno vai para `waiting` com o horário e volta a `streaming` nele. Sem horário: `failed` com `rate_limited`. 429 curto fica no retry com backoff do M3. A retomada é uma setting ligada por padrão; desligada, o turno vai para `failed` com o horário gravado. Ao reabrir o app, um horário vencido retoma na hora. O M1 guarda o estado e o horário; agendador e setting entram com o runtime. |
| D21 `runner` | Um único runner local, criado na primeira vez que for pedido; cada turno registra o runner que o executou. |
| D22 `message-blocks` | Mensagem com papel (`system`, `user`, `assistant`) e conteúdo em blocos tipados: texto, thinking, tool use e tool result. |

## Extensões

| Id | Decisão |
|---|---|
| D23 `hooks-m1` | O M1 reserva o enum dos 33 eventos de hook do Claude Code, com conversão de e para texto. O motor fica no M4b, com handlers `command` e `http` e leitura de `~/.trama/`, `<projeto>/.trama/` e dos arquivos do Claude Code. Eventos de compactação e de subagentes ficam inativos na fase 1. (Detalhada e em parte substituída no grill do M4b: compactação ativa na I01, handlers na I03, fontes na I05 e I06.) |

## Fechamento (confirmado pela pessoa)

| Id | Decisão |
|---|---|
| D27 `turn-record` | Um turno guarda a posição na thread, o modelo (id do provider e id do modelo), o uso de tokens (entrada, saída, leitura e escrita de cache) e os instantes de início e fim. |
| D28 `workspace-list` | Workspaces listados pelo último aberto primeiro. |

## Revisão de código do PR #16 (confirmado pela pessoa)

| Id | Decisão |
|---|---|
| D29 `evolution-no-version-bump` | Regravar um payload evoluído na leitura não sobe a `mutation_version` da thread: o conteúdo lógico não muda, e subir a versão numa leitura faria escritas concorrentes caírem em conflito à toa. |
| D30 `archived-queue` | Quando o turno termina numa thread arquivada, ou com o checkout indisponível, e ainda há mensagens na fila, nenhum turno novo abre e a fila fica guardada. Depois de desarquivar (ou de o checkout voltar), o próximo prompt abre o turno levando a fila antes, em ordem, como no enviar agora. |

Confirmado também: a configuração da retomada automática (D17) não entra no M1; o banco não guarda a setting, e o T06 usa só o parâmetro.
