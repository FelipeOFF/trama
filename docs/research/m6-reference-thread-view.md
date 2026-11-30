# M6: view da thread (centro) no app de referência

Pesquisa para o grill do M6. Tema: a coluna central da janela, onde fica a conversa. Cobre o cabeçalho, cada tipo de item do transcript, a régua de marcadores, a barra de baixo com o compositor, o comportamento do compositor e os atalhos. O fim do documento traz a lista do que não foi confirmado e os pontos que pesam numa decisão de produto.

## 0. Método, fontes e limites

Convenções:

- `[F]` é fato lido na fonte citada. `[I alta|média|baixa]` é inferência.
- `[S] "texto"` é uma string literal do binário instalado `/Applications/Delta.app/Contents/MacOS/delta-app`, extraída com `strings` (análise estática; o app não foi aberto nem executado).
- Caminhos `_misc/…`, `_thread_view/…` são relativos a `~/Projects/delta/decompiled/`.
- `[Img N]` é a screenshot N que o Felipe mandou (`2.png` a `8.png`).

Fontes usadas: screenshots 2 a 8; o decompilado (nomes de função e chamadas de `KeyBinding::new`); as strings do binário; `~/Projects/delta/DESIGN.md`; e as notas `settings-reference.md` e `m4-reference-runtime.md`.

Limites que pesam na leitura:

1. **Duas versões diferentes.** O decompilado veio do binário analisado em novembro (`version.txt`: 0.26.1). O binário instalado, de onde saem as strings, é mais novo: a string de versão é `0.28.4` seguida do hash do commit. Os endereços `DAT_…` do decompilado não batem com o binário instalado. Resolvi os atalhos do thread view de outro jeito: ancorei um trecho conhecido (`"ThreadViewctrl-'ctrl-alt-f…"`) e conferi o comprimento de cada string com o da chamada (§9). Onde a ancoragem desalinhou, marquei como inferência.
2. **O Ghidra resolveu poucas strings** nas funções de UI do `thread_view` e do `tools_ui`. Os textos de rótulos vêm do dump de strings. Quase sempre dá para ligar o texto ao componente pelos ids de elemento que estão ao lado (`send-stop-button`, `context-usage-trigger`…). Quando o vínculo é só pela vizinhança, está marcado como `[I]`.
3. **O texto "Ran 2 commands, thought" não existe como literal no binário.** Busquei "Ran", "thought", "commands", "a command" e "files" em ASCII, inclusive colados a outras strings. Os resultados foram só textos de protocolo ou bytes de código. `[I média]` O rótulo é montado em runtime a partir de pedaços curtos. Provavelmente ficam num `SmolStr` inline, que o compilador gera com imediatos de instrução e não guarda em `__cstring`. As funções que agrupam existem (§4.4), mas a gramática exata do rótulo não foi confirmada.
4. O `jg` não foi usado: a busca foi no `~/Projects/delta`, fora do repo, por `rg` e scripts sobre o binário. A ferramenta Grep não está disponível nesta sessão.

---

## 1. Descrição detalhada das screenshots

Medidas em "px de tela" usam a imagem como o Read a mostrou. As imagens 2, 3 e 6 aparecem a 2296×1596, com o original em 2576×1791. As imagens 4, 5, 7 e 8 aparecem a 2380×1546 ou 2380×1673, com o original em 2576. A captura é Retina (2×), então 1 pt ≈ 0,56 px da imagem 3 exibida. As cores foram amostradas de um pixel da imagem 3 ou 8 e são aproximadas, porque a captura passa pelo perfil de cor do macOS.

### Imagem 2: janela sem thread aberta (estado vazio do centro)

- **Janela.** Janela macOS escura, cantos bem arredondados (~16 px), sombra grande e difusa em fundo branco. Semáforo vermelho, amarelo e verde no canto superior esquerdo, dentro da área da sidebar.
- **Barra de título da sidebar**, na mesma linha do semáforo. À direita do semáforo, dois ícones de contorno fino e cinza claro: o de alternar a sidebar (retângulo com a metade esquerda preenchida) e uma lupa (busca). Na ponta direita da sidebar, mais dois: um relógio (histórico) e uma bandeja de entrada (inbox). A barra não tem divisor visível; a linha que separa a barra do conteúdo é muito sutil.
- **Sidebar**, com cerca de 495 px exibidos, ou ~277 pt, e fundo `#1a1c20`:
  - Linha "Zed VIP" em cinza médio (nome da organização), com um ícone de duas setas opostas (⇄, trocar de organização) alinhado à direita.
  - Linha "Overview" com ícone de prédio ou documento à esquerda e texto em branco.
  - Um divisor horizontal fino e, abaixo, o título de seção "Projects" em cinza médio.
  - "cortex" com ícone de pasta aberta. Abaixo, recuado, um chevron "›" cinza e "Ask for current status in cortex" em branco: uma thread do projeto que tem filhas, por isso o chevron.
  - O título de seção "Threads" e a linha "Ask whether delta has hooks", recuada no mesmo alinhamento do texto das threads, sem chevron. Essa linha está selecionada ou em hover, com fundo `#282c31` cobrindo a largura toda e sem cantos arredondados visíveis.
- **Rodapé da sidebar**, separado por divisor: avatar redondo pequeno (foto) + "Felipe Oliveira" em branco à esquerda. À direita, o botão "Update" com ícone de download (seta para baixo numa bandeja), borda fina arredondada e fundo levemente mais claro.
- **Área central**: vazia, fundo `#0f1115` a `#17191d`. A faixa de título, com a mesma altura da barra da sidebar, não tem conteúdo e tem um divisor fino embaixo. No centro exato aparece o logo do app em contorno muito apagado: um triângulo com outro triângulo em espiral dentro, quase invisível sobre o fundo. Não há texto de boas-vindas nem compositor. `[I média]` É o estado "nenhuma thread selecionada". O `knockouts/triangle_bg.svg` e o `triangle_fg.svg` estão entre os ícones `[S]`.

### Imagem 3: thread aberta, sem painel direito

- **Sidebar**: igual à imagem 2, mas agora a linha selecionada é "Ask for current status in cortex", com fundo `#282c31`, e "Ask whether delta has hooks" não tem destaque.
- **Cabeçalho do centro**, na mesma linha do semáforo, com altura ~58 px exibidos (~32 pt) e fundo `#17191d`:
  - À esquerda, o título da thread "Ask for current status in cortex" em cinza claro, peso regular e tamanho de UI. Não é negrito.
  - À direita, da esquerda para a direita:
    1. Um ícone de lista com checks (☰ com marcas de check, parecido com `list_todo`).
    2. Um botão de texto "Merge" com ícone à esquerda, uma seta de merge apontando para cima, em forma de "⅄".
    3. Um botão de texto "Share" com ícone de cadeado à esquerda.
    4. Um divisor vertical curto.
    5. O ícone de alternar o painel direito: retângulo com a coluna direita marcada.
  - Os botões não têm borda nem fundo no estado normal. Texto e ícones em branco ou cinza claro.
- **Transcript**, com coluna de conteúdo começando em x≈685 px exibidos e largura máxima de ~1250 px exibidos (~700 pt), alinhado à esquerda e não centralizado:
  1. **Mensagem da pessoa.** Avatar redondo (~40 px exibidos, a mesma foto do rodapé) na coluna da esquerda, x≈640. Texto "Como estamos aqui?" em branco, alinhado com o resto da prosa. Não há balão, fundo nem borda. A primeira linha da mensagem fica na altura do centro do avatar.
  2. **Bloco Thinking.** Na coluna do avatar, o ícone do agente ou provider, um círculo com uma espiral e um "C", em cinza. Ao lado, a palavra "Thinking" em cinza médio, um pouco maior que a prosa, seguida de um chevron "›" pequeno e apagado. Está fechado e mostra só o rótulo.
  3. **Prosa do agente**: "Deixa eu verificar o estado atual do workspace para responder." em branco. O ícone do agente não se repete.
  4. **Grupo colapsado**: "Ran 2 commands, thought" em cinza médio, a mesma cor de "Thinking", seguido de "›". Não tem ícone. Fica no mesmo alinhamento da prosa.
  5. **Prosa longa com código inline.** Três parágrafos. Termos como `cortex-api`, `cortex-frontend`, `cortex-infra`, `.gitmodules`, `eniac-assistant`, `ls` e `.planning` em fonte monoespaçada, com fundo levemente mais claro (`#222429`) e cantos pouco arredondados. O espaço entre parágrafos é de uma linha. A altura de linha é generosa, ~37 px exibidos (~21 pt) para prosa de 15 px. O travessão "—" aparece como caractere comum.
  6. **Segundo grupo colapsado**: "Ran a command, read 3 files, thought ›".
  7. **Prosa**: "Now I have a good picture. Let me also check the phases directory for v1.12…".
  8. **Card de comando de terminal.** Caixa com borda fina cinza escura, cantos arredondados (~8 px) e fundo quase igual ao da thread (`#111216`). Ela começa um pouco à esquerda da prosa (x≈670, contra 685) e ocupa a largura disponível até perto da régua.
     - O topo do card é o comando: `ls .planning/phases/ 2>/dev/null; echo "---"; ls .planning/phases/999.* …; cat .planning/active-prs.md 2>/dev/null | head -30`, em monoespaçada cinza (mais apagada que a saída) e quebrado em 3 linhas.
     - No canto superior direito, um chevron "⌄" pequeno e o texto "18ms" em cinza pequeno: a duração da execução.
     - Logo abaixo vem a saída, em monoespaçada branca e maior: duas colunas como o `ls` imprime, "27-brand-assets-ingestion / 34-browser-os-chrome-theming", "28-design-tokens / 35-shadcn-components-adaptation" e assim por diante.
     - Não há separador visível entre comando e saída nem prompt "$". O card continua para baixo da barra inferior, cortado pela rolagem.
- **Régua de marcadores**, à direita do transcript, x≈2165, na metade da altura (y 735 a 790): quatro traços horizontais curtos empilhados. O primeiro é mais claro e mais longo (`#989a9d`); os outros três são mais apagados. Não há barra de rolagem visível.
- **Barra inferior do centro**, com altura ~63 px exibidos (~35 pt), fundo `#131519` e divisor fino em cima:
  - À esquerda: ícone de pasta pequeno, "cortex" em branco, "/" em cinza, "main" em cinza. Depois, um divisor vertical curto e um ícone de pasta com "+" (contorno), separado.
  - À direita, da esquerda para a direita:
    1. Um anel circular fino e incompleto, como um indicador de progresso ou spinner. `[I média]` É o medidor de uso da janela de contexto (§6.3).
    2. Um ícone de balão de fala retangular.
    3. O ícone do agente (a mesma espiral com "C" do Thinking) + "kimi-for-coding" em cinza claro.
    4. O botão enviar: seta de avião de papel (`send.svg`) num quadrado arredondado de fundo cinza escuro, ícone cinza (desabilitado).
- Não há caixa de texto visível do compositor. Ver a imagem 8 e o §2.

### Imagem 4: Settings › General (fora do tema; registrada a pedido)

- Janela de Settings separada, com semáforo e um ícone de link (⛓, "Copy Page Link") no canto superior direito da sidebar.
- **Sidebar**:
  - Campo "Search settings..." com lupa e cursor azul ativo.
  - Uma lista com chevrons "›": General (selecionado, com fundo arredondado), Appearance, Sidebar, LLM Providers, Runners, Thread, Subagents, MCP, Skills, Integrations, Pane.
  - Um divisor e "Keymap" com ícone de teclado.
  - No rodapé, dois botões com largura total e borda: "Share Feedback" (ícone de pessoas ou balão) e "View Docs" (ícone de documento).
- **Conteúdo** com título "General". As seções têm cabeçalho em fonte monoespaçada cinza: "Project Checkouts", "Terminal", "Notifications".
  - "New Thread Checkout": "Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup." Botão "Configure... ⌃⌄".
  - "Delta Worktree Starting Branch", com um ícone de link à esquerda do título que aparece no hover: "Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch." Botão "Configure... ⌃⌄".
  - "Default Shell": "Shell executable for local interactive terminals. Leave blank to use your system shell." Campo de texto com placeholder "/bin/zsh".
  - "System Notifications", com um badge verde "Allowed": "macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners." Botão "Send Test Notification".
  - "Agent Notifications": "Show a system notification when an agent finishes or needs attention". Toggle ligado, com o trilho azul acinzentado e o botão branco.

### Imagem 5: Settings › Keymap (fora do tema, mas confirma atalhos da thread)

- A mesma janela. "Keymap" está selecionado e "Integrations" aparece com fundo de hover.
- Título "Keymap" e campo "Search actions or keybindings".
- Seção "Default" e tabela de três colunas (ação, contexto, teclas), com as teclas em símbolos macOS alinhados à direita:
  - Activate Pane Down, Left, Right e Up | File pane | ⌘⇧K ⌘↓, ⌘⇧K ⌘←, ⌘⇧K ⌘→, ⌘⇧K ⌘↑
  - Add Comment | Diff View | ⌥⌘M
  - Add Comment | Text editor | ⌥⌘M
  - Add Email Field | Invite Members Modal | ^⇧↵ e ⌘⇧↵
  - Add Project | Anywhere | ⌘O
  - **Add Project to Thread | Thread | ⌘⇧A**
  - **Address Draft To Agent | Thread | ?**
  - Archive Thread | Delta Window | ⌘W
  - Backspace | Diff View | ⌫, ⇧⌫, ^H
  - Backspace | Text editor and not (Embedded i… | ⌫, ⇧⌫

### Imagem 6: thread com o painel direito de arquivos aberto

- Centro e sidebar iguais à imagem 3, mas o transcript rolou um pouco: a mensagem "Como estamos aqui?" está cortada no topo. A coluna de prosa ficou mais estreita, quebrando antes, e o card do terminal também.
- O cabeçalho do centro perdeu o divisor e o toggle do painel. Esses controles foram para o cabeçalho do painel direito. No centro ficam o ícone de checklist, "Merge" e "Share".
- **Cursor de texto**: uma barra vertical branca entre os parágrafos "…doesn't include them." e "Wait — actually…", numa linha vazia. `[I alta]` O transcript é um editor de texto com caret (§2), e o caret pode ficar dentro da resposta do agente.
- A régua de marcadores acompanha a borda direita da coluna central (x≈1710).
- **Painel direito**, com ~450 px exibidos:
  - No cabeçalho, à esquerda, um ícone de quadrado com diagonal (`diffs` ou "changes" `[I baixa]`). À direita, um "±" (diff), um ícone de árvore em azul (ativo, project panel) e o toggle do painel.
  - Abaixo, a árvore de arquivos do projeto "cortex" (ícone de pasta aberta). Pastas `.claude`, `.cursor`, `.omc/state` (pastas aninhadas compactadas num caminho só), `.planning`, `.playwright-mcp`, `docs`, `DS` e `eniac-assistant-docs`. Arquivos `.cursorrules` (ícone de documento), `.gitignore` e `.gitmodules` (ícone do git), `.sleepwell-morning-report.md`, `AGENTS.md`, `CLAUDE.md`, `CONTEXT.md` e `README.md` (ícone de livro aberto, para markdown), `overview.png` (ícone de imagem) e `sentrux-report.json` (ícone `{}`).
  - Uma linha vertical fina marca a guia de recuo.

### Imagem 7: thread + arquivo aberto + árvore (três colunas)

- Janela mais larga. A sidebar está mais estreita (~350 px exibidos) e o rodapé mostra só "Felipe Oliveira", sem "Update".
- **Cabeçalho do centro**: título, ícone de checklist, **um ícone novo** em forma de garfo ou ramificação com seta (parecido com `fork`/`subthreads`), "Merge" e "Share".
- O transcript mostra o card do terminal inteiro:
  - o comando em 4 linhas;
  - "⌄ 18ms" no canto superior direito;
  - a saída com as colunas cortadas na borda direita sem quebra ("34-browser-os-chrome-themi", "35-shadcn-components-adapt…"), ou seja, sem soft wrap e com recorte;
  - depois "---", nomes como "260504-mfu-medium-followups", "---", "last_updated: 2026-04-30", "purpose: rastrear PRs ativas + histórico de merges" e "---".
- **Painel do meio-direito (file pane)**:
  - Abas ".gitignore" e "AGENTS.md", a ativa com texto mais claro e sem fundo destacado.
  - No canto, ícones de maximizar (⤢) e de split ou diff (◫).
  - Breadcrumb "AGENTS.md › # AGENTS.md", com o cabeçalho em vermelho ou rosa por ser símbolo markdown.
  - À direita, o seletor "Latest ⌄" e os ícones de lupa, lápis (azul, modo edição) e balão de comentário (azul), além de "…".
  - Conteúdo em markdown renderizado: título "AGENTS.md" com o caret no início, parágrafos, títulos "Repository Overview" e "Build & Run Commands" em negrito, "**Cortex**" em negrito, uma lista com marcadores e código inline. Blocos de código com syntax highlight: comentários `#` em cinza, comandos em azul ou ciano, flags e strings em amarelo e verde, sem moldura forte. O fundo do bloco é levemente diferente, com borda fina.
- **Árvore à direita**: igual à imagem 6, com "AGENTS.md" selecionado (fundo `#222427`).

### Imagem 8: o fim da thread com o compositor em uso

- O cabeçalho tem o mesmo conjunto da imagem 7. Não há file pane, só a árvore, onde ".gitignore" aparece selecionado.
- **Topo do transcript**: fim de uma resposta do agente em lista com marcadores. Um deles diz "Artefatos de cada rodada ficam em `.pr-autopilot/<número>/iter-1/` dentro de cada repo. Um rerun com `--resolve` retoma deles.", com código inline. Outro diz "Próximo passo natural: tratar os 2 bloqueios da #1… `develop` continua no processo, ou o fluxo vira trunk-based em `main`…".
- **Bloco da pessoa no fim**:
  - O avatar da pessoa (x≈455) com a primeira linha vazia ao lado.
  - Abaixo, alinhado com a prosa: "Olha como o texto pode ser digitado aqui:".
  - Na linha seguinte, "image ⌄", o rótulo da imagem com chevron para recolher, em cinza.
  - Logo abaixo, a imagem colada, renderizada inline em tamanho grande (~845×530 px exibidos). É a própria imagem 7 em miniatura, com cantos levemente arredondados.
  - Depois: "E da para colocar imagens e elas são exibidas"; "**olha os titulos**", um título markdown em negrito e maior; e "Ele aceita markdown".
- **Botão enviar azul** (`#5b75a3` no fundo, ícone claro): agora ele está habilitado.
- `[I alta]` Esse bloco é o **rascunho no compositor**, não uma mensagem enviada. O texto diz "o texto pode ser digitado aqui", o botão de enviar ficou ativo e não há outro campo de entrada na tela. O compositor do app é o fim do próprio transcript: a pessoa digita depois do último item, e o markdown, as imagens e os títulos já aparecem renderizados enquanto ela escreve (§2).
- A régua de marcadores aparece mais apagada à direita (x≈1965, y 730 a 770).
- A barra inferior é igual à da imagem 3, com o anel, o balão, "kimi-for-coding" e o enviar azul.

---

## 2. O modelo da view: o transcript é um editor, e o compositor mora no fim dele

Isto é o que mais muda o desenho em relação a um chat comum.

- `[F]` A view da thread é um `editor6::Editor`, e cada tipo de item é emitido num `document::DocumentBuilder`:
  - o terminal emite dobras com `DocumentBuilder::omit` (`_misc/emit_agent_fold_054fe55c.c`);
  - o `ThreadView` assina eventos do editor (`_thread_view/ThreadView_editor6_…/Editor_…/ScrollPositionChanged`, `CursorLocationChanged`);
  - o `DESIGN.md` §4 já descrevia o `editor6` com `markdown_edit`, `height_model` e `comment_set`.
- `[F]` Métodos do `ThreadView` que só fazem sentido com o compositor dentro do transcript:
  - `cursor_is_at_local_composer_end`, `cursor_occupies_phantom_composer`, `materialize_phantom_composer`;
  - `handle_trailing_composer_input`, `handle_trailing_composer_input_mode`;
  - `composing_message_region`, `selection_is_within_composing_message`;
  - `editable_area_start`, `sync_read_only_ranges`, `handle_read_only_edit_from_editor`, `handle_history_read_only_edit`;
  - `move_cursor_after_send`, `move_cursor_to_end_of_thread_and_reveal`;
  - `set_composer_placeholder`.

  A lista sai dos nomes de função em `_misc/` com o prefixo `<thread_view[…]::ThreadView>::`.
- `[I alta]` Resultado: a conversa inteira é um documento rolável, só de leitura até o ponto em que começa o rascunho. O rascunho é uma "mensagem fantasma" da pessoa no fim, com o avatar dela (Img 8). Quando ela digita, o fantasma vira um rascunho real. A barra inferior não tem campo de texto; ela concentra os controles (checkout, contexto, modelo, enviar).
- `[F]` O placeholder do rascunho: `[S] "Type to Send"`. A string está ao lado de `"Syncing this thread"` e dos ids `mobile-thread-search`. `[I média]` É o mesmo texto no desktop.
- `[F]` Editar uma mensagem antiga é editar no lugar:
  - `[S] "You're editing an earlier message"`
  - `[S] "Sending this edit will remove later messages and stop any in-progress response. Press Escape to cancel editing."`
  - `[S] "Don't show this again"` (id `dismiss-history-edit-warning`)
  - métodos `abandon_message_edit`, `cancel_pending_message_edit`, `revert_message_edit`, `editable_history_user_message`
  - erros `[S] "Inherited conversation history cannot be truncated. Start a new message instead."` e `[S] "The conversation changed while this message was being edited. Start the edit again before sending."`
- `[F]` Também dá para pôr o caret dentro da resposta do agente (Img 6), para copiar, destacar e comentar. As ações "Revert Conversation to Here", "Copy Link to This Position", "Highlight Selection" e "Fork Thread" usam a posição do cursor (§8).
- `[F]` A thread é multiusuário: `cursor_presence`, `presence::RemoteParticipant`, `FollowNextCollaborator`, `[S] "A collaborator's draft is below yours. Send again from the end to submit."` e `move_sender_drafts_ahead`. Os rascunhos de várias pessoas convivem no fim do documento. Fora do escopo do M6 se o Trama for de uma pessoa só, mas explica por que o compositor é "o fim do documento".

---

## 3. Cabeçalho da thread

| Elemento [Img 3/7] | O que é | Fonte |
|---|---|---|
| Título à esquerda | Título da thread. Editável: `edit_title`, `stop_editing_title`, `sync_title_pending_after_name_change`; ações "Rename Thread", "Regenerate Thread Title" e "Copy Thread Title". Título padrão `[S] "Untitled thread"`/`"Untitled Thread"`. | `[F]` métodos `render_thread_title`, `edit_title`; `[S] "Rename Thread"`, `"Regenerate Thread Title"` |
| Ícone de checklist | **Não confirmado.** Candidatos, em ordem: (a) o controle "Review Changes" (`thread_view::worktree_status::ReviewChangesControl`, `[S] "Review Changes"`, id `review-changes-diff-stat`), (b) o painel de Highlights (`ToggleHighlightsPanel`, ícone `highlight_panel.svg`). O SVG parece o `list_todo.svg` da lista de ícones. | `[I baixa]` |
| Ícone de garfo (só Img 7 e 8) | `[I média]` O picker de subthreads: `thread_view::ViewAllSubthreads` "Opens or closes the picker for the current parent thread's subthreads." O picker tem `[S] "Start Review"` / `"Creates a fork that walks through the changes."` / `"/review"` / `"History"` / `"View All Subthreads"` / `"Nothing here yet"`, filtros `[S] "All" "Review" "Land" "Plain" "Subagent"` e `"Show Archived"`/`"Hide Archived"`. Não confirmei por que ele aparece na Img 7 e não na Img 3; talvez dependa de a thread ter filhas carregadas ou da largura. | `[S]`; `_thread_view/subthread_picker/SubthreadPicker` |
| Botão **Merge** | Ação `native_thread_view::LandChanges`, rótulo de menu `[S] "Merge Changes"`, doc "Opens a merge subthread for the current thread." Ver §3.1. | `[S]` |
| Botão **Share** (cadeado) | Popover de compartilhamento, `thread_view::ShareThread`: "Shares the current thread, or copies its join link if it is already shared." Ver §3.2. | `[F]` `render_header_share_control`; `[S]` |
| Toggle do painel direito | `delta::ToggleRightSidebar` "Toggle Right-Side Drawer"; ícones `threads_sidebar_right_open/closed.svg`. Com o painel aberto, o toggle vai para o cabeçalho do painel (Img 6). | `[S]`; ícones |

### 3.1 Merge

- `[F]` O botão procura skills cujo frontmatter tenha `metadata: { delta-action: land }`:
  - uma skill elegível: roda "Merge Change" numa **subthread de merge**;
  - várias: a pessoa escolhe antes de a subthread ser criada;
  - nenhuma: **"Create Merge Skill"** abre uma subthread de setup que propõe a skill e pede aprovação.

  O pai observa os arquivos de skill e atualiza o botão depois da instalação. Fonte: a instrução embutida `[S] "The Merge button discovers skills whose frontmatter contains `metadata: { delta-action: land }`…"`.
- `[S]` Estados e mensagens do botão:
  - "Finding Merge Skills", "Retry Finding Merge Skills", "Create Merge Skill", "Try Again"
  - "Failed to start Merge: ", "Merge isn't available in this thread."
  - "Wait for the current response to finish before running Merge."
  - "Select an available model before running Merge."
  - "You have some text typed that you haven't submitted. Please submit or delete it before running Merge."
  - "A model is required to merge changes"
  - "Couldn't start the merge skill."
  - "The merge thread was created but could not be opened. Open its creation event, then run the merge skill manually."
- `[S]` Eventos de merge que aparecem no transcript ou na sidebar: "Merge thread", "Merge thread with conflicts", "Merged", "Merge Failed", "Merge finished", "Merged changes into", "Forked from". Ícones `badge_land.svg`, `land_success.svg`, `badge_merge.svg` e `merge.svg`.
- `[F]` Numa thread filha existe também "Merge Changes to Parent", "Bring this fork's file changes into its parent thread without committing or pushing to Git." (`thread_view::MergeIntoParent`).

### 3.2 Share

- `[S]` Popover (`share-thread-popover`):
  - visibilidades "Only People Invited", "Everyone in Your Organization" e "Anyone with the Link";
  - "Copy Link" e "Link Copied" (`share-copy-link`);
  - "Invite" e "Inviting";
  - "Share" e "Share Thread";
  - "Cannot Share: No remote configured";
  - "Share the Parent Thread First", com "Open the parent thread and choose who can view it before copying this link.";
  - "Copy Share Link", com "Copy a link directly to this fork.";
  - o toast "Thread Link Copied".
- `[I média]` O cadeado indica thread privada. Os ícones `globe.svg` e `organization.svg` devem marcar as outras visibilidades. Não confirmado.
- No Trama de uma máquina só, sem nuvem, o Share não tem backend. Ver §12.

---

## 4. Itens do transcript

### 4.1 Mensagem da pessoa
- `[F]` Img 3 e 8: avatar redondo à esquerda; texto sem balão nem fundo, na mesma coluna da prosa do agente.
- `[S]` Rótulos ligados a ela, na visão geral e na régua: "Message", "You", "Mentioned You".
- Ações: "Select User Message" (menu de contexto); editar no lugar (§2); MoveToNext/PrevMessage (§9).

### 4.2 Bloco Thinking
- `[F]` Img 3: o ícone do agente na coluna do avatar, "Thinking" em cinza e o chevron "›". Começa recolhido.
- `[F]` Funções:
  - `toggle_thinking_fold` (`_misc/toggle_thinking_fold_04e7eb30.c`), que abre e fecha;
  - `complete_streaming_thinking`, `complete_thinking_block`, `complete_stale_streaming_thinking_blocks`, `open_thinking` e `end_thinking`, para o streaming.
- `[I média]` Durante o streaming o rótulo deve ser o mesmo "Thinking", com o conteúdo crescendo dentro da dobra. Não achei "Thought for Ns".
- O controle de thinking fica no compositor e não no bloco:
  - ToggleThinking ("Enables or disables model thinking for the current thread.");
  - ToggleThinkingSelector;
  - CycleThinkingEffort;
  - `[S] "Thinking is always on at this effort level. Select a lower effort level to make it optional."`;
  - ícones `thinking_mode.svg` e `thinking_mode_off.svg`.

### 4.3 Prosa do agente (markdown)
- `[F]` Img 3, 6 e 8:
  - parágrafos com uma linha de espaço entre eles;
  - código inline com fundo `#222429`;
  - listas com marcadores;
  - títulos em negrito;
  - links;
  - imagens embutidas, com o rótulo "image ⌄" recolhível (Img 8).
- `[F]` O crate `markdown` renderiza, e o `merman_render` desenha diagramas Mermaid como imagem, com `markdown::FocusMermaidDiagram` e `PreviousMermaidNode` (`DESIGN.md`; arquivos `_markdown/FocusMermaidDiagram__052e5280.c`).
- `[F]` Blocos de código têm a ação "run in terminal": id `run-code-block-in-terminal` e `prefill_code_block_in_terminal`. Os erros `[S] "This code block cannot be prefilled in a terminal."`, `"The terminal closed before code could be prefilled."` e `"Could not prefill the terminal."` mostram que o código é **pré-preenchido** num terminal inline, não executado direto.
- `[F]` Configuração: `thread_layout.collapse_images` ("Collapse Images by Default"); a largura e a centralização da coluna (`thread_layout.width|centered|custom_width_hundredths`) vêm do `settings-reference.md` §2.1.
- `[F]` Menu de largura: `[S] "Toggle Line Width Ruler"`, `"Center Content"`, `"Justify Content Left"` e `"Make Content Full Width"`. A régua é arrastável (`thread_view::pane_layout::DraggedProseWidthGuide`).

### 4.4 Grupos colapsados de atividade ("Ran 2 commands, thought")
- `[F]` Funções de agrupamento:
  - `transcript_action_groups` (`_misc/transcript_action_groups_0501e620.c`);
  - `update_action_groups`;
  - `fold_action_run`;
  - `toggle_action_run_fold`;
  - `unfold_action_run_containing`, que abre o grupo quando o cursor ou um link cai dentro;
  - `sync_activity_collapse_setting`.
- `[F]` A setting `portable.collapse_tool_activity`, rótulo "Collapse All Tools", é lida por `trama_settings::collapse_tool_activity` (`_misc/collapse_tool_activity_06042cf8.c`). O padrão provável é `false` (settings-reference §2.2).
- `[I média]` Regra: uma sequência contínua de tool calls e pensamentos entre dois trechos de prosa vira um "action run" com um resumo em uma linha: verbo no passado, contagem, substantivo no plural e ", thought" quando há thinking no meio. O chevron "›" expande. O card do terminal da Img 3 aparece aberto porque é a **última** atividade, ainda visível e sem prosa depois. `[I baixa]` A última atividade do turno fica aberta.
- Não confirmado:
  - a lista de verbos ("Ran", "read" aparecem nas Img; "Edited", "Searched", "Fetched" são prováveis);
  - a regra exata de quando agrupa;
  - se com `collapse_tool_activity=false` cada tool aparece aberta.

### 4.5 Card de comando de terminal
- `[F]` Img 3 e 7, descrição no §1: comando em cima, em cinza; saída em baixo, em branco; "⌄" + "18ms" no canto; borda fina arredondada; sem quebra de linha na saída.
- `[S]` Ids: `terminal-execution-timing` (o "18ms"), `terminal-header-controls`, `terminal-running-indicator` e `terminal-sandboxed`. Estado `[S] "Preparing"` e `"Preparing terminal before the command timeout starts"`.
- `[F]` Saída longa: dobra "N Line"/"N Lines" (`emit_agent_fold`: o texto é `"Line"` quando N=1 e `"Lines"` nos demais casos, formatado com a contagem). O `emit_fold_divider` desenha o divisor.
- `[S]` Ações do terminal: "Bring Inline", "Scroll to Tool Call", "Scroll to Terminal", "Open Thread", "Stop Process" e "Create Inline Terminal". No menu de terminais de fundo: "Background Terminals", "Stop All Terminals", "Spawned by a user", "Spawned by you", "Spawned by the agent", "On another machine", "On this machine", "On Cloud Runner" e "Home directory".
- `[F]` Ações `tools_ui`:
  - EnterTerminal, "Moves keyboard focus into the terminal at the cursor.";
  - TerminalEscape, "Escape pressed in a focused terminal: released to the editor unless the running program owns it.";
  - OverrideTerminalEscape, que inverte isso;
  - PasteTerminal;
  - WriteTerminalInput;
  - SwitchTerminal;
  - ToggleBackgroundShell, "Shows or hides the background shell for the current thread.".
- `[F]` Terminal inline interativo é um emulador de verdade: `inline_terminal::emulator::InlineTerminal`, com strings `terminal.kitty.graphics`.
- Não confirmado: o rótulo de exit code diferente de zero e a cor de erro. Não achei "Exit code" nem "exit" como rótulo.
- **Cabeçalho do terminal inline (#174, prints de 28/11 `terminal-28/29/30.png`).**
  - `[F]` ⇄ é "Switch Terminal" (tooltip `[S]`), a ação `tools_ui::SwitchTerminal`, "Opens the focused terminal's terminal and project menu.". O menu é `ThreadView::build_terminal_switcher_menu`: o cabeçalho "New Terminal" com uma entrada por repositório da thread (`Thread::recorded_worktree_repositories`) e, se houver, um separador com "Existing Terminals" e os outros terminais.
  - `[F]` O seletor `@terminal:` tem as mesmas duas seções ("New Terminal" e "Existing Terminals", strings vizinhas de "Terminals" e "Skills").
  - `[I média]` O "▾" ao lado do nome do shell é a seta da seção dobrável (`document_ui::foldable_section::FoldableSection` em `TerminalSnapshot::format_with_run_frontiers`), como o "⌄" do card de comando: dobra a tela sob o cabeçalho. Não há escolha de shell no binário: nenhuma lista de shells nem `/etc/shells`; o shell vem só da setting `native.default_shell` ("Default Shell"), um campo de texto.
  - `[I média]` O ícone da direita (um terminal com uma seta no canto) é o de segundo plano. As strings vizinhas do selo "esc" são "Background Mode", "Send to Background", "Keep your terminal running after submitting this message.", "Keep this terminal running and free the interactive slot for a new terminal.", "Focus Terminal" e "Leave Terminal". Na referência o terminal aberto no rascunho pertence à mensagem: ao enviar, ele para, a não ser que o modo de segundo plano esteja ligado (`ThreadTerminalLayout::toggle_shell_background_mode`; erro `[S] "Couldn't send: a terminal cannot run in the background because output capture is unavailable. Stop that terminal before sending; it is still running."`).
  - `[F]` O selo "esc" lembra o `TerminalEscape`; os tooltips "Leave Terminal" e "Focus Terminal" ficam ao lado dele nas strings.

### 4.6 Tool calls de edição de arquivo (diff)
- `[F]` Formatters `edit_file_formatter`, `apply_patch_formatter` e `read_diff_formatter`; estados `edit_file_state` e `apply_patch_state`; `diff_content`, `diff_comment_index` e `external_edits_navigation` (pastas em `_tools_ui/`).
- `[F]` Abrir o arquivo do tool sob o cursor: `tools_ui::OpenToolFileAtCursor`, "Opens the file location represented by the tool output at the cursor.", com **alt-enter** (§9).
- `[F]` Configurações de diff que valem também nos cards: `diff_color_scheme` (`green_red`/`blue_orange`) e `diff_signs` (settings-reference §2.1).
- Não confirmado: o layout do card (cabeçalho com caminho e contagem +/-, hunks inline ou recolhidos). Nenhuma das Img mostra uma edição.

### 4.7 Outros formatters de tool
- `[F]` Lista: `read_file_formatter`, `grep_formatter`, `list_directory_formatter`, `fetch_formatter`, `web_search_formatter`, `skill_formatter`, `merge_thread_formatter`, `trama_thread_formatter`, mais os estados de nota (`AddNoteState`, `ReadNotesState`, `RemoveNoteState`), `CreateThreadState`, `LandSetupState`, `ReadToolOutputState` e `ReportSubthreadStatusState` (`_tools_ui/presentation/`).
- `[S]` Textos de resultado vazio: "nothing was fetched", "nothing was searched", "the command didn't run" e "Web search". `[S] "No output"` e `"Empty message"`.
- `[F]` Cursor animado durante o streaming do título de um tool: `[S] "tool-title-streaming-cursor"` e `tools_ui::cursor_pulse::CursorPulse`. Há também o indicador `tools_ui::status_pulse::StatusPulseIndicator`, com id `status-pulse`.

### 4.8 Pedidos de permissão
- `[S]` Botões: **"Allow Once"**, **"Allow for This Thread"** e **"Always Allow"**.
- `[S]` Motivos mostrados:
  - "This command asks to connect outside its sandbox"
  - "This command asks to write outside its sandbox"
  - "This command asks to write and connect outside its sandbox"
  - "This fetch asks to connect outside its sandbox"
  - "This web search needs network access the sandbox blocks"

  Campos "URL", "Query" e "Agent's reason".
- `[S]` Em ACP com a máquina de outra pessoa: "Waiting for an answer from the person whose machine runs this agent."
- `[F]` Ações `ChoosePermissionOption` e `FocusPermissionRequest` (`_trama_common/permission_controls/FocusPermissionRequest__04f7b880.c`). Para formulários do agente: `elicitation_form::Submit` e `FocusElicitationRequest`, "Focuses the next locally answerable elicitation request.", com tab e shift-tab entre campos.
- Contexto de produto: o M4 já decidiu permissões e presets no Trama. A UI de referência põe os três botões inline no transcript.

### 4.9 Subagentes e threads filhas
- `[S]` Card de subagente: id `subagent-activity` (e `subthread-activity`); estados "Queued", "Running", "Failed" e "Stopped"; ícones `subagent.svg` e `subagent_queued.svg`. Ações "Open in Tab" (dica "+ click the thread to open in a tab") e "Stop Subagent" (`stop-subagent`).
- `[F]` Atalhos no card: **alt-enter** abre como primária (OpenSubagentAsPrimary e OpenSubthreadAsPrimary); **alt-shift-enter** abre em aba (OpenSubagentInTab e OpenSubthreadInTab). Fonte: §9.
- `[S]` Lista "Subagents" na barra de baixo: id `bottom-bar-subagents-list`.
- `[S]` Aviso numa fork nova: "This fork is isolated from its parent thread", "It starts with an isolated copy of the parent thread", botão "Dismiss". Navegação para o pai: `parent-thread-navigation` e "Back to Parent Thread".
- `[S]` Erros: "An attached subagent cannot create a fork.", "A subagent run by its agent can't be reverted", "This subagent is run by the agent that started it, so it can't be continued here."

### 4.10 Erros, limites de uso e retomada
- `[S]` Tipos de erro do modelo, que viram texto no transcript: PromptTooLarge, InvalidEncryptedContent, Authentication, Permission, ContentPolicy, PaymentRequired, RateLimit, Overloaded, InvalidRequest, Timeout, InternalServer e Other (enum ao lado de `thread_view::EditHighlightNote`).
- `[S]` Ações de erro:
  - "Retry", com "Retry connection only; no message will be resent." (`retry-agent-startup`);
  - "Switch to Delta" e "Switch Back and Retry";
  - "Sign In Again" (`reconnect-model-provider`);
  - "Change Model";
  - "Connect a Provider";
  - "View Usage" e "Open Billing", com links para os consoles de OpenAI, Anthropic e Google.
- `[S]` Créditos esgotados: "Insufficient OpenRouter credit for this request." e "This OpenRouter API key has insufficient credits for this request." Limite de assinatura: "Usage limit reached" e "Your ChatGPT subscription has reached its usage limits…".
- `[S]` Retomada automática, experimental: `portable.resume_after_usage_limit`, "Resume After Usage Limits Reset", "When a ChatGPT or Claude subscription reaches its five-hour usage limit, resume the turn once the limit resets…". O prompt de retomada é "The usage limit that stopped your previous response has reset. Continue that response from where it stopped, without repeating work…".
- `[S]` Compactação: "Compaction failed", "Dismiss compaction error", "Dismiss" (`thread_view::compaction_error::CompactionErrorView`).
- `[S]` Thread interrompida: "Delta quit while this thread was still running" (m4-reference-runtime §6). Estados de sidebar "Streaming", "Unread", "Interrupted", "Sync failed" e "Failed"; ícones `thread_interrupted.svg` e `thread_failed.svg`.
- `[S]` Aviso de revert, que aparece no transcript: "Reverted to an earlier point in the conversation".

---

## 5. Régua de marcadores à direita (UserMessageRail)

- `[F]` Componente `thread_view::user_message_rail::UserMessageRail`. Ele assina `Editor::ScrollPositionChanged` (`_thread_view/user_message_rail/UserMessageRail_editor6_…/ScrollPositionChanged_`) e usa `ThreadFormatter`, `ActorCache` e `LanguageModelRegistry`.
- `[S]` Ids e textos:
  - `user-message-rail` e `user-message-rail-scrub-overlay`, um overlay de "scrub" ao arrastar;
  - `user-message-marker`, um marcador por mensagem da pessoa;
  - `end-of-thread-marker`;
  - `review-event-marker`;
  - `highlight-marker-button`;
  - `user-message-overflow-earlier` / "Earlier" e `user-message-overflow-later` / "Later", quando há mais marcadores do que cabem;
  - "Jump to End" e "No messages yet".
- `[S]` Textos de linha, na versão mobile pelo menos: "Message", "You", "1 comment", "1 highlight" e "Mentioned You". Também "click to bookmark" e "click to remove".
- `[I média]` Img 3: os 4 traços são as mensagens da pessoa e os eventos. O traço mais claro e mais longo marca a posição atual ou a mensagem visível. Clicar leva até a mensagem, e o hover mostra um resumo. Não confirmei se o traço longo é a posição atual ou o "end-of-thread".
- `[F]` Navegação por teclado entre mensagens: MoveToNextMessage e MoveToPrevMessage (§9).

---

## 6. Barra de baixo (controles do compositor)

`[F]` Métodos: `render_statusbar_row`, `set_statusbar_slots`, `render_send_button_with_input`, `build_send_shortcut_menu`, `render_bottom_bar_context_window`, `render_context_usage_menu`, `render_agent_mode_selector`, `render_agent_options_menu`, `render_bottom_bar_runner` e `render_harness_status`.

### 6.1 Chip "cortex / main"
- `[F]` É o `delta_app::native_thread_view::worktree_strip::WorktreeStrip`. Funções: `render_worktree_button` (`_misc/render_worktree_button_015a13e8.c`), `worktree_button_tooltip`, `worktree_button_status`, `handle_toggle_project_picker`, `handle_toggle_branch_picker`, `handle_add_project` e `show_project_sync_notice`.
- `[F]` Clique: "cortex" abre o picker de projeto (`ToggleProjectPicker`, "Opens or closes the picker for switching the thread's active project."). "main" abre o picker de branch (`ToggleBranchPicker`), com `[S] "Search branches"` e `"Based off the current branch"`.
- `[S]` Tooltips do tipo de checkout: "Thread using an isolated Delta worktree", "Thread using an existing local checkout" e "Thread using an existing Git worktree". Status `creating_worktree`.
- `[S]` Menu do chip: "Set as Primary Project", "Add to Thread", "Remove from Thread", "View Files", "Copy", "Remove Project", "Loading Branch" e "Branch Name".

### 6.2 Ícone depois do chip (pasta com "+")
- `[I média]` É **"Add Project to Thread"** (`thread_view::AddProject`, "Opens the picker for adding a project to the current thread."), com atalho **⌘⇧A** (Img 5) e ícone `folder_add.svg`. A ação vizinha `native_thread_view::AddFolder` é "Opens the system folder picker to add a project to the thread." / "Open Git Project". Isso **contradiz** a hipótese do briefing de que seria "nova worktree/checkout isolado": não achei ação de criar worktree isolada na barra. O checkout isolado é escolhido na criação da thread (Settings "New Thread Checkout", Img 4).

### 6.3 Anel (o "spinner")
- `[I média]` É o **medidor de uso da janela de contexto**, não um spinner de atividade. Fontes `[S]`: id `context-usage-trigger` e menu `context-usage-menu`. O menu tem:
  - "Context Window";
  - "View Context Breakdown" e "Hide Context Breakdown" (`context-breakdown-toggle`);
  - "Send Messages With";
  - "Automatic Compaction" (`bottom-bar-auto-compaction`);
  - "Compact Now" (`bottom-bar-compact-now`) e "Compacting";
  - "Soft Compaction" (`bottom-bar-soft-compaction`);
  - "Context usage unavailable".

  Métodos `context_meter_token_counts`, `context_usage_description` e `render_acp_context_usage`. Ícone provável `load_circle.svg`.
- `[S]` "Context Breakdown" mostra linhas por categoria: "System Prompt", "User Messages", "Assistant Prose", "Tool Inputs", "Tool Outputs", "Thinking Blocks", "Compaction", "Tool Definitions" (`render_prompt_structure_breakdown`, `PromptStructureRow`). `[I média]` A lista vizinha também pode ser um filtro de cópia; não confirmei.
- `[S]` Erros de compactação manual:
  - "Select a model before compacting."
  - "This agent does not support Delta compaction."
  - "This thread is already being compacted."
  - "There are no messages available to compact."
  - "Send or cancel your message edit before compacting."

### 6.4 Ícone de balão
- **Não confirmado.** Candidatos:
  - "Agent Options", `agent-options-trigger`/`agent-options-menu` `[S]`;
  - o seletor de modo do agente ACP, `agent-mode-trigger`/`agent-mode-selector`, "Selects the ACP agent's next mode.";
  - o toggle de informação da barra, `statusbar-information-toggle`, "Show Information"/"Hide Information".

  Ícones candidatos: `chat.svg`, `delta/comment_outlined.svg`. Precisa de um print com hover/tooltip.

### 6.5 Seletor de modelo ("kimi-for-coding" com o ícone do agente)
- `[F]` `thread_view::model_selector::ModelSelector` e `model_picker::ModelPicker` (`_thread_view/model_picker/`, `_thread_view/model_selector/`). Atalho **⌘⌥/**, ToggleModelSelector, "Opens or closes the language model selector.". **alt-tab** é CycleFavoriteModels.
- `[S]` Conteúdo do picker:
  - "Favorites", "Models", "Delta models", "Claude Agent (ACP)", "Other Agents", "Recommended";
  - "Filter Model List" e "Search projects";
  - "No models available.", "No matching models", "No favorite models available. Star a model in a provider's list to add it…";
  - "Sign in to use this model.", "Select Model", "No default model available", "Models are still loading. Try again in a moment.";
  - "Agent-configured model".

  Ações ToggleModelPickerPane e ToggleModelPickerSources ("Toggles the source pane and remembers the chosen layout."). Tooltip `ModelSelectorTooltip`.
- `[F]` O ícone à esquerda do nome é o do provider ou agente. Há ícones por provider em `icons/ai_*.svg` e `icons/delta/ai_*.svg`, incluindo `ai_kimi.svg` e `ai_claude_code.svg`. Qual SVG aparece na Img não foi confirmado; é o mesmo ícone que marca o bloco Thinking.
- Fast mode: ToggleFastMode **⌘⌥F**, "Enables or disables faster model responses.", `[S] "Disable Fast Mode"`. Thinking: ⌘⌥K liga ou desliga, ⌘⌥' abre o seletor, ⌃' cicla o esforço.

### 6.6 Botão enviar
- `[S]` Id `send-stop-button`: o mesmo botão vira **Stop** durante a geração (`[S] "Stop Generation"`, ícone `stop.svg`).
- `[F]` Img 3 mostra o estado desabilitado (cinza, sem conteúdo); Img 8 mostra o habilitado (azul, com rascunho). Método `has_sendable_content`.
- `[S]` Clique direito: **"Right-click to choose the send shortcut"**, que abre o `send-shortcut-menu` (`build_send_shortcut_menu`). `[I média]` Esse menu troca entre "Enter envia" e "⌘Enter envia" (a setting `send_message_with_modifier`). Ele também oferece **"Send to Fork"** e "Send in Fork" (`[S]`, ao lado de `ctrl-enter cmd-enter cmd-shift-enter`).
- `[S]` Erros de envio:
  - "A model is required to send this message"
  - "Sign in to send a message."
  - "Couldn't prepare your message for sending."
  - "Your sent message has been kept. Edit it and send again to retry."
  - "This thread is not ready for editing."
  - "You can't edit this thread with view-only access."

### 6.7 Seletor de runner (não aparece nas Img)
- `[S]` "Current Machine", "Small 2 CPU / 4GB RAM", "Medium 4 CPU / 8GB RAM", "Large", "Shared", "Can't change while a turn is running", "Other machine (Offline)", "Change Where Turns Run". Atalho ⌘⌥. (ToggleRunnerSelector). Fora do Trama local.

---

## 7. Comportamentos do compositor

- **Envio e quebra de linha.** `[F]` `send_message_with_modifier` tem padrão `true`: ⌘Enter envia e Enter quebra a linha (settings-reference §2.2). Os contextos de keymap são `SendMessageWithEnter` e `SendMessageWithModifier` (`[S] "ThreadView SendMessageWithEnter"`, `"ThreadView MentionPickerOpen SendMessageWithModifier"`).
  - `[I média]`, pela ordem das chamadas em `_misc/register_key_bindings_0393754c.c:659-670`:
    - no modo Enter: `enter` → SendMessage e `cmd-enter` → SendMessageToSubthread;
    - no modo modificador: `cmd-enter` → SendMessage e `cmd-shift-enter` → SendMessageToSubthread ("Sends the message currently being composed to a new subthread.").
- **Depois de enviar.** `[F]` `cursor_after_send`: `agent_response` (padrão) ou `next_user_message`. Métodos `move_cursor_after_send` e `unpin_scroll`/`unpin_scroll_for_turn`, que acompanham o fim enquanto a resposta chega.
- **Enviar durante um turno ativo.** `[F]` m4-reference-runtime §7: **não há fila de mensagens da pessoa**. Enviar com turno ativo interrompe e substitui (`stop_active_generation` e depois um turno novo). Não achei "Send Now", "Queue" nem "Steer" como rótulo. Escape cancela a geração (CancelGeneration, §9).
  - `[S]` Strings relacionadas: "Move to the composer without changing the conversation." e "Failed to settle messages received before Stop: ".
- **@menções.** `[F]` Mention picker:
  - ações MentionPickerInvoke (**ctrl-space**), Next/Prev (**down/ctrl-n**, **up/ctrl-p**), Confirm (**enter**/**tab**), ConfirmAndSend ("Inserts a selected skill and submits the composed message."), Cancel (**escape**) e DismissOnNav (**left**/**right**);
  - categorias `[S]`: "Files & Directories", "Threads", "Users", "Terminals" ("New Terminal", "Existing Terminals"), "Skills" e "Delta" ("Ask about using Delta");
  - vazios `[S]`: "No matching mentions", "No matching slash commands", "No matching terminals";
  - popover `MentionPopover` com `MentionDocumentationAside`.
- **/comandos e /skills.** `[F]` `update_slash_picker`, `insert_slash_command`, `insert_skill_draft`, `refresh_invocable_skills` e `reconcile_skill_commands`. Uma skill aparece no menu `/` (`[S] "By default, a skill appears in the `/` menu…"`).
  - Nomes embutidos `[S]`: add-project, approve, archive, compact, send-feedback, toggle-fast, change-model, request-changes, review, merge-into-parent, pull-from-subthread, set-thinking-level, com escopos "global" e "project".
  - Descrições `[S]`, na ordem em que aparecem:
    - "Compact the thread using soft compaction"
    - "Add a project to this thread"
    - "Approve this thread"
    - "Archive the current thread"
    - "Compact the thread using provider compaction"
    - "Send feedback about Delta"
    - "Open the model picker"
    - "Request changes to this thread"
    - "Start a review of this thread"
    - "Create an isolated fork with this thread's history"
    - "Merge this thread's changes into its parent"
    - "Choose a subthread to pull changes from"
    - "Change the thinking level"

    `[I média]` O pareamento nome↔descrição não é 1:1: há 13 descrições e 12 nomes. Deve haver um `/fork` e duas variantes de `/compact`.
- **`!` e `?` no começo.** `[F]`
  - `!` no início de uma linha do compositor abre um shell interativo (OpenInteractiveShellAtLineStart, "Opens an interactive shell from `!` at a live composer line start.").
  - `?` no início "endereça o rascunho ao agente" (AddressDraftToAgent, "Addresses your draft to the agent from `?` at its start."; Img 5 mostra o atalho `?`). `[I média]` O `?` só importa em thread compartilhada com chat mode, onde nem toda mensagem vai para o agente. O Backspace desfaz (`stop_addressing_agent_on_backspace`).
  - ctrl-` abre um shell interativo na thread (OpenInteractiveShell).
- **Colar imagem e soltar arquivos.** `[F]` `_thread_view/image_paste/`: `prepare_image_markdown`, `ingest_file`, `comment_paste_handler` e `comment_clipboard_markdown`. `ThreadView::handle_external_paths_drop` e `resolve_message_images`. A imagem colada vira **markdown de imagem** no rascunho, salva como asset da thread (`tools_ui::thread_assets`). Ela aparece renderizada inline com o rótulo "image ⌄" (Img 8).
  - `[S]` Erros: "Couldn't choose an image asset name", "Failed to write pasted image to ", "Couldn't copy image: ", "Couldn't read the clipboard. Try pasting with the keyboard shortcut instead.".
  - `[S]` Texto colado grande vira anexo: `attachment://pasted-text.txt`.
- **Markdown no rascunho.** `[F]` O rascunho é o mesmo editor, com markdown ao vivo (Img 8: título e imagem renderizados). Ações `editor6::ToggleMarkdownBold`, `ToggleMarkdownItalic`, `ToggleMarkdownInlineCode`, `IndentListItem`/`OutdentListItem` (tab e shift-tab em lista) e `thread_view::IndentMessage`/`OutdentMessage` (tab e shift-tab fora de lista).
- **Backspace no rascunho vazio.** `[F]` `protect_empty_draft_on_backspace` e `remove_empty_trailing_composer_draft`. `restore_typed_mention_on_backspace` desfaz uma menção resolvida e volta ao texto digitado.
- **Rascunho persistido.** `[F]` `record_composer_draft_edit` e `composer_draft`. `[S] "your unsent prompt"` e `"Unsent draft"`. `[I média]` O rascunho sobrevive a trocar de thread e a reiniciar.

---

## 8. Menus de contexto do transcript

`[S]` Entradas encontradas juntas, que formam o menu de clique direito do transcript:

- Seleção: "Select Code Block", "Select All", "Select User Message", "Select All Thread".
- Navegação e ação na posição: "Copy Link to This Position", "Copy Link to Selection", "Revert Conversation to Here", "Fork Thread", "Start Review".
- Copiar: "This Agent Response", "Thread Title", "Thread as Content", "Thread as JSON". Ações correspondentes: CopyAgentResponse, CopyThreadTitle, CopyThreadContent (**⌘⌥C**), CopyThreadAsJson; CopyShareLink é **⌘⌥L**.
- Destaques: "Highlight Selection", "Add Highlight Note", "Edit Highlight Note", "Open Note", "Right-click for more options", "Choose an excerpt to add or edit its note".

Revert:

- RevertConversationToCursor, **⌘⌥R**: "…at the current cursor position after confirmation."
- `[S]` "Couldn't revert the conversation", "Only submitted conversation history can be reverted", "The revert position is no longer in submitted conversation history".
- O revert restaura também as worktrees (`[S] "The user reverted this conversation and its Delta worktrees to an earlier point; transcript content after that point was removed."`).

---

## 9. Atalhos do thread view (macOS; o outro valor é Linux)

Fonte: `_misc/register_key_bindings_0393754c.c`. Cada tecla foi conferida pelo comprimento da string e pela ordem no binário instalado (§0). Contexto `ThreadView`, salvo indicação.

| Ação | macOS | Linux/outros | Certeza |
|---|---|---|---|
| ToggleModelSelector | ⌘⌥/ | ctrl-alt-/ | alta |
| ToggleRunnerSelector | ⌘⌥. | ctrl-alt-. | alta |
| ToggleThinking | ⌘⌥K | ctrl-alt-k | alta |
| ToggleThinkingSelector | ⌘⌥' | ctrl-alt-' | alta |
| CycleThinkingEffort | ⌃' | ctrl-' | alta |
| ToggleFastMode | ⌘⌥F | ctrl-alt-f | alta |
| ToggleBackgroundShell | ⌘⌥Z | ctrl-alt-z | alta |
| CycleFavoriteModels | ⌥Tab | não resolvido | alta (mac) |
| CancelGeneration | Escape | Escape | alta |
| OpenInteractiveShell | ⌃` | ctrl-` | alta |
| OpenInteractiveShellAtLineStart | `!` no início da linha | idem | alta |
| AddressDraftToAgent | `?` no início | idem | alta (Img 5) |
| RevertConversationToCursor | ⌘⌥R | ctrl-alt-r | alta |
| StartReview | ⌘⇧R (há também ⌥⇧R) | ctrl-shift-r | média |
| CopyThreadContent | ⌘⌥C (há também ⌃⇧C) | ctrl-alt-c | média/alta |
| CopyShareLink | ⌘⌥L | ctrl-alt-l | alta |
| SendMessage | ⌘Enter (modo modificador) / Enter (modo Enter) | ctrl-enter / enter | média |
| SendMessageToSubthread | ⌘⇧Enter / ⌘Enter no modo Enter | ctrl-shift-enter | média |
| Indent/OutdentMessage | Tab / ⇧Tab | idem | alta |
| MentionPickerInvoke | ⌃Space | ctrl-space | alta |
| MentionPickerPrev/Next | ↑ ou ⌃P / ↓ ou ⌃N | idem | alta |
| MentionPickerConfirm | Enter, Tab | idem | alta |
| MentionPickerCancel | Escape | idem | alta |
| MentionPickerDismissOnNav | ← / → | idem | alta |
| MoveToNext/PrevMessage | ⌥] / ⌥[ e ⌘] / ⌘[ | alt-] / alt-[ e ctrl-shift-j / ctrl-shift-k | média |
| OpenSubagent/SubthreadAsPrimary, OpenToolFileAtCursor, OpenLinkAtCursor | ⌥Enter | alt-enter | alta |
| OpenSubagent/SubthreadInTab | ⌥⇧Enter | alt-shift-enter | alta |
| OpenAsPrimary (aba de subthread) | não resolvido | — | contexto `SubthreadTab` |
| AddProject (to thread) | ⌘⇧A | — | alta (Img 5) |
| ArchiveThread | ⌘W | ctrl-w | alta (Img 5) |
| Abrir nova thread / sidebar etc. | ver `register_key_bindings_001ebbdc.c` (⌘B, ⌘Y, ⌘⇧J, ⌘R…) | — | fora do tema |

Não resolvido: o atalho de HighlightSelection(WithNote), de TurnCommentIntoNote e de CloseNote (strings construídas em runtime com `format!`); ToggleCenteredContent e ToggleLineWidthRuler. Algumas teclas da lista `[S] "ctrl-shift-g ctrl-alt-s cmd-alt-s"` são do binário novo e não existem no decompilado.

---

## 10. Estados da view

| Estado | O que aparece | Fonte |
|---|---|---|
| Nenhuma thread aberta | Logo apagado no centro, sem compositor | Img 2 |
| Thread nova, vazia | `[S] "No messages yet"` (régua); placeholder "Type to Send"; `update_welcome_message`, `set_onboarding_composer_hint` | `[S]`, nomes de função |
| Carregando ou sincronizando | `[S] "Syncing this thread"`, "Loading the latest changes from collaborators.", "This thread is still loading…" | `[S]` |
| Gerando | Botão enviar vira Stop; cursor pulsante no título do tool; anel de contexto atualiza; `sync_generation_state`, `emit_streaming_changed` | `[S]`, nomes |
| Sem modelo ou provider | "No model is available. Go to the settings to configure an LLM provider.", "No model provider is connected. Connect a provider to continue." | `[S]` |
| Somente leitura | "You can read this thread and its code, but you can't send messages, add comments, or make changes." | `[S]` |
| Divergência de sync | "This thread has diverged from the server.", "Discard Local Changes", "Keep Local Changes in a New Thread", "Fork & Restore" | `[S]` |
| Hover | Linha de thread na sidebar com fundo `#282c31` | Img 2 |
| Selecionado | O mesmo fundo; arquivo selecionado na árvore `#222427` | Img 3, 7 |

---

## 11. Settings que afetam esta view

Fonte: `settings-reference.md` §2.1 e §2.2, confirmadas nas strings.

- `thread_layout.width` (`default|full|custom`), `custom_width_hundredths`, `centered`, `constrain_wide_content`, `collapse_images`.
- `prose_font_size` (15), `ui_font_size` (16), `code_font_size_px` (15), as famílias e `ligatures`.
- `send_message_with_modifier` (true), `cursor_after_send` (`agent_response`), `collapse_tool_activity` (false).
- `diff_color_scheme`, `diff_signs`.
- Experimentais: `chat_mode`, `roundtable`, `resume_after_usage_limit`.

---

## 12. O que NÃO consegui confirmar

1. O texto literal e a gramática do resumo dos grupos ("Ran N commands, read N files, thought"), a lista de verbos e a regra de agrupamento (§0.3, §4.4).
2. O ícone de checklist do cabeçalho (§3) e o ícone de garfo que só aparece nas Img 7 e 8.
3. O ícone de balão da barra de baixo (§6.4).
4. Se o anel é o medidor de contexto. A evidência é forte, mas indireta: ids e menu existem, e o vínculo com o desenho é visual.
5. O layout do card de edição com diff, do card de permissão, do card de subagente e da mensagem de erro. Nenhuma Img mostra esses itens; só tenho os textos.
6. O rótulo de exit code e a cor de erro do card de terminal.
7. As cores exatas e os tamanhos em pt. As cores são de um pixel amostrado; os tamanhos foram convertidos assumindo captura 2×.
8. O pareamento das descrições com os nomes dos comandos `/` (§7).
9. Os atalhos de highlight e note e o de CycleFavoriteModels no Linux.
10. Se o traço mais longo da régua é a posição atual.
11. Se existe "Thought for Ns" ou outro rótulo durante o streaming do thinking.
12. O comportamento exato da fila: só as notas do M4 ("sem fila de usuário", certeza média).

---

## 13. O que mais pesa numa decisão de produto (para o grill)

1. **O compositor é o fim do transcript** (§2). Não é uma caixa de texto separada embaixo, e a barra inferior só tem controles. Copiar "igual" exige um editor único para a conversa inteira, só de leitura até o rascunho, com markdown e imagens ao vivo no rascunho e edição de mensagens antigas no lugar. No GPUI e no `editor6` isso é natural; noutra stack é o item mais caro do M6.
2. **Agrupamento de atividade.** As tools e pensamentos entre trechos de prosa viram uma linha "Ran…, thought ›" recolhível, controlada por `collapse_tool_activity`. A gramática do rótulo precisa de decisão nossa, porque não achei o literal.
3. **Terminal inline de verdade** (emulador) dentro do transcript, com duração, dobra de "N Lines", background e "Bring Inline". Um card estático é bem mais barato.
4. **Sem fila e com interrupção.** Enviar durante um turno interrompe, e Escape cancela. É uma decisão de produto a confirmar com o Felipe, já que muitos apps de agente têm fila e "steer".
5. **Merge depende de skill `delta-action: land`** e roda numa subthread de merge. Share depende de nuvem e organização. Os dois botões do cabeçalho pedem uma decisão do Trama: esconder, adaptar o Merge às skills e ao merge que o Trama já tem, ou deixar o Share para depois.
6. **A barra de baixo** tem chip projeto/branch (com pickers), Add Project to Thread (⌘⇧A, não "worktree isolada"), medidor de contexto com compactação, seletor de modelo com ícone do provider e enviar/parar com menu de atalho no clique direito.
7. **A régua de marcadores** navega pelas mensagens da pessoa, pelos eventos de review e pelos destaques. Os destaques e as notas são outra feature inteira (HighlightsPanel), que pode ficar fora do M6.
