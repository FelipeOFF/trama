# M6: janela principal e sidebar esquerda do app de referência (pesquisa para o grill)

Convenções: `[F]` fato lido na fonte citada; `[I alta|média|baixa]` inferência; `[S]` visto nas screenshots do Felipe. Caminhos do decompilado são relativos a `~/Projects/delta/decompiled/`. Nos símbolos do decompilado o app se chama "Trama" (`trama_app`, `trama_common`); no binário instalado e nas screenshots ele se chama **Delta** (`delta_app`, `delta::ToggleSidebar`). É o mesmo programa.

Método:
- Screenshots `2.png` a `8.png` (pasta de imagens da sessão), abertas com Read e com pixels amostrados por script (cores e posições).
- Strings do binário instalado, lidas de forma estática (`strings`/leitura de bytes de `/Applications/Delta.app/Contents/MacOS/delta-app`, sem executar o app). Cito o offset em bytes, como `bin@174641983`. Os rótulos em Rust ficam concatenados sem separador, então a divisão entre um rótulo e o seguinte é minha; ela fica clara pelos ids em kebab-case que os cercam.
- Decompilado (nomes de função e literais) e o grafo de chamadas (`.code-review-graph/graph.db`, igualdade exata).
- Muitas funções de render da sidebar falharam na decompilação ou não têm literais (`render_thread_item`, `build_thread_item_context_menu`, `TramaWindow::render`, `render_sidebar_header`). Nesses casos o texto vem das strings, e a posição do texto na tela vem da screenshot. Onde as duas não fecham, marco `[I]`.

---

## 0. O que mais pesa numa decisão de produto

1. **O topo da sidebar é um seletor de organização da nuvem** ("Zed VIP" + ⇄ abre `SwitchOrganization`), e **Overview é a lista de threads da organização no servidor** (`OrganizationOverview`, com busca no servidor). O Trama é local-first e não tem organização nem servidor. Copiar a tela "igual" pede decidir o que fica no lugar desses dois itens.
2. **A sidebar é uma lista agrupável e configurável**, e não uma árvore fixa. "Projects" e "Threads" são só o agrupamento padrão (`group_by: project`): threads com projeto entram embaixo do projeto, e threads sem projeto entram em "Threads". Existem também os agrupamentos por tempo, estado, dono e tag, as seções Pinned, Unread e Bookmarks, filtros, limite por projeto e ordenação manual por arrasto. Tudo isso fica em settings (`portable.thread_list.*`) e no estado da workspace (`sidebar_width`, `collapsed_projects`, …).
3. **Thread filha fica aninhada embaixo da mãe, com chevron** ("Show Nested Threads"/"Hide Nested Threads"). Isso já casa com a **Thread filha** do `CONTEXT.md`.
4. **O relógio não é um "histórico de navegação"**. Ele troca a sidebar para a *History view* (`ToggleThreadHistory`, ⌘Y), que lista as threads por tempo, com filtro de projeto e "Show Archived Threads". As threads arquivadas (⌘W arquiva) só aparecem ali.
5. **O Inbox é um popover de notificações** (convites, threads e subagentes criados, pedidos de aprovação), com filtros All/Unread e "Mark All As Read". O Trama não tem ainda um modelo de notificação.
6. **O botão "Update" do rodapé é o auto-update** (estados Checking…/Downloading…/Restarting…/Update/Retry Update). O avatar e o nome do rodapé abrem o menu do usuário (Keymap, Documentation, What's New, Send Feedback, Delta Status, organização).
7. **Estado vazio**: sem thread selecionada, a área principal mostra só o logo Δ, apagado, centralizado. Não há texto nem botão visível na screenshot.

---

## 1. Descrição detalhada das screenshots

Medidas em pontos (pt) estimadas: as screenshots são Retina (2×). Convertemos com a escala que a tool Read informou (`2.png`–`6.png`: 1 px exibido = 1,12 px real; `7.png`–`8.png`: 1,08), divididos por 2. Cores amostradas dos pixels (`#RRGGBB`). As medidas são aproximadas, com erro de ±2 pt.

### 1.1 `2.png`: janela principal, nenhuma thread aberta (estado vazio)

- **Moldura**: janela macOS escura com cantos arredondados (~10 pt) e sombra grande e difusa sobre fundo branco. Tamanho aproximado: 1174 × 783 pt.
- **Duas colunas**: sidebar à esquerda (~276 pt de largura, fundo `#1A1C20`) e área principal à direita (fundo `#131519`, mais escuro que a sidebar). Uma linha vertical de 1 px (`#292C32` no meio, bordas `#1E2025`) separa as duas, de cima a baixo, inclusive na faixa da barra de título.
- **Barra de título** (~32–34 pt de altura, a mesma faixa nas duas colunas):
  - Sidebar, da esquerda para a direita: os três botões de janela (fechar vermelho, minimizar amarelo, zoom verde), com centros em ~17, 40 e 62 pt da borda e verticalmente no meio da faixa. A ~91 pt, o ícone de **toggle da sidebar**: um retângulo com a metade esquerda preenchida (`threads_sidebar_left_open.svg`). A ~114 pt, uma **lupa** (`magnifying_glass.svg`). Na ponta direita da sidebar, dois ícones: um **relógio** (~236 pt, `clock.svg`) e uma **bandeja de entrada** (~260 pt, `delta/inbox.svg`). Os ícones são brancos acinzentados (~`#DEE0E2`), com traço fino e ~16 pt.
  - Área principal: a faixa de título está vazia (fundo `#17191D`, um tom acima do corpo `#131519`) e tem uma linha fina embaixo.
- **Linha "Zed VIP"** (~46 pt do topo): texto "Zed VIP" à esquerda (~8 pt de margem), em cinza claro (`#CBCED3`), menor que os itens da lista. Na ponta direita, o ícone ⇄ (duas setas horizontais opostas, `arrow_right_left.svg`).
- **Linha "Overview"** (~73 pt): ícone de prédio/documento (`delta/organization.svg` [I média]) e o texto "Overview" em branco (`#FFFFFF`). Logo abaixo, um divisor horizontal de 1 px (`#282C31`) cruza a sidebar inteira.
- **Cabeçalho "Projects"** (~108 pt): texto cinza médio (`#D9DCE2` no pixel mais claro; visualmente mais apagado que os itens), sem ícone e sem contador.
- **Linha de projeto "cortex"** (~135 pt): ícone de pasta aberta (`folder_open.svg` [I média]) e o nome "cortex" em branco.
- **Linha de thread "Ask for current status in cortex"** (~162 pt): um chevron "›" cinza, pequeno, apontando para a direita (~12 pt da borda), e o título em branco começando em ~29 pt. O chevron indica threads filhas recolhidas.
- **Cabeçalho "Threads"** (~195 pt): mesmo estilo de "Projects", com espaço extra acima (~33 pt entre linhas, contra ~27 pt dentro de uma seção).
- **Linha "Ask whether delta has hooks"** (~223 pt): **selecionada**. Uma faixa de largura total da sidebar, cor `#282C31`, ~27 pt de altura, sem borda e sem cantos visíveis. O título começa na mesma coluna das threads do projeto (~29 pt), e o lugar do chevron fica vazio.
- **Espaço vazio** da sidebar até o rodapé.
- **Rodapé** (~35 pt de altura, com divisor fino em cima): à esquerda, o avatar redondo (~16 pt, foto) e "Felipe Oliveira" em branco. À direita, o botão **"Update"** com ícone de download (seta para baixo numa bandeja, `download.svg`), fundo `#212328`, borda sutil e cantos levemente arredondados.
- **Área principal**: vazia, com o logo **Δ** em contorno (triângulos concêntricos formando uma espiral de traço fino), cor `#26282C`/`#282A30`, quase invisível sobre `#131519`. Tem ~67 × 56 pt. Fica centralizado na horizontal da área principal e na vertical **da janela inteira** (o centro do logo coincide com o meio da altura total, não com o meio da área abaixo da barra de título). Não há texto, botão nem dica.

### 1.2 `3.png`: thread de projeto aberta

- **Sidebar** igual à de `2.png`, exceto que a seleção (faixa `#282C31`) passou para "Ask for current status in cortex" (a thread do projeto, ainda com o chevron recolhido). "Ask whether delta has hooks" voltou ao fundo normal.
- **Barra de título da área principal**: à esquerda, o título da thread "Ask for current status in cortex" em cinza claro, tamanho de UI. À direita: um ícone de checklist (`list_todo.svg` [I média]), o botão de texto "Merge" com ícone de seta saindo de uma bifurcação, o botão "Share" com cadeado (thread privada), um separador vertical fino e o toggle da sidebar direita (`threads_sidebar_right_closed.svg` [I média]).
- **Corpo** (fora do tema desta nota; descrito para completar):
  - Mensagem do usuário com avatar redondo: "Como estamos aqui?".
  - Bloco do agente com ícone de provider (logo circular) e "Thinking ›" em cinza.
  - Parágrafo: "Deixa eu verificar o estado atual do workspace para responder."
  - Grupo recolhido de tools: "Ran 2 commands, thought ›".
  - Parágrafos em inglês com `code` inline em fundo levemente mais claro.
  - Outro grupo "Ran a command, read 3 files, thought ›".
  - Um card de terminal com o comando em fonte mono, a duração "18ms" com chevron no canto superior direito e a saída em duas colunas (`27-brand-assets-ingestion` …).
  - Um "minimapa" de traços curtos na margem direita (~x 2160), que é um índice de mensagens.
- **Rodapé da área principal** (composer recolhido): "cortex / main" com ícone de repositório; um ícone de pasta com "+" (adicionar projeto à thread [I média]); à direita, um spinner (turno rodando), um ícone de balão, "kimi-for-coding" com ícone de provider e o botão de enviar (seta de papel), em cinza.
- O rodapé da sidebar fica alinhado na mesma faixa horizontal do composer.

### 1.3 `4.png`: janela de Settings, seção General

É uma **janela separada** (sem os ícones da barra de título principal):
- Barra de título com os três botões e, na ponta direita da coluna esquerda, um ícone de **link** (copiar link da página de settings, `delta_settings_ui::CopiedSettingsLink` [I média]).
- Campo "Search settings…" com lupa e borda.
- Lista de categorias, cada uma com chevron "›": General (selecionada, com faixa arredondada), Appearance, Sidebar, LLM Providers, Runners, Thread, Subagents, MCP, Skills, Integrations, Pane. Depois um divisor e "Keymap" com ícone de teclado.
- No rodapé, dois botões de largura total com borda: "Share Feedback" (ícone de balões) e "View Docs" (ícone de documento).
- Área direita: título "General". Seção "Project Checkouts" (cabeçalho em fonte mono, cinza, com linha embaixo):
  - "New Thread Checkout": "Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup." Botão "Configure… ⌃⌄".
  - "Delta Worktree Starting Branch" (com ícone de link à esquerda, que aparece no hover): "Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch." Botão "Configure… ⌃⌄".
- Seção "Terminal": "Default Shell", "Shell executable for local interactive terminals. Leave blank to use your system shell.", com um campo de texto de placeholder "/bin/zsh".
- Seção "Notifications":
  - "System Notifications" com o selo verde "Allowed" em fonte mono: "macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners." Botão "Send Test Notification".
  - "Agent Notifications": "Show a system notification when an agent finishes or needs attention", com um toggle ligado (azul-acinzentado).
- Os detalhes das settings ficam com `settings-reference.md`.

### 1.4 `5.png`: Settings, Keymap

- Mesma janela. Keymap selecionado (faixa) e Integrations com fundo de hover.
- Título "Keymap" e o campo "Search actions or keybindings".
- Grupo "Default", com linha embaixo. A tabela tem três colunas: ação, contexto (cinza) e atalho em glifos à direita. Linhas visíveis:

| Ação | Contexto | Atalho |
|---|---|---|
| Activate Pane Down | File pane | ⌘⇧K ⌘↓ |
| Activate Pane Left | File pane | ⌘⇧K ⌘← |
| Activate Pane Right | File pane | ⌘⇧K ⌘→ |
| Activate Pane Up | File pane | ⌘⇧K ⌘↑ |
| Add Comment | Diff View | ⌥⌘M |
| Add Comment | Text editor | ⌥⌘M |
| Add Email Field | Invite Members Modal | ⌃⇧↩ |
| Add Email Field | Invite Members Modal | ⌘⇧↩ |
| **Add Project** | **Anywhere** | **⌘O** |
| Add Project to Thread | Thread | ⌘⇧A |
| Address Draft To Agent | Thread | ? |
| **Archive Thread** | **Delta Window** | **⌘W** |
| Backspace | Diff View | ⌫ / ⇧⌫ / ⌃H |
| Backspace | Text editor and not (Embedded i… | ⌫ / ⇧⌫ |

### 1.5 `6.png`: thread aberta com a sidebar direita (árvore de arquivos)

- A sidebar esquerda é idêntica à de `3.png`.
- A área do meio ficou mais estreita (o texto da thread quebra antes). O cursor de texto aparece entre dois parágrafos, porque o transcript é selecionável.
- Na barra de título do meio, o botão de toggle da sidebar direita sumiu do meio e foi para a ponta da sidebar direita.
- **Sidebar direita** (~255 pt):
  - Cabeçalho com um ícone à esquerda (`delta/project_panel.svg` [I média]) e, à direita, um ícone "±" (`toggle-changes-panel`, "Toggle Changes Panel" [I média]), um ícone de árvore azul (painel de projeto ativo, `list_tree.svg`) e o toggle da sidebar direita.
  - Árvore "cortex" (pasta aberta) com pastas (`.claude`, `.cursor`, `.omc/state`, `.planning`, `.playwright-mcp`, `docs`, `DS`, `eniac-assistant-docs`) e arquivos com ícones por tipo: `.cursorrules` (documento); `.gitignore` e `.gitmodules` (ícone git); `.md` (livro); `overview.png` (imagem); `sentrux-report.json` (chaves). Uma linha guia vertical marca o nível.
- O composer encolheu junto com a área do meio.

### 1.6 `7.png`: thread + arquivo aberto em aba + árvore

- Janela maior, capturada em outra escala.
- **A sidebar esquerda está mais estreita** (~190 pt contra ~276 pt em `2.png`; mesmo descontando a escala, ela está proporcionalmente mais estreita). **O botão "Update" sumiu do rodapé**: só aparecem o avatar e "Felipe Oliveira". [I baixa] Ou a atualização já tinha sido aplicada, ou o botão some quando falta largura. Não consegui confirmar qual das duas.
- Barra de título do meio: "Ask for current status in cortex"; à direita, checklist, **um ícone novo em forma de "Y"/bifurcação** (provavelmente o diff do branch ou "Review Changes" [I baixa]), "Merge" e "Share".
- Painel de arquivo (no meio-direita):
  - Abas ".gitignore" e "AGENTS.md" (ativa). À direita, ícones de expandir (↗↙) e de diff lado a lado.
  - Breadcrumb "AGENTS.md › # AGENTS.md" (o segundo trecho em vermelho, que é o símbolo de heading).
  - Seletor "Latest ⌄" e ícones de busca, lápis (editar, azul), comentário (azul) e "…".
  - O markdown renderizado, com títulos, listas e blocos de código com syntax highlight.
- Sidebar direita com a árvore; "AGENTS.md" selecionado na árvore (faixa).
- O card de terminal do transcript mostra a saída inteira, com a segunda coluna cortada pela largura.

### 1.7 `8.png`: thread com mensagem com imagem e markdown

- A sidebar esquerda está como em `7.png` (estreita, sem "Update").
- A área do meio está larga (o painel de arquivo foi fechado); a árvore à direita tem ".gitignore" selecionado.
- No fim do transcript, a mensagem do usuário: o avatar sozinho numa linha; depois "Olha como o texto pode ser digitado aqui:"; um chip "image ⌄"; a imagem embutida (uma screenshot do próprio app, com borda arredondada); "E da para colocar imagens e elas são exibidas"; um heading "olha os titulos" (maior, em negrito); "Ele aceita markdown".
- No composer, o botão de enviar está **azul** (habilitado). Em `3.png` ele estava cinza.

---

## 2. Janela e barra de título

- [F] A janela é `TramaWindow` (o tipo GPUI principal; `_trama_app/TramaWindow__00d6bea8.c`). A posição e o tamanho persistem em `window_bounds.json` (`DESIGN.md` §1).
- [F] A altura da barra de título é `max(1.75 × rem, 34 px)`: `trama_common::titlebar_height` (`_misc/titlebar_height_04f04994.c`). Com `ui_font_size: 16`, dá 34 pt. [S] Na screenshot ela tem ~32–34 pt.
- [F] A barra é desenhada pelo app (os traffic lights ficam dentro da sidebar). Existem `titlebar::make_window_draggable`, `titlebar_double_click` (`_misc/titlebar_double_click_019686f8.c`) e `set_native_titlebar_visibility`. Os controles do Windows e do Linux ficam em `titlebar/windows_controls` e `titlebar/linux_controls`. No macOS o menu de aplicação é o nativo; nos outros sistemas, `titlebar::application_menu::ApplicationMenu`.
- [F] Ids dos controles da barra na sidebar: `sidebar-header`, `sidebar-header-controls`, `toggle-sidebar`, `open-command-palette` e `inbox-trigger` (`bin@162268645`, `bin@181879421`). Os botões de histórico têm os ids `thread-list-history` e `thread-list-bookmarks` (`_misc/render_history_controls_015beedc.c`).
- O que cada ícone faz:

| Ícone (posição em `2.png`) | Ação | Atalho | Fonte |
|---|---|---|---|
| Sidebar (◧) | `ToggleSidebar`: "Shows or hides the thread sidebar." | ⌘B (contexto `TramaWindow`) | [F] `bin@162268645`; `_misc/register_key_bindings_001ebbdc.c` (`KeyBinding::new::<ToggleSidebar>("cmd-b","TramaWindow")`) |
| Lupa | `open-command-palette`: abre a paleta de comandos | ⌘K abre a paleta (`ToggleCommandPalette`); ⌘T abre a paleta filtrada em threads (`ToggleThreadFinder`) | [F] ids `bin@162268645`; atalhos em `register_key_bindings` e `_misc/build_0087a0b4.c`. [I média] O clique na lupa chama `TramaWindow::open_command_palette` sem filtro |
| Relógio | `ToggleThreadHistory`: "Shows or hides archived threads in the sidebar history view." Tooltip "Show Thread History"/"Hide Thread History" | ⌘Y | [F] `bin@162268645`; tooltips em `render_history_controls_015beedc.c:158-173`; atalho: anon `_368` → `build_00879c5c.c` = `ToggleThreadHistory` |
| Bandeja | `ToggleInbox`: "Shows or hides the notification inbox." | não achei | [F] `bin@181879421`; `_misc/handle_toggle_inbox_0083c5f0.c` |

- [F] Um segundo botão de histórico, **Bookmarks**, com tooltip "Show Bookmarked Threads"/"Hide Bookmarked Threads", (`ToggleBookmarkedThreads`, ⌥⌘B, anon `_372` → `build_0087a018.c`), só aparece quando existe algum favorito ou quando a History view está aberta no modo favoritos (`render_history_controls_015beedc.c:196-197`). [S] Não aparece nas screenshots, que não têm favoritos.
- [F] Com a sidebar escondida, os controles vão para o cabeçalho da área principal: existem os ids `empty-state-header-controls`, `overview-header-controls` + `overview-toggle-sidebar` e `join-takeover-header-controls` + `toggle-sidebar` (`bin@162281913`, `bin@162189613`, `bin@162268645`). [I alta] O botão de reabrir a sidebar aparece no topo da área principal.
- [F] Há um status na barra de título (`titlebar-status`, `titlebar-status-cancel` "Cancel") com textos de download de thread: "Planning sync", "Downloading deltas", "Downloading checkpoint", "Downloading checkpoint objects", "Installing checkpoint", "Preparing thread…", "Waiting for another download…", "Uploading deltas" (`bin@181833199`). É da sincronização com a nuvem.
- [F] Fontes embutidas: **IBM Plex Sans** (UI) e **Lilex** (mono), além de Noto Sans CJK e Nerd Font Symbols (`bin`: `fonts/ibm-plex-sans/…`, `fonts/lilex/…`). [S] Os cabeçalhos de seção dos Settings ("Project Checkouts") usam a mono.

## 3. Topo da sidebar: organização ("Zed VIP ⇄")

- [F] Ids: `organization-header`, `organization-switcher`, `organization-switcher-trigger`, `organization-switcher-controls`, com o rótulo "Switch Organization" (`bin@162262794`). A ação `SwitchOrganization` é "Opens the picker for switching the current organization." (`bin@162275577`).
- [F] O picker é `picker::Picker<trama_app::organization_picker::OrganizationPicker>`, com busca fuzzy sobre a lista de `cloud_api_types::Organization` (`____core/.../StringMatchCandidate...organization_picker`) e um cabeçalho fixo (`StickyHeaderOverlay`). Fechar o picker devolve o foco ao input (`_misc/dismiss_organization_picker_0085c594.c`).
- [F] Os rótulos de plano existem como strings: "Free", "Pro", "Pro Trial", "Business", "VIP", "Student" (`bin@166121166`). Existem também os vetores `business_stamp`, `vip_stamp`, `pro_trial_stamp`, `pro_user_stamp` e `student_stamp` (`bin@197506820`). O menu de organização chama `CloudSession::organization_plan` e põe a primeira letra em maiúscula (`_misc/organization_menu_entries_00e10ce0.c`).
- [I média] "Zed VIP" é o **nome da organização ("Zed") seguido do plano ("VIP")**. Não confirmei se o cabeçalho mostra os dois juntos ou se "Zed VIP" é o nome inteiro.
- [F] Outras ações da organização: `OpenOrganizationOverview`, `OpenInviteMembers` ("Invite Members…"), `CreateOrganization` ("Opens the organization creation page."), `ManageOrganization` ("Opens the current organization's page in the dashboard.") (`bin@162275577`). Convidar membros só funciona em organização de time: "Inviting members is only available for team organizations: select a non-personal one from the menu to get started." (`organization_menu_entries`).
- Não achei: se o clique no texto "Zed VIP" faz o mesmo que o ⇄, nem se o ⇄ só aparece no hover. [S] Ele aparece sempre nas screenshots.

## 4. Overview

- [F] Ação `OpenOrganizationOverview`: "Opens the current organization's thread overview." (`bin@162275577`). `TramaWindow::open_organization_overview` lê `CloudSession`, `OrganizationOverview` e `ThreadList` (`_misc/open_organization_overview_00857600.c`). Existe também `organization_overview_is_current`. [I alta] Esse estado destaca a linha "Overview" quando a tela está aberta, como a seleção de uma thread.
- [F] **É a lista de threads da organização no servidor**, não um painel de estatísticas:
  - Busca: placeholder "Search threads…", estados "Searching Threads…" e "Searching organization threads…", resultados `organization-overview-search-results` "Thread search results", vazio "No matching threads", erro "Could not search threads" (`bin@162185275`, `bin@162190000`, `bin@162194000`).
  - Carga: "Loading Threads…", "Loading More…" (paginação), "Could not load threads", vazio "No threads visible in this organization" (`bin@162190000`).
  - Botão "Refresh Threads" (`refresh-organization-threads`), com o estado "Refreshing Threads…".
  - Menu "Sort Threads" (`sort-organization-threads-menu`) com "Last Prompted" e "Creation Time" (`bin@162194000`; `OrganizationOverview::render_sort_menu`).
  - Linhas agrupadas por tempo (`organization_overview::append_overview_rows` usa `thread_list::TimeBucket::for_timestamp`), com cabeçalho fixo (`OverviewStickyHeader`). Cada linha (`organization_overview::render_thread_row`) mostra o tempo relativo (`relative_time::format_relative_time`), rótulo e divisor horizontal. Os estados possíveis da linha são `queued`, `running`, `waiting_for_approval`, `waiting_for_synchronization`, `failed` e `stopped` (`bin@162194000`). Há os rótulos "Shared Thread" e "Active".
  - Menu de linha [I média]: "Add to Sidebar", "Open Thread", "Copy Link" (`bin@166947819`, logo depois de "Thread Connection / Reconnect Now").
  - Sem conexão: "Connect to Delta to browse organization threads." (`bin@162268645` região).
- [F] O botão "New Thread" e o id `organization-overview-navigation` ficam juntos (`bin@162256265`). [I baixa] O Overview tem uma navegação própria com "New Thread".
- [F] O cabeçalho do Overview tem `overview-toggle-sidebar` (`bin@162189613`).
- Não achei: o layout exato da linha (avatar do dono? projeto?) nem um texto de cabeçalho da tela.

## 5. A lista de threads (`ThreadList`)

### 5.1 Seções e agrupamento

- [F] Setting `portable.thread_list.group_by`: "Group threads by project, time, state, owner, or tag. History always groups by time." (`bin@177920368`). Os valores são `project` | `time` | `state` | `owner` | `tag` (`settings-reference.md` §2.4).
- [F] Rótulos de seção na string pool do `thread_list` (`bin@174641983`): "Pinned", "Unread", "Bookmarks", "Active", "Archive", "Unknown Owner", "You", "Today", "Yesterday", "This Week", "%B %Y" (mês e ano), "Unknown date", "Untagged" (`bin@174647264`), "Projects" (`sidebar.projects`, `bin@174625833`) e "Threads" (`bin@174639131`).
- [F] Estado persistido de recolhimento por seção (campos de `Workspace`, `bin@176683314`): `collapsed_projects`, `threads_section_collapsed`, `projects_collapsed`, `pinned_section_collapsed`, `archived_collapsed`, `unknown_owner_collapsed`, `collapsed_tags`, `untagged_collapsed`, `today_collapsed`, `yesterday_collapsed_on`, `this_week_collapsed`, `undated_collapsed`, `unread_section_collapsed`, `shared_with_you_section_collapsed`.
- [I alta] No agrupamento por projeto (o das screenshots), a lista é:
  1. Pinned, se houver.
  2. Unread, se o experimento estiver ligado.
  3. **Projects**: um cabeçalho com um bloco por projeto (pasta + nome), e as threads do projeto embaixo.
  4. **Threads**: as threads sem projeto. O texto da ação `NewEmptyThread` é "Creates a new thread without an associated project." (`bin@162268645`), e o menu "New Thread in" oferece "No Project" (`bin@166946634`).
  5. "Shared with You": threads de convidado, com "Show More" (`show-more-guest-threads`, `bin@174639131`).
- [F] Seção "Unread" (experimental, `native.unread_section`): "Gathers unread threads into a sidebar section below Pinned. A thread returns to its usual place once you have opened it and moved on." (`bin@177916500`).
- [F] O agrupamento é calculado em `ThreadList::rebuild_threads` → `group_by_project`, que ordena por chave (`SidebarSection::sort_by_key<i64>`), e `group_by_owner` (`OwnerGroup`). Ver os nomes dos closures em `_trama_app/thread_list/SidebarSection___…/rebuild_threads/...`.
- [F] O cabeçalho de seção fica fixo no topo ao rolar: `ThreadList::sticky_header` (`_misc/sticky_header_015c5da4.c`, que usa `ListState::logical_scroll_top`) e o id `sticky-section-header`.
- [F] "Fold All": `FoldAllSidebarGroups`, "Folds every group currently shown in the thread sidebar." (`bin@162268645`).

### 5.2 Cabeçalho de seção (`render_section_header`)

- [F] Literais e chamadas (`_misc/render_section_header_015c6960.c`), nesta ordem: o rótulo (`section_label`, ou o nome do projeto/dono via `display_name`), `running_indicator`, ícones, o indicador "Unread" (`section-unread-status`), "Waiting for input", os ids `section-header` e `section-header-global`, os menus de contexto `section-header-context-menu` e `section-header-context-menu-global`, `render_filter_menu`, o botão `add-project` "Add Project" (abre um `WorktreePicker`), `render_new_thread_button` e o menu `section-actions`.
- [F] Ids dos indicadores agregados da seção (`bin@174641983`): `section-unread-indicator`, `section-unread-status`, `section-running-indicator`, `section-waiting-for-input-indicator`.
- [I média] O cabeçalho "Projects" (global) leva o filtro e o "Add Project". Cada projeto leva "New Thread" e o menu de ações. [S] Nenhum desses botões aparece nas screenshots. [I média] Eles só aparecem no hover. Não confirmei.
- [F] O botão de nova thread tem os ids `sidebar-new-thread` "New Thread" e `sidebar-new-thread-menu`, que é um `ContextMenu` (`_misc/render_new_thread_button_015bfa4c.c`). É chamado pelo cabeçalho de seção e pelo `render` da lista (grafo: `render_section_header_015c6960.c`, `render_01609bf0.c`).

### 5.3 Linha de projeto

- [S] Ícone de pasta + nome ("cortex"), sem contador nem status visível.
- [F] Ações de projeto (pool `bin@166946634`): "New Thread in", "No Project", "Rename in Sidebar", "Remove from Sidebar", "All Projects". Renomear muda só o nome mostrado (`local_project_names` no estado, `bin@176684381`; `ThreadList::start_project_rename`). Remover esconde (`hidden_projects`/`hidden_repos`; `ThreadList::persist_hidden_repos`).
- [F] O menu de projetos visíveis é `build_visible_projects_menu` ("All Projects", "No Visible Projects", `bin@166952500`). Quando todos são escondidos, aparece "All projects removed" (`bin@174641983`).
- [F] Projeto arrastável: `DraggedProject`, `ThreadList::move_project` e `project_order` no estado (`_trama_app/thread_list/DraggedProject__014db8e8.c`).
- [I média] O clique na linha do projeto recolhe ou expande o bloco (`set_section_collapsed`; `collapsed_projects`). Não confirmei se o clique faz outra coisa, como abrir uma nova thread.
- [F] Ícones de pasta embutidos: `folder.svg`, `folder_open.svg`, `delta/folder_local.svg`, `delta/folder_git.svg`, `delta/folder_link.svg`, `delta/folder_clone.svg`. [I média] A pasta aberta da screenshot é `folder_open`. Os outros podem distinguir projeto local, git, link e clone.

### 5.4 Linha de thread

- [F] Id `thread-row`, com o menu `thread-context-menu`, o rótulo `ThreadRowLabel` e os controles `ThreadRowControls` (`bin@174641983`; `_trama_app/thread_list/ThreadRow*`).
- [F] Título: "Untitled Thread" enquanto não há título e "Generating title…" enquanto o modelo rápido gera (`bin@174638119`, `bin@174641983`). `RenameThread` e `RegenerateThreadTitle` ("Generates a new title for the current thread.") existem. O rename é inline na sidebar (`ThreadList::start_rename`, `TramaWindow::rename_sidebar_thread`; item de menu "Rename").
- [F] Clique: seleciona e abre a thread no painel principal (`TramaWindow::select_thread`). Na linha de thread aninhada: "Click to open as primary" e "+ click to open in a tab"; existe o item "Open in Tab" (`bin@174638119`, `bin@174637174`). [I média] Clique com modificador (⌘) abre em aba. Não confirmei qual tecla.
- [F] Seleção múltipla: o menu `build_selected_threads_context_menu` com o cabeçalho "1 Thread Selected" (pluralizado) e `prune_thread_selection` (`bin@166952500`). [I média] Com ⌘/⇧-clique. Não confirmei.
- [F] Navegação por teclado: `ActivatePreviousThread`/`ActivateNextThread` (⌥⌘←/⌥⌘→ e ⌘{/⌘}), `ActivatePreviousRecentThread` (⌃⇧⇥) e `ActivateNextRecentThread`, com `adjacent_sidebar_navigation_target` (`register_key_bindings`; `_misc/adjacent_sidebar_navigation_target_015c2c14.c`).

### 5.5 Thread filha (aninhada)

- [F] Linha `nested-thread-row`, com o botão `thread-children-button` e os tooltips "Show Nested Threads"/"Hide Nested Threads" (`bin@181833199`). As ações são `ExpandChildThreads` ("Shows child threads of the current thread in the sidebar.") e `CollapseChildThreads` (`bin@162268645`). O estado `subthreads_collapsed` é guardado por thread (`bin@198949466`).
- [S] O chevron "›" à esquerda do título de "Ask for current status in cortex" é esse botão, e o estado é recolhido. Threads sem filhas mantêm o espaço do chevron vazio, para alinhar os títulos.
- [F] Limite de filhas: `subthreads_per_thread` (5/10/25/50/All), com "more-child-threads" e "Show more"/"Show less". Descrição: "Limit direct child threads, including subagents, under each parent. Show more reveals all remaining children without changing this preference." (`bin@177920564`).
- [F] Tipos de filha que aparecem: setting `thread_list.subthreads`, "Choose which kinds of child threads appear in the sidebar.", com os campos `plain`, `reviews`, `land`/`merges` e `subagents` (`bin@177920564`; `settings-reference.md` §2.4).
- [F] Subagentes anexados têm uma linha própria (`attached-subagent`, `attached-subagent-context-menu`; `render_attached_subagent_item`), com status "Queued", "Waiting for Delta worktree synchronization", falha ("The delegated task was stopped before it returned a result. Open the subthread to review its progress.") e `subagent-status-stopped` (`bin@181833199`).
- [F] Arrastar filha: `DraggedChildThread`, `draggable_child_row` (`_trama_app/thread_list/DraggedChildThread__014dbb7c.c`).

### 5.6 Status e indicadores da linha

Todos [F] da pool `bin@174641983` e `bin@181833199`, salvo indicação:

| Estado | Id / texto | Ícone embutido |
|---|---|---|
| Rodando | `thread-running-status`, `thread-running-status-pulse`, `thread-title-pulse` (o título pulsa); `trama_common::sidebar_row::RunningIndicator` (`_misc/running_indicator_04d8358c.c`) | `delta/terminal_running.svg` [I baixa] |
| Rodando com filhas ativas | `thread-active-child-counts`: "1 active nested thread"; tooltip "Thread running and 1 active nested thread" | — |
| Não lida | `thread-status-unread`; menu "Mark as Unread"/"Mark as Read"; `ToggleThreadUnread` ⌘⇧U | — |
| Esperando a pessoa | `thread-waiting-for-input-status` "Waiting for input"; "Needs approval", "Needs input" (`bin@162268645`) | — |
| Interrompida | `thread-error-status` / `interrupted`: "Delta quit while this thread was still running" | `delta/thread_interrupted.svg` |
| Falha de sync | `sync-failed`: "Failed to sync this thread" | `delta/thread_sync_failed.svg` |
| Erro | "This thread stopped with an error" | `delta/thread_failed.svg` |
| Merge | `thread-land-result`: "Merged Changes" / "Failed to Merge Changes"; menu "Clear Merge Indicators" | `delta/land_success.svg`, `delta/badge_failure.svg` |
| Terminais em segundo plano | `thread-background-terminals-status` "1 background terminal running"; `sidebar-background-terminal-icon` | `delta/terminal_background.svg` |
| Favorito | `thread-bookmark-indicator`; menu "Remove Bookmark" | `bookmark.svg`, `delta/bookmark_outlined.svg` |
| Compartilhada | `shared-thread` | — |
| Diff do branch | `sidebar-branch-diff`, `branch-diff-counts` "Changes against the default base branch", `branch-diff-unavailable` (`bin@166915245`); setting `native.show_thread_diff_stats` "Show lines added and deleted against the default branch." | — |
| Tags | nomes embaixo do título quando `native.show_thread_tag_names` ("Display assigned tag names under the thread title."); cores Orange, Pink, Lime, Purple, Amber, Red, Blue, Gray | — |
| Entrando/carregando | "Joining this thread and downloading its history from the server."; estados `not loaded`/`joining`/`join failed`/`loading`/`load error`/`requires reload`/`loaded` (`bin@162268645`) | — |

- [S] Nenhum desses indicadores aparece nas screenshots: as threads estão paradas e lidas. O spinner do composer em `3.png` é do turno, não da sidebar.

### 5.7 Ordenação, limites e filtros

- [F] `sort_by`: `creation` | `last_prompted` | `last_response` | `manual`, com os rótulos "Creation Time", "Last Prompted", "Last Response" e "Manual" (`_str_trama_settings/thread_list/SidebarSort__060a12ac.c`; pool `bin@166946634`). Descrição: "Order threads and their subthreads. Note that when grouping by Time, Manual sorting rolls back to Last Prompted." (`bin@177920368`).
- Padrão de `sort_by`: não achei.
- [F] `threads_per_project`: 5/10/25/50/All, "Limit top-level threads in each project. Show more reveals all remaining threads without changing this preference." (`bin@177920564`). O menu vem de `build_thread_limit_menu` (literais "10","25","50","All"; `_misc/build_thread_limit_menu_015bebcc.c`).
- [F] `owners`: `anyone` | `me` ("Anyone"/"Me"), "Show threads owned by anyone or only by you." (`bin@177920564`; `set_only_my_threads`).
- [F] Menu de filtro (`thread-list-filter`, `thread-list-filter-menu`, tooltip "Filter Threads"; `ThreadList::build_filter_menu`): seções "Filter by", "Owners", "Subthreads" e "Display"; limites 5/10/25/50/All em "Threads Per Project" e "Subthreads Per Thread"; tags ("No tags yet", "Manage Tags…", `build_tag_filter_menu`); "Show Tag Names" com o tooltip "Show tag names for all threads in the sidebar." (`bin@166952500`, `bin@174641983`).
- [F] Vazios da lista: "No threads yet", "No threads with these tags", "All projects removed" (`bin@174641983`).
- [F] Ordem manual por arrasto: `manual_order`, `project_order`, `pinned_threads` no estado (`bin@176683314`), `ThreadList::move_threads` e `move_project`.

### 5.8 Menus de contexto

[F] Rótulos da pool do `thread_list` e do menu de app. A ordem real dentro de cada menu não foi decodificada (`build_thread_item_context_menu` e `build_section_actions_menu` não têm literais no decompilado), então a ordem abaixo é a da string pool.

- **Thread (clique direito)**: "Rename" (renomear na sidebar), "Regenerate Title", "Share", "Copy Share Link", "Copy Options" › ("Thread Title", "Thread Content", "Thread Content as JSON"), "Pin"/"Unpin", "Remove Bookmark", "Mark as Unread"/"Mark as Read", tags (submenu rápido `QuickTagMenu`: "Choosing a tag…", "Auto-tag Thread", "More Tags…", "Manage Tags…", "Apply Tag to Subthreads"/"Apply Tags to Subthreads"), "Fork Thread", "Start Review" ("Creates a fork that walks through the changes."), "View Details" (`ThreadDetailsModal`, "Thread Details"), "Clear Merge Indicators", "Archive"/"Unarchive", "Delete" (`bin@166952500`, `bin@174641983`, `bin@174647264`, `bin@166940000`).
- **Thread com problema**: "Delete Empty Thread" (`thread-delete-locally`), "Remove Thread" (`thread-remove-failed-join`), "Cancel Join" (`thread-cancel-join`) (`bin@174638119`; o closure 3 de `build_thread_item_context_menu` tem "Remove Thread" e "Cancel Join", `__trama_app/thread_list/ThreadList_/build_thread_item_context_menu/_closure_3___00d58c60.c`).
- **Confirmação de apagar** [F] (`bin@166946634`): "Deletes the thread and its subthreads from this device and deletes your Cloud Runner for it. A shared thread and other participants' Cloud Runners remain available." Para várias threads, a mesma frase no plural. Filha não pode ser apagada: "Subthreads can only be archived. To delete one, delete its top-level thread, which also deletes all of its subthreads." (`bin@162268645`).
- **Seção** (`build_section_actions_menu`, `build_pinned_actions_menu`): "Unpin All", "Mark All as Unread", "Archive All", "Unarchive All", com o progresso "Updating shared threads…" (`bin@166952500`).
- **Projeto**: §5.3.
- **Botão de nova thread** (`sidebar-new-thread-menu`): [I média] "New Thread in" › a lista de projetos + "No Project". Não confirmei os itens.
- **Menu de app da thread** (menu bar do macOS, `bin@166966184`): "Rename Thread", "Regenerate Thread Title", "Add Project", "Go to Thread…", "View All Subthreads…", "Merge into Parent", "Previous Thread", "Next Thread", "Most Recent Thread", "Pin Thread", "Unpin Thread", "Toggle Thread Bookmark", "Show Bookmarked Threads", "Edit Thread Tags…", "Manage Tags…", "Archive Thread", "Reopen Archived Thread".

### 5.9 Arrastar, largura e recolher

- [F] Tipos de arrasto: `DraggedThread`, `DraggedChildThread`, `DraggedProject` (com prévia `DraggedThreadPreview`) e `DraggedSidebar` (o redimensionamento). O id da alça é `sidebar-resize-handle` (`bin@162281913`).
- [F] A largura fica em `Workspace::set_sidebar_width`, que grava no `WorkspaceStore` (`_misc/set_sidebar_width_02234434.c`). O campo `sidebar_width` é o campo 6 do estado da workspace, e `sidebar_collapsed` é o campo 2 (`bin@198935523`). Portanto **a largura persiste** entre sessões.
- [F] Ao soltar a alça, `TramaWindow::finish_sidebar_resize` tem dois caminhos: um grava `set_sidebar_collapsed` (closure 0) e o outro grava a largura (closure 1), e devolve o foco à thread se a lista estava focada (`_misc/finish_sidebar_resize_008456d8.c`; closures `_misc/_closure_0__0076ea84.c`, `_0076eb9c.c`). [I média] Arrastar abaixo de um limiar **recolhe** a sidebar.
- Não achei: a largura padrão, a mínima e a máxima. O closure do drag (`render::{closure#47}`) não foi decompilado. [S] As screenshots mostram ~276 pt (`2.png`) e ~190 pt (`7.png`).
- [F] Também há `project_panel_width` e `thread_pane_width` para os painéis da direita (`bin@198943596`).

## 6. History (relógio) e Bookmarks

- [F] `ToggleThreadHistory` (⌘Y): "Shows or hides archived threads in the sidebar history view." `ToggleBookmarkedThreads` (⌥⌘B): "Shows or hides the sidebar history view's bookmarked threads." (`bin@162268645`).
- [F] A History **substitui o conteúdo da sidebar** (é uma "sidebar history view"). Ela "always groups by time" (descrição de `group_by`).
- [F] Filtros da History: `history-project-menu`/`history-project-filter` "Filter History by Project" ("All Projects") e `history-archive-filter` "Show Archived Threads". As settings são `history_project` e `history_archived_only` (`bin@174639131`, `bin@174641983`; `settings-reference.md` §2.4). O menu é `ThreadList::render_history_project_menu`.
- [F] Vazios: "No history for this project", "No archived threads". Bookmarks: "Bookmarks:", "No bookmarked threads yet", "No bookmarks match these filters", `bookmarks-header`, "Show All Threads" (`bin@174639131`, `bin@174647264`).
- [F] Reabrir uma arquivada: `ReopenArchivedThread` ⌘⇧T, "Restores the current thread from the archive." Item "Unarchive Thread".
- [I alta] **Fluxo de arquivar**: ⌘W (`ArchiveThread`, "Moves the current thread to the archive.") tira a thread da lista principal, e ela fica acessível pela History com "Show Archived Threads".
- Não confirmei: se a History mostra também as threads ativas ou só as arquivadas por padrão (`history_archived_only` vale `false` por padrão, o que sugere que mostra todas por tempo [I média]).
- [F] Nota: `trama_app::history_inspector::HistoryInspector` ("History / Delta Worktree Inspector") é outra coisa, uma janela de depuração do banco (`_misc/render_history_row_0110b7a4.c`). Não é o relógio.

## 7. Inbox

- [F] Ações: `ToggleInbox` ("Shows or hides the notification inbox."), `ShowUnreadInboxNotifications`, `ShowAllInboxNotifications` e `MarkAllInboxNotificationsRead` ("Marks all active inbox notifications read.", ⌘⇧R no contexto `Inbox`) (`bin@181879421`; `register_key_bindings`).
- [F] UI: um popover (`trama_common::inbox::InboxPopover`, com `picker::Picker<InboxDelegate>`) ancorado no botão `inbox-trigger`. Tem o id `inbox-popover` e o menu `inbox-menu` "Inbox menu", o título "Inbox" e o filtro `inbox-filter-all` "All" / `inbox-filter-unread` (Unread). No rodapé, `inbox-mark-all-read` "Mark All As Read" e `inbox-footer-mark-read` "Mark As Read" ("Marking As Read…"); `inbox-footer-open` abre o item (`bin@181873000`–`181880400`). No contexto `Inbox`, ⌘1/⌘2 trocam o filtro e ⌘↩ abre o item [I média] (`register_key_bindings`: `secondary-1`/`secondary-2`/`secondary-enter` com contexto `Inbox`).
- [F] Estados: "Loading notifications…", "Loading…", "Load Older Notifications" (paginação), "No notifications yet", "No unread notifications", "No unread notifications in the loaded pages". Erros: "Could not mark all notifications as read. Please try again." e "Could not mark the notification as read. Please try again."
- [F] Tipos de notificação (prefixos de texto): "You are invited to a thread", "Thread created:", "Agent spawned:", "Subagent created:", "Fork created:", "Subthread created:", "Subagent spawned:", pedidos de permissão (`AcpPermissionRequestId`), "Notification from a newer version of Delta". Os itens se agrupam por tempo (cabeçalho fixo `StickyHeaderOverlay<InboxDelegate>`).
- [F] Card de aviso: "You have unread notifications, but OS alerts for Delta are off. To see them pop up, turn the setting on." (`notification-settings-card`, `bin@174639131`).
- [F] Ativar uma notificação: `TramaWindow::accept_inbox_notification` / `activate_inbox_notification` (`_misc/activate_inbox_notification_0085b48c.c`). [I alta] Abre a thread de origem.
- Não achei: um badge de contagem não lida no ícone da bandeja. [S] Não há badge nas screenshots.

## 8. Rodapé da sidebar

### 8.1 Avatar e nome (menu do usuário)

- [F] Ids `user-menu` e `user-menu-trigger`; o tipo é `trama_app::user_menu::UserMenuTrigger` (`bin@166121166`). O menu chama `organization_menu_entries` (grafo: chamado por `TramaWindow::render::{closure#5}`).
- [F] Itens encontrados juntos na pool (`bin@166947819`): "Keymap", "Documentation", "What's New", "Send Feedback", "Delta Status". Mais as entradas de organização: "Invite Members…", "Create Organization", o link do dashboard e o plano (`organization_menu_entries`). Existe também o seletor de build de dados (`database-selector`, "Select a Delta build"), que é de desenvolvimento.
- [I média] "Settings…" e "Sign Out" também estão no menu ("Sign Out" aparece em `bin@166671536`). Não confirmei.
- [F] Estado sem login: "Sign In" (`sign_in`), "Signing in", "Sign in to connect to Delta".

### 8.2 Botão "Update"

- [F] `trama_app::auto_update::{AutoUpdater, VersionStrip}`. Rótulos do botão (`update-trigger`, `bin@176707246`): "Checking…", "Downloading…", "Restarting…", "Update", "Retry Update". Erros: "Couldn't prepare the update for restart.", "Not connected to a server." A ação é `RestartToUpdate`. A setting `native.automatic_update_restart` vale `true` no exemplo (`example-settings.json`).
- [S] Ícone de download + "Update", com fundo e borda discretos.
- [I média] O botão só aparece quando há atualização (ou verificação) em andamento. Em `7.png`/`8.png` ele não está. Não confirmei a regra.

## 9. Estado vazio da área principal

- [F] Ids `empty-state`, `empty-state-header` e `empty-state-header-controls`, o texto "No Thread Selected" e o banner possível "In-memory mode — local data will not be persisted" (`bin@162281913`).
- [S] Só o logo Δ em contorno, cor `#26282C`, centralizado. O texto "No Thread Selected" **não aparece** na screenshot. [I média] Ele é título de janela ou rótulo de acessibilidade, ou aparece em outro layout.
- [F] Ícone: `delta/delta.svg`, e `icons/knockouts/triangle_bg.svg`/`triangle_fg.svg` como variantes do triângulo. [I média] O logo apagado é o `delta.svg`.
- [F] Outros estados que ocupam a área principal: "Joining Thread"/"Failed to Join Thread", "Loading Thread"/"Failed to Load Thread", "Catching Up Thread…", "Joining Thread…" (`join-takeover-*`, `bin@162281913`). Primeira execução: "Welcome to Delta", "Open Git Project" e a thread de boas-vindas (`RestartWelcomeGuide`).

## 10. Abrir projeto e criar thread

- [F] `OpenProject` (⌘O, contexto "Anywhere", visto em `5.png`): "Adds a local project folder to Delta." Abre o seletor de pasta do sistema (`TramaWindow::handle_open_project`). `CloneProject`: "Adds a project from a Git remote into Delta-managed storage." ("Clone Git Project", `CloneProjectModal`). `ImportConductorChats`: importa as conversas do Conductor (`bin@162268645`).
- [F] `NewThread` (⌘N, `key_binding_with_input::<NewThread>("secondary-n")`): "Creates a new thread associated with the current project." `NewEmptyThread` (⌘⇧N, anon `_211` → `_misc/build_00875704.c`): "Creates a new thread without an associated project." (`register_key_bindings`; `bin@162268645`).
- [F] Dentro de uma thread: `thread_view::AddProject` "Add Project to Thread" (⌘⇧A, `5.png`) e `native_thread_view::AddFolder` "Opens the system folder picker to add a project to the thread." A setting "New Thread Checkout" decide se a thread nova abre num worktree isolado (`4.png`).
- [F] Erros ao adicionar: "Couldn't add project: …", "Another project is still being prepared. Try again when it finishes.", "The primary project can't change after the first message is sent." (`bin@162268645` região).
- [F] O cabeçalho de seção tem `add-project` "Add Project" (abre `WorktreePicker`) e "New Thread" com menu (§5.2).

## 11. Atalhos ligados à janela e à sidebar

[F] de `_misc/register_key_bindings_001ebbdc.c`, com as ações anônimas resolvidas pelo `build` correspondente:

| Atalho (mac) | Ação | Contexto |
|---|---|---|
| ⌘B | ToggleSidebar | TramaWindow |
| ⌘Y | ToggleThreadHistory | — |
| ⌥⌘B | ToggleBookmarkedThreads | — |
| ⌘N | NewThread | — |
| ⇧⌘N | NewEmptyThread | — |
| ⌘O | OpenProject | Anywhere |
| ⌘W | ArchiveThread | TramaWindow |
| ⇧⌘T | ReopenArchivedThread | TramaWindow |
| ⇧⌘U | ToggleThreadUnread | TramaWindow |
| ⌥⌘← / ⌘{ | ActivatePreviousThread | !FileViewer / ThreadView && !FileViewer |
| ⌥⌘→ / ⌘} | ActivateNextThread | idem |
| ⌃⇧⇥ | ActivatePreviousRecentThread | — |
| ⌘K | ToggleCommandPalette | — |
| ⌘T | ToggleThreadFinder | — |
| ⌘J | ViewAllSubthreads | — |
| ⌘/ | ToggleKeyboardShortcuts | — |
| ⇧⌘R | MarkAllInboxNotificationsRead | Inbox |
| ⌘H / ⌥⌘H / ⌘Q | Hide / HideOthers / Quit | — |

Não resolvidos (a ação anônima não tem `build` em `trama_app`): ⌘⇧J, ⌘R, ⌘⇧E, ⌘⇧D, ⌘⇧P, ⌘P, ⌘,, ⌘⇧S, ⌥⌘⇧L. [I baixa] ⌘, abre os Settings, como de costume no macOS.

## 12. Cores e medidas amostradas (tema escuro, `2.png`)

| Elemento | Cor |
|---|---|
| Fundo da sidebar (e da barra de título sobre ela) | `#1A1C20` |
| Fundo da área principal | `#131519` |
| Barra de título da área principal | `#17191D` |
| Divisores (vertical e horizontais) | `#282C31`–`#292C32` |
| Linha selecionada | `#282C31` |
| Texto principal | `#FFFFFF` (anti-aliasing até ~`#E0E2E4`) |
| Texto secundário ("Zed VIP", títulos de seção) | ~`#CBCED3`, mais fino ou mais apagado |
| Fundo do botão "Update" | `#212328` |
| Logo vazio | `#26282C` |

- Alturas: barra de título ~32–34 pt (código: 34); linha da lista ~27 pt; espaço antes de um novo cabeçalho de seção ~33 pt; rodapé ~35 pt.
- Recuos: rótulos de seção e "Zed VIP" a ~8 pt da borda; ícones de pasta/Overview a ~9 pt; títulos de thread a ~29 pt (com a coluna do chevron em ~12 pt).
- [F] O tema padrão é "Trama One Dark"/"Trama One Light" (`example-settings.json`), com paleta Radix (`DESIGN.md` §2). Não conferi o nome desse tema no binário instalado. [I média] As cores medidas correspondem ao "One Dark" do app.

## 13. Mapeamento para o vocabulário do Trama

| Referência (Delta) | Trama (`CONTEXT.md`) | Observação |
|---|---|---|
| Project | Workspace (e seus Repositórios) | O `CONTEXT.md` diz para evitar "Projeto". |
| Thread sem projeto ("Threads") | não existe | Toda Thread do Trama mora num workspace. |
| Subthread / nested thread / attached subagent | Thread filha | Mesmo conceito, mostrada abaixo da mãe. |
| Organization, Overview, Shared with You, Inbox de convites | não existe | Dependem de nuvem/conta. |
| Archive | não decidido | O Trama não tem arquivamento ainda [I]. |
| Status running/failed/unread/waiting | Status da thread (`idle`/`running`/`failed`) | Faltam "unread" e "esperando a pessoa". |

## 14. O que NÃO consegui confirmar

- A largura padrão, mínima e máxima da sidebar, e o limiar de recolher ao arrastar.
- A ordem exata dos itens de cada menu de contexto (thread, seção, projeto, nova thread, usuário). As funções que montam os menus não têm literais no decompilado.
- Se "Zed VIP" é nome + plano ou só o nome. Se o clique no nome também abre o seletor.
- O conteúdo exato de uma linha do Overview (avatar, projeto, dono).
- Quais botões do cabeçalho de seção ficam visíveis sem hover (as screenshots não mostram nenhum).
- O clique simples na linha de projeto: recolher é a inferência; abrir outra coisa não foi descartado.
- A tecla modificadora de "+ click to open in a tab" e da seleção múltipla.
- A regra de visibilidade do botão "Update", e por que ele some em `7.png`/`8.png`.
- Por que "No Thread Selected" não aparece no estado vazio.
- O padrão de `sort_by` e de `owners`.
- Se há badge de não lidas no ícone do Inbox.
- O atalho de `ToggleInbox`.
- O que é o ícone em "Y" da barra de título em `7.png`/`8.png` (fora do tema da sidebar).
