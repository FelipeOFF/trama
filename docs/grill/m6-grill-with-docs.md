# Grill do M6 (interface)

Decisões do Felipe para a interface desktop do Trama, que deve ser igual à do app de referência e só depois ganhar as alterações dele. A pesquisa na referência está em `docs/research/m6-*.md`:

| Nota | Assunto |
|---|---|
| `m6-screenshots.md` | as telas |
| `m6-reference-shell.md` | janela e sidebar |
| `m6-reference-thread-view.md` | thread e compositor |
| `m6-reference-panes.md` | editor e árvore |
| `m6-reference-settings-ui.md` | settings e keymap |
| `m6-reference-ui-tech.md` | tecnologia e visual |
| `m6-reference-product-flows.md` | conta, Share, Merge e Runners |

A descrição detalhada das sete telas que o Felipe mandou está no fim deste documento. Os ids seguem a letra L.

## Rodada 1: tecnologia, escopo e o que depende da nuvem

| Id | Decisão |
|---|---|
| L01 `gpui-and-zed-ui` | A interface usa o GPUI e os mesmos crates de UI do Zed que a referência embute: `ui`, `theme`, `icons`, `menu`, `component` e `syntax_theme`. Eles vêm por dependência git, num commit do Zed escolhido para o Trama. A referência pina o commit `9925feb` (`m6-reference-ui-tech.md` §1.2). Esses crates são GPL-3.0-or-later, então a licença do Trama passa para a GPL do Zed. O ADR 0009 substitui a consequência do ADR 0001 que deixava os crates GPL de fora. A decisão principal do ADR 0001 continua: o decompilado é só referência de comportamento. Os crates do Zed são código aberto, não o código da referência. |
| L02 `runtime-in-app` | O app embute o `trama-runtime` no mesmo processo. O CLI fala com o app aberto por um socket Unix e, com o app fechado, roda sozinho, como a referência (`m6-reference-ui-tech.md` §4). |
| L03 `all-platforms` | O Trama vai para Windows, Linux, macOS, Android e iOS. O código já nasce preparado para isso. |
| L04 `account-server-later` | O Trama terá um servidor próprio, num marco à parte. Ele cuida do login no estilo OAuth da referência, com a gestão e a criação de conta no servidor e numa interface web, da organização "Trama VIP" e do Share do Trama. A interface já nasce com os lugares de conta, organização e Share. A referência depende do servidor dela para login, organização, Overview, Share, Inbox, Update e Feedback (`m6-reference-product-flows.md` §16). |
| L05 `runners-like-reference` | Os Runners seguem a referência (`m6-reference-product-flows.md` §9). |
| L06 `merge-land-flow` | O botão Merge segue o fluxo da referência: abre uma thread filha que roda a skill de land do projeto (commit, push, PR e CI) e, sem skill, oferece "Create Merge Skill" (`m6-reference-product-flows.md`). |
| L07 `keep-queue` | A Fila do Trama fica, como melhoria sobre a referência. Lá, mandar uma mensagem durante um turno interrompe o turno (`m6-reference-thread-view.md`). |
| L08 `english-texts` | Os textos da interface são iguais aos da referência, em inglês, só com "Delta" trocado por "Trama". A seção continua "Projects", que na tela é o Workspace. O português do código pode passar para o inglês, num marco próprio se for muito. |
| L09 `split-m6` | O M6 se divide em três marcos: M6a (janela, sidebar, thread e compositor), M6b (árvore de arquivos, editor, diff e comentários) e M6c (settings, keymap, paleta de comandos e notificações). **Decisão do Felipe (28/11), no #178:** a paleta de comandos sai do M6c e entra no M6a, depois da alfa, com as abas, as ações rápidas e o Ask; o M6c fica com settings, keymap e notificações. |
| L10 `theme-and-logo` | O tema se chama "Trama One Dark" e usa as mesmas cores da referência. As fontes são IBM Plex Sans e Lilex, e os ícones são os do Zed. O logo do estado vazio é o τ (tau). |

## Rodada 2: licença, editor, mobile, conta, Runners, land e estados

| Id | Decisão |
|---|---|
| L11 `gpl-whole-repo` | O repositório inteiro passa para a GPL-3.0-or-later, a licença dos crates do Zed. Vira o ADR 0009. |
| L12 `zed-editor-exception` | O editor pode vir do Zed (`editor`), em exceção ao custo de build. A regra de disco passa a deixar pelo menos 10 GiB livres. Antes, uma varredura do disco procura o que pode ser apagado. A referência tem um editor próprio (`editor6`, `m6-reference-ui-tech.md` §1.3). |
| L13 `mobile-gpui-mobile` | O Trama terá um app mobile completo com acesso remoto, feito sobre o `gpui-mobile` da comunidade, mesmo no começo. No mobile, o app é cliente de um runner e não roda o runtime no telefone. O que depende da plataforma fica atrás de traits desde o M6: notificações, cofre de credenciais, pty, sandbox e tecla ⌘ ou Ctrl. No M6, Linux e Windows são conferidos com `cargo check --target`. |
| L14 `account-provider-offline` | Um trait `AccountProvider` com uma implementação sem conta. O rodapé mostra o nome do `git config`, as iniciais e um "Sign In" desabilitado ("Available with Trama VIP"). Os lugares de organização (⇄), Share e Overview existem e ficam escondidos sem conta. O servidor, o OAuth, a interface web e o cadastro por usuário e senha vão para o marco "Conta e servidor". |
| L15 `runners-page-and-selector` | A página Runners e o seletor da barra do compositor seguem a referência. Até o servidor existir, só "Current Machine" funciona e as outras opções aparecem desabilitadas. As variáveis do runner são o cofre do Trama. Os Ambientes ganham a seção "Environments" na mesma página. |
| L16 `trama-land-skill` | O Trama traz a própria skill de land, ainda no M6. O `merge_checkout` continua como tool e no CLI, e a skill pode chamá-lo. |
| L17 `transcript-composer` | O compositor fica no fim do transcript, como documento num editor só, e permite editar uma mensagem antiga no lugar, igual à referência (`m6-reference-thread-view.md`). |
| L18 `unread-and-awaiting` | O glossário ganha a Thread não lida e o turno aguardando a pessoa. A linha da thread e a própria thread também avisam quando a cota do provider acabou ou o turno espera o modelo voltar, e o turno volta sozinho no horário do reset (a Retomada automática). |
| L19 `translate-code-and-system-docs` | Um marco próprio, depois do M6a, passa para o inglês o código (comentários, doc-comments e mensagens) e os documentos do sistema: os ADRs, os que explicam como o projeto funciona e os de uso do CLI. Os grills não são traduzidos. |
| L20 `sidebar-like-reference` | A sidebar tem os mesmos agrupamentos da referência (projeto, tempo, estado, dono e tag), com Pinned, Unread, Bookmarks, filtros, limite por projeto e ordem por arrasto, e mostra os estados da L18. |
| L21 `ui-tests` | O comportamento é testado no contexto de teste do GPUI, pelo portão. O visual é conferido por screenshots do app, tiradas por script e comparadas às telas na revisão de cada ticket. |

## Rodada 3: disco, land, spike, ordem, glossário e tags

| Id | Decisão |
|---|---|
| L22 `disk-and-one-build` | O portão recusa commit abaixo de 10 GiB livres, e o `target/llvm-cov-target` é apagado abaixo de 15 GiB. Uma worktree compila por vez. O `CLAUDE.md` e o `scripts/quality.py` mudam juntos. A varredura da L12 liberou 27 GiB (de 27 para 54 GiB livres): o build do M5b, os caches do npm, Dart e Gradle, os simuladores iOS sem runtime, o `.pub-cache`, o `.konan` e os dados do AdsPower. O cache do Brave ficou porque o Brave estava aberto. |
| L23 `land-skill-like-reference` | A skill de land do Trama faz exatamente o que a da referência faz: commit, push, PR e espera do CI, e devolve à thread mãe o bloco `<land-result outcome="landed\|failed" target=… commit=… ci-status=…>`. O botão acha a skill pela metadata `trama-action: land` (`m6-reference-product-flows.md`). |
| L24 `editor-spike` | Um spike mede o build com o `editor` do Zed (pelo menos 10 GiB livres) e tenta montar a tela da imagem 8 com ele. Se der, o transcript, o compositor e o editor de arquivos usam o `editor` do Zed. Se não der, o transcript e o compositor ganham um editor próprio sobre o `ui` do Zed, como o `editor6` da referência, e o `editor` do Zed fica com os arquivos no M6b. Sem LSP no M6. |
| L25 `milestone-order` | A ordem dos marcos é M6a, tradução, M6b, M6c, conta e servidor, e mobile, com as dependências conferidas na rodada 4. **Decisão do Felipe (06/12):** entra um marco novo logo depois do M6b, antes do M6c, com as issues que estavam fora de marco: #165 (organização da conta e do servidor), #76 (OAuth nos servidores MCP) e #72 (ambientes remotos nomeados). Depois do M6b entra também o marco que tira o nome do app de referência do repositório (#197), antes do de organização. A tradução passa para logo depois do M6b, o que a L28 permite, porque ela não depende de nenhum marco. A ordem passa a ser M6a, M6b, tradução, remoção do nome da referência, organização, OAuth do MCP e ambientes remotos, M6c, conta e servidor, e mobile. |
| L26 `glossary-in-english` | O `CONTEXT.md` passa para o inglês no marco da tradução. Cada termo guarda o nome em português como apelido, para os grills continuarem legíveis, e o código usa o nome em inglês. |
| L27 `tags-and-owner` | O glossário ganha a Tag. O agrupamento por dono existe e mostra só a pessoa local até o servidor existir. A referência tem tags com 8 cores, "Manage Tags…", "Auto-tag Thread" e "Apply Tag to Subthreads" (`m6-reference-shell.md`). |

## Rodada 4: dependências, código em inglês, Inbox, anexos, menu da thread e versão do Zed

| Id | Decisão |
|---|---|
| L28 `milestone-dependencies` | A ordem da L25 não tem dependência invertida. O M6a depende do spike do editor, da troca de licença e do novo toolchain. O M6b depende do layout de painéis e do editor do M6a. O M6c depende do M6b, porque o keymap e a página Pane listam as ações do editor e do diff. A tradução não depende de nenhum marco. O marco de conta e servidor depende só dos lugares de conta do M6a. O mobile depende do servidor, por causa do acesso remoto, e dos componentes do M6a. |
| L29 `english-new-code` | A partir do M6a, o código novo (comentários, doc-comments e mensagens) nasce em inglês. O marco da tradução (L19) cuida só do código que já existia e dos documentos do sistema. |
| L30 `local-inbox-hidden-update` | O Inbox entra no M6a só com o que é local: pedidos de permissão, threads filhas criadas, turnos que terminaram ou falharam e cota esgotada (L18). Na referência ele também traz convites e forks, e tem o filtro All/Unread e "Mark All As Read" (⌘⇧R) (`m6-reference-shell.md`). O botão Update fica escondido até o marco de conta e servidor. Na referência ele é o auto-update do app (Checking…, Downloading…, Restarting…, Update e Retry Update; ação `RestartToUpdate`), não a troca de plano (`m6-reference-shell.md` §8.2). |
| L31 `thread-attachments` | Como no "Add Project to Thread" (⌘⇧A) da referência, que guarda `attached_repository_ids` na thread, a thread pode anexar outros workspaces e outros checkouts, cada um com um apelido. O checkout da thread continua o principal. O glossário ganha o Anexo da thread. Isso revê a K31 do M5b, que tinha deixado o anexo por thread para depois. |
| L32 `thread-menu-items` | O menu de contexto da thread tem, já no M6a, os itens da referência: Fork Thread, Start Review ("Creates a fork that walks through the changes."), Regenerate Title, Mark as Unread, Bookmarks, Copy Options (título, conteúdo e JSON), View Details e Clear Merge Indicators. Share e Copy Share Link vão para o marco do servidor. O glossário ganha o Fork da thread. |
| L33 `zed-1-29-and-rust-1-98` | O spike pina a release estável mais nova do Zed, a v1.29.3 (commit `d01b134cd`, de 20/11/2026), e o Trama passa a fixar o Rust 1.98.1 num `rust-toolchain.toml`, o mesmo que essa release fixa. Hoje o Trama não fixa versão e roda no 1.90. Teste na `main` `419f4a5` com o 1.98.1: o `fmt` passa, os 2964 testes passam (46 pulados), e o clippy acusa lints novos. Os lints achados são `unused async` (7), `duplicated attribute` (4), `chunks_exact` com tamanho constante (1) e `single_range_in_vec_init` (1, um falso positivo). Os crates que dependem do `trama-tools` e do `trama-sync` ainda não foram conferidos e podem ter mais. A correção desses lints entra no ticket do toolchain. |

## Rodada 5: Highlights, terminal, Mermaid, autoria e o compositor

| Id | Decisão |
|---|---|
| L34 `highlights-in-m6a` | O painel Highlights entra no M6a, porque pertence à thread: a pessoa marca trechos da conversa, com nota opcional (`HighlightSelection` e `HighlightSelectionWithNote`; "Shows or hides the conversation's saved text and notes.", `m6-reference-panes.md` §3.2). A gaveta da direita nasce no M6a só com ele, e a árvore e o Changes entram nela no M6b. O visual é desenhado no estilo dos outros painéis, porque nenhuma tela mostra o painel aberto. O glossário ganha o Destaque. |
| L35 `inline-terminal` | O terminal entra no M6a como na referência: dentro do transcript ("Create Inline Terminal"), com os terminais em segundo plano num menu da barra do compositor ("Stop All Terminals", "Bring Inline") e na sidebar ("1 background terminal running"). Não é aba (`m6-reference-panes.md` §12). Usa o pty que o Trama já tem. |
| L36 `mermaid-and-math` | O transcript desenha diagramas Mermaid e fórmulas no M6a, com os mesmos crates da referência (`merman_render` e `ratex`, com as fontes KaTeX), se a licença deles for compatível com a GPL. Se não for, o diagrama ou a fórmula aparece como bloco de código, e o spec registra isso. |
| L37 `attribution-colors` | A cor por autoria no editor de arquivos ("Show Attribution Highlights") entra no M6b. Ela sai da autoria que o Trama já guarda (#128). Um trecho sem autor fica sem cor, e a referência mostra "Attribution unavailable" (`m6-reference-panes.md`). |
| L38 `vim-mode` | O modo Vim é um acréscimo do Trama: a referência não tem modo Vim nem modal, e as strings com "vim" no binário dela são sobras dos crates do Zed. Se o spike L24 der o caminho A, o Vim entra no M6a pelo crate `vim` do Zed, que só roda sobre o `editor` do Zed. É o mesmo arranjo do compositor do agente no Zed (`set_use_modal_editing`). Ele é ligado pela setting `vim_mode` (padrão `false`), vale no compositor e, no M6b, no editor de arquivos. Se o spike der o caminho B, o Vim vira um marco próprio depois do M6c. |
| L39 `send-keys-like-reference` | As teclas de envio são as da referência (`register_key_bindings`, `build_send_shortcut_menu`). Com `send_message_with_modifier` em `true`, o padrão: ⌘↩ envia, ↩ e ⇧↩ quebram a linha, e ⌘⇧↩ abre um Fork da thread com a mensagem ("Send to Fork"). Com `false`: ↩ envia e ⌘↩ manda para o fork. Fora do macOS, Ctrl toma o lugar de ⌘. O menu do botão direito no enviar tem "Send Messages With" e "Send to Fork", e ⎋ cancela a geração. Num turno rodando, enviar põe a mensagem na Fila (L07), e o Enviar agora continua. |
| L40 `composer-input-in-m6a` | O compositor do M6a aceita imagens coladas ou arrastadas, guardadas como asset da thread. A setting `thread_layout.image_display` aceita `collapsed`, `thumbnail` e `full_width`, com o padrão `full_width`, como na imagem 8, e cada imagem dobra no "image ⌄". Um texto grande colado vira anexo, e o markdown aparece renderizado enquanto se digita. Também entram os prefixos `@` (arquivos, terminais e skills), `/` (comandos e skills), `!` no começo da linha (shell) e `?` (rascunho para o agente, `AddressDraftToAgent`) (`m6-reference-thread-view.md`). |

## Rodada 7: resultado do spike

| Id | Decisão |
|---|---|
| L41 `editor-spike-result` | O spike (#135) montou a tela da imagem 8 sobre o `editor` do Zed v1.29.3, sem fork, no crate `trama-app`, e ficou no meio entre os caminhos A e B. **Deu certo:** um documento só, com as mensagens antigas e o rascunho (um `MultiBuffer` com o buffer do histórico em `Capability::ReadOnly` e o do rascunho editável, que descarta as edições na parte só de leitura); negrito e itálico inline (`highlight_text` com `font_weight` e `font_style`, com os marcadores escondidos por dobras de placeholder vazio); lista com marcador; a imagem como bloco no documento (`BlockPlacement::Replace` com o `img` do GPUI), que dobra no "image ⌄"; e o compositor editável no fim, com o avatar num bloco acima do rascunho. **Não deu sem ressalva:** o título maior. O `HighlightStyle` do GPUI não tem tamanho de fonte, e o editor tem uma altura de linha só. O título maior sai como bloco que substitui a linha (2 linhas de altura), só fora da linha do cursor; com o cursor nela, a linha volta ao markdown (`## …`, em negrito e no tamanho do corpo), como o live preview do Obsidian, e o texto pula uma linha. A referência tem um editor próprio com `height_model` (`m6-reference-ui-tech.md` §1.3), que permite título maior editável. **Custos achados:** o `editor` traz cerca de 900 crates (o `workspace`, o `project`, o LSP, o DAP, o `wasmtime` pelo `tree-sitter` e o Mermaid); o `sqlez` do Zed liga o SQLite pelo `libsqlite3-sys` 0.30, e só um pacote do grafo pode ligar o `sqlite3`, então o `rusqlite` do Trama desceu da 0.43 para a 0.32 (SQLite embutido 3.46); o workspace repete três `[patch]` do Zed (`tree-sitter-language`, `async-process`, `async-task`) e fixou 150 versões de terceiros nas do `Cargo.lock` do Zed, para o grafo bater com o que o Zed testa: duas das mais novas quebravam a compilação (o `yawc` 0.4.4 e o `merman-core` 0.8.0); o build de dev pede o `util/debug-embed` para achar os assets e o `runtime_shaders`, porque a máquina não tem o Metal Toolchain do Xcode; e a `HighlightKey` do editor é um enum fechado, e o spike usa a variante indexada `ConsoleAnsiHighlight(n)`. **Números** (8 núcleos, `opt-level = 3` nas dependências, como o perfil do workspace): build limpo do app, sem `sccache`, 12 min 8 s; incremental, com uma linha mudada no crate do app, 5,3 s; o `target/` do build limpo ocupa 2,9 GiB; o binário de dev tem 138 MB, com os assets embutidos; o clone do Zed em `~/.cargo/git` ocupa 0,8 GiB; antes do commit que mede a cobertura, o disco livre caiu de 45,0 GiB para 34,2 GiB, e o `target/` da worktree subiu de 7,9 GiB para 17,6 GiB (o build de dev do app, o de testes com o `test-support` do GPUI e o do clippy); com a cobertura adiada, o portão de um commit só do crate do app levou 1 min 44 s, e o de um commit que muda o `Cargo.toml` da raiz, que valida o workspace inteiro (2972 testes), levou 15 min 13 s. **Plataformas:** o `cargo check --target` de Linux e de Windows para nos scripts de build nativos, antes de chegar ao Rust do app. No Linux, falta o compilador C cruzado (`x86_64-linux-gnu-gcc`) para o `zstd-sys`, o `ring`, o `aws-lc-sys`, o `libsqlite3-sys`, o `tree-sitter` e o `wasmtime`, e o `pkg-config` cruzado para o `fontconfig` e o `wayland`. No Windows, falta o compilador C do MSVC para os mesmos crates C e o `llvm-rc` para o manifesto do `gpui`. Os dois pedem um toolchain cruzado (por exemplo o `cargo-zigbuild`) ou um runner de CI na plataforma. **Decisão do Felipe (25/11):** o caminho A, com o título no estilo live preview: maior fora da linha do cursor e em markdown (`## …`, negrito, tamanho do corpo) na linha do cursor. Os custos acima ficam aceitos, e o `machine.disk_min_free_gib` continua em 20 GiB, separado dos 10 GiB do portão. |

## Rodada 8: thread sem projeto

| Id | Decisão |
|---|---|
| L42 `thread-without-project` | **Decisão do Felipe (25/11), depois do #136:** a thread sem projeto entra no M6a (#155). Na referência, a ação `NewEmptyThread` (⌘⇧N) "Creates a new thread without an associated project.", o menu "New Thread in" oferece "No Project", e a seção "Threads" da sidebar lista essas threads (`m6-reference-shell.md` §5.1 e §10); no banco dela, o `primary_repository_id` da thread aceita nulo. No Trama, a thread sem projeto roda numa pasta própria dentro da instância (`threads/<thread>`), sem git e sem checkout para a pessoa: não tem Merge, branch nem checkout isolado. Turnos, settings, permissões e threads filhas funcionam como em qualquer thread. A sidebar mostra essas threads na seção "Threads", com o status, e a seção some quando não há nenhuma; o botão "New Thread" do cabeçalho de seção abre o menu "New Thread in" com "No Project", e ⌘⇧N faz o mesmo. A barra do compositor não mostra checkout nem branch, e mantém o "Add Project to Thread". Por dentro, a pasta é o checkout de um workspace que as listas de projetos deixam de fora, um por thread. |

## Rodada 9: o checkout do fork, o sandbox do CLI e a pasta da thread sem projeto

| Id | Decisão |
|---|---|
| L43 `fork-isolated-copy` | **Decisão do Felipe (25/11), depois da revisão do #142:** o Fork da thread ganha uma cópia isolada do checkout da thread de origem, com as mudanças que ela ainda não commitou, como a referência ("This fork is isolated from its parent thread", "It starts with an isolated copy of the parent thread", `m6-reference-thread-view.md`). Isso cobre o workspace virtual, em que o fork não usa os repositórios originais, e o arquivamento da origem, que não apaga a cópia do fork. A thread sem projeto (#155) ganha uma cópia da pasta `threads/<thread>`. O fork mostra o aviso da referência com "Dismiss", e lê as saídas paginadas que a origem gravou. **Como o #142 fez:** a cópia sai de onde a origem trabalha (a pasta original em `local`, a cópia dela quando isolada), no mesmo commit e com os arquivos soltos; o merge do fork vai para o checkout de origem da origem; sem espaço para a cópia, o fork não nasce; o "Dismiss" vale até o app fechar (a referência guarda `subthread_introduction_acknowledged`); o fork guarda a própria cópia das páginas; apagar a origem leva os forks e as cópias deles, com o `--discard` quando um fork tem trabalho não mesclado. |
| L44 `sandbox-own-runtime` | **Decisão do Felipe (25/11), no #139:** exceção à L02. O `trama run --sandbox` roda num runtime próprio mesmo com o app aberto, em vez de falar com o app pelo socket. |
| L45 `delete-no-project-folder` | **Decisão do Felipe (25/11):** complemento à L42. Apagar uma thread sem projeto apaga também a pasta `threads/<thread>` e o workspace oculto dela. Fica para o #143. |

## Rodada 10: a seção Unread, a ordem Last Response e onde ficam Group By e Sort By

| Id | Decisão |
|---|---|
| L49 `unread-section-setting` | **Decisão do Felipe (26/11), no #144:** a seção Unread fica atrás da setting `unread_section`, desligada por padrão, como a setting experimental `native.unread_section` da referência ("Gathers unread threads into a sidebar section below Pinned. A thread returns to its usual place once you have opened it and moved on.", `m6-reference-shell.md` e `m6-reference-settings-ui.md`). Com a setting desligada, a thread não lida fica no lugar dela, só com o indicador. |
| L50 `last-response-answered-turns` | **Decisão do Felipe (26/11), no #144:** a ordem Last Response conta só os turnos que o agente respondeu. Um turno que falhou ou foi cancelado antes de qualquer resposta do agente não muda o horário da última resposta; um turno que falhou ou foi cancelado depois de parte da resposta conta, pelo fim dele. A referência só nomeia a ordem (`SidebarSort::LastResponse`, "Last Response", `m6-reference-shell.md`), e não achei no decompilado qual evento ela usa. |
| L51 `sidebar-filter-menu` | **Decisão do Felipe (26/11), no #144, corrigida no #172 (28/11):** Group By e Sort By ficam no menu Filter Threads da sidebar, que grava as chaves `thread_list.group_by` e `thread_list.sort_by`. A referência tem os dois nos dois lugares: na janela de Settings, na seção Organization (`portable.thread_list.group_by` e `portable.thread_list.sort_by`, `m6-reference-settings-ui.md`), e no menu Filter Threads, como mostra o print 25 de 28/11 (`notes-m6/menus/filter-menu-25.png`). O texto anterior dizia que a referência os tinha só na janela de Settings. O menu do print é curto, com um submenu (›) por linha e a escolha em vigor em cinza à direita: Filter by (Projects, Owners, Subthreads, Tags), uma divisória, Group by e Sort by, uma divisória e Display (Threads Per Project, Subthreads Per Thread, Show Tag Names) (`m6-reference-shell.md`). |

## Rodada 11: o corte do limite por projeto, as threads filhas e o Unarchive

| Id | Decisão |
|---|---|
| L52 `limit-cuts-by-active-order` | **Decisão do Felipe (27/11), no #144:** o limite de threads por projeto (`thread_list.threads_per_project`) corta pela ordem ativa, como a referência: ficam à mostra as primeiras na ordem de `sort_by`, e as últimas ficam atrás do "Show more". Só na ordem Creation Time as escondidas são as mais antigas. A referência diz "Limit top-level threads in each project. Show more reveals all remaining threads without changing this preference." (`m6-reference-shell.md` §5.7). O critério do #144 dizia "esconde as mais antigas" e passa a dizer "esconde as últimas na ordem ativa". |
| L53 `subthreads-and-unarchive` | **Decisão do Felipe (27/11), no #144:** entram no #144, com TDD e conferidos na referência, os filtros e o limite próprios das threads filhas e o Unarchive de uma thread arquivada, que remonta o checkout como manda a K13. **Na referência:** a setting `thread_list.subthreads` (`SubthreadVisibility`, com os campos `plain`, `reviews`, `land` e `subagents` e os rótulos Plain, Reviews, Merge e Subagents; o texto anterior dizia "Merges", e o submenu da referência diz "Merge", correção do Felipe de 28/11 no #180) "Choose which kinds of child threads appear in the sidebar."; `thread_list.subthreads_per_thread` (5, 10, 25, 50 ou All) "Limit direct child threads, including subagents, under each parent. Show more reveals all remaining children without changing this preference."; os dois ficam no menu Filter Threads, na parte Subthreads (`m6-reference-shell.md` §5.5 e §5.7, `m6-reference-settings-ui.md` §4.3). O menu da thread tem "Archive"/"Unarchive" (`ReopenArchivedThread`, "Restores the current thread from the archive."); lá, arquivar não apaga a pasta, e desarquivar só traz a thread de volta. **Como o #144 fez:** os quatro tipos começam ligados, e o limite começava em `all` (o #180 passou o padrão para 10, L79); uma filha escondida leva junto as filhas dela; o `land` vale para as threads de merge do botão Merge (#153), que ainda não existem; o limite das filhas corta pela ordem ativa, como a L52. No Trama, arquivar desmonta e apaga a cópia (K13), e o Unarchive a remonta: a peça git volta como worktree na branch que guardou o trabalho, e a peça sem git volta com a linha do tempo dela; uma peça cujo trabalho já tinha sido mesclado, e cuja branch ou linha do tempo saiu, ganha uma cópia nova, como uma thread isolada nova. Sem disco ou sem como montar, a thread volta em `local`, com o motivo num aviso, como na criação da cópia. |

## Rodada 12: o Inbox no banco e os forks no Inbox

| Id | Decisão |
|---|---|
| L58 `inbox-persisted-and-paged` | **Decisão do Felipe (27/11), no #152:** as notificações do Inbox e o estado de lida ficam no banco local, numa migração nova (`0046_inbox_notifications`), e sobrevivem ao reinício do app. O runtime grava cada notificação antes de avisar o canal da instância, então o CLI sozinho também grava, e apagar a thread apaga as notificações dela. O pedido aberto continua só em memória, porque ele vive e fecha com o processo. **Na referência:** as notificações vêm do servidor, em páginas (`NotificationBackend::list` pede `/client/notifications` e, para a página seguinte, `?before_id=<id>`; o tamanho da página fica com o servidor), com "Load Older Notifications", "Loading…" e "No unread notifications in the loaded pages" (`m6-reference-shell.md` §7). O Trama pagina igual, no banco local: páginas de 50, da mais nova para a mais velha, pelo id da mais velha carregada. "Mark All As Read" marca também as que não foram carregadas ("Marks all active inbox notifications read."). |
| L59 `inbox-forks` | **Decisão do Felipe (27/11), no #152:** o Inbox também avisa dos forks locais criados por Fork Thread e Start Review, além das threads dos subagentes. O texto é o prefixo da referência, "Fork created:", para os dois tipos de fork (`m6-reference-shell.md` §7, que lista "Fork created:" entre os tipos de notificação). Isso revê a L30, que deixava os forks de fora por virem do servidor da referência. |

## Rodada 13: o texto colado grande como anexo

| Id | Decisão |
|---|---|
| L46 `paste-attachment-on-demand` | **Decisão do Felipe (25/11), no #150:** um texto colado grande vira anexo que o modelo lê sob demanda pelo `read_file`, com a URI `attachment://<id>/<arquivo>`, como a referência. Até o #150, o anexo do #140 ia inteiro no prompt. O `composer.paste_attachment_chars` continua em 2000, e o Fork da thread copia os anexos, como já copiava as imagens. **Na referência:** `Thread::add_pasted_text` guarda o texto com um id novo e a URI `attachment://<id>/pasted-text.txt` (`is_thread_attachment_uri` confere o esquema, o id e um nome sem `/`), e a descrição do `read_file` diz "To read an attached paste, use its exact `attachment://<id>/<filename>` URI. `worktree` is ignored for attachments. Attachments are immutable and survive later turns. Prefer line ranges or grep to inspect large attachments; output is paginated when necessary."; uma URI errada volta com "invalid attachment URI; use the exact attachment:// reference from the conversation". **Como o #150 fez:** o runtime guarda cada anexo de uma mensagem em `attachments/<id>/<nome>` nos arquivos da thread, com o id tirado do hash do texto, e o modelo recebe um `<attachment name=… lines=… uri=…>` no lugar do texto; o `read_file` lê a URI com as linhas numeradas, os intervalos e as páginas de qualquer arquivo, e recusa a URI de um anexo que a thread não tem. O texto continua gravado na mensagem, para o transcript, o título e a compactação. Um agente externo (ACP) não tem o `read_file` do Trama e continua recebendo o texto inteiro. Uma mensagem gravada antes do #150, sem id, também vai com o texto. O `grep` não lê anexos. |

## Rodada 14: quando o land conta como feito e o menu sem skill

| Id | Decisão |
|---|---|
| L60 `land-done-on-main` | **Decisão do Felipe (27/11), no #153:** o land só conta como feito quando a mudança chega na `main`. A skill embutida faz commit, push e PR, espera o CI verde, faz o merge do PR na `main` (`gh pr merge`) e só então devolve `<land-result outcome="landed" …>`, com o commit da `main` que traz a mudança. Se não consegue mesclar (CI vermelho, conflito, PR recusado ou fechado), devolve `outcome="failed"` com o motivo. O texto "Merged changes into main" só aparece no `landed`; o `failed` mostra "Merge Failed". O protocolo que o Trama manda junto de qualquer skill de land, a do projeto também, diz a mesma regra. Sem remoto, o `merge_checkout` na pasta de origem continua valendo como land; com um remoto que não aceita PR, a skill devolve `failed`. **Na referência:** a skill embutida commita, faz push, abre o PR e espera o CI, e devolve o mesmo bloco (`m6-reference-product-flows.md` §5); não achei no decompilado se ela mescla o PR. Isso revê a L23 e o texto anterior da skill, que dava `landed` com o PR aberto e o CI verde e mandava não mesclar o PR. |
| L61 `land-menu-without-skill` | **Decisão do Felipe (27/11), no #153:** num projeto sem skill de land, o menu do Merge mostra as duas opções: "Merge Changes", que roda a skill embutida, e "Create Merge Skill", que abre a thread filha com o prompt da referência ("Opens a subthread to create this project's merge skill."). O critério do #153 dizia só "Sem skill, aparece 'Create Merge Skill'". |

## Rodada 15: a revisão final do M6a

| Id | Decisão |
|---|---|
| L47 `prune-keeps-live-fork-copy` | **Decisão do Felipe (25/11), na revisão final do #142:** o prune não recolhe a cópia de um fork vivo. O fork fica sempre isolado da origem, mesmo quando a cópia dele parece sem uso. |
| L48 `start-review-like-reference` | **Decisão do Felipe (25/11), na revisão final do #142:** o Start Review só aparece nos tipos de thread em que a referência mostra, e não numa thread de review. |
| L54 `limit-spares-threads-section` | **Decisão do Felipe (27/11), no #144:** o limite de threads por projeto (`thread_list.threads_per_project`) não corta a seção Threads, a das threads sem projeto. Ela não é um projeto. |
| L55 `filter-menu-limit-sections` | **Decisão do Felipe (27/11), no #144:** no menu Filter Threads, as opções de limite ficam em duas seções, "Threads Per Project" e "Subthreads Per Thread", como as duas settings. O menu rola quando não cabe na janela de 780 px. |
| L56 `keep-thread-unarchive` | **Decisão do Felipe (27/11), no #144:** o comando `trama thread unarchive` fica, ao lado do Unarchive do menu da thread. |
| L57 `auto-tag-like-reference` | **Decisão do Felipe (27/11), no #145:** o Auto-tag funciona igual à referência. Roda só pelo item "Auto-tag Thread" e aplica uma tag por clique. Reaproveita a tag existente quando o nome bate (`tag_names_match`); se nenhuma bater, cria uma tag nova com a cor menos usada entre as 8. Usa o modelo auxiliar, o mesmo dos resumos, e não o `Purpose::Title`. O prompt leva `<existing_tags>`, `<thread_title>` e `<transcript>`, e a resposta é `{"name":"..."}`. Mostra "Choosing a tag…" enquanto roda. **Na referência:** `bin@162261304`, `_misc/_closure_0__00770358.c:118-282` e `_misc/palette_ask_model_0083767c.c:62-146`. Até o #159, o Trama aceitava vários nomes. |
| L62 `parity-after-alpha` | **Decisão do Felipe (27/11):** as lacunas de paridade com a referência que ficaram fora dos tickets do M6a vão para um ticket de paridade, logo depois da alfa e antes do marco de tradução: no Inbox, o agrupamento por data, o "Mark As Read" de um item e o ⌘↩; as buscas no Add Project, no seletor de modelo e no Vim; o menu Work In; favoritar uma tag no gerenciador; o mapa cor → tag; os itens Reveal, Open in Zed e Copy Path no menu do projeto; e as ações de teclado do painel Highlights. |
| L63 `land-target-default-branch` | **Decisão do Felipe (27/11), no #153:** o alvo do land é o branch principal do repositório, o branch padrão do remoto (`main`, `master` ou outro), e não o nome `main` fixo. O texto "Merged changes into …" mostra esse branch. Isso completa a L60. |
| L64 `runner-selector-out` | **Decisão do Felipe (27/11), no #151:** o seletor de runner sai da barra do compositor, com o ícone de monitor e os textos "Large 8 CPU / 16GB RAM" e "Available with Trama VIP". Ele volta só com o runner remoto, no marco de conta e servidor. |
| L65 `app-identifier` | **Decisão do Felipe (27/11), no #157:** o identificador do app é `io.github.felipeoff.trama`. |
| L66 `question-mark-plain-text` | **Decisão do Felipe (27/11), no #147:** o `?` vira texto comum no rascunho, como a referência faz com o chat mode desligado. O critério do #147 passa a dizer isso. |
| L67 `timeline-merge-without-git` | **Decisão do Felipe (28/11), no #161:** numa thread de projeto sem git, cuja cópia é do tipo timeline, o Merge traz as edições de volta para a pasta do projeto pelo merge local da K11, com a mesma confirmação. A referência sempre roda a skill de land; aqui o Trama diverge dela. O texto do #159 e o critério ligado à L42 passam a dizer isso. |
| L68 `pending-after-alpha` | **Decisão do Felipe (28/11), no #161:** as pendências do #159 que ficaram abertas vão para o #162, depois da alfa. O Merge escondido nas mesmas threads em que o Start Review fica escondido vai para o #160. |

## Rodada 16: as decisões de 28/11 e 29/11 depois da alfa (#180)

| Id | Decisão |
|---|---|
| L69 `cli-alone-waits-for-app` | **Decisão do Felipe (28/11), no #180, revisa a H23 do M4:** um `trama run` que roda sozinho (o app estava fechado na partida, ou com `--sandbox`, L44) e não pode perguntar, sem terminal ou com `--json`, deixa cada pedido ao app aberto: o pedido de permissão, a pergunta do agente, a pergunta do servidor MCP e a confirmação do Trama esperam a resposta do app, no card da thread e no Inbox, como a referência faz quando o CLI é cliente do app. Vale a primeira resposta. Sem app no socket, ou quando o app fecha, o pedido é cancelado como antes (`cancelled` para o agente, `decline` para o servidor MCP, e a tool não roda). Um pedido que o CLI larga, porque o turno acabou ou foi cancelado, fecha também no app. A linha do stderr diz "it waits for an answer in the Trama app" quando o app ouviu o pedido. **Como o #180 fez:** o runtime ganhou o `Runtime::wait_for_app`, que guarda o pedido enquanto o app o ouve pelo socket. |
| L70 `project-names-in-settings` | **Decisão do Felipe (28/11), no #160:** o nome dado em "Rename in Sidebar" fica na setting `sidebar.project_names`, e não no estado local, como a referência faz (`local_project_names`). Assim o agente lê e muda o nome, como manda a regra das settings do `CLAUDE.md`. |
| L71 `hide-project-keeps-thread` | **Decisão do Felipe (28/11), no #160:** esconder o projeto da thread aberta ("Remove from Sidebar" ou o filtro Projects) mantém a thread aberta. |
| L72 `tag-shortcuts-in-db` | **Decisão do Felipe (28/11), no #160:** o mapa cor → tag dos atalhos de cor do menu da thread fica no banco, junto das tags (migration `0056_tag_color_shortcuts`), porque é dado das tags e não configuração. A referência guarda o mapa ao lado das tags (`StoredThreadTags::color_shortcut`). |
| L73 `highlights-wrap` | **Decisão do Felipe (28/11), no #180:** no painel Highlights, ir para o próximo no último item volta ao primeiro, e ir para o anterior no primeiro vai ao último, como no Inbox. A revisão do #160 tinha feito a navegação parar na ponta. |
| L74 `keymap-file` | **Decisão do Felipe (28/11), no #167:** o Keymap (⌘/) do menu da conta abre o `keymap.json` da instância, e o app lê esse arquivo, como o Zed: uma entrada do arquivo sobrescreve o atalho padrão no mesmo contexto. O formato, o escopo e o efeito estão no `docs/settings.md`. **Como o #180 fez:** o app lê o arquivo quando a janela abre, no formato do `keymap.json` do Zed (`settings::KeymapFile`), com os atalhos dele depois dos padrões; um arquivo que não é JSON válido fica de fora e valem os padrões. A referência guarda os atalhos mudados nas settings (`native.keymap`, uma lista de `BindingOverride`), e a página Keymap fica para o M6c. |
| L75 `whats-new-latest` | **Decisão do Felipe (28/11), no #167:** o What's New abre `releases/latest`, e não mais a release fixa da versão do app. |
| L76 `automatic-compaction-per-thread` | **Decisão do Felipe (28/11), no #168:** o ✓ de "Automatic Compaction" do menu do contexto vale para a thread aberta e fica gravado com ela, e a setting `compaction.automatic` dá só o padrão, como a referência (`Thread::auto_compaction_enabled`, um `Option<bool>` da thread). **Como o #180 fez:** os modos ficam na tabela `thread_compaction_modes` (migration `0059`); um modo que a thread nunca mudou segue a setting. **Divergência observada na revisão do 180a:** a referência copia o padrão de compactação automática quando cria uma thread com modelo definido (`initialize_new_thread_settings_008619bc.c:55`). No Trama, mudar a setting também muda o comportamento das threads existentes que ainda seguem o padrão. **Resolvida no #181:** L94. |
| L77 `soft-compaction-mode-and-budget` | **Decisão do Felipe (28/11), no #168:** "Soft Compaction" vira um modo da thread, com ✓, que corta os resultados de tool antigos por um orçamento de bytes, como a referência, e não mais pelo corte fixo (6 mensagens, 600 e 300 caracteres). O orçamento é a setting `compaction.soft_max_bytes`. **Na referência:** `ThreadView::toggle_soft_compaction` vira o `Thread::set_soft_compaction_enabled` da thread (`toggle_soft_compaction_0357d8cc.c`), o "Compact Now" usa a compactação suave com o modo ligado (`compact_now_035653f8.c` chama `soft_compact`), e `summary::soft_compaction_maximum_bytes` limita o orçamento recebido a 64 KiB (`0x10000`) ou a 128.000 bytes numa thread filha em que a mãe tem uma marca que não decodifiquei (`soft_compaction_maximum_bytes_0388edec.c`). **Como o #180 fez:** com o modo ligado, a compactação no gatilho e o "Compact Now" usam a suave; enquanto o que a thread manda passa do orçamento, o resultado mais antigo que sobra vira uma nota do corte, e os da mensagem mais nova ficam inteiros. O padrão do modo sai do `compaction.method` (`soft`). O Trama usa um orçamento só, sem o caso da thread filha. **Revista no #181:** L93. |
| L78 `context-kb-decimal` | **Decisão do Felipe (28/11), no #168:** o KB do menu do contexto segue a base da referência. **Na referência:** cada linha do breakdown sai do `util::size::format_file_size(bytes, true)` do Zed (`render_prompt_structure_breakdown::{closure#1}`, `next_03a6933c.c:634`), na base 1000 (`1.0KB` a partir de 1000 bytes). O Trama passou a chamar a mesma função, e a base 1000 da revisão fica. |
| L79 `subthreads-default-ten` | **Decisão do Felipe (28/11), no #169:** o padrão de `thread_list.subthreads_per_thread` passa de `all` para 10, como no print 25. Isso revê o "o limite começa em `all`" da L53. |
| L80 `turn-summary-rules` | **Decisão do Felipe (28/11), no #171:** o resumo do turno tem uma frase de até 35 palavras, como na referência. Uma thread de agente externo (ACP) nunca é resumida, pela mesma razão do título: o conteúdo dela não vai para outro modelo. O modelo do resumo segue a H19, e a setting própria `turn_summary.model` permite trocar. |
| L81 `projects-filter-lists-all` | **Decisão do Felipe (28/11), no #172:** o filtro Projects do menu Filter Threads grava na `thread_list.hidden_projects`, e o submenu lista todos os projetos, os ocultos também, para permitir reexibir um oculto (#160). |
| L82 `subagent-shares-checkout` | **Decisão do Felipe (28/11), no #171:** a thread do subagente usa o mesmo checkout da mãe, então não existe o status "Waiting for worktree synchronization" da referência. |
| L83 `open-in-tab-later` | **Decisão do Felipe (28/11), no #171:** o ⌥⇧↩, que abre a thread em aba, fica para quando existirem abas. |
| L84 `thread-mention-link` | **Decisão do Felipe (29/11), no #173, parte 180b:** a thread mencionada com @ vai como link, e não como anexo. O agente ganha a tool `read_thread`, que lê a thread por id com paginação, igual à ferramenta de threads da referência, e respeita a redação de segredos. **Como o #180 fez:** a `read_thread` recebe `thread_id` e `page` e devolve a conversa em páginas de até 16 KiB, o tamanho em que a referência troca o transcript pelo resumo em cache, com "Page N of M" no fim. O conteúdo vem do banco. A tool aplica a redação atual antes de paginar, e o executor redige o resultado de novo, como o de toda tool (J40). Um agente ACP recebe o link como texto, como na referência. |
| L85 `trama-help-skill` | **Decisão do Felipe (29/11), no #173, parte 180b:** "Ask about using Trama" não manda mais a documentação como anexo. Ela vira a skill embutida `trama-help`, carregada sob demanda como a `delta-help` da referência, e o item do @ só aponta a skill. **Como o #180 fez:** o item do @ insere `[Trama](trama://skill/trama-help)`, no formato do link `delta://skill/` da referência. A skill fica no catálogo de todo turno de provider, como `builtin`, sem o menu `/` (`user-invocable: false`), e por isso a listagem e a tool `skill` sempre aparecem, como na referência. **Divergência:** a referência baixa o `delta-101.md` do site; o Trama embute o guia da paleta e o `README.md`, e a referência das settings fica na operação `schema` da `trama_settings`, porque o `docs/settings.md` passa do limite de 100 KiB de uma skill. |
| L86 `background-terminal-turn` | **Decisão do Felipe (29/11), no #175, parte 180b:** se um comando do agente em segundo plano termina com a thread parada, o runtime abre um turno sozinho com o `<terminal-notification>`, como a referência. Um turno que já roda recebe o aviso na rodada seguinte. A fila de prompts e o cancelamento são respeitados. O aviso sai quando o comando termina, estoura o tempo ou é parado, e não quando escreve saída, como a referência. **Como o #180 fez:** o fim de um comando avisa o runtime, que abre o turno se a thread não tem turno aberto; um turno aberto entrega o aviso na rodada seguinte e, ao fechar com aviso pendente, acorda a thread, salvo se a pessoa o cancelou. O fim por arquivar, remover o checkout ou fechar o app não abre turno. O turno abre no modelo do último turno, sem as referências, os hooks de prompt nem o pedido de título de um envio da pessoa, e o app o segue em stream. A referência faz isso no app (`UserSession::wake_thread_for_terminal_notice`, que reage a `AgentTerminalNoticeReceived`). |
| L87 `comment-draft-and-stream` | **Decisão do Felipe (29/11), no #177, parte 180b:** o rascunho do comentário ainda não enviado fica gravado e volta quando a thread é reaberta, e a resposta do agente dentro da cadeia aparece em stream, como na referência. O ⌥↩ e o botão que mostra ou recolhe a cadeia ficam. **Divergência registrada:** o comentário continua gravado dentro da mensagem; a referência usa um `CommentSet`. **Como o #180 fez:** o rascunho fica na tabela `comment_drafts` (migration `0060`), um por thread, com o texto redigido, e some ao cancelar ou quando o envio ou a gravação da nota é confirmado; uma thread aberta de novo, inclusive depois de reabrir o app, mostra o comentário sob o trecho. A resposta em stream entra na cadeia até onde chegou, assim que o seletor `<quote>`, `<context>` ou `<comment>` fechou. |
| L88 `palette-ask-and-recent` | **Decisão do Felipe (29/11), no #178:** o Ask da paleta segue a referência: usa o modelo escolhido no compositor e o prompt dela (manifesto, introdução e pergunta, sem o conteúdo da thread). As Recent Threads mostram 4 threads, como a referência. **Divergência observada na revisão do 180a:** a referência lê `ThreadView::selected_model` (`palette_ask_model_0083767c.c:62`). O Trama consulta o modelo do último turno salvo, ou o padrão quando ainda não houve turno. Uma troca feita no compositor só afeta o Ask depois de um turno no novo modelo. **Resolvida no #181:** L95. |
| L89 `terminal-mention-card` | **Decisão do Felipe (29/11), no #174:** no terminal aberto pelo `@terminal:`, a seta ▾ dobra o cartão e o ícone da direita manda o terminal para o segundo plano, como a referência. **Divergência registrada:** o terminal do rascunho continua rodando depois do envio. |
| L90 `view-menu-palette-later` | **Decisão do Felipe (29/11), no #163:** o item "Command Palette…" do menu View fica para o #163 (M6b, a barra de menus). |
| L91 `tab-keeps-composer` | **Decisão do Felipe (29/11), no #167:** o foco por ⇥ e ⇧⇥ na janela inteira não rouba o ⇥ do compositor nem do terminal inline. **Como o #180 conferiu:** o ⇥ do compositor movia o foco para o controle seguinte, porque o app não ligava o ⇥ do editor. Agora o ⇥ e o ⇧⇥ indentam no compositor, como os `IndentMessage` e `IndentListItem` da referência. Os campos de uma linha e os trechos somente leitura do transcript passam as duas teclas para a navegação de foco da janela. O terminal inline mantém as duas teclas. |
| L92 `stable-tests` | **Decisão do Felipe (29/11), no #180:** os testes `terminal::the_transcript_menu_creates_an_inline_terminal`, `attached_projects::the_arrows_scroll_the_selected_project_into_view` e `default_model::a_turn_with_an_empty_catalog_uses_the_default_of_the_local_table` esperam uma condição observável, sem prazo curto, pela regra do `CLAUDE.md`. |

## Rodada 17: as correções do code review do pós-alfa (#181)

| Id | Decisão |
|---|---|
| L93 `soft-compaction-subagent-budget` | **Decisão do Felipe (29/11), no #181, revê o "orçamento só" da L77:** a compactação suave segue os tetos de `summary::soft_compaction_maximum_bytes` da referência (`soft_compaction_maximum_bytes_0388edec.c`): 64 KiB (`0x10000`) numa thread e 128.000 B (`0x1f400`) numa thread filha. A thread de subagente usa 128.000 B, e a thread mãe continua com 64 KiB. **Como o #181 fez:** o `compaction.soft_max_bytes` ganhou `maximum: 65536` no schema, e o validador do schema passou a conferir o `maximum`. A thread de subagente lê a setting nova `compaction.subagent_soft_max_bytes`, de 1 a 128000, com padrão 128000, para o orçamento dela também morar nas settings (regra das settings do `CLAUDE.md`). Um valor acima do teto recusa o arquivo, e um valor dado na hora acima dele vale como o teto. **Divergência:** na referência o teto vale para o valor que o chamador passa, que nas chamadas achadas sai do `compact_at_tokens` (`model_switch_compaction_source_02f48660.c:99`), e não de uma setting; a marca da mãe que decide o caso da filha não foi decodificada, e o Trama usa "é thread de subagente". |
| L94 `automatic-compaction-copied` | **Decisão do Felipe (29/11), no #181, resolve a divergência da L76:** a thread nova copia o `compaction.automatic` na hora em que é criada, como `initialize_new_thread_settings` da referência (`initialize_new_thread_settings_008619bc.c:55`). Mudar a setting depois só afeta as threads novas. **Como o #181 fez:** cada criação de thread do runtime (o primeiro prompt, a thread vazia de um projeto ou sem projeto, o fork e a thread de subagente) grava o valor em `thread_compaction_modes`, sem trocar um modo que a thread já escolheu. Uma thread criada antes do #181, que nunca mudou o próprio modo, segue a setting. **Divergência:** a referência copia só quando a thread nasce com modelo definido; o Trama copia em toda thread nova. |
| L95 `palette-ask-composer-model` | **Como o #181 fez a L88:** o Ask da paleta usa o modelo escolhido no compositor da thread aberta (`ThreadStore::next_model`), como `ThreadView::selected_model` da referência. Sem escolha, vale o do último turno; sem thread aberta, ou com o modelo de um agente externo, o modelo auxiliar padrão. A divergência da L88 deixa de valer. |
| L96 `tool-definitions-before-request` | **No #181 (#168):** antes do primeiro request medido, o detalhamento do contexto mostra Tool Definitions separado, estimado pelos schemas das tools nativas para o modelo selecionado no compositor, com `edit_file` ou `apply_patch` conforme o provider, `merge_checkout` e a descrição de sandbox quando ativa. As tools de servidores MCP entram na medição do request. A thread de um agente externo fica sem a linha. O System Prompt fica em zero até o primeiro request. |
| L97 `start-review-hidden-in-merge` | **No #181 (L48, L68):** o menu da própria thread esconde o Start Review numa thread de merge (`ForkKind::MergeSkill`), como já fazia o menu da sidebar: o Start Review some nas mesmas threads em que o Merge some, as reviews, as threads de merge e as de subagente, como `can_start_review_or_land` da referência. |
| L98 `kept-after-review` | **Decisão do Felipe (29/11), no #181:** ficam como estão: o ⌘N, o ⌘O e o ⌘W globais seguem o menu File da referência (print 2): New Thread, Add Project e Archive Thread; o "Turn Into Note" do cartão de comentário existe na referência; o "Comment on Selection" do menu Edit entra no #163. |
| L99 `thread-view-split-done` | **Decisão do Felipe (29/11), no #181 (#162): terminar a divisão do ThreadView agora.** **Como o #181 fez:** num commit só de reorganização, os buffers do documento foram para `Parts`, os formulários dos cards para `RequestForms`, o estado do rail para `RailState`, a última passada do markdown para `MarkdownPass` e os comentários entregues para `DeliveredComments`; o cursor no rascunho, os links, a introdução do fork, a barra do compositor e o layout e o desenho dos blocos foram para módulos próprios. O `impl ThreadView` principal ficou com cerca de 400 linhas de orquestração. Os testes GPUI do refactor passam sem mudança de asserção. As capturas variam com os horários e IDs dos dados de exemplo. A captura da thread de merge espera o texto da resposta e a introdução do fork, que muda a altura disponível, e posiciona o transcript no fim antes de gravar a imagem. |
| L100 `stable-tests-181` | **No #181, pela regra do `CLAUDE.md`:** o `model::the_request_asks_for_the_output_limit_of_the_model_in_the_catalog` desvia o título e o resumo do turno para a fila à parte do servidor, e conta só o request do turno. Os testes do `agent_background_terminals` decidem o aviso entregue e os turnos fechados com uma leitura só do transcript, aceitam o turno aberto pelo aviso cuja primeira rodada já entrega o aviso de outro comando e esperam a primeira linha da saída antes de ler o status. |

## Rodada 18: subagentes nativos (#170)

A referência está em `docs/research/m6-reference-native-subagents.md`. Os textos das tools saem do binário instalado (0.28.x), em que `spawn_subthread` substituiu o `spawn_subagent` legado.

| Id | Decisão |
|---|---|
| L101 `native-subthread-survives-parent-cancel` | **Decisão do Felipe (29/11), no #170, como a referência:** cancelar o turno da mãe não para os subagentes nativos. O `cancel_turn` da referência não chama nada que pare um filho (`cancel_turn_02cff8a0.c`, conferido no grafo). Cada subagente tem o seu Stop. Um subagente parado pela pessoa entrega à mãe "The user stopped this subthread before it returned a result. Open the subthread to review its progress.", com `status=cancelled`. O subagente do ACP continua fechando junto com a mãe, porque roda dentro do processo do agente externo. |
| L102 `parent-controls-subthread` | **Decisão do Felipe (29/11), no #170, acrescenta à referência:** a mãe faz tudo o que a referência permite: manda trabalho novo com `send_agent_message`, lê a thread do filho e puxa as mudanças dele com `merge_checkout`. O Trama acrescenta a tool `stop_subthread`, que a referência não tem: o agente da mãe para o turno em curso de um descendente seu, e só dos seus. A mãe recebe o relatório com `status=cancelled`. |
| L103 `profile-checkout` | **Decisão do Felipe (29/11), no #170, como a referência:** `worker`, `reviewer` e os perfis próprios recebem uma cópia isolada do checkout. As mudanças voltam à mãe só por um `merge_checkout` explícito. O `scout` usa o checkout vivo da mãe (`shared`). A L82 continua valendo para o subagente do ACP. |
| L104 `subagent-limits` | **Decisão do Felipe (29/11), no #170, como a referência, com a contagem pela instância:** `subagents.max_per_thread` (padrão 4) e `subagents.max_total` (padrão 8) contam os subagentes com turno rodando, não os que só existem. O total conta na instância inteira, pelos turnos vivos no banco, e não por processo como na referência ("across this Delta process"). O app e cada `trama run` dividem as vagas. O valor 0 pausa: o spawn devolve ao modelo "subagent spawning is paused by the concurrency settings". Acima do limite, o subagente não falha: entra numa fila com status "Queued", e as vagas giram entre as mães (`admit_turns`, `rotate_left`). Mudar a setting vale na hora. |
| L105 `subagent-result-delivery` | **Decisão do Felipe (29/11), no #170, como a referência:** o `spawn_subthread` volta quando a filha é aceita, com o id, o link e o status, sem esperar o fim. Com `start_failed`, a filha já existe e a mãe informa o id e o erro, sem criar outra. Quando a filha termina, a última mensagem do assistente chega à mãe como `<subagent-completion from="…" status="completed|failed|cancelled">…</subagent-completion>`. Uma filha sem mensagem final entrega "The subagent finished without a final assistant message.". A entrega usa a fila de prompt da thread (H21, D15): com a mãe ociosa, abre um turno novo; com a mãe em turno, entra entre rodadas. |
| L106 `subagent-profiles` | **Decisão do Felipe (29/11), no #170, como a referência:** três perfis embutidos, `worker` (todas as tools, o padrão), `scout` e `reviewer` (terminal e web, sem edição), e perfis próprios em `subagents.profiles.<id>`. Os campos são `name` (até 64 B), `description` (obrigatória, até 1.000 B), `checkout` (`isolated` ou `shared`), `prompt` (até 64 KiB), `model`, `thinking` (exige `model`) e `overrides.<provider>`. O id aceita `[a-z0-9_-]` e começa com letra ou dígito. Cabem até 10 perfis ativos, contando os embutidos. O perfil próprio tem as tools do `worker`. O `scout` não recebe as tools de spawn. Os outros perfis podem criar filhas, que reportam à mãe imediata. Os limites da L104 contam todas. |
| L107 `subagent-model` | **Decisão do Felipe (29/11), no #170:** o modelo do subagente sai, nesta ordem: do `model` pedido pela mãe, se `subagents.allow_parent_model_override` (padrão `true`) deixar; do `overrides.<provider da mãe>` do perfil; do `model` fixo do perfil. Senão, vale o modelo da mãe. A referência ainda usa um modelo por papel do perfil no provider da mãe (código, pesquisa, revisão), e esse mapeamento entra com o #183, no M6b. O esforço sai do `thinking` do perfil ou do sufixo `[effort=<level>]`, validado contra os níveis do modelo. `list_subagent_models` lista o modelo atual primeiro, depois os do mesmo provider, com os níveis de esforço de cada um. |
| L108 `subagent-delegation` | **Decisão do Felipe (29/11), no #170, como a referência:** `subagents.delegation` aceita `never` (as tools de subagente saem), `on_request` (só quando a pessoa pede) e `automatic`, o padrão, com os textos de prompt da referência. O nível `max` da referência fica de fora, porque o texto dele não foi achado. |
| L109 `send-agent-message-scope` | **Decisão do Felipe (29/11), no #170, como a referência, limitado ao workspace:** `send_agent_message` entrega a `parent`, a um filho ou a qualquer thread do mesmo workspace, pelo id ou pelo link, e acorda o destinatário: abre um turno, ou entra no turno em curso. Mandar para si mesmo é recusado. A descrição da tool é a da referência (`str@0xaca9ae8`). |
| L110 `subagent-hooks` | **Decisão do Felipe (29/11), no #170, revê a I01 do M4b:** `SubagentStart` e `SubagentStop` passam a disparar nos subagentes nativos, com a semântica do Claude Code. O matcher é o id do perfil. O `additionalContext` do `SubagentStart` entra no contexto do subagente antes do primeiro prompt. O `SubagentStop` recebe `last_assistant_message`, e um `decision: "block"` mantém o subagente rodando, com o `reason` como próxima instrução. A referência não dispara hook nos turnos do motor dela. O Trama já diverge nisso desde o M4b. |
| L111 `subagent-settings-json` | **Decisão do Felipe (29/11), no #170:** o #170 entrega as settings `subagents.*` no `settings.json`, no schema e no `docs/settings.md`, pela regra de Settings. A seção Subagents da janela de Settings, com delegação, os dois máximos, a escolha de modelo pela mãe e uma subpágina por perfil, entra com a janela de Settings do M6c. |
| L112 `subagent-tools-per-turn` | **No #170, pela ADR 0007:** as tools de subagente entram por turno, como a `merge_checkout`, e não na lista fixa das nativas. As tools dependem da thread (raiz, filha, perfil) e da delegação. O perfil fixa as tools da filha quando ela é criada, para o prefixo do cache não mudar dentro da thread. |
| L113 `global-subagent-queue` | **Decisão do Felipe (30/11), no #186, revê o rodízio da L104:** a fila dos subagentes nativos vira uma só na instância, coordenada pelo banco. O app e os `trama run` admitem da mesma fila, com o rodízio entre mães da referência (`admit_turns`), e uma filha "Queued" não depende do processo que a criou. A referência tem uma fila por processo. Entra no #189, junto com a retomada da entrega e da fila depois de uma queda, a falha ao iniciar, a retomada do H10 pela admissão e a espera de vaga em todos os turnos da filha. |
| L114 `stop-subagent-only-on-card` | **Decisão do Felipe (30/11), no #187, como a referência:** o "Stop Subagent" de uma filha nativa fica no cartão do transcript da mãe e no cabeçalho da filha, e não no menu de contexto da sidebar, que a revisão tinha acrescentado. Na referência, o `stop-subagent` só aparece no cartão e nos controles do cabeçalho (`subagent-header-controls`). |

## Rodada 19: as correções da revisão dos subagentes nativos (#190)

A revisão do #170 teve dois eixos, padrões e spec. As decisões abaixo fecham os pontos que mudavam comportamento. A referência não dispara hooks nos turnos do motor dela (L110), então as L115 a L118 tomam o Claude Code como base.

| Id | Decisão |
|---|---|
| L115 `subagent-stop-replaces-stop` | **Decisão do Felipe (30/11), no #190, como o Claude Code:** numa filha nativa, o `SubagentStop` dispara no lugar do `Stop`. Um hook `Stop` roda só na mãe e nas threads que não são subagente. |
| L116 `subagent-session-start` | **Decisão do Felipe (30/11), no #190, diverge do Claude Code pela I08:** a filha nativa dispara o `SessionStart`, porque cada thread é uma sessão. O contexto do `SessionStart` entra antes do contexto do `SubagentStart`. |
| L117 `subagent-start-every-turn` | **Decisão do Felipe (30/11), no #190, diverge do Claude Code:** o `SubagentStart` dispara a cada turno novo da filha, venha ele da mãe, de um `send_agent_message` ou da pessoa. O `additionalContext` não se repete no contexto. |
| L118 `subagent-hook-session-id` | **Decisão do Felipe (30/11), no #190, pela I08 e pela I20:** nos hooks da filha, `session_id` e `transcript_path` apontam para a própria filha, e o id da mãe vai num campo à parte. No Claude Code, apontam para a sessão principal. |
| L119 `send-now-respects-limit` | **Decisão do Felipe (30/11), no #190:** quando a reserva de uma filha vence com um "Enviar agora" pendente, o turno substituto passa pela admissão, respeita o limite de vagas e entra na frente da fila global (L113). |
| L120 `crash-during-isolation` | **Decisão do Felipe (30/11), no #190:** se o processo cai enquanto o checkout da filha é criado, a retomada fecha a filha como `failed`, com o motivo, e a mãe recebe o relatório. A retomada não recria um checkout pela metade. |
| L121 `trama-run-recovers-own-children` | **Decisão do Felipe (30/11), no #190:** um `trama run` retoma só as filhas órfãs descendentes da própria thread. O app retoma todas. Um `trama run` não espera o trabalho de outra thread para sair. |
| L122 `edit-and-send-now-queue` | **Decisão do Felipe (30/11), no #190, pela L104:** editar uma mensagem ou usar o "Enviar agora" numa filha, com as vagas cheias ou com a primeira tarefa ainda na fila, entra na fila e mostra "Queued", sem falhar. |
| L123 `cancelled-only-for-native-children` | **Decisão do Felipe (30/11), no #190:** um turno que termina `Completed` depois do Stop é gravado `Cancelled` só nas filhas nativas, onde isso decide o status do relatório à mãe. Nas outras threads, a resposta completa vale como `Completed`. A referência não mostrou esse caso. |
| L124 `stop-subthread-native-only` | **Decisão do Felipe (30/11), no #190, restringe a L102:** o `stop_subthread` para só descendentes nativos. O subagente do Claude Agent fica fora do alcance da tool, que recusa com uma mensagem clara. O Stop do #169 continua com a pessoa. |

## Rodada 20: importar o histórico do Delta (#179)

O spike rodou sobre uma cópia dos dados do Felipe, com o CLI do Delta 0.29.1 num sandbox (`docs/research/m6-delta-import-spike.md`). O precedente da referência é o `thread import conductor`: importa como threads gravadas, marca com a tag "Conductor", é incremental e imprime uma linha JSON por chat e uma de totais (`docs/research/m6-delta-import-research.md`, seção 4).

| Id | Decisão |
|---|---|
| L125 `delta-images-from-blob-table` | **Decisão do Felipe (01/12), no #179:** o CLI não exporta os bytes das imagens, só o `oid`. O importador lê os PNGs da tabela `local_history_blobs` da cópia do banco, em modo somente leitura e aplicando o WAL. É a única leitura direta do banco do Delta. |
| L126 `delta-model-mapping` | **Decisão do Felipe (01/12), no #179:** cada turno importado guarda o modelo original para exibição. Ao continuar, a thread usa o mesmo modelo se ele existir num provider do Trama; senão, o modelo padrão, e a pessoa troca pelo seletor. |
| L127 `delta-acp-threads` | **Decisão do Felipe (01/12), no #179:** uma thread do Claude Agent entra como thread do Claude Agent, com o histórico visível. O próximo prompt abre uma sessão nova, e o Trama avisa que o agente não tem a memória da conversa antiga. **Revisão do Felipe (03/12), no #194:** a sessão nova recebe a conversa importada como texto, pelo `<trama-thread-history>`, como o Delta faz (o aviso dele diz que a próxima mensagem abre uma sessão nova "with the updated conversation"). O agente fica sem a sessão do Delta, não sem a conversa, e o aviso diz isso. O Trama não corta o histórico: numa thread do porte da maior do spike, o primeiro prompt leva cerca de 1 MB. |
| L128 `delta-children-and-forks` | **Decisão do Felipe (01/12), no #179:** pelo `thread tree`, uma filha com `agent_spawned` vira subagente nativo da mãe (L101); as outras viram forks. **Decisão do Felipe (05/12), no #195:** a filha importada entra como `worker` sem cópia do checkout. Se a pessoa continuar a filha, o primeiro prompt novo cria a cópia isolada a partir do checkout atual da mãe, antes dos hooks, como a L103 e a referência pedem; as mudanças voltam à mãe só por merge explícito. O fork importado entra com o próprio texto, que já contém o trecho herdado da mãe, sem copiar os turnos dela. |
| L129 `delta-skip-empty-and-broken` | **Decisão do Felipe (01/12), no #179:** uma thread vazia, ou que o próprio Delta não carrega, fica de fora e aparece no relatório final com o motivo. |
| L130 `delta-comments` | **Decisão do Felipe (01/12), no #179:** os comentários do Delta entram como comentários do Trama (#177), na mesma mensagem. |
| L131 `delta-import-entry-points` | **Decisão do Felipe (01/12), no #179:** o comando é `trama import delta`. O item "Import from Delta…" no menu entra com os menus do M6b (#163). |
| L132 `delta-import-isolation` | **Decisão do Felipe (01/12), no #179:** o importador repete o isolamento do spike. Ele copia os dados por clone, roda o CLI do Delta num sandbox sem escrita na pasta original (salvo `installation-locks/`) e sem rede externa, e recusa rodar com o Delta aberto. |

## Rodada 21: Comentários pendentes (#196)

A referência guarda vários comentários pendentes por thread (`Thread::pending_comments`, gravados no `CommentSet`) e os junta numa pilha no fim do transcript, acima do composer (`build_comments_summaries`, `append_trailing_pending_members`). O #177 guardava um pendente só.

| Id | Decisão |
|---|---|
| L133 `pending-comments-send-whole-turn` | **Decisão do Felipe (01/12), no #196:** o atalho de enviar no cartão ou na pilha faz o mesmo que no composer: manda o texto do composer, se houver, com todos os pendentes. Muda o comportamento do #177, que mandava o comentário sozinho. |
| L134 `pending-comments-summary-local` | **Decisão do Felipe (01/12), no #196:** no Delta o cabeçalho "N comments" é texto gravado no documento sincronizado da thread; o Trama não tem esse documento e desenha a pilha só na interface. A mensagem enviada continua mostrando "N comment(s) ⌄" como hoje. |

## Rodada 22: escopo e ordem do M6b

A referência não tem marcos. Os levantamentos estão em `docs/research/m6-reference-panes.md` e nas notas da rodada.

| Id | Decisão |
|---|---|
| L135 `m6b-scope` | **Decisão do Felipe (06/12):** o M6b é a árvore de arquivos, o painel de arquivos com abas e splits, o editor, o diff, os comentários em arquivo e diff, a barra de menus (#163), as lacunas de paridade (#164), os seletores do composer (#183), a cor por autoria (L37), o Vim no editor de arquivos (L38) e a detecção de agentes e modelos instalados (L140). O que aparecer fora disso vai para um marco seguinte. |
| L136 `m6b-order` | **Decisão do Felipe (06/12):** os tickets saem em três fases: primeiro os painéis (gaveta, árvore, Changes, painel de arquivos, editor, diff, comentários em arquivo e diff, autoria e Vim); depois a paridade e os seletores (#164 e #183); por último os menus (#163), que só ligam as ações das fases anteriores. |
| L137 `copy-link-needs-server` | **Decisão do Felipe (06/12):** "Copy Link to This Position" e "Copy Link to Location" pedem um link de compartilhamento ao servidor (`CopyLinkToLocation`) e ficam em cinza até o marco de conta e servidor, como o Share. O link local `worktree://<id>/<caminho>#L42` que o agente escreve já abre o arquivo na linha no M6b. |
| L138 `comments-on-files-and-diffs` | **Decisão do Felipe (06/12):** o Comentário vale para um trecho do transcript, de um arquivo ou de um diff, igual à referência: o botão tem três estados (escondido, visível e "Comment Mode On"), o comentário entra na mesma pilha de pendentes do #196 e vai ao agente no próximo envio. O glossário muda junto. |
| L139 `file-editor-autosave` | **Decisão do Felipe (06/12):** o editor de arquivos salva sozinho, como os editores da JetBrains: cada alteração vai ao disco do checkout sem ⌘S e sem marcador de aba modificada. A referência também não tem salvar. A gravação entra na linha do tempo como Edição externa da pessoa. |
| L140 `detect-installed-agents` | **Pedido do Felipe (06/12):** o Trama detecta na inicialização os agentes e modelos instalados, como a referência. O comportamento exato está na rodada 23 (L141 a L146). |

## Rodada 23: agentes e modelos na inicialização

A referência não procura agentes na máquina: não olha o PATH nem pastas fixas. Ela tem uma lista fixa de agentes (`acp_client::allowlist::policy_for_agent`: só `claude-acp` na 0.26.1; `claude-acp` e `codex-acp` na 0.30), cada um desligado até a pessoa ligar (`native.registry_agents.<id>.enabled`). Na inicialização ela captura o ambiente do login shell, registra os agentes ligados (`AcpHarness::register`), atualiza o adaptador deles pelo registry ACP em segundo plano e carrega os catálogos dos providers configurados. As chaves de ambiente entram uma vez só nas settings (`migrate_desktop_model_keys`). Ollama e LM Studio são só presets com `localhost`. A pessoa vê isso no onboarding "Choose your LLM provider" e em Settings › LLM Providers › Agent Connections.

| Id | Decisão |
|---|---|
| L141 `known-agents` | **Decisão do Felipe (06/12):** o Trama conhece sozinho, como a referência 0.30, o Claude Agent e o Codex, e também o Gemini, o Antigravity e o Kimi. O adaptador de cada um vem do registry ACP quando o agente está lá, como a referência faz; o ticket confirma o caminho de instalação dos que não estiverem. Os agentes declarados em `agents.<id>` continuam valendo. |
| L142 `startup-detection` | **Decisão do Felipe (06/12):** igual à referência. Na inicialização, para cada agente ligado, o Trama atualiza o adaptador em segundo plano e consulta o login dele (`auth/status`); os catálogos dos providers com credencial carregam em segundo plano. O Trama não varre o PATH. |
| L143 `agents-off-by-default` | **Decisão do Felipe (06/12):** igual à referência. Cada agente começa desligado, com o interruptor `agents.<id>.enabled`, que vale na hora. Uma migração liga os agentes que já têm thread no banco. |
| L144 `login-shell-environment` | **Decisão do Felipe (06/12):** a F19 continua: a chave é lida do ambiente a cada uso. O app herda o ambiente inteiro do login shell, como a referência, e não só o `PATH`; assim a chave exportada no `.zshrc` vale também com o app aberto pelo Dock. |
| L145 `probe-local-model-servers` | **Decisão do Felipe (06/12), diverge da referência:** na inicialização o Trama procura servidores locais de modelos em `localhost:11434` (Ollama) e `localhost:1234` (LM Studio), com prazo curto. Antes de listar, confere pela resposta própria de cada servidor que é mesmo o Ollama ou o LM Studio, e não outro serviço na porta. O servidor confirmado aparece no seletor com os modelos que ele lista, sem declarar nada. |
| L146 `agent-onboarding-and-settings` | **Decisão do Felipe (06/12):** igual à referência: o onboarding "Choose your LLM provider" na primeira abertura e a página Settings › LLM Providers › Agent Connections, com o interruptor, o "Sign In" e o "Refresh Account" de cada agente. Os dois entram quando as telas estiverem prontas: o onboarding e os estados do seletor no M6b, e a página de Settings junto com a tela de settings (M6c). |

## Rodada 24: gaveta, árvore, versões, conflito, diff, subthreads e autoria no M6b

A referência guarda os arquivos num documento sincronizado (CRDT) que o agente e a pessoa editam juntos. Daí saem o seletor "Latest", a ausência de conflito e a autoria por trecho. O Trama escreve no disco e sincroniza a árvore Automerge depois, por isso três destas decisões pedem peças novas.

| Id | Decisão |
|---|---|
| L147 `latest-selector-turn-revision` | **Decisão do Felipe (06/12):** igual à referência. O seletor do arquivo tem no máximo três itens: "Latest", a versão do último turno e "Historical revision", que só indica a versão aberta e não se escolhe. Fora de "Latest" o arquivo abre só para leitura, com o tempo relativo. Para isso o Trama sincroniza a árvore e grava os heads dela no fim de cada turno, de provider ou de agente ACP, ligados ao turno. |
| L148 `editor-disk-conflict` | **Decisão do Felipe (06/12), diverge da referência, que não tem o caso:** quando o arquivo muda no disco, o editor recarrega e mantém o cursor. Se houver edição da pessoa ainda não gravada, o Trama junta as duas linha a linha (merge de 3 vias com a versão que o editor carregou). Se as duas mexem nas mesmas linhas, fica a versão do disco, e um aviso oferece "Restore my edit". |
| L149 `unified-diff` | **Decisão do Felipe (06/12):** igual à referência. O diff é sempre unificado, sem visão lado a lado. O menu do diff tem Collapse All / Expand All Files, Mark All as Seen / Unseen e Show / Hide Comments. A base pode ser a branch padrão, o último commit ou o último turno (L147). |
| L150 `subthread-opens-in-tab` | **Decisão do Felipe (06/12):** igual à referência. Clicar no card de um subagente abre a subthread numa aba do painel; com o modificador, abre como principal. ⌥⇧↩ abre em aba (destrava a L83), e o botão "Open as Primary" leva a aba para a thread principal. Muda o comportamento de hoje, em que a subthread sempre abre como principal. |
| L151 `line-authorship` | **Decisão do Felipe (06/12), diverge da referência na origem do dado:** a autoria passa a ser por linha, num armazenamento novo. A cada gravação, do agente (tool ou ACP) ou da pessoa (editor), o Trama compara com a versão anterior e grava quem escreveu as linhas mudadas, com a thread e o turno. Linha mudada por fora do Trama fica sem autor. "Show Attribution Highlights" pinta as linhas com a cor de quem escreveu (L37). |
| L152 `right-drawer-one-panel` | **Decisão do Felipe (06/12):** igual à referência (`StoredRightPanel`). A gaveta da direita mostra um painel por vez: Project, Changes ou Highlights. O Highlights só abre quando a thread tem destaques. "Toggle Right Sidebar", sem painel escolhido, abre o Changes se a thread tem mudanças e o Project se não tem. |
| L153 `file-tree-behavior` | **Decisão do Felipe (06/12):** igual ao app instalado. Clicar numa pasta abre ou fecha a pasta, sem seta ao lado. A seleção acompanha o arquivo aberto, mas não muda quando a pessoa só troca de aba. O menu de contexto tem New File, New Folder, Collapse All, Rename (F2) e Delete. |

## Rodada 25: a pasta `.trama/` na árvore e a regra de "thread com mudanças"

Duas dúvidas que surgiram na implementação do #199. A referência não tem uma pasta equivalente à `.trama/` dentro do checkout, porque guarda os arquivos no documento sincronizado.

| Id | Decisão |
|---|---|
| L154 `trama-dir-visible` | **Decisão do Felipe (06/12), sem equivalente na referência:** a pasta `.trama/` continua visível na árvore de arquivos. Duas settings, as duas desligadas por padrão, deixam a pessoa mudar isso: `project_panel.hide_trama_dir` esconde a pasta na árvore, como o `.git`; `git.ignore_trama_dir` faz o Trama pôr `/.trama/` no `.git/info/exclude` do checkout, que é local e não entra no repositório, e tira a linha quando a setting volta a `false`. O `.trama/.gitignore` continua mantendo o marcador fora do git nos dois casos. Entram no #203. |
| L155 `thread-has-changes-until-diff` | **Decisão do Felipe (06/12):** até o #206, uma thread "tem mudanças", para a regra do "Toggle Right Sidebar" (L152), quando há mudança não commitada no checkout, fora o marcador, ou diferença com a branch padrão de `origin`. O #206 troca essa regra pelo diff contra a base escolhida, como na referência. |
| L156 `file-size-limits` | **Decisão do Felipe (06/12), a referência não mostra limite para texto:** o maior arquivo que uma aba do painel de arquivos abre vira setting da instância, em bytes: `file_pane.max_text_size` (padrão 2097152, 2 MiB) e `file_pane.max_image_size` (padrão 33554432, 32 MiB), documentadas no schema e no `docs/settings.md`, valendo na próxima abertura de arquivo. Os limites internos de decodificação de imagem (pixels e quadros) ficam fixos, como proteção. Acima do limite, a aba mostra "File too large" e o botão "Open in Default App", que abre o arquivo no app do sistema, como os links faziam antes do #200. |
| L157 `tab-drag-splits` | **Decisão do Felipe (07/12), no #201:** arrastar uma aba para a borda de um split divide o painel, e a aba vai para o split novo daquele lado; arrastar a aba para outra aba do mesmo split muda a ordem das abas. O Felipe confirmou que a referência faz o mesmo. |
| L158 `restore-missing-file` | **Decisão do Felipe (07/12), no #201: igual à referência.** Ao reabrir a thread, uma aba guardada cujo arquivo não abre (sumiu, virou pasta, deu erro ou não terminou de abrir no prazo) fecha sem toast e sem aba de erro, só com um aviso no log, como o `close_pane_item_restore` da referência. Depois, como o `prune_empty_pane_leaves`, um split que ficou sem abas sai, o outro lado do split ocupa o lugar dele, e uma árvore toda vazia vira um split vazio. Na restauração, a proporção de cada lado fica entre 0,1 e 0,9. O estado guardado nomeia o checkout pelo id do banco, e não pela pasta, para sobreviver quando o checkout muda de lugar. |
| L159 `thread-pane-divider` | **Decisão do Felipe (07/12), no #201: igual à referência (`RightSideLayout`).** A thread tem no mínimo 360 px e o painel de arquivos precisa de 360 px para aparecer, menos com zoom. Arrastar o divisor entre os dois muda a largura da thread; se o painel ficar com menos de 216 px, ele recolhe no trilho "Show Pane" (`resize_thread`). Ao soltar com o painel recolhido, a thread volta à largura de antes, o foco vai para a thread e nada é gravado; sem recolher, a largura da thread é gravada por thread, em px. O recolhimento vale só na sessão. Duplo clique no divisor volta a thread à largura automática. O trilho tem 12 px, a faixa do título no topo, um chevron de 14 px e o tooltip "Show Pane"; o clique, abrir um arquivo ou focar um split mostram o painel de novo, aumentando a janela se faltar espaço (`reveal_file_pane`). A gaveta da direita tem padrão de 260 px, mínimo de 180 e máximo de 600, e fecha quando é arrastada abaixo de 108 px. Numa janela estreita, a gaveta some primeiro e o painel de arquivos depois, e os dois voltam quando cabem. |
| L160 `deleted-file-tab` | **Decisão do Felipe (07/12), no #202: igual à referência.** Quando o arquivo de uma aba aberta é apagado no disco, a aba continua aberta com o último conteúdo, e o tooltip da aba diz "This file was deleted. Showing its last contents.". Uma edição nela é recusada com "Couldn't edit this file because it was deleted or replaced.". Se um arquivo novo aparece no mesmo caminho, a aba passa a mostrar esse arquivo. A mensagem "The linked file or location is no longer available…" fica só para o erro de abrir um link. |
| L161 `read-only-label` | **Decisão do Felipe (07/12), no #202, diverge da referência:** um arquivo sem permissão de escrita, ou que as tools de edição não gravam (`.git`, `.jj`, fora do checkout), abre só leitura, com o rótulo pequeno "Read-only" na barra da aba, no lugar onde a referência põe o "View only" de quem só tem acesso de visualização ao projeto. A referência não tem só leitura por permissão. |
| L162 `restore-overlapping-only` | **Decisão do Felipe (07/12), no #202, complementa a L148:** "Restore my edit" devolve as linhas da pessoa só nos trechos em que as duas versões se sobrepuseram; o resto do que veio do disco fica, e o que a pessoa digitou depois do aviso também. |
| L163 `acp-turn-user-edits-to-209` | **Decisão do Felipe (07/12), no #202:** uma gravação da pessoa no editor durante um turno ACP aberto, que hoje o fim do turno absorve como do agente e não chega ao bloco de Edições externas, fica para o #209 (autoria por linha), que já registra quem gravou cada linha. O #202 não mexe no runtime. |
| L164 `read-only-folder-reason` | **Decisão do Felipe (07/12), no #203, diverge da referência:** sem escrita na pasta (sem permissão no disco, ou dentro de `.git` ou `.jj`, que as tools de edição não gravam), New File, New Folder, Rename e Delete aparecem desabilitados no menu da árvore com o motivo "This folder is read-only, so you can't create files." (e "create folders", "rename files", "rename folders", "delete files", "delete folders"). A referência diz "You have view-only access to this project, so you can't …", porque o caso dela é o acesso só de visualização ao projeto, que o Trama não tem. |
| L165 `rename-folders` | **Decisão do Felipe (07/12), no #203, diverge da referência:** Rename (F2 e menu de contexto) vale também para pasta, com a mesma edição dentro da árvore e as mesmas validações de nome. As abas abertas de arquivos dentro da pasta renomeada passam para o novo caminho, com as edições pendentes, o cursor e o histórico de desfazer, depois do salvamento automático em curso, e o estado guardado das abas da thread (#201) passa a apontar o novo caminho. Os textos da referência só falam em arquivo ("Rename the selected file.", "rename the file", "rename files"), então ela provavelmente só renomeia arquivo (certeza média). |
| L166 `reference-newsletter-2026-11` | **Decisão do Felipe (07/12):** as novidades da newsletter da referência de novembro de 2026 entram na lista. O realce automático para cerca de 70 linguagens a mais vira o #225 e as fontes "ChatGPT Subscription" e "Grok" no agente nativo viram o #226, os dois no M6b. Cloud Runner e Personal Runners ficam no marco de ambientes remotos (comentário no #72), e achar as threads compartilhadas pelos colegas fica no de organização (comentário no #165). O agente nativo usando as abas do navegador no macOS vira o #227, no M6c. Destacar um trecho com nota já existe no Highlights. Como o app instalado é mais novo que o decompilado, cada item confere o comportamento na referência e passa pelo grill antes de ir para implementação. |
| L167 `vim-unknown-command` | **Decisão do Felipe (07/12), no #204, a referência não tem Vim (L38):** no editor de arquivos com `vim_mode`, uma linha de comando que não é comando mostra "Not an editor command: …", o texto do Vim, numa linha pequena e vermelha embaixo da aba, no estilo do "Pattern not found" do compositor, até a próxima ação no arquivo. |
| L168 `vim-extra-commands` | **Decisão do Felipe (07/12), no #204, a referência não tem Vim (L38):** além de `:w` (que não faz nada, porque o editor salva sozinho, L139) e `:q`, a linha de comando aceita `:wq`, `:x` e os nomes longos e com `!`, que fecham a aba como `ZZ` e `ZQ`, e `:` com um número, que vai à linha. Os outros comandos de ex dizem "Not an editor command" (L167). |
| L169 `vim-pattern-not-found` | **Decisão do Felipe (07/12), no #204, a referência não tem Vim (L38):** uma busca de `/`, `?`, `n` ou `N` que não acha nada no arquivo mostra "Pattern not found: …", com o texto e o estilo do compositor (#160), na linha de mensagens embaixo da aba, e o cursor fica onde estava, até a próxima ação no arquivo. |
| L170 `live-settings-only-vim` | **Decisão do Felipe (07/12), no #204:** o app vigia o arquivo de settings da instância só para o `vim_mode`, que passa a valer na hora no compositor e nas abas abertas. As outras settings do app desktop continuam com a regra de cada uma, até a tela de settings do M6c. A referência não tem Vim (L38). |
| L171 `vim-deleted-file-notice` | **Decisão do Felipe (07/12), no #204, complementa a L160, a referência não tem Vim (L38):** num arquivo apagado, os comandos do Vim que editariam o texto (`x`, `dd`, `p`, `r`, `>>`, `u`, `o` e os demais) mostram o mesmo aviso de edição recusada da digitação no modo insert, "Couldn't edit this file because it was deleted or replaced.". Mover e copiar não mostram nada. |
| L172 `recorded-version-before-last-turn` | **Decisão do Felipe (08/12), no #205, igual à referência, corrige a descrição da L147:** a "Recorded version" do seletor do arquivo é o arquivo **antes** do último turno, e não no fim dele, como o `last_turn_base_version` da referência ("No version of … is available from before the last turn."). Para isso, cada turno, de provider ou de agente ACP, sincroniza o checkout e grava os heads da árvore também no começo, antes das tools, sob a mesma reserva do salvamento automático e das tools, o que inclui as edições da pessoa desde o turno anterior; o fim do turno continua gravando. Um arquivo que não existia antes do último turno fica sem a versão, e a aba do Latest não mostra o seletor; uma versão de antes igual à Latest continua no menu. O mesmo estado é a base "Last Turn" do diff (#206). |
| L173 `m6b-usable-first` | **Decisão do Felipe (08/12), revê a ordem da L136 e a L146:** o app ainda não é usável porque não há tela para configurar o modelo (a chave só entra por `trama auth login` ou por variável de ambiente, e o app aberto pelo Dock só herda o `PATH`). Depois do #205, a `feat/m6b` vai para a `main` e o app é instalado; o M6b segue então nesta ordem: #211 (ambiente do login shell) → #212 (agentes conhecidos e detecção) → #213 (servidores locais) → #226 (fontes ChatGPT Subscription e Grok) → #183 (seletores do composer) → #214 (onboarding) → #228 (página Settings › LLM Providers, trazida do M6c). Os painéis restantes (#206 a #210 e #225), a fase 2 e a fase 3 vêm depois. A `main` passa a receber a `feat/m6b` a cada fase fechada, com instalação, em vez de só no fim do marco. |
| L174 `known-agents-install-paths` | **Registro do #212 (08/12), a confirmar pelo Felipe:** o registry do ACP (`cdn.agentclientprotocol.com/registry/v1/latest/registry.json`, consultado em 08/12) lista os cinco agentes da L141, e o Trama instala todos por ele, com a política de cada um em `trama_acp::install::allowlist`: o Claude Agent (`claude-acp`, binário das releases do GitHub ou npm `@agentclientprotocol/claude-agent-acp`, 0.100.0 ou mais), o Codex (`codex-acp`, npm `@agentclientprotocol/codex-acp`), o Gemini CLI (`gemini`, npm `@google/gemini-cli`, com o argumento `--acp` do registry), o Antigravity (`antigravity-acp`, só o binário `agy_acp_server.par` num zip de `dl.google.com/agy-extensions/releases/`) e o Kimi Code (`kimi-code`, npm `@moonshot-ai/kimi-code`, com o argumento `acp`; o `kimi` do registry é o CLI antigo, arquivado). Nenhum precisa de outro caminho de instalação. Os ids no Trama, nas settings e no modelo, são `claude-agent`, `codex`, `gemini`, `antigravity` e `kimi-code`, nessa ordem no seletor. **Na referência:** a 0.26.1 do decompilado só conhece o `claude-acp` (`policy_for_agent_048740ec.c:8-11`); a 0.30 instalada conhece também o `codex-acp`, e guarda o interruptor pelo id do registry (`native.registry_agents.<id>.enabled`). Ela instala o adaptador no primeiro uso e atualiza quando o agente sobe (`AgentConnections::start` → `check_for_update`, `start_048a4250.c:224-232`), e consulta o login (`auth/status`) só ao abrir Settings › Agent Connections ou no "Refresh Account" (`refresh_logins_004431c4.c:37-49`), e não na inicialização; não achei migração que ligue os agentes com thread. O Antigravity do registry é o servidor ACP, e não o `agy`: ele sobe sem o `--process-per-session` da I66. |
| L174 `known-agents-install-paths` (#237) | **Registro do #237 (13/12):** a entrada `antigravity-acp` do registry mudou depois do #212. Na 1.5.29 o binário vem do bucket `https://storage.googleapis.com/antigravity-public/antigravity-cli/<versão>/<plataforma>/`, como `.tar.gz` com `./antigravity` no macOS e no Linux e como `.exe` solto no Windows, com o `sha256` de cada arquivo e os argumentos `acp --process-per-session`. A política `trama_acp::install::allowlist::ANTIGRAVITY` aceita esse prefixo, conferido na URL já normalizada, e ainda o antigo `dl.google.com/agy-extensions/releases/`; outro bucket do `storage.googleapis.com` é recusado. O `kimi-code` continua no npm `@moonshot-ai/kimi-code` (2.10.0), com o argumento `acp`. |

## Rodada 26: agentes conhecidos e login shell (#211 e #212)

| Id | Decisão |
|---|---|
| L175 `known-agents-registry-ids` | **Decisão do Felipe (08/12), no #212, revê os ids da L174, igual à referência:** os agentes conhecidos usam o id do registry, como a referência guarda o interruptor (`native.registry_agents.<id>.enabled`): `codex-acp`, `gemini`, `antigravity-acp` e `kimi-code`. O Claude Agent continua `claude-agent`, que já existia antes do M6b. Isso tira o choque achado na revisão do #212, em que um `providers.codex` podia ter o turno desviado para o agente ACP de mesmo id. Um provider ou um agente declarado com o id de um agente conhecido não é aceito: a validação das settings nomeia o conflito. As threads importadas do Delta com um desses ids (`codex-acp` e os outros) abrem no agente conhecido de mesmo id, e não ficam mais só de leitura. |
| L176 `disabled-agent-refuses-turn` | **Decisão do Felipe (08/12), no #212:** um agente desligado (`agents.<id>.enabled: false`) recusa o turno, numa thread nova ou que já usa o agente, na fila e no `trama run -m`, com "Turn on <nome> in Settings to continue.", e não instala o adaptador. Antes ele só saía do seletor. |
| L177 `declared-agent-on-and-checked` | **Decisão do Felipe (08/12), no #212:** um agente declarado com `command` começa ligado. A detecção da abertura consulta também o login dos declarados ligados, sem instalar nem atualizar nada deles. |
| L178 `agent-login-check-timeout` | **Decisão do Felipe (08/12), no #212, mantém a divergência da L174:** o login dos agentes é consultado na abertura do app, e não só ao abrir Settings › Agent Connections, como faz a referência. A consulta tem o prazo da setting `agents.login_check_timeout`, em segundos, com padrão 30. Quando o prazo acaba, o processo da consulta é encerrado e o estado do login vira falha, com o motivo; a próxima detecção ou o "Refresh Account" tenta de novo. |
| L179 `login-shell-timeout-setting` | **Decisão do Felipe (08/12), no #211:** o prazo para ler o ambiente do login shell vira a setting `login_shell.timeout`, em segundos, com padrão 10, no lugar da constante de 30 s. A captura continua entrando na pasta pessoal antes de carregar o shell. O log em arquivo, em `~/.trama/logs/`, fica para o #229. |

## Rodada 27: Grok Build e a chave da xAI (#226)

| Id | Decisão |
|---|---|
| L180 `grok-build-known-agent` | **Decisão do Felipe (08/12), no #226, complementa a L141 e a L175:** o Grok Build entra como sexto agente conhecido, com o id do registry `grok-build` (distribuição npx no registry do ACP), em "Other Agents", com o mesmo interruptor `agents.grok-build.enabled`, desligado por padrão, a mesma migração das threads e a mesma detecção na abertura dos outros. O login é o do próprio Grok Build. **Na referência:** a 0.30 só conhece o `claude-acp` e o `codex-acp` entre os agentes do registry; o Trama diverge, como já faz com o Gemini, o Antigravity e o Kimi Code. |
| L181 `grok-source-key-fallback` | **Decisão do Felipe (08/12), no #226, diverge da referência:** a fonte "Grok" do agente nativo aceita a assinatura da conta xAI (SuperGrok, login por código de dispositivo), como a referência, e também a `XAI_API_KEY` (ambiente, arquivo ou Keychain, F19), contra a API pública da xAI. Com login na conta feito, vale a assinatura; sem login, vale a chave, cobrada pela API. Assim a variável no `.zshrc` não troca a assinatura pela cobrança por uso. Na referência, a chave da xAI só serve ao provider custom com o preset `xai`, que continua existindo. |

## Rodada 28: seletores do composer e pendências do #213 e do #226 (#183)

| Id | Decisão |
|---|---|
| L182 `gpt6-capabilities-table` | **Decisão do Felipe (08/12), no #183:** a tabela fixa de capacidades dos modelos GPT (F30) ganha os 6.x que a referência 0.30 conhece: `gpt-6.2-sol`, `gpt-6.1-sol`, `gpt-6-sol`, `gpt-6-luna`, `gpt-6.1-terra`, `gpt-6.2-astra` e `gpt-6-astra`, com janela de contexto, limite de saída, níveis de esforço e esforço padrão lidos no binário da referência. O menu de esforço do #183 lista esses níveis. |
| L183 `model-picker-source-order` | **Decisão do Felipe (08/12), no #183, segue a referência:** o painel de fontes do seletor segue a ordem do print da referência: Favorites, depois os providers configurados do agente nativo (Hosted by Zed, ChatGPT Subscription, Grok, OpenAI…, assinaturas antes das chaves) e, no fim, "Other Agents". |
| L184 `grok-key-like-other-keys` | **Decisão do Felipe (08/12), no #226, complementa a L181:** a fonte "Grok" só com a `XAI_API_KEY` segue a regra dos outros providers por chave: aparece no seletor, entra na ordem H17 do modelo padrão e lista todos os modelos de texto que a API da xAI devolve, não só os três da assinatura. |
| L185 `local-servers-reprobe-on-picker` | **Decisão do Felipe (08/12), no #183, amplia a divergência da L145:** além da abertura do app, o Trama ressonda o Ollama e o LM Studio em segundo plano a cada abertura do seletor de modelo. O catálogo anterior fica visível até o resultado, e um servidor que parou sai da lista. **Na referência:** não há sondagem (só presets por URL, `KnownProvider::from_url`). |

## Rodada 29: o que sobrou do #183

| Id | Decisão |
|---|---|
| L186 `gpt6-from-catalog` | **Decisão do Felipe (09/12), no #183, revoga a L182 e segue a referência:** a tabela fixa dos GPT (F30) fica só com os 5.x. Os GPT 6.x vêm do catálogo do backend do ChatGPT, com janela e níveis de esforço, como a referência faz (a `catalog_language_model` estática dela tem só os 5.x). |
| L187 `model-picker-default-row` | **Decisão do Felipe (09/12), no #183:** a linha "Default (<modelo>)" no topo da seção "Models" (print 36) limpa a escolha de modelo da thread. A thread passa a usar o modelo padrão (setting `model` ou ordem H17) e acompanha quando o padrão muda. O nome entre parênteses é o modelo que o padrão resolve agora. **Na referência:** o texto não aparece no binário analisado; a semântica é do Trama. |
| L188 `thinking-and-fast-split` | **Decisão do Felipe (09/12), no #183:** ToggleThinking ⌘⌥K, ToggleFastMode ⌘⌥F e `/toggle-fast` (B14 do #164) saem do #183 para o #231, depois do #228, porque pedem um campo novo no turno. |

## Rodada 30: a linha Default depois do #183

| Id | Decisão |
|---|---|
| L189 `new-thread-follows-default` | **Decisão do Felipe (09/12), complementa a L187 e muda a H17 para threads novas:** uma thread nova criada sem modelo pedido fica em Default até alguém escolher outro modelo (no seletor, por `--model` ou por `/model`), e acompanha a setting `model` e a ordem H17 a cada turno. Threads que já existem mantêm o modelo gravado. Um prompt ou uma edição recusados não tiram a thread de Default: a saída acontece na mesma transação que aceita a escolha e abre o turno. **Na referência:** não achei esse caso. |
| L190 `effort-per-model` | **Decisão do Felipe (09/12), segue a referência (`store_model_thinking_settings`):** o nível de esforço fica guardado por modelo, separado da escolha do modelo. Escolher um nível com a thread em Default não a tira do padrão: o nível vale para o modelo que o padrão resolver e, se esse modelo não tiver o nível, vale o esforço padrão dele. |

## Rodada 31: estados do seletor e onboarding em instalações existentes (#214)

| Id | Decisão |
|---|---|
| L191 `agent-states-in-settings` | **Decisão do Felipe (10/12), segue a referência e ajusta a L146:** o seletor de modelo lista só as fontes ligadas, com ícone e nome; a fonte que falhou mostra "Failed to load models: <motivo>" com "Retry". Os estados de cada agente e servidor (ligado, desligado, "Sign In", "Refresh Account") ficam em Settings › Agents, no #228. **Na referência:** `SourcePickerDelegate::render_match` e `render_catalog_status`; os estados em `RegistryAgentsSettingsView`. |
| L192 `onboarding-once-per-install` | **Decisão do Felipe (10/12):** o onboarding "Choose your LLM provider" aparece enquanto a setting `onboarding.llm_provider_completed` não for `true`, inclusive uma vez numa instalação que já existe. "Set Up Later" fecha e grava o fim; escolher um provider grava o modelo dele na setting `model` da instância, e as threads em Default passam a usá-lo. **Na referência:** o fim fica no estado do workspace (`llm_onboarding_completed`); não achei como ela trata quem atualiza. |

## Rodada 32: Settings › LLM Providers (#228)

| Id | Decisão |
|---|---|
| L193 `set-up-later-only-closes` | **Decisão do Felipe (10/12), segue a referência e confirma a L192:** "Set Up Later" só fecha o onboarding e grava o fim, sem abrir as settings. A página LLM Providers abre pelo ⌘, e pelo aviso "No model is available". **Na referência:** `complete_llm_onboarding` sem modelo. |
| L194 `agent-sign-in-embedded-terminal` | **Decisão do Felipe (10/12), segue a referência:** o "Sign In" de um agente roda o login de terminal do agente num terminal embutido na janela, em Settings › Agent Connections e no passo do Claude Agent do onboarding (#214). Depois do login, o estado do agente é consultado de novo. **Na referência:** o "Sign In to Claude Agent" de `RegistryAgentsSettingsView` e o `ClaudeCodeSetup`. |
| L195 `fast-model-per-provider` | **Decisão do Felipe (10/12), segue a referência e muda a H19:** cada provider tem um Fast model em Model Preferences (`model_preferences.provider_roles`), com as opções da referência (Parent Model, Global, Unavailable). Os pedidos auxiliares, como o título da H19, usam o Fast model do provider da thread; com Parent Model, o modelo da thread; com Unavailable, o caminho atual da H19. |
| L196 `providers-leftovers-ticket` | **Decisão do Felipe (10/12):** os workspaces da chave da Anthropic e as opções por modelo dos Custom Providers (Prompt Caching, Interleaved Reasoning, Parallel Tool Calls, Add Model/Fetch Models, a confirmação "rejected this API key") entram num ticket próprio do M6b. |

## Rodada 33: painel Changes (#206)

| Id | Decisão |
|---|---|
| L197 `changes-menu-like-reference` | **Decisão do Felipe (10/12), segue a referência:** o menu de um arquivo no painel Changes tem "Open File" (no lugar do "Open in Zed" da referência, abre o arquivo numa aba do Trama), "Open in Default App", "Reveal in Finder" e "Copy Path". Sem "Copy Relative Path". |
| L198 `changes-without-git` | **Decisão do Felipe (10/12):** um checkout sem git aparece no painel Changes com "Comparison unavailable with this checkout". **Na referência:** não há esse caso; o texto vem do aviso de clone raso. |

## Rodada 34: base do diff e arquivos vistos (#207)

| Id | Decisão |
|---|---|
| L199 `diff-base-per-thread` | **Decisão do Felipe (10/12):** a base do diff escolhida numa thread (Branch, com a branch escolhida, Last Commit ou Last Turn) fica gravada na thread e volta ao reabrir o app; a setting `file_pane.default_diff_base` vale só para threads novas. **Na referência:** a descrição da setting fala em "new threads"; não achei onde a escolha é gravada. |
| L200 `seen-per-base` | **Decisão do Felipe (10/12), segue a referência:** a marca de visto de um arquivo é guardada por base; trocar de base mostra as marcas daquela base. A marca cai quando o conteúdo do arquivo muda. O "por usuário" da referência não se aplica (uma pessoa por instância). |

## Rodada 35: comentários em arquivo e diff (#208)

| Id | Decisão |
|---|---|
| L201 `comment-mode-per-workspace` | **Decisão do Felipe (12/12), segue a referência:** o modo de comentário (digitar no arquivo cria comentário em vez de editar) é uma setting de workspace, `file_pane.comment_mode`, no `settings.json` do workspace. Cada workspace lembra o seu modo. **Na referência:** o modo é global e fica gravado por workspace. |
| L202 `comment-menu-as-reference` | **Decisão do Felipe (12/12), segue a referência:** o menu do botão direito do botão de comentário tem só "Show Comments"/"Hide Comments". O modo continua no clique do botão e em ⌘⌥C; o item "Comment Mode" que o ticket pedia sai. |

## Rodada 36: autoria das escritas de um turno ACP (#209)

| Id | Decisão |
|---|---|
| L203 `acp-turn-window-authorship` | **Decisão do Felipe (12/12), segue a referência e restringe a L151 e a K21:** num turno de agente ACP, tudo o que muda no checkout entre o início e o fim do turno fica com o agente daquele turno, inclusive o que um comando de terminal do agente, o formatter dele ou outro processo gravaram na janela. A exceção é a gravação da pessoa pelo editor durante o turno, que fica dela (L163). Fora de um turno, a mudança de fora continua sem autor (L151). **Na referência:** o cliente ACP não atende `fs/*` nem `terminal/*`; no fim do turno, `attribute_agent_turn_disk_writes` espera o checkout assentar e credita ao agente as escritas da janela (`docs/research/m3b-reference-acp.md`). |

## Rodada 37: download e atualização das extensões de linguagem (#225)

| Id | Decisão |
|---|---|
| L204 `language-extensions-switch` | **Decisão do Felipe (12/12), segue a referência e acrescenta um interruptor:** ao abrir um arquivo de linguagem sem gramática, o Trama baixa sozinho a extensão do Zed recomendada (`file_pane.language_extensions_url`, padrão `https://api.zed.dev`) e guarda em cache, como a referência. A setting de instância `file_pane.language_extensions` (padrão `true`) desliga o download: desligada, nenhuma chamada de rede, as extensões guardadas continuam valendo e o arquivo sem gramática abre em texto simples sem aviso. **Na referência:** baixa sem perguntar, sem interruptor, com a URL numa constante. |
| L205 `language-extensions-updates` | **Decisão do Felipe (12/12), segue a referência:** as extensões guardadas se atualizam. Ao abrir um arquivo que usa a extensão, passado o intervalo `file_pane.language_extensions_update_interval_seconds` (padrão 86400) desde o último download ou checagem, o Trama consulta `/extensions/updates` em segundo plano, baixa quando a versão difere, troca a pasta de forma atômica e recarrega o realce das abas abertas. Uma falha mantém a versão anterior. **Na referência:** `start_extension_install` checa ao abrir o arquivo depois de 24 h e compara a versão como texto. |

## Apêndice: as sete telas, descritas em detalhe

Cópia de `docs/research/m6-screenshots.md`, incluída aqui a pedido do Felipe.


Sete capturas do app de referência rodando no macOS, mandadas pelo Felipe como alvo da interface do M6 ("quero a interface igual mesmo"). A numeração segue a da conversa (imagem 2 a imagem 8). Medidas em pixels são da captura em tela Retina, então valem como proporção, não como tamanho final. Onde a imagem não deixa claro o que um elemento é, a descrição diz isso; as notas `m6-reference-*.md` confirmam pelo decompilado.

### Visão geral do layout

Todas as telas da janela principal têm até quatro colunas, da esquerda para a direita:

1. **Sidebar**, cerca de 23% da largura da janela (≈ 495 px de 2100 na imagem 2).
2. **Thread**: o transcript e, embaixo, a barra do compositor.
3. **Editor**: abas de arquivos, opcional (imagem 7).
4. **Árvore de arquivos**, opcional (imagens 6, 7 e 8).

```text
┌───────────────┬──────────────────────────┬───────────────────────┬───────────────┐
│ ● ● ● ◧ ⌕   ◷ ✉ │ título da thread  ☑ ⑂ ⅄Merge 🔒Share ◨ │ abas   ⤢ ◫  │ ▧      ± ☷ ◨ │
├───────────────┼──────────────────────────┼───────────────────────┼───────────────┤
│ Zed VIP     ⇄ │ transcript               │ breadcrumb  Latest ⌄  │ 📂 cortex     │
│ ▤ Overview    │                          │ ⌕ ✎ 💬 ⋯             │  📁 .claude   │
│───────────────│                          │                       │  …            │
│ Projects      │                          │ conteúdo do arquivo   │               │
│ 📂 cortex     │                          │                       │               │
│  › thread     │                          │                       │               │
│ Threads       │                          │                       │               │
│   thread      │                          │                       │               │
├───────────────┼──────────────────────────┤                       │               │
│ (avatar) nome  ⤓Update │ ⎘ cortex / main  ⊕ │ ◌ 💬 (agente) modelo ➤ │      │               │
└───────────────┴──────────────────────────┴───────────────────────┴───────────────┘
```

Características comuns:

- **Tema escuro.** A sidebar tem um fundo cinza-grafite um pouco mais claro (≈ `#1E1F23`). O conteúdo é quase preto (≈ `#17181B`). As bordas são linhas de 1 px pouco mais claras que o fundo. O texto principal é branco levemente acinzentado, e o secundário é cinza médio (≈ `#8B8E94`).
- **Janela nativa do macOS** com cantos arredondados e o semáforo (vermelho, amarelo, verde) dentro da própria sidebar. Não há barra de título separada: a primeira faixa de cada coluna é a barra de título, com altura ≈ 58 px na escala da captura, e uma linha fina a separa do conteúdo.
- **Fonte de interface** sem serifa, de desenho humanista (parece a IBM Plex Sans, usada pelo Zed). Os códigos, a saída de terminal e os títulos de grupo das settings usam uma fonte monoespaçada.
- **Ícones** de traço fino e monocromático, no estilo Lucide/Zed, em cinza claro. Um ícone ativo fica azul.
- Nenhuma sombra interna e nenhum degradê. A hierarquia vem de cor do texto, peso e linhas divisórias.

### Imagem 2: estado vazio, nenhuma thread aberta

**Janela.** Ocupa a captura inteira, com sombra externa sobre fundo branco.

**Barra de título da sidebar**, da esquerda para a direita:
- o semáforo;
- o ícone de alternar sidebar, um retângulo com a metade esquerda cheia;
- o ícone de busca (lupa);
- encostados na direita da coluna, um relógio, que parece ser o histórico, e uma bandeja de entrada, que parece ser o inbox.

**Barra de título do conteúdo.** Vazia, com a linha divisória na mesma altura da linha da sidebar.

**Sidebar, de cima para baixo:**
1. **"Zed VIP"** em cinza médio, que parece ser a conta ou a organização. À direita fica o ícone ⇄ (duas setas opostas, trocar). A linha não tem fundo.
2. **"Overview"** com um ícone de prédio ou documento empilhado à esquerda, em texto branco. Uma linha divisória horizontal vem logo abaixo.
3. **Título de seção "Projects"** em cinza médio, menor e sem ícone.
4. **"cortex"** com o ícone de pasta aberta: o projeto, que no Trama é o workspace.
5. **"Ask for current status in cortex"**, uma thread dentro do projeto. Tem um chevron `›` cinza à esquerda (fechado), sinal de que ela tem threads filhas. O texto fica recuado em relação ao do projeto.
6. **Título de seção "Threads"** em cinza médio.
7. **"Ask whether delta has hooks"**, uma thread fora de projeto, com fundo de destaque que ocupa toda a largura da sidebar (cinza um pouco mais claro). Esse destaque é provavelmente hover, porque o conteúdo continua vazio. O texto fica no mesmo recuo das threads de projeto, sem ícone nem chevron.
8. **Espaço vazio** até o rodapé.
9. **Rodapé**, separado por uma linha:
   - à esquerda, o avatar redondo pequeno (uma foto) e o nome "Felipe Oliveira" em branco;
   - à direita, o botão "Update" com o ícone de download (seta para dentro de uma bandeja), borda fina, fundo levemente mais claro e cantos arredondados.

**Conteúdo.** Vazio, com o logo do produto centralizado na horizontal e na vertical. O logo é um triângulo em traço fino e quase invisível (cinza muito escuro sobre o fundo), formado por um triângulo externo aberto e um interno que se encaixam como uma espiral.

### Imagem 3: thread aberta, sem painéis à direita

**Sidebar.** A linha "Ask for current status in cortex" agora tem o fundo de seleção, e "Ask whether delta has hooks" voltou ao normal. Isso confirma que o destaque da imagem 2 era hover, ou a thread selecionada antes.

**Barra de título do conteúdo:**
- **à esquerda**, o título da thread, "Ask for current status in cortex", em cinza claro e no tamanho do corpo;
- **à direita**, na ordem:
  1. um ícone de checklist (linhas com marcas), que parece ser o plano ou a lista de tarefas do agente;
  2. o botão "Merge", com um ícone que lembra um merge de git (⅄ com seta para cima);
  3. o botão "Share", com o ícone de cadeado;
  4. uma barra vertical fina;
  5. o ícone de alternar o painel direito, um retângulo com a metade direita marcada.

**Transcript.** A coluna de texto tem largura máxima (≈ 1250 px na captura) e fica alinhada à esquerda, com um recuo para a coluna de avatares. Não ocupa a largura toda.

1. **Mensagem da pessoa:** avatar redondo, a mesma foto do rodapé, na coluna esquerda. À direita dele, "Como estamos aqui?" num corpo um pouco maior.
2. **Resposta do agente:** o ícone do agente na coluna esquerda, uma espiral ou engrenagem cinza com um pequeno "C" sobreposto no canto. Ao lado vem **"Thinking"** em cinza médio com um chevron `›`: o bloco de raciocínio, fechado.
3. Parágrafo em branco: "Deixa eu verificar o estado atual do workspace para responder."
4. **Grupo fechado "Ran 2 commands, thought ›"** em cinza médio. Ele junta tool calls e raciocínio entre dois trechos de texto num só resumo clicável.
5. Parágrafo longo em inglês com código inline: `cortex-api`, `cortex-frontend`, `cortex-infra`, `.gitmodules`, `eniac-assistant` e `eniac-assistant-frontend`. Cada um aparece em fonte monoespaçada, num retângulo de cantos arredondados um pouco mais claro que o fundo.
6. O parágrafo "Wait — actually let me check whether those directories exist…", com `ls` inline.
7. O parágrafo "Let me check more context: docs, planning, …", com `.planning` inline.
8. **Grupo fechado "Ran a command, read 3 files, thought ›".**
9. O parágrafo "Now I have a good picture. Let me also check the phases directory for v1.12…".
10. **Card de comando de terminal:**
    - caixa com borda fina, cantos arredondados e fundo um pouco mais escuro;
    - no topo, o comando em monoespaçada cinza, quebrado em 3 linhas: `ls .planning/phases/ 2>/dev/null; echo "---"; ls .planning/phases/999.* 2>/dev/null; ls .planning/quick/ 2>/dev/null | tail -5; echo "---"; cat .planning/active-prs.md 2>/dev/null | head -30`;
    - no canto superior direito, um chevron para baixo `⌄` e a duração **"18ms"** em cinza pequeno;
    - abaixo, a saída em monoespaçada branca, no formato de colunas do `ls`: `27-brand-assets-ingestion`, `34-browser-os-chrome-theming`, `28-design-tokens`, `35-shadcn-components-adaptation` e assim por diante;
    - o card é cortado pela borda de baixo da área de rolagem.

**Régua de navegação.** Na borda direita da coluna do transcript, na altura do meio da tela, há uma pilha de 5 traços horizontais curtos. O primeiro é mais claro e mais comprido. É um navegador do transcript, com um traço por mensagem e o traço da posição atual destacado. Ele não é uma barra de rolagem comum.

**Barra do compositor**, embaixo do conteúdo, numa linha só com a mesma altura do rodapé da sidebar:
- **à esquerda:**
  1. o ícone de checkout (contorno de pasta ou nuvem);
  2. **"cortex"** em branco, uma barra `/` em cinza e **"main"** em cinza: o checkout e a branch;
  3. uma barra vertical;
  4. o ícone de pasta com `+`, que parece servir para criar um checkout isolado ou um worktree.
- **à direita:**
  1. um círculo de progresso parcial, que pode ser o spinner de turno rodando ou o medidor de uso do contexto (confirmar no decompilado);
  2. um ícone de balão de fala;
  3. o ícone do agente seguido de **"kimi-for-coding"**, o seletor de modelo ou agente;
  4. o botão de enviar (avião de papel) num quadrado com borda, cinza (desabilitado porque não há rascunho).

Não há caixa de texto visível. O rascunho aparece no próprio transcript (imagem 8).

### Imagem 4: Settings, seção General

**Janela.** É uma janela separada, menor, com o semáforo próprio e sombra.

**Coluna de navegação:**
1. **No topo, à direita,** um ícone de corrente (link), que parece copiar o link da página das settings.
2. **Campo "Search settings..."** com lupa, borda fina e cantos arredondados. Está focado: o cursor azul pisca antes do "S".
3. **Lista de seções**, cada uma com um chevron `›` cinza à esquerda (fechado, então elas abrem subseções):
   - General, selecionada com fundo cinza mais claro e cantos arredondados;
   - Appearance, Sidebar, LLM Providers, Runners, Thread, Subagents, MCP, Skills, Integrations e Pane.
4. Uma linha divisória e, abaixo dela, **"Keymap"** com o ícone de teclado e sem chevron.
5. **No pé da coluna,** dois botões da largura toda, com borda: **"Share Feedback"** (ícone de pessoas ou conversa) e **"View Docs"** (ícone de documento).

**Conteúdo**, com título **"General"** grande:

- **Grupo "Project Checkouts".** O título do grupo é monoespaçado, em cinza, com uma linha embaixo.
  - **"New Thread Checkout":** título branco, descrição cinza com até 3 linhas: "Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup." À direita, um botão-dropdown **"Configure... ⌃⌄"** (chevrons para cima e para baixo, como um seletor do macOS), com borda.
  - Uma linha divisória.
  - **"Delta Worktree Starting Branch":** à esquerda do título, fora da coluna, aparece o ícone de corrente, provavelmente no hover, para copiar o link direto da setting. Descrição: "Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch." À direita, o mesmo dropdown "Configure...".
- **Grupo "Terminal".**
  - **"Default Shell":** "Shell executable for local interactive terminals. Leave blank to use your system shell." À direita, um campo de texto largo com o placeholder **"/bin/zsh"** em cinza.
- **Grupo "Notifications".**
  - **"System Notifications":** ao lado do título, um badge **"Allowed"** em texto monoespaçado verde, com borda verde escura e fundo levemente esverdeado. Descrição: "macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners." À direita, o botão **"Send Test Notification"**.
  - Uma linha divisória.
  - **"Agent Notifications":** "Show a system notification when an agent finishes or needs attention". À direita, um toggle ligado: trilho cinza-azulado e o botão branco à direita.

A página continua para baixo, cortada pela captura.

O app se chama "Delta" nos textos da interface.

### Imagem 5: Settings, Keymap

Mesma janela de settings.
- Na navegação, **"Keymap"** está selecionado (fundo de seleção). "Integrations" tem um fundo de hover.
- O conteúdo tem o título **"Keymap"** e o campo **"Search actions or keybindings"** com a largura toda.
- O título de grupo **"Default"** vem em cinza, com uma linha embaixo. São os atalhos padrão; os da pessoa devem formar outro grupo.

Abaixo vem uma tabela de 3 colunas, sem cabeçalho:
- **ação**, em branco;
- **contexto**, em cinza, numa coluna alinhada;
- **atalho**, alinhado à direita com os símbolos do macOS. Um acorde aparece como duas teclas separadas por espaço.

A lista está em ordem alfabética:

| Ação | Contexto | Atalho |
|---|---|---|
| Activate Pane Down | File pane | ⌘⇧K ⌘↓ |
| Activate Pane Left | File pane | ⌘⇧K ⌘← |
| Activate Pane Right | File pane | ⌘⇧K ⌘→ |
| Activate Pane Up | File pane | ⌘⇧K ⌘↑ |
| Add Comment | Diff View | ⌥⌘M |
| Add Comment | Text editor | ⌥⌘M |
| Add Email Field | Invite Members Modal | ⌃⇧↵ |
| Add Email Field | Invite Members Modal | ⌘⇧↵ |
| Add Project | Anywhere | ⌘O |
| Add Project to Thread | Thread | ⌘⇧A |
| Address Draft To Agent | Thread | ? |
| Archive Thread | Delta Window | ⌘W |
| Backspace | Diff View | ⌫ |
| Backspace | Diff View | ⇧⌫ |
| Backspace | Diff View | ⌃H |
| Backspace | Text editor and not (Embedded i… | ⌫ |
| Backspace | Text editor and not (Embedded i… | ⇧⌫ (cortada) |

O contexto longo é truncado com reticências. A ação aparece uma vez por atalho, então uma ação com três atalhos ocupa três linhas.

### Imagem 6: thread com a árvore de arquivos à direita

São três colunas: sidebar, thread e árvore de arquivos. A thread ficou mais estreita (≈ 1150 px) e a árvore tem ≈ 450 px.

**Barra de título da thread.** Ficou com o título, o checklist, Merge e Share. O toggle do painel direito saiu dali e foi para a barra da árvore.

**Barra de título da árvore:**
- **à esquerda**, um ícone de quadro com linhas diagonais, que pode alternar entre arquivos e mudanças ou indicar um checkout sem arquivo aberto (confirmar);
- **à direita:**
  1. um ícone **"±"**, as mudanças ou o diff;
  2. o ícone de árvore, **em azul**, ativo: a visão de árvore está selecionada;
  3. o toggle do painel, um retângulo com a metade direita cheia.

**Árvore.**
- A raiz é **"cortex"**, com a pasta aberta e sem recuo. Os filhos ficam recuados, com uma guia vertical fina à esquerda.
- **Pastas,** com o ícone de pasta fechada, primeiro e em ordem: `.claude`, `.cursor`, `.omc/state`, `.planning`, `.playwright-mcp`, `docs`, `DS`, `eniac-assistant-docs`. A `.omc/state` mostra o caminho junto, porque a pasta `.omc` só contém `state`.
- **Arquivos** depois, com o ícone conforme o tipo:

  | Ícone | Arquivos |
  |---|---|
  | Folha | `.cursorrules` |
  | Git (ramo com nó) | `.gitignore`, `.gitmodules` |
  | Livro aberto (markdown) | `.sleepwell-morning-report.md`, `AGENTS.md`, `CLAUDE.md`, `CONTEXT.md`, `README.md` |
  | Imagem | `overview.png` |
  | Chaves `{}` (JSON) | `sentrux-report.json` |

- A ordem é a de arquivos com ponto primeiro e depois em ordem alfabética sem diferenciar maiúsculas.

**Transcript.**
- O texto quebra mais cedo.
- Um **cursor de texto** (barra vertical) aparece entre dois parágrafos da resposta do agente, na linha em branco depois de "…doesn't include them.". Isso indica que o transcript é um documento selecionável, com cursor, como um editor de texto somente leitura.
- A régua de traços continua na borda direita da coluna.
- O card de terminal e a barra do compositor são iguais aos da imagem 3.

### Imagem 7: thread, editor de arquivo e árvore (quatro colunas)

A janela é mais larga, e a captura foi reduzida, então as fontes parecem menores.

**Sidebar.** Igual à da imagem 3, mas o rodapé tem só o avatar e "Felipe Oliveira", sem o botão Update.

**Barra da thread.** Ganhou um ícone de **branch ou fork** (⑂) entre o checklist e "Merge". Ele deve aparecer quando a thread tem um checkout isolado ou uma branch própria.

**Transcript.** O card de terminal está inteiro:
- O comando fica no topo, com "18ms" e o chevron.
- A saída vem em colunas: `27-brand-assets-ingestion` … `33-ds2-tokens-ingestion` à esquerda, e `34-browser-os-chrome-themi…` … `38-helper-classes-demo-ski…` e `_archive` à direita.
- Depois vem `---`, seguido das linhas `260504-mfu-medium-followups`, `260504-orm-query-interceptor`, `260504-rfx-cortex-rapid-fixes`, `260504-sub-subscription-merge-ux` e `260605-ljr-adicionar-provider-openrouter-com-arquit`.
- Por fim, `---`, `---`, `last_updated: 2026-04-30` e `purpose: rastrear PRs ativas + histórico de merges`.
- Na saída, uma linha longa é **cortada** na borda do card e não quebra. O comando, por outro lado, quebra.

**Coluna do editor:**
- **Barra de abas:** `.gitignore` (inativa, cinza) e `AGENTS.md` (ativa, em texto branco e com fundo igual ao do conteúdo). À direita ficam um ícone de expandir (⤢), para maximizar o painel, e um ícone de dividir ou de alternar a visão (◫ com colchetes).
- **Barra do arquivo:**
  - **à esquerda**, o breadcrumb **"AGENTS.md › # AGENTS.md"**. O nome do arquivo vem em monoespaçada cinza e o símbolo atual (o título markdown `# AGENTS.md`) em **vermelho-rosado**, a cor de título do tema;
  - **à direita**, na ordem:
    1. um seletor **"Latest ⌄"** com borda, que escolhe a versão do arquivo, provavelmente a linha do tempo ou um ponto do histórico;
    2. a lupa, para buscar no arquivo;
    3. o **lápis em azul**, que liga a edição e está ativo;
    4. o **balão de comentário em azul**, que liga os comentários e está ativo;
    5. `⋯`, que abre mais ações.
- **Conteúdo:** markdown **renderizado**, com um cursor de texto piscando no começo do título. É um editor de markdown ao vivo, editável na própria visão formatada. Aparecem:
  - o H1 "AGENTS.md";
  - o parágrafo "This file provides guidance to Codex (Codex.ai/code) when working with code in this repository.";
  - o H2 "Repository Overview";
  - um parágrafo com **"Cortex"** em negrito;
  - uma lista com marcadores `•` e código inline (`cortex-api/ — Backend (Python/FastAPI)`, `cortex-frontend/ — Frontend (React/TypeScript/Vite)` e `cortex-docs/ — Planning documents (PDFs/markdown, no code)`);
  - um parágrafo com `.git`, `main` e `develop` inline;
  - o H2 "Build & Run Commands";
  - o subtítulo em negrito "Backend (`cortex-api/`)";
  - um **bloco de código com syntax highlight de shell**, sem rótulo de linguagem, com borda e fundo um pouco diferente:
    - comentários em cinza (`# Install dependencies`, `# Run dev server (port 8000)`, `# Run all tests`, `# Alembic migrations`, `# Docker`);
    - comandos em azul-ciano (`pip`, `uvicorn`, `pytest`, `alembic`, `docker`);
    - argumentos em amarelo-esverdeado;
    - números em laranja (`8000`);
    - um comentário no fim da linha cortado na borda (`# run migrations onl…`);
  - outro subtítulo, "Frontend (`cortex-frontend/`)", e outro bloco de código (`npm install`, `# Dev server with mock backend (port 3000 + mock on 3001)`).

**Árvore.** Igual à da imagem 6, com **"AGENTS.md"** destacado (o fundo de seleção). Ela acompanha o arquivo aberto no editor.

### Imagem 8: o compositor com rascunho, imagem colada e markdown

São três colunas (sidebar, thread e árvore), e o editor está fechado.
- Na árvore, **".gitignore"** está destacado.
- Na barra da thread aparecem o checklist, o ícone de branch, Merge e Share.

**Fim do transcript.** É o final da última resposta do agente: uma lista com marcadores.
- A primeira linha aparece cortada no topo: "cortex-api e cortex-infra não tinham PRs abertas. Nada a revisar lá."
- "Artefatos de cada rodada ficam em `.pr-autopilot/<número>/iter-1/` dentro de cada repo. Um rerun com `--resolve` retoma deles."
- "Próximo passo natural: tratar os 2 bloqueios da #1. Isso pede uma decisão de fluxo. `develop` continua no processo, ou o fluxo vira trunk-based em `main` com remoção da linha do deploy table?"

**O rascunho.** Logo abaixo, como uma mensagem nova da pessoa, vem o avatar redondo na coluna esquerda, e o texto do rascunho começa uma linha abaixo dele. O compositor é **o próprio fim do transcript**: um editor rico com o mesmo recuo e a mesma tipografia das mensagens, não uma caixa separada. O conteúdo:
1. "Olha como o texto pode ser digitado aqui:"
2. Uma linha **"image ⌄"** em cinza: o rótulo de um anexo de imagem, com um chevron que fecha ou abre a prévia.
3. **A imagem colada, renderizada no rascunho:** uma miniatura grande (≈ 840 px de largura) com cantos arredondados. Ela mostra a própria tela da imagem 7.
4. "E da para colocar imagens e elas são exibidas"
5. **"olha os titulos"**, maior e em negrito: um título markdown renderizado na hora.
6. "Ele aceita markdown"

**Barra do compositor.**
- Igual à das imagens anteriores: "cortex / main", o ícone de pasta com `+`, o círculo, o balão e "kimi-for-coding".
- A diferença é que o **botão de enviar está azul**: com conteúdo no rascunho, ele fica habilitado.

### O que as imagens não mostram

- Se o círculo da barra do compositor é um spinner ou o medidor de contexto, e o que o balão faz.
- O que o checklist, o ⑂ e o ícone do topo da árvore abrem.
- O conteúdo das telas Overview, Histórico (relógio), Inbox e busca (lupa da sidebar).
- O menu do "Configure...", o fluxo de Merge e Share, o menu de contexto das threads, os estados de erro, de permissão e de turno rodando no transcript.
- As outras seções das settings.

Esses pontos ficam com as notas `m6-reference-*.md`, tiradas do decompilado.
