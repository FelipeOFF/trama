# Menções e referências no prompt do app de referência

Data: 2026-11-19

Escopo: como o binário em `~/Projects/delta/` deixa a pessoa citar arquivos, pastas, threads, pessoas e outros lugares no composer, como isso fica gravado e o que chega ao modelo, nativo e ACP. Alimenta a R13 e a R14 do grill da #72 (`docs/grill/remote-envs-grill-with-docs.md`). É referência de comportamento (ADR 0001) e não transcreve código. Complementa `remote-envs-reference.md` (§2, "Menção") e `docs/research/m4-reference-runtime.md` (§5).

Convenções:

- Os símbolos estão como no corpus (`trama_common`, `thread_view`, `acp_harness`). As strings estão como no binário (`delta://`, `Delta`).
- `str@0x…` é o offset de arquivo do bloco de string num dump local de `strings -t x` do `delta-app`.
- `fmt@0x…` é o endereço virtual de um template de `format!` lido do binário com `dd` e `objdump -d` (só leitura). O Rust novo grava o template com os pedaços literais e marcadores de argumento; aqui ele aparece só como o texto que produz (`[{}]({})`).
- Os callers saíram do grafo (`.code-review-graph/graph.db`, só leitura, igualdade exata).
- O `jg` voltou "0 relevant files" na subárvore `_thread_view` e já falhava na raiz (resource_limit), como nas notas anteriores. A busca foi feita com o índice de nomes, as strings, o grafo e a desmontagem pontual de três funções.
- Não rodei o app nem abri o banco real.

---

## 1. Caracteres de menção e tipos

**Resposta.** O composer tem quatro gatilhos. Nenhum deles é `#`.

| Gatilho | Abre | Evidência |
|---|---|---|
| `@` | o picker de menções | `mention_picker::detect_trigger` chama `detect_prefixed_trigger` com `'@'` |
| `/` | slash commands e skills | `detect_slash_trigger` (o token precisa começar com `/` e não ter outra `/`) |
| `!` | terminal inline | placeholder "@ for mentions, / for commands, and ! for inline terminals" |
| `:` | emoji por shortcode (`:smile:`) | `detect_symbol_trigger` chama `detect_prefixed_trigger` com `':'` e aceita letras, dígitos, `+`, `-` e `_`; o `SymbolCatalogue` é o catálogo de emoji, e há emoji próprios (`custom_emoji::custom_emojis`) |

O `@` só dispara no começo da linha, depois de espaço ou depois de alguns sinais de abertura. Ele procura para trás a partir do cursor e para no primeiro espaço.

**Categorias do picker de `@`:** Files & Directories, Threads, Users, Terminals, Skills, Agent e Delta ("Ask about using Delta").

- A pessoa pode filtrar por categoria digitando um prefixo: `@file:`, `@thread:`, `@user:` e `@terminal:`. Os prefixos mínimos reconhecidos são `f`, `th`, `u` e `term` (`MentionCategory::from_query_prefix_word`).
- Escolher uma categoria no menu insere `@<categoria>:`, pelo template `fmt@0x10b6405cc` (`@{}`).

**O que cada tipo insere** (`MentionMatch::replacement_text`, desmontado):

| Tipo | Texto inserido no composer |
|---|---|
| Arquivo ou pasta | `[<nome>](worktree://<worktree-id>/<caminho relativo>) `. O rótulo é o nome do arquivo (`RelPath::file_name`), ou o caminho inteiro quando não há nome. Os caracteres de Markdown do rótulo (`[`, `]`, `&`, `*`, `` ` ``, `~`) viram entidades HTML (`&#91;` e outras). |
| Thread | `[<nome>](delta://thread/<id>) `. O esquema muda por canal (`delta-dev://`). |
| Pessoa | `[@](delta://user/<id>) `. O rótulo fica vazio, e a UI mostra `@username`. |
| Agente | `@delta `, para chamar o agente numa thread multiplayer. |
| Slash command ou skill | `/<nome>`. Também existe o link `delta://skill/`. |
| Emoji | `:<shortcode>:` |
| Terminal | não confirmei o formato |

Todos terminam com um espaço.

**Menção de máquina, runner ou regra:** não existe. Também não há menção de símbolo de código: "symbols", no picker, são emoji. A nota m4 §2 de `remote-envs-reference.md` chamou de "símbolos/arquivos"; o certo é emoji e, à parte, arquivos.

**Evidência.**
- Símbolos `trama_common::thread_view::mention_picker::{detect_trigger, detect_prefixed_trigger, detect_slash_trigger, detect_symbol_trigger, MentionCategory::from_query_prefix_word, MentionMatch::replacement_text}`. No grafo, `detect_trigger` é chamado por `update_mention_picker_in` e `remove_picker_token`, e `detect_slash_trigger` por `update_slash_picker`.
- `str@0xa4a96a7` (placeholder dos gatilhos), `str@0xa074e7e` (categorias), `str@0xa4acec8` (`file:thread:user:terminal:`), `str@0x998d685` ("@delta I just imported…").
- Templates: `fmt@0x10b6b0cb3` (`[{}]({}) `), `fmt@0x10b63f024` (`worktree://{}/{}`, o Display de `worktree_links::WorktreeLink`), `fmt@0x10b642e52` (`{}://thread/{}`), `fmt@0x10b6b1377` (`[@]({}{})`), `fmt@0x10b68d6a9` (`:{}:`), `fmt@0x10b640e1c` (`/{}`).
- `str@0x95a6624` ("An `@`-mention of a thread is stored as a Markdown link"), `str@0x9ffb4e7` (menção de usuário), `str@0xb6b0ac6` (`delta://skill/`).

**Certeza.** Alta para os quatro gatilhos, as categorias, os prefixos e os formatos de arquivo, thread, pessoa e emoji. Média para o `@delta ` ser a entrada "Agent", porque a ligação entre a linha da tabela e o ramo do código é inferida. Baixa para o formato da menção de terminal.

---

## 2. Como a menção a arquivo é completada

**Resposta.** A busca é fuzzy sobre os caminhos relativos dos worktrees da thread. Na escolha não há ambiguidade, porque o link leva o id do worktree e o caminho inteiro.

- **Fonte.** O picker lê o snapshot de cada worktree carregado na thread pelo TramaDB (`Thread::loaded_worktrees`, `Worktree::snapshot`, `WorktreeFile`), não o disco. Arquivos e pastas entram juntos ("Files & Directories").
- **Casamento.** `fuzzy_match::match_strings` com `StringMatchCandidate` e `CharBag`, no estilo do `fuzzy` do Zed. Os separadores `_/,:;|` contam como fronteira de palavra. Os recentes vêm primeiro (`record_recent_mention`, `same_mention_target`, `recents_boundary`), separados por categoria (`category_results_boundary`).
- **Vários repositórios.** As linhas mostram o nome do repositório (`refresh_mention_picker_repository_names`).
- **Dois arquivos com o mesmo nome.** Aparecem como duas linhas, e a pessoa escolhe. O rótulo inserido é só o nome do arquivo, mas o destino é `worktree://<id>/<caminho completo>`, então os dois continuam distintos. Não achei regra de desempate nem aviso de ambiguidade.
- **Texto digitado sem escolher.** Fica como texto. Só a menção a pessoa digitada (`@fulano`) é convertida na hora de enviar: `convert_typed_mentions` é chamado por `prepare_message_submission`, e há o log "skipped converting a typed mention in a comment".
- **Backspace.** Apagar uma menção pronta devolve o texto digitado (`restore_typed_mention_on_backspace`).
- **Saída do agente.** O caminho vai no sentido contrário: um `path:line` em texto puro, numa mensagem, vira link pelo `worktree_link_detector` e por `resolve_worktree_link_target_for_relative_path` (`RelativePathCandidate`). Isso é só exibição.

**Evidência.** `_misc/new_04ed6e30.c` (`MentionPicker::new`, que chama `collect_matches`, `fuzzy_match::match_strings` e `CharBag`). O fecho `update_mention_picker_in::{closure#10}::{closure#0}` lê `Worktree::snapshot` e `local_repository_id`. Também `str@0xa4aceb8` (`_/,:;|`) e os símbolos de `ThreadView` e de `trama_common::worktree_links` citados acima.

**Certeza.** Alta para a busca fuzzy sobre o snapshot e para o link carregar o caminho inteiro. Média para os detalhes de ordenação. Média para não haver tratamento especial de ambiguidade.

---

## 3. Como a menção fica gravada

**Resposta.** Como link Markdown no texto da mensagem. A mensagem é Markdown puro, sem bloco estruturado de menção.

- O composer mostra o link como um chip (`MentionEditor`, `MentionIndicator`).
- A menção a pessoa também fica num estado à parte, `mention_notifications` na thread replicada, para notificar. É só para notificação; o conteúdo continua sendo o link.
- `ThreadView::reconcile_mention_worktree_watchers` vigia os worktrees citados.

Esquemas que aparecem no texto:

| Esquema | Uso |
|---|---|
| `worktree://<worktree-id>/<path>[#L42, #L42C7, #L42-L48]` | arquivo ou pasta |
| `delta://thread/<id>` | thread |
| `delta://user/<id>` | pessoa |
| `delta://skill/<nome>` | skill |
| `attachment://<uuid>/<arquivo>` | texto colado grande |
| `scratch://<path>` | só nas tools, por turno |
| `delta://worktree/<history>#t=<timeline>` | só na tool de merge |
| `delta-emoji://`, `delta-img://` | exibição |

**Colagem grande.** Uma colagem de 32 KiB ou mais (`0x8000` bytes) vira anexo (`composer::pasted_text_attachment` → `Thread::add_pasted_text`). O chip mostra "[Pasted text N lines]", e o arquivo fica em `attachment://…/pasted-text.txt`. "Attachments are immutable and survive later turns."

**Evidência.** `str@0xb38ca70` (`attachment://pasted-text.txt`), `str@0xb6894c7` ("[Pasted text "), `str@0xa0b2a94` (como ler um anexo), `thread::attachment::is_thread_attachment_uri` (exige `attachment://` mais um UUID). O limite está em `__thread_view/ThreadView_/new/_closure_18_/_closure_3_/_closure_0___037df378.c`. Também `str@0xb394098` (`mention_notifications` no `ThreadData`).

**Certeza.** Alta.

---

## 4. O que o modelo recebe

**Resposta.** O harness nativo não anexa o conteúdo do arquivo: o modelo recebe o link e lê pelas tools. No ACP, o Delta acrescenta um `resource_link` sem conteúdo e embute só os anexos.

**Harness nativo.**
- O coletor de mensagens (`RequestMessageCollector::collect`, `RequestCapabilities::project_messages`) não reescreve links e não busca arquivos.
- Ele só separa referências de imagem em blocos de imagem (`split_at_image_references`, `image_references_as_markers`).
- O system prompt explica os links (seção "## Delta worktrees", com "- {label} ({id})") e pede que o modelo responda com `worktree://` e âncora `#L`.
- A tool `read_file` diz: "Never attempt to read a path that hasn't been previously mentioned". Arquivo grande volta como outline. Arquivos fora dos worktrees ficam fora do alcance (`/tmp`, `$HOME` só pelo terminal). Leitura de `scratch://` vai até 8 MiB.
- Anexos (`attachment://`) são lidos e buscados por `read_file` e `grep`, com paginação.

**ACP (`acp_harness::prompt`).** Por mensagem:
1. Percorre o Markdown e coleta os links que começam com `worktree://` ou `attachment://` (`collect_event_references`, com `linkify` para URLs soltas).
2. Para cada `worktree://`:
   - resolve o caminho absoluto no worktree montado em disco da sessão (`SessionExecutionContext::absolute_path`);
   - monta um `file://` (`file_uri`, que ainda troca `&`, `(` e `)` por `%26%28%29`);
   - acrescenta a âncora de linha e coluna (`#L…C…`);
   - adiciona um `PromptPart::ResourceLink`, cujo `name` é o caminho.
3. Reescreve o destino do link no próprio texto para esse `file://`. O fecho 3 de `project_messages` devolve a string do URI.
4. Os `attachment://` viram `resource` embutido (`TextResourceContents`). Há o erro "Attachment … isn't a text resource" e o texto "Attached text (".
5. Erros possíveis: "A session file path isn't valid UTF-8", "Delta worktree … has no on-disk mount available", "failed to mount on disk", "failed to materialize its current version".

**Limites.**
- O `resource_link` não leva conteúdo, então não tem limite.
- Para o anexo embutido não achei limite. O limite de colagem é só a fronteira de 32 KiB que decide se vira anexo.
- Imagens têm orçamento próprio ("bytes of images exceeded the …").

**Evidência.**
- `_misc/collect_event_references_02b28d90.c`: compara os prefixos `attachment://` e `worktree://` como constantes de 8 bytes.
- `_misc/_closure_2__02b22384.c` (`project_messages::{closure#2}`): `MarkdownEventParser`, `WorktreeLink::from_str`, `WorktreeLinkPosition::from_str`, `absolute_path`, `file_uri`, `Url::set_fragment` e o push de `PromptPart` com o discriminante de `ResourceLink`.
- `_misc/_closure_3__02b23708.c`; `_misc/file_uri_02b292d8.c`; `str@0x9ff1669` (`%26%28%29`); `str@0x9ff1205`; `str@0xb670fda`-`0xb67104a`; `str@0xb671133`, `str@0xb671158`.
- `_misc/drop_0276c650.c`: `PromptPart` tem quatro variantes, texto, imagem, `TextResourceContents` e `ResourceLink`.
- Nativo: `_misc/collect_06cce494.c` não cita `worktree_links`, `file_uri` nem `attachment`. Também `str@0xa0b2793`, `str@0xa0b2240`, `str@0xa0b2b9a`.

**Certeza.**
- Alta para o nativo não anexar conteúdo.
- Alta para o ACP gerar `resource_link` com `file://` absoluto a partir de `worktree://`.
- Média para a reescrita do texto (o fecho devolve a string, mas não vi onde ela é aplicada).
- Média para anexo virar `resource`.
- Não sei se o Delta confere `promptCapabilities.embeddedContext` antes de mandar `resource`; não achei a checagem.

---

## 5. Turnos ACP

**Resposta.** Sim: a referência usa os dois blocos do `session/prompt`. `resource_link` para arquivo e pasta do worktree, e `resource` para anexo. O recibo do prompt grava cada parte com o tipo `text`, `image`, `resource` ou `resource_link`.

- **Ambiente do agente ACP.** Cada sessão recebe um bloco `<delta-environment>` com "## Worktrees", que lista "- name (id): root" com a raiz em disco.
- **Pedido de saída.** Uma seção "## File links" pede que o agente responda com `worktree://<id>/<path>#L42`, em vez de caminho absoluto ou `file://`. Arquivos fora dos worktrees ficam como texto.
- **Ida e volta.** Na entrada, o Delta traduz `worktree://` para `file://` no disco. Na saída, pede que o agente escreva `worktree://`.
- **Threads.** O link `delta://thread/` não vira `resource_link`: continua texto, e o agente usa a CLI do Delta, cujo caminho vem no mesmo bloco.

**Evidência.** O recibo (`prompt_receipt`) grava as quatro tags. O fecho de `prompt_receipt` serializa `ResourceLink`. Ver também `str@0x9feae23` (`resource_link`), `str@0x9fe70fa`-`0x9fe72fe` ("## File links") e `str@0x9fe7721`/`0x9fe7735` (`<delta-environment>`, "## Worktrees").

**Certeza.** Alta.

---

## 6. Lugares fora do worktree

**Resposta.** Pelo prompt dá para citar threads, pessoas, skills e anexos. Não dá para citar outra máquina, runner ou ambiente, e um arquivo fora dos worktrees não vira link.

- **Outra thread.** `delta://thread/<id>` serve para mandar mensagem (`send_agent_message`), fazer fork ou merge. O conteúdo da thread não é anexado.
- **Outra linha do tempo.** `delta://worktree/<history>#t=<timeline>` só existe como parâmetro da tool de merge, não como menção.
- **Outra máquina ou runner.** Não há menção (`remote-envs-reference.md` §2). A escolha é pelo seletor do composer, e o agente sabe onde está pelo `<execution-environment>`.
- **Arquivo fora do worktree.** "Leave files outside the listed worktrees as plain text". O terminal pode rodar na home ("Run the command in the user's home directory instead of a Delta worktree").

**Evidência.** `str@0xa08d2bc`, `str@0xa08dbbe` e `str@0xa08df4f`. Para o `<execution-environment>`, as notas de ambientes remotos.

**Certeza.** Alta.

---

## ACP e Claude Code (fontes externas)

**Claude Code `@arquivo`.** Fonte: doc oficial, https://code.claude.com/docs/en/common-workflows, seção "Reference files and directories", lida em 2026-11-19.
- O `@` inclui o conteúdo do arquivo na conversa quando cabe no limite da tool Read (25.000 tokens por padrão). Arquivo de texto com mais de 256 KB não entra.
- Uma pasta entra como listagem, sem o conteúdo dos arquivos.
- `@server:recurso` traz recurso MCP.
- O `@` também adiciona o `CLAUDE.md` da pasta do arquivo e das pastas acima.
- Com `CLAUDE_CODE_DISABLE_FILE_MENTIONS=1`, o Claude recebe só os caminhos, com uma nota para lê-los pelas tools.
- O `@` não passa pelos hooks `PreToolUse`, mas respeita as regras de deny do `Read`.

**Claude Agent no ACP.** Fonte: `src/prompt-to-claude.ts` do repositório `agentclientprotocol/claude-agent-acp`, lido pelo `gh api` (o Delta instala esse adaptador, `str@0xa0e0843`).
- `resource_link` vira só texto `[@<nome>](file://…)`. O agente lê o arquivo com as tools dele, e o adaptador não expande o conteúdo. Não verifiquei se o Claude Code expande esse `@` vindo pelo SDK; a leitura do código sugere que não.
- `resource` com texto vira o link mais um bloco `<context ref="uri">…</context>` no fim da mensagem.
- `resource` blob vira imagem ou documento.
- Áudio é ignorado.

**ACP, blocos de prompt.** Fonte: crate `agent-client-protocol-schema` 1.18.0 (`src/v1/content.rs` e `src/v1/agent.rs`).
- `ContentBlock` tem `text`, `image`, `audio`, `resource_link` e `resource`.
- Todo agente deve aceitar `text` e `resource_link` no prompt.
- `resource` (EmbeddedResource) exige a capacidade `promptCapabilities.embeddedContext`.
- `image` e `audio` exigem as capacidades de mesmo nome.

---

## Sugestão para o `#` no Trama local-first

1. Na referência, o `#` está livre: os gatilhos são `@`, `/`, `!` e `:`. Ele só dispara no começo da linha ou depois de espaço e seguido de caractere não branco, como o `@` da referência. Assim, `# ` de heading e `#L42` dentro de link não abrem o picker.
2. Um picker só, com duas seções, Ambientes e Arquivos, e filtro por prefixo (`#env:` e `#file:`, como o `@file:` da referência). Com nome exato de ambiente, ele aparece primeiro.
3. Gravação como link Markdown com esquemas distintos, para que o tipo nunca dependa de adivinhar o texto: `[#minha_vps](trama://env/<id>)` e `[src/x.rs](worktree://<id>/src/x.rs)`. O rótulo do arquivo é o caminho relativo inteiro, como pede a #72, e não só o nome, como faz a referência. Texto que a pessoa digitou e não confirmou fica texto. No CLI, o Trama resolve `#nome` na hora de enviar (como `convert_typed_mentions`) e recusa quando há ambiguidade.
4. Ao modelo nativo vão o link e um bloco por turno com os ambientes citados (nome, tipo e caminho do checkout), que alimenta o parâmetro `ambiente` das tools (R05). Arquivo não leva conteúdo, como na referência.
5. Ao agente ACP: arquivo como `resource_link` com `file://` absoluto (a referência faz o mesmo), e o ambiente como texto descritivo mais um meio de execução, porque a menção sozinha não deixa o agente agir.
6. Meio recomendado para o ACP: o Trama gera, por turno, um `ssh_config` temporário com `Host trama-minha_vps` em cima do mesmo ControlMaster da R12. A sessão recebe `TRAMA_SSH_CONFIG` e o bloco diz "use `ssh -F $TRAMA_SSH_CONFIG trama-minha_vps …`". O agente usa o Bash dele, nenhum segredo entra no prompt, e o alias expira com o turno, o que cumpre a R06.
7. Alternativa, ou complemento numa segunda fase: um servidor MCP do Trama (`exec`, `read` e `write` com o argumento `ambiente`), passado em `mcpServers` no `session/new`. Ele dá permissão e transcript por tool call, mas depende do agente aceitar MCP e custa um processo por sessão. Só descrever o ambiente no texto não basta.
8. No CLI, avisar que o `#` precisa de aspas no shell: no zsh com `interactivecomments`, um `#` sem aspas no começo de palavra vira comentário.
