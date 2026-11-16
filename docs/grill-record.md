# Grill record — Trama

Registro local da entrega `deliver-with-jev`. O estado oficial fica no host do Specgate; este arquivo guarda o que o host ainda não tem.

## Runs

Uma spec por marco, cada uma com o próprio run. As decisões transversais (decompilado, workspace, destino das PRs) entram em cada run que as cita.

| Spec | run_id | Estado |
|---|---|---|
| Trama M1 (trama-core + trama-db), v3 | `3f841e05cd3947dfbf32ad34713d4d40` | aberto em 2026-11-16 com o grill consolidado; 27 perguntas, uma por decisão `Dxx` (mais a dos crates) |
| Trama M1, v2 (histórico) | `647d311cfd78446d9b93d96e2e0f2f2a` | 62 perguntas atômicas; `grill_complete`, mas o `jev_verify` de cobertura falhou no host com 63 claims (`Error executing tool jev_verify`) |
| Trama M1, v1 (histórico) | `90832cf11e2745eab104ca871008a1e5` | substituído; spec `079e503d…` ficou em `spec_review`, sem publicar |
| M2, M3, M4, M4b, M5 | — | depois do M1 |

## Setup

- 2026-11-16: `specgate setup --project ~/Projects/trama --scope project`, rodado pelo agente a pedido explícito da pessoa. Política padrão (confiança 0,8, research_budget 12, tracker github); delegação `manual`, sem hosts, repositórios nem publicações.
- 2026-11-16: repositório privado `FelipeOFF/trama` criado pelo agente com autorização da pessoa; `main` enviada só com docs.
- 2026-11-16: a pessoa rodou `specgate setup --scope global --autonomy until_draft` com projeto `~/Projects/trama`, host do Specgate, repositório `FelipeOFF/trama` e publicações `spec` e `tickets` (delegação revisão `2069942d6a5806d7ceb6f83cca58528e89dd542b184e230a2ed93e88c40169d1`). PRs draft continuam com revisão humana.
- `specgate doctor` seguiu com `project_id: null` depois do setup. `project_setup` no host devolveu `identity_unconfigured` (falta o catálogo privado de identidades no servidor). O `grill_start` funcionou sem o namespace.

## Evidência preparada

Os documentos de `~/Projects/delta/` foram reescritos entre a 1ª e a 2ª invocação: todos os hashes mudaram e `DELTADB.md`/`deltadb-schema.sql` viraram `TRAMADB.md`/`tramadb-schema.sql`. Hashes do arquivo inteiro na 2ª invocação (a revisão de cada evidência enviada é o sha256 do trecho enviado):

| id | Fonte | sha256 |
|---|---|---|
| ev-capabilities | `~/Projects/delta/CAPABILITIES.md` | `ade8eeff17f2653d21b19d14d97849ca51a934430aabf4c9c9ccf60c436ac389` |
| ev-design | `~/Projects/delta/DESIGN.md` | `a7dd4d2c5e2a8234cb2fb9c5cc764a8221d2ec8cc18fbd64f0014b51453c8851` |
| ev-llm | `~/Projects/delta/LLM-INTEGRATION.md` | `5f030ca7b4bcf48ca9495a45a0774168d203e3a4f67846114e3f8bd31ca9623a` |
| ev-tramadb | `~/Projects/delta/TRAMADB.md` | `d0a19a4a3741270c72517c6fd10271d694277ec4010c33071bbdc7c518f8018e` |
| ev-schema | `~/Projects/delta/tramadb-schema.sql` | `667eb4358952e29ba92172badc5ddb833f39be44640c0b91425aca78f4585a0b` |
| ev-cli-full | `~/Projects/delta/cli-help-full.txt` | `09402e155af8622c06dbfcd5beb0ada00c2052567555eff2a7a6363534d686c5` |
| ev-cli | `~/Projects/delta/cli-help.txt` | `fae8c4da6c043897ad7768ee797bbc075fc0a1d68c175c24b27676255bf65b09` |
| ev-hook-events | array de eventos de hook no binário do Claude Code 2.1.325 (33 nomes) | sha256 do trecho |

`cli-help-full.txt` saiu quebrado (os subcomandos foram chamados como `thread/list`); a ajuda útil está em `cli-help.txt`.

Nos documentos, "Trama" nomeia o app analisado, não este projeto.

## Código decompilado

A 2ª invocação pediu para traduzir, transcrever e copiar estruturas de `~/Projects/delta/decompiled/`. O agente recusou. A pessoa então fixou a regra (2026-11-16):

- O app analisado é baseado no Zed. O Zed é open source: `gpui` sob Apache-2.0, o editor sob GPL.
- O `decompiled/` serve só como referência de comportamento. Nada dele é transcrito, e nenhuma estrutura é copiada: o código é reescrito.
- `gpui` entra como dependência oficial (crates.io ou GitHub), no M6.

Consequência técnica a confirmar no M6: depender só de crates do Zed sob Apache-2.0 (como `gpui`). Um crate GPL do Zed obrigaria o Trama inteiro a sair sob GPL, não `MIT OR Apache-2.0`.

## Decisões humanas tomadas fora do grill

Origem `human`. Entram como evidência nas perguntas do grill.

| Data | Pergunta | Resposta |
|---|---|---|
| 2026-11-16 (1ª) | Abrir projeto sem remote: aceitar diretório sem git? | Qualquer diretório; git e remote opcionais. Com git, isolamento por worktree git; sem git, cópia CRDT do diretório + merge pelo trama-sync. |
| 2026-11-16 (1ª) | Hooks iguais aos do Claude Code: escopo da fase 1 | Mesmo schema e os 33 nomes de evento; dispara os que têm gatilho na fase 1; handlers `command` e `http`. Os demais ficam aceitos e documentados como inativos. |
| 2026-11-16 (1ª) | Onde ler hooks, plugins e skills | `~/.trama/` e `<projeto>/.trama/` com o mesmo schema, e também os arquivos do Claude Code (`~/.claude/settings.json`, `.claude/settings.json`, `hooks/hooks.json` de plugins, `SKILL.md`). |
| 2026-11-16 (1ª) | Marco dos hooks | Novo M4b depois do `trama run`: crate `trama-hooks` + runtime mínimo de tools e permissões. O M1 só reserva os tipos de evento em `trama-core`. |
| 2026-11-16 (2ª) | Destino do código e das PRs draft | Git local agora; depois um repositório privado na conta GitHub da pessoa. |
| 2026-11-16 (2ª) | Eventos de compactação e subagentes na fase 1 | Compactação e subagentes são runtime de LLM e ficam fora de M1–M5 por desenho. `PreCompact`, `PostCompact`, `SubagentStart` e `SubagentStop` ficam aceitos e inativos na fase 1. |
| 2026-11-16 (2ª) | Interpretação de `snapshot_evolution` | A primeira leitura vale: evolução do payload versionado na leitura, não a timeline do CRDT. Não vai para o M2; fica na camada de storage. No app analisado, é um job retomável (`snapshot_evolutions`: base → target, fase, índice de operação), com fila e pins contra o GC. |

## Decisões do run M1

Todas com `origin=human`. A checagem de formulação nunca passou pelo gate (probabilidades entre os cortes), então cada turno ficou em revisão e recebeu a resposta da pessoa por `grill_answer`.

| Pergunta | Opção | Jev (`jev_decide`) |
|---|---|---|
| `decompiled-use` | `behavior-reference` | mesma opção, 1,00 |
| `workspace-open` | `any-directory` | mesma opção, 1,00 |
| `hooks-m1` | `reserve-event-types` | mesma opção, 0,98 |
| `snapshot-evolution-m1` | `evolve-on-read` | mesma opção, 1,00 |
| `code-destination` | `local-then-private-github` (autorização concedida) | sem avaliação: `human_authorization_required` |
| `sqlite-layer` | `rusqlite-bundled` | absteve-se: `insufficient_context` |
| `mutation-version-scope` | `per-thread` | mesma opção, 0,57 |
| `transcript-storage` | `relational` | mesma opção, 0,83 |

Ações de linhagem: nenhuma. Defeitos de formulação acima de 0,80 apareceram em opções de `workspace-open`, `snapshot-evolution-m1`, `sqlite-layer`, `mutation-version-scope` e `transcript-storage`; em todos a pessoa decidiu, sem reformulação.

## Questões abertas

Nenhuma fora do grill.

## 2026-11-16 — spec do M1 publicada (run v3)

- Run `3f841e05cd3947dfbf32ad34713d4d40`: `spec_published`, revisão 68.
- Spec `9c7c35a8…` publicada como issue #1 de `FelipeOFF/trama`.
- Aceite humano registrado para 9 resíduos: 7 de formulação, `fidelity:solution` (ciclo encerrado em
  `evidence_gate_closed`) e `coverage:0aa6859a…` (D16, ciclo encerrado em `stagnation`). Os temas das duas
  pesquisas foram escolhidos pela pessoa.
- Próxima fase: `to-tickets-jev`.
- Grafo de código desligado neste repositório; a busca usa o `jg`.

## 2026-11-16 — tickets do M1 publicados

- Run `3f841e05…`: `tickets_published`, revisão 107. Issues #2 a #9 de `FelipeOFF/trama`, com blocked-by nativos.
- Próxima fase: `implement-spec-jev`.
