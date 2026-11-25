# M6: fluxos de produto da referência que o Trama local-first talvez não tenha

Pesquisa só de leitura, feita em 2026-11-24 para o grill do M6 (interface desktop). Vale a ADR 0001: o binário e o decompilado são só referência de comportamento; nada aqui é código para copiar, e o app não foi executado.

## Fontes e convenções

- **Strings do binário** `/Applications/Delta.app/Contents/MacOS/delta-app` (`strings -n 4`, só leitura, como fizeram as notas anteriores). É a fonte dos rótulos exatos. Cito como `str: "…"` e, quando ajuda, o id do elemento GPUI que vem colado ao rótulo (por exemplo `share-thread`). A versão gravada no binário hoje é **0.28.4** (string `0.28.43997569bb…`); o `~/Projects/delta/version.txt` ainda diz 0.26.1, então o app foi atualizado depois da análise original.
- **Decompilado** em `~/Projects/delta/decompiled/`. Nele, `delta` aparece trocado por `trama` e `zed` por `jamal` (por exemplo `trama_app::feedback_modal`). Cito como `dec: arquivo` e o símbolo.
- **Arquivos de `~/Projects/delta/`**: `README.md`, `DESIGN.md`, `CAPABILITIES.md`, `urls-embedded.txt` (também anonimizado: `trama.dev` = `delta.dev`, `jamal.dev` = `zed.dev`).
- **Notas anteriores do Trama** em `docs/research/`: `settings-reference.md`, `m2-reference-workspace.md`, `remote-envs-reference.md`, `m4-reference-runtime.md`.
- **Screenshots** do app real que o Felipe mandou: imagens 2 a 8 (seção 1).
- Nos textos abaixo, "a referência" é o app de referência (CONTEXT.md). Os rótulos ficam exatamente como no binário, com "Delta" e "Zed", porque são o texto que aparece na tela.
- Certeza: **[C]** confirmado (string ligada ao id ou ao símbolo, ou visível no screenshot); **[I]** inferido de strings vizinhas ou do contexto; **[N]** não achei ou não consegui confirmar.

---

## 1. Descrição detalhada das imagens

Todas são do macOS, tema escuro ("Delta One Dark" ou parecido), janela com cantos arredondados e sombra, sem barra de título nativa: os três semáforos (vermelho, amarelo e verde) ficam dentro da faixa superior escura do próprio app. A fonte da interface é uma sans-serif de UI (parece a Inter ou a fonte de sistema do tema); o código e os títulos de seção da tela de Settings usam monoespaçada. Fundo da área de conteúdo quase preto (cinza muito escuro, levemente azulado); a sidebar é um tom um pouco mais claro; as divisórias são linhas finas cinza-escuro.

### Imagem 2: janela principal sem thread aberta (estado vazio)

- **Faixa superior da sidebar** (altura de uma linha de título, ~44 px na escala do screenshot): os três semáforos à esquerda; logo depois, dois ícones de contorno fino: um retângulo com a metade esquerda preenchida (mostrar ou esconder a sidebar, `delta::ToggleSidebar`, ⌘B **[C]** no decompilado, `register_key_bindings_001ebbdc.c:1615-1616`) e uma lupa (abre a paleta de comandos: id `open-command-palette` dentro de `sidebar-header-controls` **[I]**). No lado direito da mesma faixa, ainda dentro da largura da sidebar: um relógio (provavelmente a história de threads arquivadas, `delta::ToggleThreadHistory`, "Shows or hides archived threads in the sidebar history view." **[I]**) e uma bandeja de entrada (inbox de notificações, `delta::ToggleInbox`, "Shows or hides the notification inbox." **[I]** pelo ícone).
- **Cabeçalho da organização**: texto cinza "Zed VIP" à esquerda e, à direita, o ícone ⇄ (duas setas horizontais opostas), que é o seletor de organização (`organization-switcher`, `organization-switcher-trigger`, rótulo "Switch Organization" **[C]** string; o ícone ligado ao seletor é **[I]**).
- **Item "Overview"**, com ícone de prédio ou documento com linhas, texto branco. Abre a visão geral de threads da organização (`delta::OpenOrganizationOverview`, "Opens the current organization's thread overview." **[C]**). Logo abaixo, uma divisória horizontal.
- **Seção "Projects"** (rótulo cinza menor). Linha "cortex" com ícone de pasta aberta. Abaixo, indentada, uma thread "Ask for current status in cortex" com um chevron ">" cinza à esquerda (a thread tem filhas recolhidas ou é expansível **[I]**).
- **Seção "Threads"** (rótulo cinza): uma linha "Ask whether delta has hooks", sem ícone, com fundo levemente destacado (linha selecionada ou com hover). São threads sem projeto (`delta::NewEmptyThread`, "Creates a new thread without an associated project." **[I]** pela seção separada).
- **Rodapé da sidebar**, separado por divisória: avatar redondo pequeno (foto) e "Felipe Oliveira" em branco (gatilho do menu do usuário, `user-menu-trigger` **[I]**); à direita, um botão com borda sutil, ícone de download (seta para baixo numa bandeja) e o texto "Update" (`update-trigger` da `VersionStrip` do `AutoUpdater` **[C]** string `Update` + `update-trigger`).
- **Área principal**: vazia, sem título na faixa superior, com o logo da referência centralizado em cinza muito escuro (um triângulo de contorno duplo, com um triângulo menor e uma espiral interna). É o estado "No Thread Selected" (`empty-state-header`, "No Thread Selected" **[C]** string; a ligação ao logo é **[I]**).
- Entre a sidebar e a área principal há uma divisória vertical fina; a sidebar ocupa cerca de 22% da largura.

### Imagem 3: thread aberta com transcript

- **Sidebar**: igual à imagem 2, mas agora a thread "Ask for current status in cortex" está selecionada (fundo cinza mais claro em toda a largura da sidebar) e "Ask whether delta has hooks" ficou sem destaque.
- **Faixa superior da área principal** (o "titlebar strip" da thread): à esquerda o título "Ask for current status in cortex" em cinza claro. À direita, da esquerda para a direita: um ícone de lista com dois "✓" (lista de verificação; **[I]** é o controle de revisão `open-review` ou o plano do agente; não confirmei o tooltip), um ícone de merge (seta subindo de uma bifurcação) com o texto "Merge" (`open-land-menu`, ação `native_thread_view::LandChanges`, "Merge Changes" **[C]**), um cadeado com o texto "Share" (`share-thread`, rótulo "Share" **[C]**; o cadeado indica visibilidade privada **[I]**), uma divisória vertical curta e um ícone de painel com a metade direita marcada (abre o painel direito, `delta::ToggleRightSidebar`, "Toggle Right-Side Drawer" **[C]** string).
- **Transcript** (prosa grande, ~15 px de prose font):
  - Mensagem da pessoa: avatar redondo e "Como estamos aqui?".
  - Resposta do agente: ícone do agente (o "C" estilizado do kimi/provider) e uma linha "Thinking" em cinza com chevron ">" (bloco de raciocínio recolhido).
  - Parágrafo do agente "Deixa eu verificar o estado atual do workspace para responder."
  - Linha cinza recolhida "Ran 2 commands, thought >" (grupo de tool calls recolhido; `collapse_tool_activity`).
  - Parágrafos em inglês com trechos de código inline em fundo cinza (`cortex-api`, `.gitmodules`, `ls`, `.planning`).
  - Outra linha recolhida "Ran a command, read 3 files, thought >".
  - Parágrafo "Now I have a good picture. …".
  - Card de terminal: fundo um tom mais claro, borda arredondada, o comando em monoespaçada cinza (`ls .planning/phases/ 2>/dev/null; echo "---"; …`), no canto superior direito um chevron "⌄" e o tempo "18ms"; a saída em monoespaçada branca, em duas colunas (`27-brand-assets-ingestion`, `34-browser-os-chrome-theming`, …), cortada pela borda da janela.
  - Na borda direita da área do transcript, uma régua vertical de traços curtos (minimapa ou trilho das mensagens da pessoa, `user_message_rail` **[I]**).
- **Barra do composer** (rodapé da área principal): ícone de dois quadrados sobrepostos + "cortex" em branco + "/" + "main" em cinza (projeto e branch; seletores `native_thread_view::ToggleProjectPicker` e `ToggleBranchPicker` **[I]**), divisória, ícone de pasta com "+" (adicionar projeto à thread, `thread_view::AddProject`, ⌘⇧A **[I]** pelo ícone). À direita: um círculo de progresso (spinner parcial; uso de contexto ou turno em andamento **[I]**), um ícone de monitor (seletor de onde os turnos rodam, `thread-runner-selector`, "Current Machine" **[I]**), o ícone do provider + "kimi-for-coding" (seletor de modelo) e um botão quadrado com seta de enviar (desabilitado, cinza).
- Não aparece caixa de texto do composer com placeholder: o composer está recolhido ou o transcript ocupa a área; o placeholder conhecido é "@ for mentions, / for commands, and ! for inline terminals" **[C]** string.

### Imagem 4: Settings, página General

- Janela separada, menor, também sem barra nativa. No canto superior direito da coluna de navegação, um ícone de corrente (copiar link da página, `Copy Link for Settings Window` **[C]**).
- **Coluna de navegação**: campo de busca com lupa e placeholder "Search settings…" (com cursor azul piscando). Lista com chevrons ">": General (selecionado, fundo destacado), Appearance, Sidebar, LLM Providers, Runners, Thread, Subagents, MCP, Skills, Integrations, Pane; divisória; "Keymap" com ícone de teclado. No rodapé, dois botões de largura total com borda: "Share Feedback" (ícone de dois balões de conversa) e "View Docs" (ícone de documento).
- **Conteúdo** com título grande "General":
  - Seção monoespaçada "Project Checkouts" com linha divisória.
  - "New Thread Checkout": "Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup." e botão "Configure… ⌃⌄" à direita.
  - Na próxima linha aparece um ícone de corrente à esquerda do título (copiar link da setting; provavelmente só no hover **[I]**). "Delta Worktree Starting Branch": "Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch." e "Configure… ⌃⌄".
  - Seção "Terminal": "Default Shell", "Shell executable for local interactive terminals. Leave blank to use your system shell.", campo de texto com placeholder "/bin/zsh".
  - Seção "Notifications": "System Notifications" com o selo verde "Allowed" (texto verde monoespaçado em caixa de borda verde-escura), descrição "macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners." e botão "Send Test Notification".
  - "Agent Notifications": "Show a system notification when an agent finishes or needs attention" (cortado; o texto completo é "…while Delta is in the background." **[C]**) e um toggle ligado (trilho azul-acinzentado, bola branca à direita).
- A página continua abaixo da dobra; pelas strings, seguem "Mention and Invitation Notifications", "Agent Completion Sound", "Keep Computer Awake", "Sync Threads Across Devices", "Proxy", "Restart to Update When Inactive", "Node Executable" **[C]** (ids `general.*`); a ordem exata abaixo da dobra é **[N]**.

### Imagem 5: Settings, página Keymap

- Mesma janela; agora "Keymap" está selecionado e "Integrations" aparece com fundo de hover.
- Título "Keymap", campo de busca "Search actions or keybindings", grupo "Default" com divisória.
- Tabela de três colunas (ação, contexto, atalho em símbolos de teclado alinhados à direita):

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
| Add Project | Anywhere | ⌘O |
| Add Project to Thread | Thread | ⌘⇧A |
| Address Draft To Agent | Thread | ? |
| Archive Thread | Delta Window | ⌘W |
| Backspace | Diff View | ⌫ |
| Backspace | Diff View | ⇧⌫ |
| Backspace | Diff View | ⌃H |
| Backspace | Text editor and not (Embedded i… | ⌫ |
| Backspace | Text editor and not (Embedded i… | ⇧⌫ |

- O contexto vem do nome do contexto de keymap humanizado: `InviteMembersModal` vira "Invite Members Modal", `DeltaWindow` vira "Delta Window", sem restrição vira "Anywhere" **[C]** strings `Anywhere` e `No context restriction`.
- Os atalhos de acorde (⌘⇧K seguido de ⌘↓) aparecem como duas teclas separadas por espaço.

### Imagem 6: thread com o painel de projeto aberto à direita

- Igual à imagem 3, com o transcript mais estreito e uma terceira coluna à direita (~20% da largura).
- **Faixa superior da coluna direita**: à esquerda, um ícone de quadro com um risco diagonal (ação desconhecida **[N]**); à direita, "±" (painel de mudanças, `delta::ToggleChangesPanel` **[I]**), um ícone de árvore em azul (painel de projeto ativo, `delta::ToggleProjectPanel` **[I]**) e o ícone de painel direito.
- **Árvore de arquivos** do projeto "cortex" (ícone de pasta aberta): pastas `.claude`, `.cursor`, `.omc/state` (pastas com um filho só aparecem juntas, como no Zed), `.planning`, `.playwright-mcp`, `docs`, `DS`, `eniac-assistant-docs`; arquivos `.cursorrules` (ícone de página), `.gitignore` e `.gitmodules` (ícone de git), `.sleepwell-morning-report.md`, `AGENTS.md`, `CLAUDE.md`, `CONTEXT.md` (ícone de livro aberto, Markdown), `overview.png` (ícone de imagem), `README.md`, `sentrux-report.json` (ícone "{ }"). Uma linha vertical fina liga os filhos à raiz.
- O transcript mostra o cursor de texto (barra vertical) numa linha vazia entre dois parágrafos: o transcript é um documento editável (editor6), e o cursor fica nele.

### Imagem 7: thread, arquivo aberto e painel de projeto (três colunas)

- Janela mais larga. A faixa superior da thread mostra os ícones lista ✓, um ícone novo em forma de bifurcação "Y" (**[N]**: subthreads, forks ou revisão), "Merge" e "Share". A sidebar perdeu o botão "Update" do rodapé (só o avatar e o nome).
- **Coluna do arquivo** (pane de arquivos): abas ".gitignore" e "AGENTS.md" (a ativa em branco); à direita da faixa, ícones de expandir (setas diagonais) e de dividir ou alternar visualização. Abaixo, a barra do arquivo: breadcrumb monoespaçado "AGENTS.md › # AGENTS.md" (o símbolo atual em vermelho-rosado), um seletor "Latest ⌄" (versão do arquivo, base do diff **[I]**), lupa (buscar), lápis azul (modo de edição), balão azul (comentários), "…".
- **Conteúdo do arquivo**: Markdown renderizado (título "AGENTS.md" com cursor de texto, parágrafos, "Repository Overview", lista com itens em monoespaçada, "Build & Run Commands", "Backend (`cortex-api/`)") e blocos de código com destaque de sintaxe (comentários cinza, comandos em amarelo e verde, números em laranja).
- **Coluna direita**: a mesma árvore da imagem 6, com "AGENTS.md" destacado (fundo de seleção).
- O transcript à esquerda mostra a saída longa do terminal até `last_updated: 2026-04-30` e `purpose: rastrear PRs ativas + histórico de merges`.

### Imagem 8: transcript com imagem colada e Markdown na mensagem da pessoa

- Sem a coluna de arquivo; o transcript ocupa o centro e a árvore fica à direita, com ".gitignore" destacado.
- Topo do transcript: o fim de uma lista do agente em PT-BR ("Artefatos de cada rodada ficam em `.pr-autopilot/<número>/iter-1/` …", "Próximo passo natural: tratar os 2 bloqueios da #1. …").
- Mensagem da pessoa (avatar à esquerda, sem balão): "Olha como o texto pode ser digitado aqui:", depois "image ⌄" (anexo recolhível) e um screenshot inline grande (da própria imagem 7), "E da para colocar imagens e elas são exibidas", um título em negrito maior "olha os titulos" e "Ele aceita markdown". A mensagem da pessoa é Markdown renderizado com imagem.
- O composer mostra o botão de enviar em azul (ativo), sinal de que há texto ou rascunho para enviar **[I]**.

---

## 2. Conta, login e organização

### 2.1 O que a referência faz

- **Login só com GitHub.** Onboarding: "Sign In with GitHub", "Sign in with your GitHub account.", estados "Signing In…" e "Waiting for Keychain…" (ids `onboarding-sign-in`, `onboarding-signing-in`) **[C]** str. A sessão fica no keychain; erros: "Your sign-in credentials were rejected. Please sign in again.", "Sign-in timed out.", "Too many sign-in requests. Wait a minute and try again.", "This sign-in request was already used. Start sign-in again.", "Couldn't save credentials to your keychain.", "Your keychain is locked and its unlock prompt was dismissed. Retry to unlock it.", "Upgrade your plan to continue." (HTTP 402) **[C]** str. Há também acesso restrito: "Join the Waitlist", "Review Terms" (`delta-access-required`) **[C]**.
- **Toast de conexão**: "Your session expired. Sign in again to continue." com "Sign In", "Reconnect", "Dismiss"; estados do indicador de conexão: "Offline / No network route is available", "Signed out / Sign in to connect to Delta", "Signing in / Authentication is in progress", "Waiting for keychain / Unlock your keychain in its prompt to continue", "Connecting / Connecting to the Delta server", "Connected / All core services are available", "Connection failed", "Update required" (`connection-indicator`, `connection-status-detail`) **[C]** str.
- **Avatar e nome** no rodapé da sidebar (imagens 2 e 3): gatilho do menu do usuário (`delta_app::user_menu::UserMenuTrigger`, `user-menu-trigger`) **[C]** símbolo. O decompilado tem `_trama_app/user_menu/render_user_menu/` e `organization_menu_entries/` (só closures, sem texto legível) **[C]**. A foto vem do GitHub (`https://avatars.githubusercontent.com/u/…` em `urls-embedded.txt`) **[I]**.
- **Itens prováveis do menu do usuário** (strings em sequência): "Keymap", "Documentation", "What's New", "Send Feedback", "Delta Status" **[C]** str, **[I]** que formam esse menu. "Delta Status" leva a `https://status.zed.dev/` **[C]** str. Também aparecem, no mesmo contexto do menu, "Sign In", "Invite Members", os planos "Free", "Pro", "Pro Trial", "Business", "VIP", "Student" e "Sign Out" **[I]**.
- **"Zed VIP"**: o plano "VIP" é um plano do Zed ("You have access to Zed's hosted models through your VIP subscription." **[C]** str). O texto "Zed VIP" no cabeçalho é provavelmente o nome da organização pessoal com o plano, ou o nome do plano Zed da conta **[N]**: não achei a string que monta esse rótulo.
- **Organizações** (`trama org` no CLI: list, current, create, switch, invite; `CAPABILITIES.md` §6) **[C]**:
  - Troca: ícone ⇄ no cabeçalho (`organization-switcher`, "Switch Organization"; ação `delta::SwitchOrganization`, "Opens the picker for switching the current organization."; picker `delta_app::organization_picker::OrganizationPicker`) **[C]**.
  - Criar: `delta::CreateOrganization`, "Opens the organization creation page." (abre o navegador); no onboarding de time há um formulário nativo: "Add your team", "Share your threads and code with the people you collaborate with.", "Organization name", "Invite teammates (optional)", três campos de e-mail (`team-invite-email-1..3`), "Create Organization", estados "Creating…", "Selecting…", "Inviting…", "Created", "Retry Invitations", "Skip", "Invite Teammates"; validação "Organization name must not be empty." e "…must not contain control characters." **[C]** str.
  - Gerenciar: `delta::ManageOrganization`, "Opens the current organization's page in the dashboard." → `https://dashboard.zed.dev` **[C]**.
  - Configuração vinda do servidor (`OrganizationConfiguration`, `ui_permissions`: `is_collaboration_enabled`, `can_manage_organization`, `can_install_github_app`…) já está em `settings-reference.md` §3.2 **[C]**.
- **Convite de membros** ("Invite Members Modal"): `delta::OpenInviteMembers`, "Opens the organization member invitation form.", item de menu "Invite Members to Organization"; título "Invite Members to <org>" **[C]**. Ações do modal (`invite_members_modal::{AddEmailField, Submit, Dismiss, FocusNextField, FocusPreviousField}`; dec: `_trama_app/invite_members_modal/*.c`) **[C]**. Atalhos: Add Email Field ⌃⇧↩ e ⌘⇧↩ (imagem 5); no decompilado o contexto `InviteMembersModal` liga `escape`, `ctrl-enter`/`cmd-enter` e `ctrl-shift-enter`/`cmd-shift-enter` **[C]** str (ordem de ligação **[I]**). Mensagens: "Personal organizations can't have members. Select or create a team organization, then try again.", "Inviting members is only available for team organizations: select a non-personal one from the menu to get started.", "Select a non-personal organization to invite members.", "Email invitations aren't available here. Ask an organization owner how to add teammates.", "An invitation is already pending. Ask them to check their email.", "Already a member. No invitation is needed.", "You don't have permission to invite members. Ask an organization owner to invite them.", "Too many invitations were requested. Wait a few minutes, then try again.", "This organization's plan doesn't allow invitations…", "…billing needs attention…", "Some invitations weren't sent. See the reason why below, update the email address, or ask an organization owner for help." **[C]** str. Endpoint `/threads/members/invite` e `/organizations/threads/list` no mesmo bloco **[C]** str.
- **De onde vêm os dados**: servidor da referência (`https://cloud.zed.dev`, `https://dashboard.zed.dev`, `DELTA_REMOTE_URL`, `DELTA_AUTHCLOUD_URL`) **[C]** str e `urls-embedded.txt` (anonimizado como `cloud.jamal.dev`, `dashboard.jamal.`).

### 2.2 O que o Trama tem

- Nenhuma conta, login de usuário, organização nem servidor. A fase 1 é local: o sync entre dispositivos fica fora (ADR 0002, D09, E08, E16), e "o Trama não tem nuvem" (F18, `m3-grill-with-docs.md`).
- Os únicos logins do Trama são **credenciais de provider** (chave de API, ChatGPT, Grok, Copilot, Claude Agent pelo ACP) e o **cofre de segredos** (CONTEXT.md "Credencial", "Segredo"; F18, G11, I51). No CLI: `trama auth login|logout|status <provider>` (H09).
- Não há avatar nem nome: o Trama não sabe quem é a pessoa. Fonte possível de nome e foto: `git config user.name` e o Gravatar ou o GitHub, mas isso seria decisão nova **[N]** (nada decidido).

### 2.3 Decisão de produto que isso pede

O rodapé da sidebar (avatar + nome + Update) e o cabeçalho (org + ⇄) não têm dado no Trama. Opções: esconder; mostrar o nome do git e um menu só com itens locais (Keymap, Documentation, What's New, Send Feedback); ou trocar o cabeçalho da org pelo workspace atual. A tela "igual" exige decidir o que cada um mostra.

---

## 3. Overview (visão geral da organização)

- Item "Overview" no topo da sidebar (imagens 2, 3, 6, 7, 8). Ação `delta::OpenOrganizationOverview`, "Opens the current organization's thread overview." **[C]**. View `delta_app::organization_overview::OrganizationOverview` (dec: `_trama_app/organization_overview/`, tipos `OrganizationOverview`, `OverviewEvent`, `OverviewStickyHeader`, `OverviewThread`) **[C]**; tem keymap próprio (`organization_overview::register_key_bindings`, dec `_misc/register_key_bindings_001ebbdc.c:1294`) **[C]**.
- Conteúdo, pelas strings: lista de threads da organização com filtro por projeto (`organization-overview-projects`), dono (`organization-thread-owner`), visibilidade (`organization-overview-visibility`: "Private Access", "Organization Access", "Link Access"), ordenação "Sort Threads" com "Last Prompted" e "Creation Time" (`sort-organization-threads-menu`), busca ("Searching Threads…", `organization-overview-search-heartbeat`), "Remote Threads" e "Suggested Commands"; estados `queued`, `running`, `waiting_for_approval`, `waiting_for_synchronization`, `failed`, `stopped`; vazio sem conexão "Connect to Delta to browse organization threads."; menu de contexto por thread (`organization-thread-context-menu-…`) com "Add to Sidebar", "Open Thread", "Copy Link" **[C]** str, **[I]** a ligação do menu.
- Dados: servidor (`/organizations/threads/list`, `/threads/search`) **[C]** str.
- **Trama**: não existe. O equivalente local seria uma lista de todas as threads de todos os workspaces da instância, com filtro por workspace, status e data. Hoje o CLI tem `trama thread list|show` só para o workspace atual (H09). **[N]** decisão.

---

## 4. Share (compartilhar thread) e o cadeado

### 4.1 Na referência

- Botão "Share" com cadeado na faixa da thread (imagens 3, 6, 7, 8). Id `share-thread`; a ação é `thread_view::ShareThread`; item de menu "Share Thread"; popover `thread_view::share_popover::SharePopover` (ids `share-thread-popover`, `share-thread-preparing`, `share-thread-loading-settings`) **[C]**. O cadeado indica que a thread está privada **[I]** (a outra visibilidade deve trocar o ícone; não achei o nome do ícone **[N]**).
- **Conteúdo do popover** (strings em sequência) **[C]** str:
  - Título "Share Thread"; "Copy Link" / "Link Copied" (`share-copy-link`); "Invite" / "Inviting…" (`invite-email`); campo "Invite by email or @username" ou "Invite by email, comma separated".
  - "General Access" com as opções `share-visibility-private` ("Only me"), `share-visibility-organization` e `share-visibility-unlisted` (link). Escolher o link pede confirmação: "Grants access to this thread and all repositories it references." com "Confirm and Copy Link" e "Cancel".
  - Lista de pessoas com papéis "Owner", "Invited", "Can edit", "Can view"; "Only the thread's owner can grant access."; "You don't have permission to change general access".
  - Estados: "Loading Share Settings…", "This thread isn't uploaded yet.", "Cannot Share: No remote configured", "Inviting by username isn't available here. Use an email address instead.", "Inviting isn't available on this platform.", "Failed to send invites. Try again.".
  - Avisos ao copiar: "Link copied, but this thread is still private. Only people with access can open it." e as variantes para a thread mãe; num fork, "Share the Parent Thread First" / "Open the parent thread and choose who can view it before copying this link." e "Copy a link directly to this fork.".
- **O que é compartilhado**: a thread (transcript, replicado pelo TramaDB) e os worktrees que ela referencia ("Grants access to this thread and all repositories it references."). Exige git remote: "This thread uses <projeto>, which has no Git remote, so it can't sync or be joined. Please add a remote to <projeto>, then continue in a new thread." **[C]** str; `m2-reference-workspace.md` §1.
- **Visibilidade padrão**: `portable.default_thread_visibility` (`private` | `organization`; a UI também conhece "anyone"), "Choose who can access new threads when they are uploaded. Your organization is the organization selected at that time." **[C]** str; `settings-reference.md` linha da tabela 98.
- **Entrar numa thread compartilhada**: `delta::JoinThread`, "Opens the dialog for joining a shared thread."; na paleta, "Join Shared Thread", "Paste a shared thread link or ID, then press enter.", "Enter a valid shared thread link or ID."; links `https://delta.dev/join/…` e `delta://join/` **[C]**.
- **Colaboração em tempo real**: presença de cursores, "Follow Next Collaborator", comentários, menções e convites no inbox ("You are invited to a thread"), "Roundtable" e "Chat Mode" experimentais **[C]** str; `DESIGN.md` §5–6.
- Dados: servidor (`/threads/members/invite`, `/users/mentionable`, `/users/threads/mentions`, sync do TramaDB por websocket) **[C]** str; `CAPABILITIES.md` §5.

### 4.2 No Trama

- Não há compartilhamento. As instâncias só trocam **pacotes de mudanças** da árvore em bytes, sem rede (E08), e o transcript não sincroniza (ADR 0002).
- O botão "Share" com cadeado não tem função local equivalente. Opções a decidir **[N]**: esconder; exportar a thread (Markdown ou JSON, como "Copy Thread as JSON" da referência **[C]** str); ou exportar o pacote de mudanças.

---

## 5. Merge (do checkout isolado)

### 5.1 Na referência

- Botão "Merge" com ícone de merge na faixa da thread (imagens 3, 6, 7, 8): id `open-land-menu`, ação `native_thread_view::LandChanges`, "Opens a merge subthread for the current thread.", item de menu "Merge Changes" **[C]**. O nome interno é "land" (telemetria "Land Clicked", "Land Started") **[C]**.
- **O que acontece**: o Merge não mescla direto. Ele procura a **merge skill** do projeto e abre um fork (subthread) que roda essa skill **[C]** str:
  - "Finding Merge Skills…", "Checking this thread's available merge skills.", "Finding merge skills timed out. Try again.", "Retry Finding Merge Skills", "Skill discovery failed. Try again before creating a thread.".
  - Sem skill: "Create Merge Skill", "Opens a subthread to create this project's merge skill." com o prompt "Help me create a merge skill for this project. Propose how it should work and ask for my approval before creating it. Don't merge any changes yet.".
  - Com skill: "Creates a fork that runs the merge skill."; erros "Failed to start Merge: …", "Merge isn't available in this thread.", "The merge thread was created but could not be opened. Open its creation event, then run the merge skill manually.", "The execution environment changed. Choose Merge again to select a skill available there.".
  - O fork de merge termina com um bloco `<land-result outcome="landed|failed" target=… commit=… ci-status=…>` que volta para a thread mãe; a skill normalmente commita, faz push, abre PR e espera o CI **[C]** str (instruções embutidas); `m5b-grill-with-docs.md` K11 já registrou: "A referência leva as mudanças de volta pelo git, por uma thread de land.".
  - Eventos no transcript: "Merge thread", "Merge thread with conflicts", "Merged", "Merge Failed", "Merge finished", "Merged changes into", "Worktree Merge Started/Stalled/Completed/Failed/Deferred/Cancelled" **[C]** str.
- **Outro merge, entre forks**: "Merge Changes to Parent", "Bring this fork's file changes into its parent thread without committing or pushing to Git." (`thread_view::MergeIntoParent`, item "Merge into Parent", comando `/merge-into-parent` "Merge this thread's changes into its parent"); e o inverso "Pull from Subthread" ("Choose a subthread to pull changes from") **[C]** str. Esse é o merge de linha do tempo (TramaDB), sem git.
- Os botões "Merge" e "Share" aparecem mesmo com a thread em "cortex / main" (imagem 3), o que sugere que o botão fica sempre visível e o menu explica quando não serve **[I]**.

### 5.2 No Trama

- O merge existe e é explícito: `trama thread merge` ou a tool do agente, que pede confirmação por padrão (K11). No git, a thread commita na branch `trama/<título>` e o merge roda `git merge --no-ff` na branch do checkout de origem; sem git, mescla a linha do tempo (K16, K17, ADR 0008). Não há merge automático no fim do turno (K11).
- Falta a peça de interface: o botão. A diferença de produto é grande: o Merge da referência é **"rodar a skill de land"** (commit, push, PR e CI por um agente), e o do Trama é **"trazer as edições de volta para a pasta"**. Para a tela ficar igual, o botão pode existir, mas o que ele faz precisa de decisão **[N]**: (a) o merge do K11/K17 direto, com confirmação; (b) como na referência, uma thread filha que roda uma skill `merge` do projeto; (c) um menu com as duas.
- O "Merge into Parent" e o "Pull from Subthread" entre forks não existem no Trama (as threads filhas existem; o merge entre linhas do tempo existe no M2, E13/E28).

---

## 6. Update (atualização automática)

- Botão "Update" com ícone de download no rodapé da sidebar (imagens 2, 3, 6), ausente nas 7 e 8 **[C]** visual; **[N]** por que sumiu (talvez já tivesse instalado, ou a janela mais larga não mudaria isso).
- Implementação: `delta_app::auto_update::{AutoUpdater, GlobalAutoUpdater, VersionStrip, UpdateStatus, DownloadedUpdate, ReleaseAssetResponse, MacosUpdateRequiresAdministrator, AutoRestartChecks}` (dec: `_trama_app/auto_update/`) **[C]**.
- Estados do botão: "Checking…", "Downloading…", "Restarting…", "Update" (`update-trigger`) **[C]** str. Ação `delta::RestartToUpdate`; toast com "Restart to Update" e "Retry Update" (`connection-status-toast-restart-to-update`, `…-retry-update`, `…-check-for-updates`) **[C]**.
- Erros: "Couldn't restart Delta to apply the update.", "An automatic background update couldn't be installed. Another Delta session or installer is using this installation. Finish active turns and stop other Delta sessions, then retry. The downloaded update has been kept.", "Delta needs administrator privileges to update this installation.", "check failed:", "download failed:", "preparation failed:" **[C]** str.
- Mecânica: baixa o asset de release do servidor (campos `asset`, `delta`, `os`, `macos`, `aarch64`, `delta-app`), e um `update.sh` espera o processo sair, troca o `.app` e reabre (com `open -g … --no-activate` no modo de fundo) **[C]** str. URL do feed **[N]**: não achei; `urls-embedded.txt` só tem `https://delta.dev/download` ("Update Delta" aparece em várias mensagens).
- Setting `native.automatic_update_restart` "Restart to Update When Inactive": "Restart Delta after an update is downloaded and Delta has been inactive with no running work for five minutes." **[C]**; menu do app "Check for Updates" e "About Delta" **[C]**; `delta::WhatIsNew` "Opens the latest release notes in the browser." **[C]**. CLI: `trama update [--check]` (`CAPABILITIES.md` §9).
- Canais: Dev, Trunk, Nightly, Stable, com ícone de app por canal ("Change Build Icon") **[C]** str.
- **Trama**: não tem update automático nem canal de distribuição definido **[N]**. Precisa de decisão: esconder o botão, ou ter um verificador de versão (GitHub Releases do projeto) que só avisa.

---

## 7. Share Feedback e View Docs

### 7.1 Share Feedback

- Botão no rodapé da navegação de Settings (imagens 4 e 5), id `settings-share-feedback`, "Share Feedback" **[C]**. Também: `delta::SendFeedback` "Opens the native feedback form.", item "Send Feedback" do menu, comando `/send-feedback` "Send feedback about Delta" **[C]**.
- Modal nativo `delta_app::feedback_modal::FeedbackModal` (dec: `_trama_app/feedback_modal/`; ações `Submit`, `Dismiss`, `FocusNextField`, `FocusPreviousField`) **[C]**. Campos **[C]** str:
  - "Tell us what happened or what you wish Delta could do." (texto principal).
  - "Which model were you using? (optional)" (`feedback-model`).
  - "Leave an email or Discord handle so we can follow up (optional)." (`feedback-contact`).
  - "Add Screenshot" / "Replace" / remover ("PNG, JPEG, or WebP", "5 MB maximum"; erros "Screenshots must be 5 MB or smaller.", "The screenshot no longer exists.").
  - Caixas: "Include recent logs" ("Includes recent logs saved to disk, which may span sessions and threads. Logs may contain file paths, repository names, and other sensitive information."; envia `delta.log` e `delta.log.old`), "Include performance data" ("Captures recent hang durations and contributing operations when selected."), "Include conversation context and tool output" ("Shares recent messages, system instructions, and tool activity. Reasoning and images are excluded.").
  - Botões "Cancel" e "Send Feedback"; sucesso "Feedback sent. Thank you!".
  - Exige login: "Sign in to send feedback, then choose Send Feedback again." **[C]**. Vai para o servidor da referência **[I]** (rota `/feedback` aparece perto **[I]**).
- **Trama**: não há servidor. Opções **[N]**: abrir uma issue no GitHub do projeto com o texto e os anexos escolhidos; gerar um pacote local (logs redigidos, versão, settings sem segredos) para a pessoa mandar; ou esconder.

### 7.2 View Docs

- Botão "View Docs" (id `settings-documentation`) **[C]**; abre `https://delta.dev/docs` (string vizinha) **[C]**. O menu do usuário também tem "Documentation" **[I]**. O agente de ajuda carrega `https://delta.dev/docs/delta-101.md` pela skill `delta-help` **[C]** str.
- **Trama**: a documentação é `docs/settings.md` e o resto de `docs/`. O botão pode abrir a doc do repositório (GitHub) ou um arquivo local **[N]** decisão.

---

## 8. Notificações do sistema

- Seção "Notifications" de General (imagem 4) **[C]**:
  - **System Notifications** (`general.system-notifications`, `delta_settings_ui::system_notifications::SystemNotificationsSettings`): só UI, sem chave. Mostra o estado da permissão do macOS num selo: "Allowed", "Not Requested", "Banners Off", "Denied", e "Checking notification permission in macOS…", "Waiting for your answer to the macOS permission prompt…" **[C]** str. Textos por estado **[C]** str:
    - Allowed: "macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners." (imagem 4).
    - Banners Off: "macOS allows notifications from Delta but shows no banners. Choose Banners or Alerts in System Settings to see them."
    - Not Requested: "macOS hasn't asked whether Delta can show notifications. Send a test notification to choose."
    - Denied: "macOS blocks notifications from Delta and won't ask again. Allow them in System Settings."
    - Erro: "Delta couldn't read its notification permission from macOS."; fora do bundle: "Notifications are unavailable because Delta is not running from a macOS app bundle."
  - Botões "Send Test Notification" (`send-test-notification`) e "Open System Settings" (`open-system-notification-settings`); resultado "Sending test notification…", "macOS accepted the test notification. If no banner appeared, check Focus, Do Not Disturb, and the alert style.", "macOS blocked the test notification. Allow notifications for Delta in System Settings.", "Notifications from Delta are working." **[C]** str. Qual botão aparece em cada estado **[N]** (na imagem 4, com Allowed, só "Send Test Notification").
  - **Agent Notifications** (`native.os_notifications`, toggle, ligado na imagem 4): "Show a system notification when an agent finishes or needs attention while Delta is in the background." **[C]**.
  - **Mention and Invitation Notifications** (`native.mention_notifications`), **Agent Completion Sound** (`native.play_sound_when_agent_done`), **Keep Computer Awake** (`native.prevent_system_sleep`) **[C]**; tabela em `settings-reference.md` §2.10.
  - No cliente web há "Desktop notifications" (`general.browser-notifications`) **[C]**.
- Coordenação: `NotificationCoordinator` (dec: `_trama_app/app/NotificationCoordinator__00d40d18.c`), `delta_common::notifications::Notifications`, `notification_sound` **[C]**.
- **Inbox** (ícone de bandeja na faixa da sidebar): `delta::ToggleInbox`, "Show Unread"/"Show All" (⌘1/⌘2 no contexto `Inbox`), "Mark all … read" (⌘⇧R), "Load Older Notifications", vazios "No notifications yet", "No unread notifications" **[C]** dec `register_key_bindings_001ebbdc.c:1699-1701, 4159-4170` e str. Conteúdo: menções, convites e eventos de threads da conta (servidor) **[I]**.
- **Trama**: nada disso existe hoje. `settings-reference.md` §5 já propõe `notifications.agent_done`, `notifications.mentions` e `notifications.sound` (instância) e `system.auto_update_restart`; as de menção e convite não fazem sentido sem conta. A notificação de "agente terminou ou precisa de atenção" faz sentido local (aprovação, elicitation, fim do turno). O Inbox local poderia juntar essas notificações **[N]** decisão.

---

## 9. Runners

- Página "Runners" das Settings (imagem 4, só o item) **[C]**. Conteúdo pelas strings **[C]**: "Run Turns on This Machine" ("Allow your other desktops and web clients to send turns here while Delta is connected."), "Machine Name" ("This name appears in the runner picker on your other devices."), "Personal Runners", "Preferred Runner Size" (Cloud Runners Small 2 CPU/4 GB, Medium 4/8, Large 8/16), "Environment Variables", "Configured Variables", "Import from Files" ("Import Variables from File": "Pull variables from a .env file into encrypted user settings. Values are never shown again. Cloud Runners read these settings."), "Add Environment Variable", "Redact in Threads", "No environment variables are configured.". Views `LocalMachineSettingsPage` e `RunnerEnvironmentSettingsPage` (dec `_trama_app/runner_settings/`) **[C]**.
- O seletor no composer (ícone de monitor na imagem 3) é o `thread-runner-selector`: "Current Machine", "Small 2 CPU / 4GB RAM", "Medium 4 CPU / 8GB RAM", "Large", "Shared", "Can't change while a turn is running" **[C]** str; ícone **[I]**.
- Tudo depende do servidor (Cloud Runners da referência e turnos entregues pela nuvem). Detalhe completo em `remote-envs-reference.md`.
- **Trama**: "Runner" na fase 1 é só o local (CONTEXT.md). O equivalente de produto são os **Ambientes** (`environments.<nome>`, SSH e containers, grill remote-envs e M5), e as variáveis viram o **cofre de segredos** (I51, I54). A página "Runners" da tela igual pode virar "Ambientes" com a lista de ambientes e o cofre **[N]** decisão de nome e conteúdo.

---

## 10. Integrations

- Página "Integrations" (imagens 4 e 5) **[C]**. Só GitHub **[C]** str:
  - "GitHub Account Access" (`integrations.github-account-access`): "Authorizing Delta with your GitHub account lets Cloud Runners push commits and open pull requests as you in repositories where the Delta GitHub App is installed."; estados "Authorized", "Authorization expired", "Authorize", "Reauthorize".
  - "GitHub Organizations" (`integrations.github-organizations`): "Connect Organization", "Configure on GitHub", "Selected repositories", "Suspended" ("suspended on GitHub"), "Unknown account".
  - Fluxo pelo servidor: `/frontend/delta/github_app/install` e `/frontend/delta/github_app/connect`; `https://github.com/settings/installations/` e `https://github.com/organizations/` **[C]** str e `urls-embedded.txt`.
- Uso: Cloud Runners fazem push e abrem PR; picker de repositórios GitHub no clone ("Search GitHub repositories", "Refresh Repositories") **[C]** str.
- **Trama**: não há GitHub App. O agente usa o `git` e o `gh` da máquina da pessoa. A página pode sumir ou listar integrações locais (por exemplo, o `gh` autenticado, os servidores MCP) **[N]** decisão.

---

## 11. Onboarding e primeiro uso

### 11.1 Na referência

Sequência pelas strings e ids (a ordem exata das telas é **[I]**):

1. **Sign In with GitHub** (seção 2.1). Sem acesso: "Join the Waitlist" / "Review Terms".
2. **Proteção de dados**: "Delta stores your repository and thread history", "We store this data on our servers and your machine. This keeps your work in sync across devices, and makes sharing easy.", "Threads stay private by default." (`data-protection-continue`, `data-protection-back`) **[C]** str.
3. **Escolha do provider de LLM** (`delta_common::onboarding::LlmProviderOnboarding`) **[C]**: "Choose your LLM provider"; opções "ChatGPT" ("Use your ChatGPT Plus or Pro subscription."), "Claude Agent" ("Use your Claude subscription directly in Delta."), "Zed" ("Use models hosted by Zed.", "Free 14-day Pro trial with $5 of tokens.", "Start with the Zed Pro Free Trial") e "Set Up Later" ("Set up Grok, OpenRouter, and more later."). Login por código: "Copy this one-time code, then continue in your browser.", "Copy Code", "Open Browser".
4. **Time**: "Add your team" (seção 2.1).
5. **Thread de boas-vindas** "Welcome to Delta": um agente de ajuda ("You are Delta's welcome guide…") sem acesso ao projeto, com a skill `delta-help`. A mensagem inicial pede para enviar `go`, ensina a comentar no texto da resposta ("Move your cursor to the question and just type your answer: *What should an agent never say?*") e indica ⌘N para thread nova e ⌘O para abrir projeto ({NEW_THREAD_SHORTCUT}, {OPEN_PROJECT_SHORTCUT}; strings "command-N", "command-O") **[C]** str. `delta::RestartWelcomeGuide` recria a thread ("Restart Welcome Guide") **[C]**.
6. Avisos de primeiro uso: "Projects Sync to the Cloud" ("Delta enables real-time sharing of threads across your devices with collaborators. You always control who can see each thread and its code.", botão `got-it`) ao adicionar projeto; cards de importação ("Import Conductor Chats") e de alerta de notificação, dispensáveis (`dismissed_conductor_import_card`, `dismissed_notification_alerts_card`) **[C]** str.
- Estado: `installation_record.json` (first_open, flow_id), telemetria "Onboarding Started", "Onboarding Milestone Reached", "Onboarding Completed", "Onboarding Screen Viewed" **[C]** str; `settings-reference.md` §1.

### 11.2 No Trama

- Sem conta e sem nuvem, os passos 1, 2 e 4 não se aplicam. O passo 3 tem base: os logins de provider e o Claude Agent já existem (M3). A thread de boas-vindas pede um agente de ajuda com docs do Trama, que não existe **[N]**.
- Também não há tela de "nenhum workspace aberto": o primeiro uso precisa de "abrir ou criar workspace" (ADR 0005).

---

## 12. Abrir projeto, Add Project (⌘O) e Add Project to Thread (⌘⇧A)

### 12.1 Add Project (⌘O)

- Ação `delta::OpenProject`, "Adds a local project folder to Delta.", rótulo "Add Project", contexto "Anywhere", atalho ⌘O (imagem 5; dec `register_key_bindings_001ebbdc.c:3444-3446`, `key_binding_with_input::<OpenProject>` com `secondary-o`) **[C]**.
- Abre o seletor de pasta do sistema. Exige login, organização, git e remote ("Couldn't open project: finish signing in or select an organization before opening a Git repository.", e os erros de remote) **[C]**; `m2-reference-workspace.md` §1.
- Alternativa: `delta::CloneProject` "Adds a project from a Git remote into Delta-managed storage." ("Clone Git Project"; picker de repositórios GitHub; "Finding existing projects…", "Cloning project…", "Fetching project…", "Couldn't clone or fetch the Git project.") **[C]** str.
- Ao adicionar: o aviso "Projects Sync to the Cloud" (seção 11). Menu do projeto na sidebar: "Reveal in File Manager", "Open in Zed", "Open in Default App", "Copy Path", "Project Settings", "Reveal in Finder", "Remove Project", "View Files", "New Thread in…" **[C]** str, **[I]** quais estão no menu de contexto do projeto.
- **Trama**: existe a ação "abrir ou criar workspace", que aceita pasta sem git e acha os repositórios internos (ADR 0005, E34), e o workspace virtual (K31). O ⌘O pode abrir o seletor de pasta e chamar essa ação **[I]** (mapeamento natural, sem decisão registrada).

### 12.2 Add Project to Thread (⌘⇧A)

- Ação `thread_view::AddProject`, "Add Project to Thread", contexto "Thread", ⌘⇧A (imagem 5; a lista de teclas do contexto `ThreadView` traz `ctrl-shift-a`/`cmd-shift-a` **[C]** str). Comando `/add-project` "Add a project to this thread" **[C]** str.
- Abre a folha `thread_view::add_project_sheet::AddProjectSheet` com o picker `thread_view::project_picker::{ProjectPicker, RecentProjectsDelegate}` ("Search projects…"), "Open Git Project…" (`native_thread_view::AddFolder`, "Opens the system folder picker to add a project to the thread.") e o clone ("Clone Git Project", `clone-project-choice`, picker GitHub) **[C]** str. O ícone de pasta com "+" no composer (imagem 3) deve ser esse botão **[I]**.
- Semântica: **a thread anexa um segundo repositório** (worktree) além do principal; as tools ganham um parâmetro `worktree` e o terminal faz `cd`; "The primary project can't change after the first message is sent." e "Removes a project folder from the current thread." (`delta::RemoveWorktree`) **[C]** str; `m2-reference-workspace.md` §2 e K31. Erros: "Couldn't add project: the destination thread is no longer available.", "You don't have permission to add this project.", "Couldn't add the project." **[C]**.
- O menu "Work In" de cada projeto da thread: "Isolated Delta Worktree" ("Delta creates and manages a separate checkout for this thread, keeping its files isolated from your local checkout and other threads."), "Existing Local Checkout" ("Work directly in your local checkout instead of a checkout managed by Delta."), "Existing Git Worktree" ("Choose an existing Git worktree to work in its files directly."); "The workspace cannot be changed after the agent has used this project." **[C]** str.
- **Trama**: o equivalente é o **workspace virtual** (K31), mas ele é um conjunto fixo por workspace; anexar e soltar repositório por thread "ficam para depois" (K31). Portanto ⌘⇧A não tem equivalente direto. Opções **[N]**: (a) ⌘⇧A adiciona um membro ao workspace virtual da thread; (b) implementar anexar por thread, revendo a K31; (c) deixar o atalho sem ação no M6. O "Work In" corresponde ao `local`/`isolated` por thread (K01, K14), sem a opção "Existing Git Worktree".

---

## 13. Atalhos globais: criar thread, arquivar e navegação

Ligações confirmadas no decompilado (`_misc/register_key_bindings_001ebbdc.c`, função `trama_app::app::register_key_bindings`). `secondary` é ⌘ no macOS e Ctrl nos outros. Contexto `TramaWindow` = "Delta Window" na tela.

| Atalho (macOS) | Ação | Contexto | Fonte |
|---|---|---|---|
| ⌘N | `NewThread` ("Creates a new thread associated with the current project.") | global | linhas 3406-3407 **[C]**; "command-N" no welcome **[C]** |
| ⌘⇧N | ação anônima (vtable `_anon_…_211`) | global | linha 3412 **[I]** provável `NewEmptyThread` |
| ⌥⌘N, ⌥⇧⌘N | ações anônimas (`_208`, `_207`) | global | linhas 3451, 3477 **[N]** |
| ⌘O | `OpenProject` (Add Project) | global | 3444-3446 **[C]** |
| ⌘W | `ArchiveThread` ("Moves the current thread to the archive.") | Delta Window | 1785-1786 **[C]**; imagem 5 |
| ⌘W | `CloseWindow` | SettingsWindow | 1794 **[C]** |
| ⌘W | `ToggleProjectPanelFocus` / `ToggleChangesPanelFocus` | ProjectPanel / ChangesPanel | 1262-1271 **[C]** |
| ⌘⇧T | `ReopenArchivedThread` | Delta Window | 1790-1792 **[C]** |
| ⌘⇧U | `ToggleThreadUnread` | Delta Window | 1787-1789 **[C]** |
| ⌘B | `ToggleSidebar` | Delta Window | 1615-1616 **[C]** |
| ⌥⌘← e ⌘{ / ⌥⌘→ e ⌘} | `ActivatePreviousThread` / `ActivateNextThread` | `!FileViewer` / `ThreadView && !FileViewer` | 1491-1502 **[C]** |
| ⌘K | `ToggleCommandPalette` | global | 3743-3745 **[C]** |
| ⌘⇧P, ⌘T, ⌘P | ações anônimas | global | 3680, 3708, 3858 **[I]** palette, thread finder e file finder |
| ⌘J | `ViewAllSubthreads` | (contexto variável) | 1850-1852 **[C]** |
| ⌘1 | `FocusThreadEditor` | (contexto variável) | 3611-3613 **[C]** |
| ⌥⌘P / ⌘D | `ToggleThreadPinned` / `ToggleThreadBookmarked` | global | 3955-3961 **[C]** |
| ⌘⇧R | `MarkAllInboxNotificationsRead` | Inbox | 1699-1701 **[C]** |
| ⌘, | ação anônima (`_378`) | global | 1856 **[I]** abrir Settings |
| ⌘Q, ⌘H, ⌥⌘H | Quit, Hide, Hide Others (anônimas) | global | 1413-1467 **[I]** pela ordem do menu |

- Arquivar na referência não mescla nem apaga: "Archive" e "Unarchive" no menu da thread; "Subthreads can only be archived. To delete one, delete its top-level thread, which also deletes all of its subthreads."; apagar é outra ação, "Deletes the current thread and its data from this device." (`delta::DeleteThread`) **[C]** str. K13 já registrou que "a referência arquiva sem merge e não confere o disco".
- **Trama**: arquivar e desarquivar existem (D10); arquivar sincroniza, desmonta e apaga a pasta isolada, mantendo as edições no banco ou na branch (K13); apagar só pela API, e "na interface gráfica (M6), a pessoa só arquiva" (I65). Os atalhos são decisão do M6, mas ⌘N, ⌘O, ⌘W e ⌘⇧T casam com o que o Trama já tem.

---

## 14. Paleta de comandos

- Existe. `delta_app::command_palette::CommandPalette` com picker genérico (`picker::Picker<CommandPaletteDelegate>`); ações `ToggleCommandPalette` (⌘K **[C]**), `SearchAllPaletteItems` (⌘1), `SearchPaletteThreads` (⌘2), `SearchPaletteCommands` (⌘3), `SearchPaletteFiles` (⌘4), `TogglePaletteAskMode` (Tab), todas no contexto `CommandPalette` (dec `register_key_bindings_001ebbdc.c:4105-4130`) **[C]**. A lupa da faixa da sidebar abre a paleta (`open-command-palette`) **[I]**.
- Seções e textos **[C]** str: "Quick Actions", "Recent Threads", "Threads", "Files", "Recent Files", "Open Files", "Recent Commands", "Remote Threads", "Suggested Commands", "All"; placeholders "Search…", "Search commands…", "Search files…", "Ask about Delta…", "Paste a thread link…"; vazios "No matching files, threads, or commands. Hit tab to ask Delta about it.", "No matching threads.", "No matching commands.", "No matching files.", "Type to search files.", "Indexing files…".
- **Modo Ask**: Tab troca entre busca e "Ask Delta" ("Ask how to do something in Delta, then press enter.", "Thinking…", "Back to Search"); usa o modelo rápido configurado ("On desktop, also used for Ask in the command palette and the welcome thread.") **[C]** str.
- **Join**: "Join Shared Thread", "Paste a shared thread link or ID, then press enter." **[C]**.
- Os comandos listados são as ações com rótulo humano ("Add Project", "Clone Git Project", "Invite Members to Organization", "View Keymap", "Toggle Command Palette", "Go to Thread", "Go to File", "Show Bookmarked Threads", "Toggle Thread Read Status", "Toggle Right-Side Drawer", "Previous Thread", "Next Thread", "Previous Recent Thread", "Next Recent Thread", "Previous File Tab", "Next File Tab", "Reset Fork Introduction", "Add Project to Thread", "Open Git Project…", "Merge Changes", "Create Review Thread", "Send Message to Fork", "Send Comment to Fork", "Open in Claude Code", "Next Message", "Create Inline Terminal", "Send Escape to Program", "Open History / Delta Worktree Inspector") **[C]** str (tabela de rótulos).
- **Trama**: não existe (nem no CLI). É peça de UI pura, sem dependência de nuvem, exceto "Remote Threads", "Join" e o "Ask" (que precisa de um modelo e de docs para responder).

---

## 15. Menu da aplicação (barra do macOS)

Itens em sequência nas strings (a divisão por menu é **[I]**; os títulos de menu não aparecem colados) **[C]** str:

- App: "About Delta", "Check for Updates", "Settings…", "Install CLI…", "Import Conductor Chats", "Open Log Viewer", "Open ACP Log", "Open Delta Inspector", "Open History / Delta Worktree Inspector", "View Dependency Licenses", "Pause Connectivity", "Hide Delta", "Hide Others", "Quit Delta".
- Thread e navegação: "New Folder", "Send Message to Fork", "Rename Thread", "Regenerate Thread Title", "Add Project", "Go to Thread…", "View All Subthreads…", "Merge into Parent", "Pull from Subthread…", "Go to File…", "Open Terminal", "Review Changes", "Join Thread", "Share Thread", "Previous Thread", "Next Thread", "Most Recent Thread", "Pin Thread", "Unpin Thread", "Toggle Thread Bookmark", "Show Bookmarked Threads", "Edit Thread Tags…", "Manage Tags…", "Archive Thread", "Reopen Archived Thread", "Close Window".
- Edição: "Cut", "Paste", "Select All", "Find Next", "Find Previous", "Use Selection for Find", "Comment on Selection", "Cancel Comment", "Revert Conversation to Cursor", "Copy Thread Title", "Copy Thread Content", "Copy Thread as JSON", "Copy This Agent Response", "Open in Claude Code".
- Ver: "Command Palette…", "Follow Next Collaborator", "Zoom In", "Reset Zoom", "Cycle Cursor Position", "Toggle Line Width Ruler", "Make Content Full Width", "Toggle Centered Content", "Toggle Light/Dark Theme", "Split Pane" (Right, Up), "File Pane", "Fold All Sidebar Groups", "Collapse Child Threads", "Expand Child Threads", "Toggle Project Panel Focus", "Toggle Changes Panel Focus".
- Janela: "Window", "Restart Welcome Guide".

Fora do macOS, o mesmo menu vira um menu de aplicação na faixa superior (`titlebar::application_menu::ApplicationMenu`, "Open Application Menu", F10, setas esquerda e direita) **[C]** dec `register_key_bindings_001ebbdc.c:3337-3342` e str.

---

## 16. Resumo: o que o Trama tem e o que falta

| Fluxo da referência | Depende do servidor da referência | Equivalente no Trama hoje | Decisão pendente para a tela "igual" |
|---|---|---|---|
| Login GitHub, avatar, nome | sim | nenhum (só credenciais de provider) | o que mostrar no rodapé e no menu do usuário |
| Organização "Zed VIP" e ⇄ | sim | nenhum | esconder ou trocar por workspace |
| Invite Members | sim | nenhum | esconder |
| Overview | sim | nenhum (CLI lista só o workspace atual) | lista local de threads de todos os workspaces? |
| Share + cadeado | sim (sync e git remote) | nenhum (pacotes da árvore sem rede, E08) | esconder ou exportar |
| Merge | não (skill + git + PR pelo agente) | `trama thread merge` e a tool (K11, K17) | o que o botão faz |
| Update | sim (release asset) | nenhum | esconder ou checar versão |
| Share Feedback | sim | nenhum | issue no GitHub, pacote local ou esconder |
| View Docs | site da referência | `docs/` do repositório | para onde aponta |
| System/Agent Notifications | não (macOS local) | nenhum | entra no M6? chaves propostas em `settings-reference.md` §5 |
| Inbox | sim (menções, convites) | nenhum | inbox local de notificações? |
| Runners | sim (Cloud Runners, máquinas da conta) | Ambientes e cofre (M5, I51) | renomear a página para Ambientes? |
| Integrations (GitHub App) | sim | nenhum | esconder ou listar integrações locais |
| Onboarding | em parte (login, dados, time) | logins de provider (M3) | só a escolha de provider? thread de boas-vindas? |
| Add Project ⌘O | exige login e remote | abrir ou criar workspace (ADR 0005) | ligar o ⌘O a essa ação |
| Add Project to Thread ⌘⇧A | não | workspace virtual fixo (K31) | anexar por thread ou membro do virtual |
| ⌘N, ⌘W, ⌘⇧T | não | criar, arquivar, desarquivar (D10, K13) | só ligar os atalhos |
| Paleta de comandos ⌘K | só Join, Remote e Ask | nenhum | entra no M6? |

## 17. O que não consegui confirmar

- A string que monta "Zed VIP" e se é nome da org, plano ou os dois.
- A ordem e a lista exata do menu do usuário (os itens "Keymap", "Documentation", "What's New", "Send Feedback", "Delta Status" vêm em sequência, mas não achei o código que os liga ao avatar).
- O tooltip e a ação do ícone de lista com ✓ e do ícone em "Y" na faixa da thread (hipóteses: revisão `open-review`, subthreads ou forks).
- O ícone de quadro riscado na faixa do painel direito (imagens 6 a 8).
- As ações das teclas ligadas por vtable anônima (⌘⇧N, ⌥⌘N, ⌥⇧⌘N, ⌘⇧P, ⌘T, ⌘P, ⌘,, ⌘Q, ⌘H, ⌥⌘H, ⌘Y, ⌥⌘B, ⌘⇧J, ⌘R, ⌘⇧E, ⌘⇧D, ⌘/, ⌘?, ⌘⇧S, ⌥⇧⌘L): o decompilado só passa o ponteiro da ação.
- A URL do feed de update e o formato da verificação.
- Por que o botão "Update" some nas imagens 7 e 8.
- O ícone da visibilidade quando a thread não é privada (o cadeado aberto ou outro).
- A divisão dos itens da barra de menu do macOS por menu (os títulos dos menus não aparecem junto dos itens).
- O conteúdo da página "Runners" e "Integrations" na tela: tenho os textos, não o layout.
