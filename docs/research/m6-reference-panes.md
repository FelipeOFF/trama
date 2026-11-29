# M6: painéis da direita, editor, diff e splits no app de referência

Pesquisa só de leitura, feita em 2026-11-24 para o grill do M6. O tema é tudo o que fica à direita da thread: a gaveta da direita (árvore de arquivos, painel Changes e painel Highlights), o painel de arquivos com abas e splits, o editor, o preview de markdown, a view de diff, os comentários e o terminal. A descrição das telas inteiras está em `m6-screenshots.md`. Aqui só entra o que toca nestes painéis, com mais detalhe.

ADR 0001 vale: o decompilado e o binário são só referência de comportamento. Nada foi copiado e o app não foi executado.

## Fontes e convenções

- **Strings do binário** `/Applications/Delta.app/Contents/MacOS/delta-app`, extraídas com `strings` (leitura estática, sem executar). No texto abaixo: "strings: …". As strings do Rust vêm grudadas, então a ordem delas na mesma linha costuma seguir a ordem do código.
- **Decompilado** `~/Projects/delta/decompiled/`. No corpus, `delta` aparece como `trama` (o crate `delta_app` vira `trama_app`). Os rótulos que o decompilado referencia por endereço (`DAT_10a0…`) foram resolvidos lendo o binário instalado no mesmo trecho: o build do decompilado é outro, mas os rótulos vizinhos batem em ordem e tamanho. Onde isso foi feito, a nota diz "rótulo resolvido pelo endereço".
- **Grafo de chamadas** `~/Projects/delta/.code-review-graph/graph.db`. Usado para achar quem chama `render_revision_controls` (é o `render_content` do `OpenFile`, `_misc/render_content_03d23554.c`) e `toggle_editor_comment_mode`.
- **Screenshots** do Felipe, imagens 2 a 8 (`m6-screenshots.md`). Cores foram amostradas dos pixels da imagem 7 e valem como aproximação: a captura passa por perfil de cor.
- **Notas anteriores**: `settings-reference.md` (2.3 e 2.19), `m2-reference-workspace.md`, `m5-reference.md`.

Certeza: **alta** quando há rótulo ou descrição explícita no binário ou no decompilado; **média** quando vem de ordem, tamanho de string ou de um indício só; **baixa** quando é hipótese.

## 1. O que mais pesa numa decisão de produto

1. **A gaveta da direita tem três painéis, não um.** O cabeçalho dela tem quatro botões: Highlights, Toggle Changes Panel (`±`), Toggle Project Panel (a árvore) e Toggle Right Sidebar. A árvore de arquivos é só um dos três. Fonte: strings `toggle-highlights-panel`, `Highlights`, `Toggle Project Panel`, `Toggle Changes Panel`, `Toggle Right Sidebar`. Certeza alta.
2. **O painel de arquivos fica entre a thread e a gaveta, e as abas dele moram na faixa do título da janela.** A imagem 7 mostra quatro colunas: sidebar, thread, painel de arquivos, árvore. As abas `.gitignore` e `AGENTS.md` estão na mesma faixa do título da thread. Certeza alta (imagem 7).
3. **Uma aba não é só arquivo.** Os tipos de item do painel são arquivo (`OpenFile`, `OpenBuffer`), diff de revisão (`DiffItem`, a aba Changes), subthread e subagente (`OpenSubthread`, `OpenSubagentThread`), imagem da thread (`ThreadImageTab`, "Thread Image"), imagem de arquivo (`ImageViewer`) e abas de carregamento (`LoadingFileItem`, `LoadingTab`, `LoadingAttachmentItem`). Não há item de terminal. Fonte: nomes de tipo em `_pane/`. Certeza alta.
4. **Não existe botão de salvar.** O arquivo editado vai direto para a linha do tempo do checkout. Não há string de "unsaved", "save" nem marcador de aba suja. Certeza média (ausência de indício).
5. **O editor é um editor de markdown "ao vivo".** O markdown aparece renderizado e editável no mesmo lugar: cursor no título, sem `#` visível (imagem 7). Há um botão para alternar entre "Show Markdown Preview" e "Show Markdown Source". Certeza alta para o botão, média para o comportamento WYSIWYG.
6. **"Latest" é o seletor de revisão do arquivo, não de linha do tempo.** O tooltip é "Select file revision". O menu lista versões anteriores do arquivo na história do checkout, e uma versão antiga aparece como "Historical revision", com um botão "View Latest". Certeza alta para os rótulos, média para o conteúdo da lista.
7. **Comentário é um modo de digitação.** O botão de comentário tem três estados: "Comments Hidden", comentários visíveis com digitação editando o arquivo, e "Comment Mode On", em que digitar cria comentário. O mesmo modelo vale no transcript, no arquivo e no diff. O agente responde dentro da thread do comentário com um bloco `<comment-reply>`. Certeza alta.
8. **O diff tem base trocável e controle de "visto".** A base pode ser Branch, Last Commit ou Last Turn, com seletor de branch, filtro por projeto e marcação "Mark File as Seen". A barra traz "Merge Changes". Certeza alta.
9. **Os splits são uma árvore de painéis.** Há quatro direções de split, foco por direção (`⌘⇧K` seguido de `⌘` + seta, imagem 5), arrastar aba para dividir, alça de redimensionar e zoom (`shift-escape`) que esconde a thread. Certeza alta.
10. **Terminal não é painel.** Terminais aparecem inline no transcript ("Create Inline Terminal") e como "Background Terminals" na barra do compositor. Certeza alta.

## 2. Layout das colunas

Fonte: imagens 6, 7 e 8, medidas na imagem exibida.

| Imagem | Sidebar | Thread | Painel de arquivos | Gaveta (árvore) |
|---|---|---|---|---|
| 6 (sem arquivo aberto) | ≈ 23% | ≈ 55% | — | ≈ 21,5% |
| 7 (arquivo aberto) | ≈ 15,7% | ≈ 35% | ≈ 35% | ≈ 14,4% |
| 8 (árvore, sem arquivo) | ≈ 15,7% | ≈ 70% | — | ≈ 14,4% |

- Na imagem 7 todas as colunas parecem menores que na 6, inclusive a sidebar e o texto. É provável que a imagem 7 tenha outra escala de UI ou outro tamanho de fonte, e não que a abertura do arquivo tenha encolhido a sidebar. Não confirmado.
- A árvore tem alça de redimensionar (strings: `project-panel-resize-handle`). Certeza alta.
- A faixa do título vai de ponta a ponta. Cada coluna põe os controles dela nessa faixa: título e ações da thread, abas do arquivo com zoom e split, e o cabeçalho da gaveta. Imagem 7.
- Quando o painel de arquivos é recolhido, aparece um trilho com "Show Pane" (strings: `folded-file-pane-rail`, `Show Pane`). Certeza média, porque não sei quando o trilho aparece.
- `delta::ToggleFilePaneFocus`: "Moves focus between the file pane and the thread editor." `delta::FocusFileEditor` e `delta::FocusThreadEditor` movem o foco para cada lado. Fonte: descrições das actions nas strings. Certeza alta.

## 3. Gaveta da direita ("Right-Side Drawer")

### 3.1 Cabeçalho

Imagens 6, 7 e 8, recorte ampliado. Da esquerda para a direita:

| Posição | Ícone na tela | Tooltip / rótulo | Action e descrição | Certeza |
|---|---|---|---|---|
| esquerda | quadrado com hachura diagonal | "Highlights" (id `toggle-highlights-panel`) | `delta::ToggleHighlightsPanel`: "Shows or hides the conversation's saved text and notes." Ícone provável `icons/delta/highlight_panel.svg` | alta (tooltip), média (ícone) |
| direita 1 | `±` | "Toggle Changes Panel" (`toggle-changes-panel`) | `delta::ToggleChangesPanel`: "Shows or hides the changes panel, showing the review diff when opening it." | alta |
| direita 2 | árvore (galho com dois nós), **azul** quando ativo | "Toggle Project Panel" (`toggle-project-panel`) | `delta::ToggleProjectPanel`: "Shows or hides the project panel." Ícone provável `icons/delta/project_panel.svg` | alta |
| direita 3 | retângulo com a metade direita preenchida | "Toggle Right Sidebar" (`toggle-right-sidebar`) | `delta::ToggleRightSidebar`: "Shows or hides the right sidebar." No keymap, o nome é "Toggle Right-Side Drawer" | alta |

- Botão ativo: ícone azul (amostra ≈ `#85aef9`). Inativo: cinza claro. Imagens 6 e 7.
- Outras actions: `delta::CloseRightSidebar` ("Hides the right sidebar without opening it when already closed."), `delta::ToggleProjectPanelFocus` ("Moves focus between the project panel and the thread editor.") e `delta::ToggleChangesPanelFocus` ("Moves focus between the changes panel and the thread editor, showing the review diff when it opens the panel."). Fonte: strings. Certeza alta.
- Telemetria: "Right Sidebar Toggled", "Changes Panel Toggled", "Project Panel Toggled", "Open In Zed Clicked". Fonte: strings. Não importa para a UI, mas confirma que os três toggles existem.
- Não sei se os painéis Changes e Project aparecem juntos (empilhados) ou se um substitui o outro. Nas imagens só a árvore está ligada.

### 3.2 Painel Highlights

- `thread_view::highlights::HighlightsPanel`, com actions `highlights::{Open, SelectFirst, SelectLast, SelectNext, SelectPrevious}` e, na thread, `HighlightSelection` e `HighlightSelectionWithNote`. Guarda trechos da conversa marcados pela pessoa, com nota opcional. Fonte: strings e `settings-reference.md` 2.19. Certeza alta para a existência, baixa para o visual: nenhuma imagem mostra o painel.

## 4. Árvore de arquivos (project panel)

### 4.1 Visual

Imagens 6, 7 e 8, recortes ampliados.

- **Raiz**: ícone de pasta aberta preenchida e o nome do checkout (`cortex`) em texto claro, sem indentação.
- **Filhos**: indentados cerca de 15 pt, com uma **guia vertical** fina à esquerda, da primeira à última linha filha.
- **Sem chevrons.** Nenhuma pasta mostra a seta de expandir, embora o pacote de ícones tenha `file_icons/chevron_down.svg` e `chevron_right.svg`. É provável que a seta só apareça no hover ou que a pasta abra com clique. Não confirmado.
- **Pastas compactadas**: `.omc/state` aparece numa linha só. É o "Fold Directory" do Zed: uma cadeia de pastas com um único filho vira uma linha. O menu de contexto tem "Fold Directory" e "Unfold Directory" (seção 4.3). Certeza alta.
- **Ordem**: pastas primeiro, depois arquivos, em ordem alfabética sem diferenciar maiúscula. Na imagem: `.claude`, `.cursor`, `.omc/state`, `.planning`, `.playwright-mcp`, `docs`, `DS`, `eniac-assistant-docs`, e depois `.cursorrules`, `.gitignore`, `.gitmodules`, `.sleepwell-morning-report.md`, `AGENTS.md`, `CLAUDE.md`, `CONTEXT.md`, `overview.png`, `README.md`, `sentrux-report.json`. Arquivos ocultos aparecem. Certeza alta para o que a imagem mostra.
- **Altura da linha**: cerca de 24 pt na imagem 6 e cerca de 16,5 pt na imagem 7, que está em outra escala.
- **Seleção**: a linha inteira ganha fundo cinza um pouco mais claro (≈ `#222427` sobre ≈ `#101214`). Na imagem 7, a linha selecionada é `AGENTS.md`, a aba ativa. Na imagem 8, é `.gitignore`, sem arquivo aberto. Não sei se a seleção segue a aba ativa ou só o último clique.
- Tipografia: a mesma fonte sans da UI. O app embute IBM Plex Sans (UI e prosa), Lilex (código) e Symbols Nerd Font Mono. Fonte: strings `fonts/ibm-plex-sans/…`, `fonts/lilex/…`. Certeza alta.

### 4.2 Ícones por tipo de arquivo

O pacote de ícones é o do Zed: nomes iguais e o mesmo mapa de extensão para ícone (`file_icons/*.svg` mais a lista de sufixos nas strings). Fonte: strings `icons/file_icons/…` e a tabela de tipos (`gitignore`, `gitattributes`, `gitkeep`, `gitmodules`, `COMMIT_EDITMSG` …). Certeza alta para os arquivos existirem, média para o mapa exato.

| Na tela | Arquivos da imagem | Ícone provável |
|---|---|---|
| pasta fechada, contorno | `.claude`, `docs`, `DS` … | `file_icons/folder.svg` |
| pasta aberta preenchida | raiz `cortex` | `file_icons/folder_open.svg` |
| folha com canto dobrado | `.cursorrules` | `file_icons/file.svg` (genérico) |
| galho do git (dois nós ligados) | `.gitignore`, `.gitmodules` | `file_icons/git.svg` |
| livro aberto | todos os `.md` | `file_icons/book.svg` |
| imagem (moldura com montanha) | `overview.png` | `file_icons/image.svg` |
| chaves `{ }` | `sentrux-report.json` | `file_icons/code.svg` |

Também existem ícones para link simbólico (`symlink_icon`, tooltip "Symbolic Link"), para pastas ligadas (`.delta/linked`, `.agents/linked`) e cerca de 80 linguagens (rust, python, typescript, docker, toml, yaml, lock, terminal, settings, database, diff, video, audio, font…). Fonte: strings.

### 4.3 Menu de contexto de uma entrada

Fonte: `__project_panel/ProjectPanel_/build_entry_context_menu/_closure_0___01eb9414.c`. Rótulos resolvidos pelo endereço no binário. Ordem do código:

1. **New File** e **New Folder**, só quando o checkout aceita escrita. Sem escrita, o item aparece desabilitado com um motivo ("create files" / "create folders"). Separador.
2. **Open in Zed**, **Open in Default App** e um terceiro item com rótulo que depende do SO. Provavelmente "Reveal in Finder" no macOS (strings: "Reveal in Finder", "Reveal in File Manager"; action `RevealInFileManager`). Separador. "Open in Zed" exige checkout local: "Open in Zed needs a local checkout of every project in this thread."
3. **Copy Path** (condicional, provavelmente só com caminho local) e **Copy Relative Path**. Separador.
4. **Unfold Directory** e **Fold Directory**, só para pastas. Depois **Collapse All**.
5. Separador e **Delete**, só com escrita e fora da raiz. O motivo desabilitado é "delete files" ou "delete folders".

Certeza alta para os rótulos e a ordem, média para as condições.

**O que não tem**: Rename, Cut, Copy, Paste, Duplicate e "New Thread here". Não há action `Rename` em `project_panel` (são 21 actions, lista em `settings-reference.md` 2.19). Certeza alta.

### 4.4 Criar e apagar

- Criação inline: uma linha de edição na árvore (`project-panel-new-entry`, contexto de teclado `ProjectPanel && editing`). Fonte: strings.
- Erros de nome (strings, tipo `NewEntryError`): "Names can't contain …", "Names can't start with …", "Path segments can't be empty", e os casos `Backslash`, `AbsolutePath`, `InvalidSegment`, `AlreadyExists`, `ParentIsNotDirectory`, `CaseConflict`, `VcsMetadata` (dentro de `.git`), `LinkedPath`, `WorktreeUnavailable` e `CreateFailed` ("create the file" / "create the folder"). Certeza alta para os casos. Os textos finais completos não foram montados.
- Apagar: diálogo "Are you sure you want to permanently delete …? This cannot be undone." com os botões **Delete** e **Cancel**. Fonte: strings. Certeza alta.

### 4.5 Estados

Fonte: strings do `project_panel`. Certeza alta para os textos.

- Carregando: "Loading project", "Preparing" (`project-panel-preparing`).
- Vazio: "No files".
- Projeto descarregado: "This project is no longer loaded."
- Só leitura: "You have view-only access to this project."
- Aviso de sync: "Projects Sync to the Cloud — Delta enables real-time sharing of threads across your devices with collaborators…", botão "Got it" (`project-sync-notice`). Fica fora do escopo do Trama local.

### 4.6 Teclado (contexto `ProjectPanel && !editing`)

Fonte: `_misc/register_key_bindings_01e95cb0.c` (`project_panel::register_key_bindings`). O decompilado mostra as teclas em ordem, mas nem sempre a action. A coluna "action provável" segue a ordem das actions e o padrão do Zed.

| Tecla (macOS) | Action provável | Certeza |
|---|---|---|
| `up` / `ctrl-p` | SelectPrev | alta (`up` está ligado a SelectPrev no código) |
| `down` / `ctrl-n` | SelectNext | média |
| `home` / `end` | SelectFirst / SelectLast | alta para `end` |
| `left` / `right` | CollapseSelectedEntry / ExpandSelectedEntry | média |
| `ctrl-up` / `ctrl-down` | SelectPrevDirectory / SelectNextDirectory | média |
| `enter` | Open | alta |
| `delete`, `cmd-backspace`, `cmd-delete` | Delete | alta para `delete` |
| `escape` | menu::Cancel | alta |
| `alt-cmd-left` | CollapseAllEntries | baixa |
| `cmd-alt-c` / `cmd-alt-shift-c` | CopyPath / CopyRelativePath | média |
| `cmd-alt-r` | RevealInFileManager | média |
| `cmd-alt-backspace`, `cmd-alt-w`, `backspace` | não identificadas | — |

## 5. Painel Changes (botão `±`)

Fonte: strings do `changes_panel`. Nenhuma imagem mostra o painel.

- Árvore só com os arquivos mudados (`changes-panel-entries`), com pastas que dobram e contagens de linhas adicionadas e removidas por linha (`DiffLineCounts {added, deleted}`, `diff-stat`). Certeza alta.
- Vazio: "No changes". Erro: "Diff contents could not be loaded". Certeza alta.
- Menu de contexto: "Copy Relative Path". Certeza alta. Não sei se tem outros itens.
- Actions: `changes_panel::Open` ("Opens the selected file in the diff view, or toggles the selected directory's collapse state."), `SelectFirst`, `SelectLast`, `SelectNext`, `SelectPrev`, `ExpandSelectedEntry` ("Expands the selected entry, or steps into it when already expanded.") e `CollapseSelectedEntry` ("Collapses the selected entry, or steps out to its parent when already collapsed."). Teclas no contexto `ChangesPanel`: `up`, `ctrl-p`, `ctrl-n`, `end`, `right`, `enter` e `escape`. Fonte: strings. Certeza alta.
- Abrir o painel também abre a aba de diff de revisão (descrição de `ToggleChangesPanel`).
- `native.show_thread_diff_stats` ("Show Branch Diff Stats") mostra as mesmas contagens na sidebar, contra a branch padrão.

## 6. Painel de arquivos: abas, barra e conteúdo

### 6.1 Abas

Imagem 7 e strings.

- As abas ficam na faixa do título. A aba ativa tem o fundo do editor (≈ `#101214`) e texto branco. A inativa tem o fundo da faixa (≈ `#141618`) e texto cinza claro. Há divisores verticais finos entre as abas. Na imagem, as abas mostram só o nome: sem ícone de tipo, sem `×` visível e sem marcador de "modificado".
- Há botão de fechar no hover (id `close-tab`) e menu de contexto (`file-tab-context-menu`). Certeza alta para os ids, média para o `×` aparecer só no hover.
- **Menu de contexto da aba** (`__pane/Pane_/build_tab_context_menu`, rótulos resolvidos pelo endereço): **Split Left**, **Split Right**, **Split Up**, **Split Down**, separador, **Close**, **Close Others**, **Close Left**, **Close Right**, separador, **Close All**. Certeza alta.
- Arrastar abas: `DraggedTab` e `DraggedTabPreview`. Soltar na borda divide o painel (`DraggedPaneSplit`). Certeza alta para os tipos, média para a borda de soltura.
- Descrições: `pane::CloseOtherTabs` ("Closes every file tab except the active one."), `CloseTabsToTheLeft`/`Right`, `CloseAllTabs` ("Closes every tab in the active file pane."), `CloseFile` ("Closes the active file tab."), `ActivateTab` ("Activates the file tab at a zero-based index."), `delta::ActivateNextFileTab` / `ActivatePreviousFileTab`. Fonte: strings.

### 6.2 Botões à direita das abas

Imagem 7: dois ícones, separados das abas por um divisor vertical.

| Ícone | Id / tooltip | Action | Certeza |
|---|---|---|---|
| setas diagonais para fora | `file-zoom`, "Zoom In" | `pane::ToggleZoom`: "Expands the file drawer to fill the window, hiding the thread column while preserving any splits; toggles back when zoomed." Tecla `shift-escape` no contexto `FileViewer` | alta |
| retângulo com divisória central | `split-pane-menu`, "Split Pane" | abre o menu Split Left / Split Right / Split Up / Split Down (`build_split_pane_menu`, mesmos rótulos da 6.1) | alta |

### 6.3 Barra de caminho e ferramentas (segunda linha)

Ordem confirmada em `OpenFile::render_content` (`_misc/render_content_03d23554.c`), rótulos resolvidos pelo endereço, e na imagem 7.

| # | Na tela (imagem 7) | Id | Tooltip / rótulo | O que faz | Certeza |
|---|---|---|---|---|---|
| 1 | `AGENTS.md` em fonte mono cinza (≈ `#ced1d4`) | `toggle-file-finder`, `file-path-header` | "Go to File" | abre o file finder (`delta::ToggleFileFinder`: "Opens the file finder for the thread's worktrees.") | alta |
| 2 | `›` e `# AGENTS.md` em mono salmão (≈ `#e1888a`, a cor de título markdown) | `toggle-file-outline` | "Show Symbol Outline" | abre o picker de outline (`outline::ToggleOutline`: "Opens the symbol outline for the active file."). O texto é o breadcrumb do símbolo onde está o cursor (`FileOutlineModel::refresh_breadcrumbs`) | alta |
| 3 | botão "Latest" com divisória e chevron `⌄`, borda e fundo mais escuro | `file-revision-selector-trigger` | "Select file revision" | menu de revisões do arquivo (6.4) | alta |
| 4 | lupa | `toggle-file-search` | "Search" | abre a barra de busca do editor (`editor_search_bar::Find`) | alta |
| 5 | lápis, azul (≈ `#86aef9`) | `toggle-markdown-preview` (só em arquivo markdown) | "Show Markdown Source" com o preview ligado, "Show Markdown Preview" com ele desligado | alterna preview e fonte | alta para o botão e os tooltips, média para o lápis ser este botão |
| 6 | balão de fala, azul (≈ `#81a7ef`) | `toggle-comment-mode` (clique), `comment-options` (botão direito) | três estados (6.5) | modo de comentário | alta |
| 7 | `…` | id que começa com `file-act` (`file-actions-menu`) | "Display Options" | menu da 6.6 | alta para o menu, média para o tooltip |

O botão de markdown só é montado quando o arquivo é markdown (`if (*(char *)(param_2 + 0x398) == '\x01')` em `render_content`). Em arquivo de código, a barra deve ter um botão a menos. Certeza média.

### 6.4 Seletor "Latest" (revisão do arquivo)

- Rótulos (strings e `__pane/OpenFile_/render_revision_controls`): "Latest", "Historical revision", "Recorded version", "View Latest" (`view-latest-file`), "Earlier version", `file-revision-age` (provavelmente a idade da revisão), `commented-version` / `commented-version-stat` (a versão em que um comentário foi feito). Certeza alta para os rótulos.
- O menu é um `ContextMenu` com itens marcáveis (`toggleable_entry_disabled_when`). Abrir uma revisão chama `NativeThreadView::open_worktree_file_at_revision`, que lê `HistoricalWorktreeFile` de uma `HistoryVersion` do banco. Fora de "Latest", o arquivo é só leitura e aparece o botão "View Latest". Certeza média para o fluxo.
- No vocabulário do Trama, cada item corresponde a uma versão do arquivo na linha do tempo montada do checkout. Não sei como a lista é cortada (por turno, por commit, por edição).

### 6.5 Botão de comentário: três estados

Fonte: `render_content`, que escolhe título, tooltip e ícone por estado; rótulos resolvidos pelo endereço. O ícone vem do enum `TramaIconName` pelo índice. Em ordem alfabética dos ícones `icons/delta/*`, `0x19` = `chat_invisible`, `0x1f` = `comment_filled` e `0x20` = `comment_outlined`. O índice e a ordem alfabética batem, mas a ordem do enum não está confirmada.

| Estado | Título | Tooltip | Ícone provável |
|---|---|---|---|
| comentários escondidos | "Comments Hidden" | "Click to show comments and enter Comment Mode; right-click for options" | `chat_invisible` |
| comentários visíveis, digitação edita o arquivo | não resolvido, provavelmente "Comment Mode Off" (a string existe no binário) | "Typing edits the file; right-click for options" | `comment_outlined` (a imagem 7 mostra este) |
| modo comentário | "Comment Mode On" | "Typing adds comments; right-click for options" | `comment_filled` |

- O botão direito abre `comment-options`. Os itens não foram confirmados. É provável que incluam "Show Comments" / "Hide Comments" e "Comment Mode" (strings vizinhas).
- Atalhos no contexto `FileViewer`: `pane::ToggleCommentMode` = `cmd-alt-c` ("Switches file input between editing text and creating comments.") e `pane::ToggleCommentVisibility` = `cmd-alt-v` ("Shows or hides comments in the active file or diff tab."). Fonte: `_misc/register_key_bindings_03d05108.c` (`pane::register_key_bindings`). Certeza alta.

### 6.6 Menu "…" (Display Options)

Fonte: `__pane/Pane_/build_file_actions_menu`, rótulos resolvidos pelo endereço. Certeza alta.

1. **Show Line Numbers** / **Hide Line Numbers**
2. **Enable Soft-Wrap** / **Disable Soft-Wrap**
3. **Show Attribution Highlights** / **Hide Attribution Highlights**, só quando a atribuição está disponível

O rótulo muda conforme o estado atual. Descrições: `pane::ToggleLineNumbers` ("Toggles line numbers for plain and syntax-highlighted files."), `pane::ToggleSoftWrap` ("Toggles soft wrapping for plain and syntax-highlighted files.") e `pane::ToggleAttributionHighlights` ("Colors the active file's text by the threads and commits that wrote it."). Atalhos em `FileViewer`: line numbers `cmd-;`, soft wrap `alt-z`, outline `cmd-shift-o`, close others `alt-cmd-t`. Fonte: `pane::register_key_bindings`. Certeza alta.

A atribuição colore o texto pela thread ou commit que o escreveu (`AttributionHighlights`, `AttributionInlay`, `git-author-info`, "Attribution unavailable", "Unknown version"). Para o Trama, isso depende de guardar quem escreveu cada trecho da linha do tempo. Certeza alta para a feature, baixa para o visual.

### 6.7 Estados de carregamento e erro do painel

Fonte: strings. Certeza alta para os textos.

- Abrindo: "Opening file", "Waiting for this file to become available", "Preparing worktree", "This file will open when it's ready." (aba `LoadingTab`, com logo `loading-tab-logo` e opções `loading-tab-options`).
- Arquivo: "Empty file", "Read-only", "View only", "file is binary", "This attachment is not UTF-8 text", "This attachment's contents are unavailable".
- Links quebrados: "The linked file or location is no longer available. It may have been moved or deleted.", "The linked file changed while opening", "The worktree changed or was detached while opening", "The matching file was replaced by a folder.", "No attached worktree contains this file. Its worktree may have been removed, or the link copied from another thread."
- Anexos: "Couldn't open this attachment. Try again." com o botão "Retry".
- Foco em seleção compartilhada: barra "Focused on content shared with this link" com o botão "Exit Focus" (`esc`).

## 7. Editor (`editor6`)

### 7.1 Markdown

- Imagem 7: o `AGENTS.md` aparece renderizado. O H1 é grande e em negrito, sem `#`. Os H2/H3 ("Repository Overview", "Build & Run Commands") são negrito médio. Listas com bolinha, código inline em mono com fundo, blocos de código com borda e fundo levemente mais escuro (≈ `#0e1012`). Há um cursor no começo do H1, e a linha do cursor tem fundo destacado (≈ `#15181a`). O editor tem `markdown_edit`, então a edição acontece sobre o texto renderizado. Certeza alta para o visual, média para a edição WYSIWYG.
- O botão da 6.3 (#5) alterna entre preview e fonte crua.
- Ações de markdown: `editor6::ToggleMarkdownBold`, `ToggleMarkdownItalic`, `ToggleMarkdownInlineCode` ("Toggles Markdown bold around the selection or word at the caret."), `IndentListItem` / `OutdentListItem` (`tab` / `shift-tab`), `OpenLinkAtCursor`, `MoveToNextTableCell` / `MoveToPreviousTableCell` ("in a read-only table"). Fonte: strings e `editor6::register_key_bindings`. Os atalhos de negrito, itálico e código não foram identificados no desktop. No mobile há botões "Bold", "Italic" e "Inline Code".
- Mermaid: blocos ` ```mermaid ` viram diagrama navegável (`markdown::FocusMermaidDiagram` com `enter`, `NextMermaidNode` / `PreviousMermaidNode` com `tab` / `shift-tab`, `ExitMermaidDiagram` com `escape`). O app colore o diagrama pelo tema. Fonte: strings e keybindings. Certeza alta.
  - Contextos (`editor6::register_key_bindings`, formato `"{} && {} && !{}"`): `enter` em `Editor6 && MermaidDiagram && !editor_has_non_empty_selection`, `tab` / `shift-tab` em `Editor6 && MermaidNode` e `escape` em `Editor6 && MermaidNode && !MermaidDiagram`. O documento marca as linhas do diagrama com `key_context_in(…, "MermaidDiagram")` e mantém o caret nelas (`render_mermaid_block`). Certeza alta.
  - Quadro (`MermaidDiagramElement::render_controls`, #176): abas "Preview" / "Source" (`mermaid_presentation_tabs`); à direita, "Fit to View" (`mermaid-reset`, ícone `Crosshair`, só fora do padrão), "Zoom In" (`mermaid-zoom-in`, `Plus`, ×1,25) e "Zoom Out" (`mermaid-zoom-out`, `Dash`, ×0,8), com a dica "Holding ⌘ and scrolling also zooms", e "Copy Source" (`mermaid-copy-source`, `Copy`), que copia ` ```mermaid\n{fonte}\n``` `. O clique direito abre um menu que copia o PNG (`deploy_context_menu` → `copy_image`). Certeza alta.
  - Zoom e pan (`image_viewer::PanZoom`): zoom entre 0,5 e 6 em volta do ponteiro (`set_zoom`), arrasto (`drag_to`) e pan limitado para o diagrama cobrir ao menos 20% do quadro (`clamp_pan_offset`). O quadro tem 70% da altura da área e o diagrama cabe nele com 9 px de folga, sem passar do tamanho natural (`ReadyMermaidDiagram::render`, `image_bounds`). Com um nó focado, `MermaidDiagramElement::image_bounds` usa a escala inicial, reduz a imagem se o nó exceder a largura disponível e centra o nó.
  - Ordem dos nós (`mermaid_nodes_with_backgrounds`): a navegação segue a posição no fonte. O destaque usa a união dos limites pintados das formas do nó (`painted_bounds`). Certeza alta.
  - Cores dos nós: as classes `zed-accent-N` do `mermaid_render`; o fundo do quadro é o do bloco de código (`build_mermaid_theme` → `document::code_block_background`). No print de 28/11, a ordem é azul, índigo, âmbar, roxo, verde-água, vermelho, amarelo e laranja. Certeza média para o índigo, medido do print.
- Fórmulas: crates `ratex_*` (parser e layout de LaTeX) estão no binário. Certeza média de que renderizam `$…$` no markdown.
- Imagens: `![…](…)` aparece inline. `markdown::OpenImageTab` abre a imagem numa aba. A imagem 8 mostra uma imagem colada no compositor. Certeza alta.
- Links: `worktree://<id>/<caminho>#L42` abrem no painel de arquivos. O agente é instruído a usar esse formato (strings, seção "## File links" do prompt). Certeza alta.

### 7.2 Código e syntax highlight

- Tree-sitter com gramáticas por linguagem (`language`, `extension_languages`). Há instalação de linguagem como extensão recomendada ("Couldn't install the recommended extension: …", `pane::extension_install::install_extension_language`). Certeza alta para existir, baixa para o fluxo na UI.
- Cores do bloco bash na imagem 7 (tema "Delta One Dark", amostras aproximadas): comando em azul (≈ `#91c1ff`), argumentos e strings em amarelo-claro e verde, número (`8000`) em laranja, comentário `#` em cinza (≈ `#6b717d`). O bloco não quebra linha: o comentário `# run migrations onl` é cortado à direita.
- Números de linha: padrão ligado (`portable.file_pane.line_numbers`, "Show line numbers in file tabs by default."). A imagem 7 não mostra números no markdown. Ou o preview esconde os números, ou a pessoa os desligou. Não confirmado.
- Soft wrap: padrão desligado (`portable.file_pane.soft_wrap`, "Soft-wrap file tabs by default. This applies only to file tabs, not the Changes tab.").
- Outros: modo máquina de escrever (`ToggleTypewriterMode`, `f14` e `cmd-alt-shift-t`; `TypewriterUp` / `Down` com `cmd-alt-up` / `down`), `CycleCursorPosition` (`ctrl-l`: "Moves the cursor row between the viewport center, top margin, and bottom margin."), tamanho de fonte (`cmd-=`, `cmd-+`, `cmd--`, `cmd-0`; "Increases the font size used by editors and thread content."), `CopyLinkToLocation` (`cmd-alt-l`: "Requests a shareable link to the current selection or cursor through the host."), `InsertTab` / `Backtab` ("Inserts language-appropriate indentation in an editable file."). Atalhos de movimento estilo Emacs e macOS. Fonte: `editor6::register_key_bindings`. Certeza alta.

### 7.3 Busca no arquivo

- Barra de busca compartilhada por thread, arquivo e diff (`editor_search_bar::SearchBar`, montada em `Pane::search_bar_in_pane`, `ThreadView::new` e `ThreadView::show_review_changes`). Certeza alta.
- Teclas (`secondary` = `cmd` no macOS): `secondary-f` Find ("Opens the search bar for finding text in the active item."), `secondary-g` FindNext, `secondary-shift-g` FindPrevious, `secondary-e` UseSelectionForFind ("Uses the selected text as the current search query."). Dentro do campo, `enter` e `shift-enter`. Fonte: `editor_search_bar::register_key_bindings`. Certeza alta.
- Há indicador de varredura (`update_search_sweep_indicator`). Contador de resultados, opções de maiúscula/regex e substituir não foram achados. Não confirmado.

### 7.4 Outline

- `pane::ToggleOutline` (`cmd-shift-o` em `FileViewer`) abre um picker (`FileOutlinePicker`) com os símbolos do arquivo; em markdown, os títulos. A barra de caminho mostra o símbolo atual como breadcrumb. Certeza alta.

## 8. Comentários

Fontes: strings (prompt do agente, actions) e keybindings.

- **Criar**: `editor::AddComment` ("Adds a comment to selected content, or starts a reply at the active comment."). Na paleta: "Comment on Selection". Atalho `⌥⌘M` nos contextos "Diff View" e "Text editor" (imagem 5). No modo comentário, basta digitar. Há também um seletor no gutter (`comment-gutter-picker-entry`) e, no toque, "New Comment". Certeza alta.
- **Cancelar**: `editor::CancelComment` com `escape` ("Cancels the comment currently being composed."). **Enviar**: `editor::SendComment` ("Requests submission of the comment at the cursor."). O tutorial do app diz "Press {SEND_SHORTCUT} to send your comment", o mesmo atalho de enviar mensagem. Certeza alta.
- **Responder num fork**: `editor::SendCommentToSubthread`, "Send Comment to Fork" ("Requests routing the comment chain at the cursor to a new subthread."). Certeza alta.
- **Navegar**: `editor6::ViewComment` (`alt-enter` com o cursor num comentário: "Moves between the comment at the cursor and its other display instance."). No mobile: "View Reply", "Go to Comment in Thread", "Go to Original Comment", "Go to Comment Target". Certeza alta.
- **Comentários entregues**: indicador `delivered-comment-indicator`, "Show Comment Thread", "Show Comment Threads", "Hide Comment Thread", e `editor::ToggleDeliveredComments`. Certeza alta para os rótulos.
- **O agente**: comentários de arquivo e de diff chegam ao agente como grupos `<comments>` com `<file>`, linhas numeradas e prefixos de diff, a seleção em `<quote>` e cada comentário em `<comment from="…">`. O agente responde num bloco `<comment-reply>`, que o app encaixa na thread do comentário (strings: "## Comments and replies", "## Replying to Comments"). Certeza alta. É uma decisão grande para o Trama: o comentário em arquivo vira entrada do próximo turno.
- **Conferido no decompilado (#177)**, antes de implementar:
  - Formato: `thread::request_messages::comments::render_comment_group_with_members` monta um `<comments>` por grupo: o `<file>` de um comentário de arquivo, o `<context>` com o texto antes, `<quote>` e o texto depois (`<omitted-context bytes="N"/>` marca o que ficou de fora), um `<comment from="…">` por membro da cadeia e, num comentário de arquivo, o `<reply-with>`. `comment::escape_comment_text` escapa `&`, `<` e `>`. O prompt do agente ("## Comments and replies") traz o exemplo `<context><quote>Hello</quote> there.</context>`.
  - Onde fica: num `comment_set::CommentSet<selection::DiffAnchor>`, uma réplica do documento da thread no `deltadb`, ao lado do transcript; os comentários pendentes também ficam nela, e `deliver_pending_comments_to_recorded_destinations` e `comments_delivered_with_message` os ligam à mensagem que os entregou, inclusive num turno só de comentários (`comment_only_turn`). O Trama não tem esse documento replicado: grava o grupo entregue como um bloco `comments` da própria mensagem da pessoa (conteúdo v10) e refaz as cadeias a partir do transcript.
  - Segundo ícone do cartão: "Turn Into Note" (`editor::TurnCommentIntoNote`, "Moves the pending comment at the cursor into a highlight note.", tooltip "Highlights the text and keeps this as a note, not submitted to the agent."), com a volta em "Turn Into Comment".
  - Leitura do `<comment-reply>`: o bloco só vale no começo de uma linha (`scan`, `block_at`), é lido enquanto chega (`streaming_reply_started`, que procura o `</comment-reply>`), e `materialize_agent_comment_replies` o encaixa na cadeia pelo seletor copiado (`<quote>`, `<file>`, `<context>` ou `<comment from>`, com `[...]` para o que o agente cortou).
- Chat Mode (experimental) muda quem manda comentários de quem (`portable.chat_mode`, "…sends only your own drafts along with everyone's finished comments…"). Fora do escopo local.

## 9. View de diff (aba Changes / "Review Changes")

### 9.1 Abrir

- `delta::ReviewChanges` ("Opens or activates the current thread's review."), o botão "Review Changes" (`open-diff`, com `review-changes-diff-stat` ao lado) e os atalhos de base `delta::OpenBranchDiff` ("Reviews the thread's changes against the repository's default branch."), `OpenUncommittedDiff` ("Reviews every change not yet committed.") e `OpenLastTurnDiff` ("Reviews only the changes made by the most recent assistant turn."). `delta::CycleDiffBase` ("Advances the review to the next comparison base in order.") aparece como "Cycle Diff Base". A action provavelmente usa `alt-shift-d`, sem confirmação. Fonte: strings. Certeza alta.
- A aba abre no mesmo painel de arquivos (`DiffItem`).

### 9.2 Barra do diff

Fonte: strings e `__pane/DiffItem_/render_*`.

| Elemento | Id | Rótulo / tooltip | Certeza |
|---|---|---|---|
| seletor de base | `diff-base-selector-trigger` | tooltip "Change comparison base"; opções "Branch", "Last Commit" e "Last Turn" ("Switches diff base to Last Commit / Branch / Last Turn") | alta |
| seletor de branch | `branch_base_picker` | "open branch picker", "Looking for local branches", "Couldn't load local branches: …", "Another Checkout", "default branches" | alta para os textos |
| filtro por projeto | `diff-worktree-selector-trigger` | "Filter by project", "All Projects", "Unavailable Project" | alta |
| busca | `toggle-diff-search` | mesma barra da 7.3 | alta |
| estatística | `pane-diff-stat` | +N / −N | alta para existir |
| opções | `diff-display-options` | "Display Options"; itens prováveis "Collapse All Files", "Mark All as Unseen", "Show Comments" / "Hide Comments", "Line Numbers", "Comment Mode" | média para os itens |
| progresso de revisão | `diff-seen-progress` | arquivos vistos sobre o total | média |
| botão | — | "Merge Changes" (`native_thread_view::LandChanges`) | alta |

Configuração: `portable.default_diff_base` ("Choose which changes comparison new threads show by default.", valores `branch`, `uncommitted` e `last_turn`), `portable.diff_color_scheme` (`green_red` ou `blue_orange`) e `portable.diff_signs` (mostra `+` e `-` nas linhas). Fonte: `settings-reference.md` 2.3 e strings da página Pane.

### 9.3 Corpo do diff

Fonte: strings do `diff_view` e `diff_view::register_key_bindings` (`_misc/register_key_bindings_03e6bd5c.c`).

- Um cabeçalho por arquivo, com caixa de visto (`seen-checkbox`: "Mark File as Seen" / "Mark File as Unseen"), "Collapse File" / "Expand File" e "Open File" (`/open-file`). Certeza alta.
- Trechos com contexto expansível: `expand-up` / `expand-down`, "Expand Excerpt" (`diff_view::ExpandExcerpts`). Certeza alta.
- Linhas marcadas com `+` e `-` (quando `diff_signs` está ligado), "(binary)" para arquivo binário e "(CRLF → CRLF)" para mudança de fim de linha. Certeza alta para as strings.
- Unificado ou lado a lado: não confirmei. Há "main-side rows require main text", que sugere um lado principal, mas não achei opção de lado a lado. Provável unificado.
- Menu de contexto: "Comment", "Cut", "Paste", "Select All", "Mark File as Seen" / "Unseen". "Copy" está na lista de actions do menu (`editor::Copy`), mas não aparece entre os rótulos. Certeza média.
- Links: "Copy Link Address", "Copy Link to This Position", "Copy Link to Selection" (toque) e `diff_view::CopyLinkToLocation` ("Requests a shareable link to the current diff or comment selection."). Certeza alta.
- Teclas (contexto `DiffView`): `cmd-[` / `cmd-]` arquivo anterior e próximo ("Moves the cursor to the first visible line of the next file."), `tab` / `shift-tab` dobra o arquivo (`DiffView && !CommentCursor`), `enter` desdobra (`FoldedCursor`), `alt-enter` OpenFile ("Opens … the corresponding live-buffer position"), `escape` CancelComment, `enter` / `shift-enter` nova linha no comentário (`CommentCursor`), `cmd-alt-y` / `cmd-shift-y` provavelmente ToggleSeen e ToggleSeenAll ("Marks the file containing the cursor as seen or unseen."), e movimento de texto como no editor. Certeza alta, exceto o par `cmd-alt-y`, que é média.
- Erros: "Diff contents could not be loaded", "Couldn't find the default comparison branch", "HEAD and comparison branch have no common ancestor", "Couldn't resolve comparison base", "Resolving comparison base", "Comparison unavailable with this checkout", "Using last known merge base, computed for an earlier HEAD or ref tip." e o botão "Fetch Diff". Certeza alta.

## 10. Divisão em painéis (splits)

Fonte: strings, tipos do `pane` e imagem 5.

- Modelo: árvore de nós (`FilePaneLayoutNode`, `PaneNode`, `PaneLeaf`). Remover uma folha mantém a raiz ("removing one of multiple pane leaves preserves a root"). Certeza alta.
- Dividir: `pane::SplitPane{Left,Right,Up,Down}` ("Splits the active file pane and opens the current item on the left / right / above / below."). Pelo menu da aba, pelo botão "Split Pane" ou arrastando uma aba. Certeza alta.
- Alça entre splits: `file-pane-split-handle` (`render_split_divider`, `DraggedPaneSplit`). Certeza alta.
- Foco por direção: `pane::ActivatePane{Left,Right,Up,Down}` ("Moves focus to the split neighbouring the active one on the left / right / above / below."). Atalhos `⌘⇧K ⌘←`, `⌘⇧K ⌘→`, `⌘⇧K ⌘↑` e `⌘⇧K ⌘↓` no contexto "File pane" (imagem 5, recorte ampliado). São acordes de dois toques. Certeza alta.
- Foco por índice: `pane::ActivatePane` ("Focuses the split at a zero-based index, counted left to right, top to bottom, or clones the active split to its right when that index is absent. Bound window-wide rather than inside the file pane, because it must reach a file column that is currently hidden; the owner handles it and reveals the column first."). Tecla provável `secondary-1…`, não confirmada.
- Zoom: 6.2.
- Ainda há 11 atalhos no contexto `FileViewer`, montados com `format!` a partir de um modificador e de `w` (provavelmente `cmd-w` CloseFile e `cmd-1…9` ActivateTab). No contexto `FileViewer`, `cmd-{` / `cmd-}` e `secondary-alt-left` / `right` trocam de aba. Fonte: `pane::register_key_bindings` e `trama_app::app::register_key_bindings`. Certeza média.

## 11. Visualizador de imagem

Fonte: strings do `pane::image_file`.

- Controles: "Zoom In" (`image-zoom-in`), zoom out (`image-zoom-out`) e "Fit to View" (`image-fit`). SVG é rasterizado de novo a cada escala. Certeza alta.
- Estados: "Opening image", "Couldn't open image: …", "The file has an unsupported or invalid image format", "Could not decode the image", "Could not parse the SVG image", "Couldn't redraw the SVG at this scale. Try zooming again." Formatos: PNG, GIF, PNM, TGA, DDS, BMP, ICO, HDR, OpenEXR, QOI, PCX, WebP, TIFF. Certeza alta.

## 12. Terminal

- Não há aba de terminal no painel de arquivos: nenhum tipo de item de terminal existe em `pane`. Certeza alta.
- Terminal inline no transcript: `thread_view::OpenInteractiveShell`, "Create Inline Terminal" no keymap, "Open Terminal" na paleta (provável), e `OpenInteractiveShellAtLineStart`. Teclas e ações: `tools_ui::EnterTerminal` ("Moves keyboard focus into the terminal at the cursor."), `PasteTerminal`, `WriteTerminalInput`, `SwitchTerminal` ("Shows the focused terminal's terminal and project menu."), `TerminalEscape`, `OverrideTerminalEscape` ("Send Escape to Program") e `ToggleBackgroundShell` ("Shows or hides the background shell for the current thread."). Certeza alta.
- Terminais em segundo plano: menu `background-terminals-menu` na barra do compositor, com "Background Terminals", "Stop All Terminals", "Stop Process", "Bring Inline", "Scroll to Tool Call", "Scroll to Terminal" e "Open Thread". Na sidebar: "1 background terminal running". Certeza alta.
- Shell: `native.default_shell`, "Shell executable for local interactive terminals. Leave blank to use your system shell." (imagem 4, `/bin/zsh`).
- Detalhe do terminal inline fica com a nota do transcript, não com esta.

## 13. Página "Pane" das Settings

Imagem 4 (o item "Pane" no menu lateral) e strings da página. Certeza alta.

- **Files**: "Line Numbers" (`pane.line-numbers`, "Show line numbers in file tabs by default.") e "Soft Wrap" (`pane.soft-wrap`, "Soft-wrap file tabs by default. This applies only to file tabs, not the Changes tab.").
- **Changes**: "Default Diff Base" (`pane.diff-base`, "Choose which changes comparison new threads show by default.", opções Branch, Uncommitted e Last Turn).

## 14. Atalhos do tema, consolidados (macOS)

| Ação | Tecla | Contexto | Fonte | Certeza |
|---|---|---|---|---|
| Activate Pane Left/Right/Up/Down | `⌘⇧K` e depois `⌘` + seta | File pane | imagem 5 | alta |
| Add Comment | `⌥⌘M` | Diff View, Text editor | imagem 5 | alta |
| Toggle Zoom | `shift-escape` | FileViewer | keybindings do pane | alta |
| Toggle Line Numbers | `cmd-;` | FileViewer | idem | alta |
| Toggle Outline | `cmd-shift-o` | FileViewer | idem | alta |
| Toggle Soft Wrap | `alt-z` | FileViewer | idem | alta |
| Toggle Comment Mode | `cmd-alt-c` | FileViewer | idem | alta |
| Toggle Comment Visibility | `cmd-alt-v` | FileViewer | idem | alta |
| Close Other Tabs | `alt-cmd-t` | FileViewer | idem | alta |
| Copy Link to Location | `cmd-alt-l` | editor | idem | alta |
| Find / Next / Previous / Use Selection | `cmd-f` / `cmd-g` / `cmd-shift-g` / `cmd-e` | Editor6 | search bar | alta |
| Arquivo anterior / próximo no diff | `cmd-[` / `cmd-]` | DiffView | diff_view | alta |
| Abrir arquivo do diff | `alt-enter` | DiffView | diff_view | alta |
| Cancelar comentário | `escape` | comentário | diff_view, editor6 | alta |
| Font size + / − / reset | `cmd-=` / `cmd--` / `cmd-0` | Editor6 e diff | idem | alta |
| Typewriter mode | `f14`, `cmd-alt-shift-t` | Editor6 | editor6 | alta |
| Close File | provavelmente `cmd-w` | FileViewer | app | média |
| Aba anterior / próxima | provavelmente `cmd-{` / `cmd-}` | FileViewer | app | média |
| Cycle Diff Base | provavelmente `alt-shift-d` | ? | pane | baixa |

Fora do `FileViewer`, `cmd-w` arquiva a thread (imagem 5: "Archive Thread — Delta Window — ⌘W"). O contexto mais específico vence.

## 15. As imagens, na parte destes painéis

A descrição completa de cada tela está em `m6-screenshots.md`. Aqui ficam só os detalhes dos painéis.

### Imagem 5 (Keymap)

Linhas ligadas ao tema, com os textos exatos:

- "Activate Pane Down" — "File pane" — `⌘ ⇧ K  ⌘ ↓`
- "Activate Pane Left" — "File pane" — `⌘ ⇧ K  ⌘ ←`
- "Activate Pane Right" — "File pane" — `⌘ ⇧ K  ⌘ →`
- "Activate Pane Up" — "File pane" — `⌘ ⇧ K  ⌘ ↑`
- "Add Comment" — "Diff View" — `⌥ ⌘ M`
- "Add Comment" — "Text editor" — `⌥ ⌘ M`
- "Backspace" — "Diff View" — `⌫`; outra com `⇧ ⌫`; outra com `^ H`
- "Backspace" — "Text editor and not (Embedded i…" — `⌫` e `⇧ ⌫` (o contexto vem cortado com reticências)

Os acordes aparecem como dois grupos separados por espaço, com os símbolos do macOS. A segunda coluna é o contexto em linguagem natural ("File pane", "Diff View", "Text editor").

### Imagem 6 (árvore aberta, sem arquivo)

- Cabeçalho da gaveta, na faixa do título: à esquerda, o ícone de Highlights (quadrado com hachura diagonal, contorno cinza claro). À direita: `±` (branco), o ícone de árvore (azul, ativo) e o toggle da gaveta (retângulo com a metade direita preenchida). Não há título de texto.
- Corpo: a raiz `cortex` com pasta aberta preenchida. Abaixo, indentados, oito pastas com ícone de contorno e dez arquivos. Os ícones seguem a tabela da 4.2. Uma linha vertical fina liga os filhos à raiz. Nenhuma linha selecionada. Fundo igual ao da thread. Um divisor vertical de 1 px separa a gaveta da thread.
- A thread tem uma régua de marcas à direita (quatro traços curtos, um mais claro). É navegação do transcript e não deste tema.

### Imagem 7 (arquivo aberto)

- Faixa do título, coluna do arquivo: aba `.gitignore` (inativa, fundo da faixa) e aba `AGENTS.md` (ativa, fundo do editor, texto branco), separadas por divisores verticais. No fim da faixa, depois de um divisor: o ícone de zoom (duas setas diagonais para fora) e o ícone de split (retângulo dividido ao meio).
- Segunda linha: à esquerda, `AGENTS.md › # AGENTS.md`, todo em mono, com o primeiro segmento cinza e `# AGENTS.md` em salmão. À direita, o botão composto "Latest" | `⌄` com borda e fundo mais escuro, a lupa (cinza claro), o lápis (azul), o balão (azul) e `…` (branco).
- Conteúdo: markdown renderizado com o cursor no H1 e a linha do cursor destacada. Blocos de código bash com syntax highlight e sem quebra de linha. Sem números de linha e sem gutter visível. Sem scrollbar visível na captura.
- Gaveta: a mesma da imagem 6, mais estreita, com a linha `AGENTS.md` selecionada (fundo cinza).
- Faixa do título da thread: entre o ícone de checklist e "Merge" aparece um ícone em forma de "Y" (fork) que não está na imagem 6. É controle da thread, fora deste tema. Não identifiquei o que é.

### Imagem 8 (árvore aberta, rascunho no compositor)

- Painel de arquivos fechado: a thread ocupa a área entre a sidebar e a gaveta.
- Gaveta com `.gitignore` selecionado (fundo cinza na linha inteira).
- O compositor mostra markdown renderizado (título "olha os titulos" em negrito maior) e uma imagem colada com rótulo "image ⌄". A miniatura é uma captura da imagem 7. Detalhe do compositor fica com a nota da thread.

## 16. O que não consegui confirmar

- Se os painéis Changes e Project aparecem juntos na gaveta ou alternam.
- O visual do painel Highlights e do painel Changes: nenhuma imagem mostra os dois.
- Por que a árvore não mostra chevrons, e se um clique na pasta expande ou seleciona.
- O título do estado intermediário do botão de comentário. Provavelmente "Comment Mode Off".
- Os itens do menu de botão direito do comentário (`comment-options`).
- Se o lápis é o toggle de preview de markdown. É a leitura mais provável pela ordem dos botões em `render_content`, mas a imagem não mostra tooltip.
- O conteúdo da lista do seletor "Latest": quais versões entram e como são rotuladas.
- Se o diff é unificado ou lado a lado.
- O mapeamento exato de várias teclas da árvore e do `FileViewer` (tabela 4.6 e seção 14).
- O comportamento de seleção da árvore em relação à aba ativa.
- Se o painel de arquivos tem largura própria guardada, ou se a divisão entre thread e arquivo é fixa.
- Se há "Rename" por outro caminho (por exemplo, F2 no editor). No `project_panel` não há.
- Se a edição de markdown é de fato WYSIWYG em todos os elementos (tabela, imagem, código) ou só em texto.
