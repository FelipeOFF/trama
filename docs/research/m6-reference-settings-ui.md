# M6: a janela de Settings e o Keymap do app de referência

Pesquisa só de leitura, feita em 2026-11-24 para o grill do M6 (interface desktop igual à da referência). A ADR 0001 vale aqui: o decompilado e o binário são só referência de comportamento. Nada foi copiado, e o app não foi aberto.

Esta nota complementa a `settings-reference.md`, que já tem o inventário das chaves do documento de settings e a proposta de chaves JSON do Trama. Aqui o foco é a **tela**: navegação, linhas, textos exatos, controles, estados, ações, e a página Keymap com a lista inteira de atalhos padrão.

## 1. Fontes, método e limites

### 1.1 Fontes

| Fonte | O que deu |
|---|---|
| Screenshots do Felipe `4.png` (Settings, página General) e `5.png` (Settings, página Keymap) | Layout, ordem da navegação, ordem das seções da General, controles, estados visuais, as 17 primeiras linhas do Keymap |
| Strings do binário instalado `/Applications/Delta.app/Contents/MacOS/delta-app` (`strings -n 4`, versão 0.28.x) | O registro de settings da tela: id de navegação, título, palavras de busca, caminho da chave e descrição de cada linha; rótulos de botões, mensagens de estado, textos do editor de atalho |
| Decompilado `~/Projects/delta/decompiled/` (versão 0.26.1, com `delta` trocado por `trama`) | `_misc/register_*key_bindings_*.c` (34 funções): cada `KeyBinding::new::<Ação>(teclas, contexto)`; `_trama_settings_ui/` e `__trama_settings_ui/` (tipos da tela: `SettingsView`, `NavigationEntry`, `SettingsRow`, `SettingsDropdown<T>`, `KeymapSettingsPage`, `BindingEditor`, `KeybindingRecorder`, `ShortcutRow`) |
| `docs/research/settings-reference.md` | Chaves, tipos, padrões observados, escopo `portable`/`native` |
| `~/Projects/trama/settings.schema.json` e `docs/settings.md` | O que o Trama já tem |

No binário, as strings Rust ficam coladas, sem separador. O registro de settings aparece como blocos `id` + `Título` + palavras de busca + `portable.chave` + `Descrição`. Exemplo literal: `general.default-shellDefault Shellzshexecutablenative.default_shellShell executable for local interactive terminals. Leave blank to use your system shell.`

### 1.2 Como a tabela do Keymap foi montada

1. Um script leu as 34 funções `register_*key_bindings` do decompilado e extraiu cada chamada `KeyBinding::new`, `key_binding_with_input`, `KeyBinding::load_internal`, `load_island` e `load`, com ação, teclas e contexto.
2. Nas chamadas `load_internal`, a ação vem como vtable anônima (`_anon_…_377`). Ela foi resolvida pelo arquivo `<Ação as gpui::action::Action>::build` que devolve a mesma vtable. Exemplo: `_anon_…_377` é `Quit`, `_anon_…_367` é `ToggleFilePaneFocus`.
3. Teclas e contextos que o Ghidra não decodificou aparecem como `&DAT_<endereço>`. **O decompilado é da 0.26.1 e o binário instalado é da 0.28.x, então os endereços não batem.** Foram resolvidos:
   - **certeza alta**: o pool de strings do `delta_settings_ui::register_key_bindings`. Os tamanhos e os deslocamentos dos 14 endereços antigos (`0x10a0ee95e`…`0x10a0ee9ea`) casam exatamente com o bloco contíguo do binário novo `SettingsView > SettingsContent`, `SettingsView > NavigationMenu`, `escape`, `enter`, `SettingsView`, `tab`, `ctrl-n`, `shift-tab`, `up`, `ctrl-p`, `SettingsView > search`, `right`, `pageup`, `end`. Também resolvido com certeza alta: `DAT_109580cb8` = `DiffView`, porque as 3 linhas "Backspace / Diff View" do screenshot batem com as 3 bindings de `Backspace` do `diff_view`.
   - **certeza média**: por tamanho mais uso, como `DAT_10a06ffd4` (10 bytes, contexto de todas as ações da thread) = `ThreadView`, e `DAT_109f6282c` (4 bytes, usado em `SelectFirst`, `MoveToStart` e `FocusFirstNavEntry`) = `home`.
   - O resto ficou marcado como "não resolvido" na tabela.
4. Contextos montados em runtime com `format!` (por exemplo, no `delta_app::app`, a partir de `"TerminalFocused"`) não puderam ser lidos. Ficaram como `?`.
5. A tabela foi ordenada como a tela: por nome exibido, depois por contexto e atalho.

### 1.3 Legenda

- **alta**: string literal no binário ligada ao id e à chave, ou visível no screenshot.
- **média**: dedução por tamanho, vizinhança ou um único indício.
- **baixa**: hipótese.
- "Não achei": procurei nas strings e no decompilado sem resultado.

## 2. Descrição detalhada dos screenshots de Settings

As medidas estão em pixels do PNG, 2024×1724. A captura é de tela Retina, então o tamanho lógico é a metade.

### 2.1 Screenshot 4: Settings, página General

**Janela.** É uma janela própria, separada da janela principal. Tem cantos arredondados (raio lógico de ~12 px), sombra externa difusa e cinza sobre fundo branco. O tema é escuro e o fundo é quase preto azulado: a área de conteúdo usa ~`#16171b`, e a coluna da navegação é um tom pouco mais claro, ~`#1b1c20`. Não há barra de título com texto. Os três semáforos do macOS (vermelho, amarelo e verde, ~24 px de diâmetro no PNG) ficam no canto superior esquerdo, dentro da coluna da navegação, a ~38 px da borda. O título da janela no binário é `Delta - Settings` (string `Delta - Settings`, alta). Ele não aparece desenhado.

**Ícone de link no topo.** Na mesma linha dos semáforos, encostado na borda direita da coluna da navegação (x≈584), fica um ícone de corrente (link) cinza, com dois elos horizontais. Pelas strings, é o botão `settings-home` com tooltip `Copy Link for Settings Window`, que copia o deep link da janela (`delta://settings/`). Ao copiar, aparecem o toast ou o rótulo `Link Copied` / `Copied` (`CopiedSettingsLink`). Certeza alta para o texto; o tooltip exato no hover não foi visto.

**Coluna da navegação** (largura ~490 px no PNG, ~245 pt), separada do conteúdo por uma linha vertical de 1 px um pouco mais clara.

- **Busca.** No topo, um campo com borda de 1 px cinza-escura, cantos arredondados (~6 px lógicos), altura ~62 px no PNG e largura da coluna menos as margens (~16 px lógicos de cada lado). À esquerda fica uma lupa cinza; o placeholder é `Search settings...` em cinza médio. No screenshot, o cursor de texto (barra vertical azul) está logo antes do "S", então o campo está focado ao abrir. O binário tem a string `Search settings` seguida de reticências.
- **Lista de páginas**, com fonte de interface (sans, ~17 pt lógicos no PNG grande) em cinza claro e um chevron `>` cinza à esquerda de cada item:
  1. **General**, o item selecionado. A linha tem fundo cinza levemente mais claro (~`#26272c`), cantos arredondados, a largura da coluna e o texto em branco.
  2. Appearance
  3. Sidebar
  4. LLM Providers
  5. Runners
  6. Thread
  7. Subagents
  8. MCP
  9. Skills
  10. Integrations
  11. Pane
- Depois do item Pane há um **divisor horizontal** de 1 px, e abaixo dele o item **Keymap**, sem chevron e com um ícone de teclado à esquerda. O Keymap é uma página própria (`KeymapSettingsPage`), fora da árvore de seções.
- O chevron `>` indica que o item expande na navegação. As ações `ExpandNavEntry` (`right`) e `CollapseNavEntry` (`left`) abrem e fecham os filhos do item, que são as seções da página (Project Checkouts, Terminal, Notifications…). Não vi a navegação expandida em nenhum screenshot.
- **Rodapé da coluna**: dois botões de largura total, um sobre o outro, com borda fina e fundo igual ao da coluna:
  - `Share Feedback`, com ícone de dois balões de conversa (id `settings-share-feedback`). Pelo nome, abre o modal de feedback (`feedback_modal`). A ligação direta não foi confirmada.
  - `View Docs`, com ícone de documento (id `settings-documentation`). Abre `https://delta.dev/docs` (a string fica ao lado de `settings-share-feedback`; certeza média para o destino).

**Conteúdo da página.** As margens laterais são de ~64 px no PNG.

- **Título da página** `General` em fonte de interface maior (~22 pt lógicos), branco, no topo à esquerda (`SettingsPageHeader`). Pelas strings, o cabeçalho também tem `Copy Page Link` (`settings-page-header`). No screenshot, nenhum ícone aparece ao lado do título, então o botão provavelmente só surge no hover (certeza média).
- **Cabeçalhos de seção** (`SettingsSectionHeader`, id `settings-section-header`) em **fonte monoespaçada**, cinza médio e tamanho menor: `Project Checkouts`, `Terminal`, `Notifications`. Abaixo de cada um há uma linha horizontal de 1 px da largura do conteúdo.
- **Linhas de setting** (`SettingsRow`, id `settings-row`):
  - À esquerda, o título em branco (~17 pt) e, abaixo dele, a descrição em cinza claro, em até ~3 linhas e com largura máxima de ~60% do conteúdo.
  - À direita, o controle, alinhado verticalmente ao título.
  - Entre duas linhas da mesma seção há um divisor de 1 px (entre New Thread Checkout e Delta Worktree Starting Branch, e entre System Notifications e Agent Notifications).
  - Entre a última linha de uma seção e o próximo cabeçalho há um espaço maior, sem divisor.
- **Ícone de link à esquerda do título.** Na linha `Delta Worktree Starting Branch` aparece um ícone de corrente cinza à esquerda do título, fora da margem do texto (x≈657). É o `SettingsCopyLinkButton`: ele aparece no hover da linha (o ponteiro estava ali na captura) e, ao clicar, copia o link da setting (`Copy Link`), como `delta://settings/general/…`. O texto que o app dá ao agente confirma: "Users can hover over a setting and click the link icon beside its title to copy". Certeza alta.

Linhas visíveis, de cima para baixo:

| Seção | Título | Descrição exata | Controle |
|---|---|---|---|
| Project Checkouts | New Thread Checkout | Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup. | Botão-dropdown `Configure...` com ícone de seta dupla vertical (⌃⌄) à direita, fundo cinza-escuro e cantos arredondados |
| | Delta Worktree Starting Branch | Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch. | `Configure...` igual; ícone de link visível à esquerda do título (hover) |
| Terminal | Default Shell | Shell executable for local interactive terminals. Leave blank to use your system shell. | Campo de texto largo (~450 px no PNG) com borda, mostrando `/bin/zsh` em cinza (placeholder ou valor; o cinza sugere placeholder com o shell do sistema) |
| Notifications | System Notifications, com o badge `Allowed` | macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners. | Botão `Send Test Notification` |
| | Agent Notifications | Show a system notification when an agent finishes or needs attention (cortada pela borda inferior; o texto inteiro termina com "while Delta is in the background.") | Toggle ligado: trilho cinza-azulado e bolinha branca à direita |

O badge `Allowed` fica colado à direita do título, em fonte monoespaçada pequena, verde (~`#7fd88f`), sobre fundo verde muito escuro, com borda fina e cantos arredondados. Os outros estados do badge estão na seção 4.1.

A página continua abaixo da dobra; a ordem do resto está na seção 4.1.

### 2.2 Screenshot 5: Settings, página Keymap

A janela, a coluna da navegação, a busca `Search settings...` (sem foco, sem cursor) e os botões do rodapé são idênticos aos do screenshot 4. Mudam duas coisas:

- **Keymap** está selecionado, com fundo cinza arredondado como o General do screenshot 4.
- **Integrations** também tem fundo cinza claro. É o hover do ponteiro, não uma segunda seleção. O hover usa o mesmo fundo da seleção, ou um muito parecido.

**Conteúdo:**

- O título `Keymap`.
- Logo abaixo, um campo de busca de largura total, com borda fina e cantos arredondados, sem ícone de lupa, e o placeholder `Search actions or keybindings` (string `Search actions or keybindings`, alta; id `keyboard-shortcuts-search`).
- O cabeçalho de grupo `Default`, em fonte de interface pequena e cinza (não monoespaçada, ao contrário dos cabeçalhos de seção do General), com uma linha de 1 px abaixo. As strings também têm o grupo `Customized`, para atalhos que a pessoa mudou (`DefaultCustomized`, alta).
- A lista em três colunas, sem cabeçalho de coluna e sem divisores entre linhas, com altura de ~72 px no PNG por linha:
  - **coluna 1**: o nome da ação em branco, ~17 pt;
  - **coluna 2**: o contexto em cinza, começando em ~40% da largura;
  - **coluna 3**: o atalho alinhado à direita, em glifos do macOS (⌘ ⇧ ⌥ ^ ↵ ⌫ setas) cinza, com as teclas de um acorde em sequência e um espaço entre os acordes.
- Um contexto longo é truncado com reticências: `Text editor and not (Embedded i...`.

As 17 linhas visíveis, exatamente como na tela:

| Ação | Contexto | Atalho |
|---|---|---|
| Activate Pane Down | File pane | ⌘⇧K ⌘↓ |
| Activate Pane Left | File pane | ⌘⇧K ⌘← |
| Activate Pane Right | File pane | ⌘⇧K ⌘→ |
| Activate Pane Up | File pane | ⌘⇧K ⌘↑ |
| Add Comment | Diff View | ⌥⌘M |
| Add Comment | Text editor | ⌥⌘M |
| Add Email Field | Invite Members Modal | ^⇧↵ |
| Add Email Field | Invite Members Modal | ⌘⇧↵ |
| Add Project | Anywhere | ⌘O |
| Add Project to Thread | Thread | ⌘⇧A |
| Address Draft To Agent | Thread | ? |
| Archive Thread | Delta Window | ⌘W |
| Backspace | Diff View | ⌫ |
| Backspace | Diff View | ⇧⌫ |
| Backspace | Diff View | ^H |
| Backspace | Text editor and not (Embedded i... | ⌫ |
| Backspace | Text editor and not (Embedded i... | ⇧⌫ (cortada na borda inferior) |

O que essas linhas confirmam sobre a tela:

- **O nome exibido** é o nome do comando na paleta quando ele existe. `delta::OpenProject` aparece como "Add Project" e `thread_view::AddProject` como "Add Project to Thread", os mesmos nomes da tabela da paleta no binário. Quando não existe, o nome vem do nome da ação separado em palavras, com cada palavra capitalizada: `AddressDraftToAgent` vira "Address Draft To Agent", com "To" maiúsculo. Uma ação com argumento ganha o argumento no nome: `ActivatePane` com direção vira "Activate Pane Down".
- **O contexto** é traduzido para um rótulo:
  - sem contexto vira `Anywhere` (string `Anywhere`, alta);
  - `ThreadView` vira `Thread`;
  - `DeltaWindow` vira `Delta Window`;
  - `FileViewer` vira `File pane`;
  - `DiffView` vira `Diff View`;
  - `InviteMembersModal` vira `Invite Members Modal`;
  - os operadores viram palavras: `&&` vira "and" e `!` vira "not".

  A lista de rótulos fixos no binário é `Agent log`, `Embedded input focused`, `Send with modifier`, `Send with Enter`, `Fork picker`, `Changes panel`, `Project panel`, `Keybinding editor`, `Command palette`, `About window`, `Settings window`, `Text field`, `File pane` e `Text editor`, mais `No context restriction`. Os identificadores fora dessa lista são separados em palavras.
- **Há uma linha por binding, não por ação.** A mesma ação com dois atalhos ou dois contextos ocupa duas linhas.
- **A ordem** é alfabética pelo nome exibido.
- **Os atalhos do outro sistema não entram na lista.** O macOS mostra `^⇧↵` e `⌘⇧↵` para Add Email Field porque as duas bindings são registradas sem condição de plataforma (`invite_members_modal::register_key_bindings`). Não é a variante do Linux.
- **A ordem dos modificadores** no glifo é ^ ⌥ ⌘ ⇧, como em `⌥⌘M`, `⌘⇧K` e `^⇧↵`.

## 3. A janela de Settings: estrutura e comportamento

### 3.1 Componentes (tipos de `delta_settings_ui`)

| Componente | Papel | Fonte |
|---|---|---|
| `SettingsView` | A janela inteira: navegação e conteúdo | strings, `_trama_settings_ui/SettingsView__*.c` |
| `SettingsNavItem`, `NavigationEntry` | Item da navegação. Pelo decompilado, `NavigationEntry` é um enum com pelo menos 26 variantes (`*param_2 < 0x1a`) | `NavigationEntry__04aa4274.c` |
| `SettingsPageHeader`, `SettingsPageBreadcrumb` | Título da página e trilha, nas subpáginas como Change Build Icon e Cloud Runner Rules | strings |
| `SettingsSectionHeader` | Cabeçalho de seção, em fonte monoespaçada | strings, screenshot 4 |
| `SettingsRow`, `SettingsList` | Linha de setting e lista | strings |
| `SettingsCopyLinkButton` | Ícone de link no hover | strings, screenshot 4 |
| `SettingsDropdown<T>` | Dropdown de enum. Tipos vistos: `ImageDisplay`, `AppearanceMode`, `CursorAfterSend`, `DefaultDiffBase`, `CompactionMethod`, `SubagentDelegation`, `ThreadContentWidth`, `SharedString`, `SidebarSort`, `SidebarOwners`, `SidebarGrouping`, `ThreadListLimit`, `SandboxPreset`, `String`, `McpAuthenticationMode`, `SkillScope`, `DatabaseTarget` | strings |
| `SettingTextField` | Campo de texto (Default Shell, Proxy, Node Executable) | strings |
| `SettingNumberField` | Campo numérico com botões `decrement` e `increment` em volta de `number-input` | strings |
| `FontFamilyDropdown`, `FontFamilyPicker` | Picker de fonte com busca (`Search fonts…`, `No matches`). Mostra as fontes instaladas, não um campo livre. O comentário de tipo no binário diz: "renders these fields as a dropdown of installed fonts instead of the free-text input" | strings |
| `DiffColorSchemePicker`, `DiffSignsPicker` | Escolha visual: `Green/Red`, `Blue/Orange`; `Hidden`, `Shown` | strings |
| `SettingsConfiguredCard`, `SettingsPlaceholder` | Card de "configurado" e placeholder de lista vazia | strings |
| `NotificationSettingsCard` | Card "You have unread notifications, but OS alerts for Delta are off. To see them pop up, turn the setting on.", com `Open OS Notification Settings` e `Don't show this again` | strings |
| `SystemNotificationsSettings` | A linha System Notifications com badge e botões | strings |
| `ModelPreferencesView`, `ProfileModelRuleRow`, `ProviderAccountTooltip` | Página LLM Providers | strings |
| `CloudInstructionsSettingsView`, `CloudInstructionsEditor` | Subpágina Cloud Runner Rules, com editor | strings |
| `AppIconSettingsPage` | Subpágina Change Build Icon | strings |
| `KeymapSettingsPage`, `ShortcutRow`, `BindingEditor`, `KeybindingRecorder` | Página Keymap | strings, decompilado |

### 3.2 Busca `Search settings...`

- A busca filtra pelo título, pela descrição e pelas **palavras de busca** de cada linha, que vêm no registro logo depois do título. Exemplos:
  - `general.proxy`: `proxy socks socks5 https connect tunnel vpn`;
  - `appearance.diff-colors`: `colorblind color blind accessibility green red orange added deleted`;
  - `general.keep-awake`: `sleep hibernate suspend power running`.

  Certeza alta para a existência das palavras; o algoritmo de casamento exato (prefixo, substring ou fuzzy) não foi confirmado.
- O trecho que casa é destacado (`ui::components::label::highlighted_label`, média).
- Sem resultado, a tela mostra `No Results` (alta).
- Cada mudança no texto emite `SearchQueryChanged`, e cada troca de página emite `SelectedPageChanged` (eventos de telemetria/UI no decompilado).
- Teclado: `tab` vai da busca para a navegação (`SettingsView > search`). A seta para baixo provavelmente faz o mesmo (`DAT_109f62828`, 4 bytes, não resolvido; hipótese `down`).

### 3.3 Navegação por teclado (contexto `SettingsView > NavigationMenu`)

| Tecla | Ação |
|---|---|
| `up`, `shift-tab` | FocusPreviousNavEntry |
| `tab` (e provavelmente `down`) | FocusNextNavEntry |
| `left` | CollapseNavEntry |
| `right` | ExpandNavEntry |
| `home` | FocusFirstNavEntry |
| `end` | FocusLastNavEntry |
| `pageup` | FocusPreviousRootNavEntry |
| `pagedown` | FocusNextRootNavEntry |
| `cmd-shift-e` (contexto `SettingsView`) | ToggleFocusNav: alterna o foco entre a navegação e o conteúdo |
| `left` em `SettingsView > SettingsContent` | ToggleFocusNav: volta à navegação |
| `tab`, `ctrl-n` (e provavelmente `down`) em `SettingsView > SettingsContent` | SelectNext |
| `shift-tab`, `ctrl-p`, `up` em `SettingsView > SettingsContent` | SelectPrevious |
| `escape` em `SettingsView` | menu::Cancel |
| `cmd-w`, `escape` em `SettingsWindow` | CloseWindow |

Fonte: `delta_settings_ui::register_key_bindings` e `settings_window::register_key_bindings`, com as strings resolvidas na seção 1.2.

### 3.4 Abrir a janela e os deep links

- **Ações**:
  - `delta_settings_ui::OpenSettings`, descrita como "Opens Delta settings.";
  - `OpenSettingsPage`;
  - `OpenSettingsLink`, que abre um link `delta://settings/...`.
- **Atalho**: `cmd-,` está registrado no app sem contexto, com a ação na vtable anônima `_anon_378`. Pelo padrão do macOS e por eliminação, é o `OpenSettings` (média). No menu da aplicação, o item é `Settings…`.
- **Links**:
  - `delta://settings/` (home);
  - `delta://settings/models`;
  - `delta://settings/models/provider/<id>`;
  - `delta://settings/subagents/profile/<id>`;
  - o id de cada linha (`general.default-shell`, `appearance.ui-font-size`…) é o destino de navegação.

  Os ids completos estão na seção 4.
- **Erros de link**, exatos:
  - "This settings link is not valid. Showing Settings home."
  - "This settings page was not found. Showing Settings home."
  - "This settings page is not available in this client or for this account. Showing Settings home."
  - "This setting was not found. Showing its settings page."
  - "This setting is not available in this client or for this account. Showing its settings page."
- **Copiar link**:
  - `Copy Link` na linha;
  - `Copy Page Link` no cabeçalho da página;
  - `Copy Link for Settings Window` no ícone do topo;
  - `Copy Provider Link`, `Copy Profile Link` e `Copy GitHub Link` nos itens dinâmicos.

  A confirmação é `Link Copied` / `Copied`.
- **Erros de montagem**: "Could not attach Node executable to General settings", "Could not attach default visibility to Thread settings", "Could not attach agent profiles to Subagents settings", "Could not attach repository guidance controls to Thread settings", "Could not attach worktree controls to General settings", "Could not attach database controls to General settings", "Could not attach app icon settings to Appearance settings", "Could not attach terminal sandbox settings to Thread settings" e "Could not attach system notification status to General settings". Isso mostra que várias linhas vêm do `delta_app`, que as anexa a páginas do `delta_settings_ui`.
- **Erro de gravação**: "settings local writer rejected an edit; changes remain in this session" e "Your edits were retained locally" (ver `settings-reference.md`, 1.1).

### 3.5 Páginas que não aparecem no screenshot

Nos ids de navegação, além das 12 páginas visíveis, existem:

- `experimental` ("Experimental"), que só aparece com feature flag;
- `usage` ("Usage (staff only)"), só para staff;
- `Production Database` (staff, `DatabaseTarget`).

O screenshot da conta do Felipe não mostra nenhuma delas.

## 4. Inventário por página

Formato de cada linha da tabela:

- **id**: o destino de navegação e do link (`delta://settings/...`);
- **título** e **descrição**: os textos exatos da tela (strings do registro, certeza alta, salvo nota);
- **chave**: o caminho no documento de settings;
- **controle**: o tipo de controle;
- **padrão**: o valor padrão, quando se sabe, vindo da `settings-reference.md` (*obs.* = observado num `settings.json` real).

A ordem dentro de cada página segue o screenshot quando ele mostra a página (só a General). Nas outras páginas, segue a ordem do registro no binário, que **não é** a ordem da tela: na General, o registro começa por Updates, e a tela começa por Project Checkouts.

### 4.1 General (`general`)

Palavras de busca da página: `notification update shell connection network system`.

| Seção (tela) | id | Título | Descrição exata | Chave | Controle | Padrão |
|---|---|---|---|---|---|---|
| Project Checkouts (`general.delta-worktrees`) | `general.delta-worktrees` (linha `new-thread-checkouts-setting`) | New Thread Checkout | Choose where fresh project threads start. By default, Delta creates isolated worktrees. Threads created from another thread still inherit its setup. | `native.new_thread_checkouts.<projeto>` (enum com tag `kind`: `isolated`, `local`, `path`/`local_path`, `git_worktree`) | Botão `Configure…` (`new-thread-checkouts-trigger`, rótulo acessível "Configure new thread checkouts by project"). Abre um menu por projeto da sidebar com as opções: **Isolated Delta Worktree**, "A separate, isolated worktree managed by Delta. (Default)"; **Local Checkout**, "The local copy of the repository on your machine."; e **Git Worktree** (`git-worktree-option`), com "Loading Git worktrees…", "No linked Git worktrees found.", "No Git worktrees found" e busca "Search Git worktrees…" | `isolated` |
| | `general.delta-worktrees` (linha `worktree-starting-branches-setting`) | Delta Worktree Starting Branch | Choose which branch new isolated Delta worktrees start from for each open project in the sidebar. By default, Delta uses each repository's default branch. | `portable.repository_settings.<repo>.default_worktree_branch` | Botão `Configure…` (`worktree-starting-branches-trigger`, "Configure starting branches by project"). Abre um picker de branch por projeto (`StartingBranchPicker`, "Search branches…"). Erros: "the selected Git remote changed", "checking the starting branch timed out" | branch padrão do repo |
| Terminal | `general.default-shell` | Default Shell | Shell executable for local interactive terminals. Leave blank to use your system shell. | `native.default_shell` | Campo de texto; o screenshot mostra `/bin/zsh` | vazio |
| Notifications | `general.system-notifications` | System Notifications + badge de estado | Depende do estado; ver abaixo | só UI | Badge e botão `Send Test Notification` (`send-test-notification`); em alguns estados também `Open System Settings` (`open-system-notification-settings`) | — |
| | `general.agent-notifications` | Agent Notifications | Show a system notification when an agent finishes or needs attention while Delta is in the background. | `native.os_notifications` | Toggle (ligado no screenshot) | `true` *obs.* |
| | `general.mention-notifications` | Mention and Invitation Notifications | Show system notifications when someone mentions you or invites you to a thread, independently of agent notifications. | `native.mention_notifications` | Toggle | ? |
| | `general.completion-sound` | Agent Completion Sound | Play a sound when a thread finishes or needs attention while Delta is in the background. | `native.play_sound_when_agent_done` | Toggle | ? |
| Updates | `general.automatic-update` | Restart to Update When Inactive | Restart Delta after an update is downloaded and Delta has been inactive with no running work for five minutes. | `native.automatic_update_restart` | Toggle | `true` *obs.* |
| ? | `general.keep-awake` | Keep Computer Awake | Prevent the computer from sleeping while any thread is running and a window is open. | `native.prevent_system_sleep` | Toggle | `true` *obs.* |
| ? | `general.sync-threads` | Sync Threads Across Devices | Keeps your account's thread list and sidebar the same on every device. Turning it back on restores threads removed locally while it was off. | `native.account_thread_sync` | Toggle | `false` *obs.* |
| ? | `general.proxy` | Proxy | The proxy to use for network requests. | `native.proxy` | Campo de texto; placeholder provável `socks5h://localhost:10808` (string vizinha, média) | vazio |
| ? | `general.node-executable` | Node Executable | Used for ACP agents installed from npm, which require Node.js 22 or newer; agents with a binary for this platform don't need Node. Leave blank to use Node from your login-shell PATH. This setting is machine-local. | `native.node_path` | Campo de texto | vazio |
| (só cliente web) | `general.browser-notifications` | Desktop notifications | não achei | só UI | — | — |
| (staff) | — | Production Database | não achei | `DatabaseTarget` | Dropdown | — |

**System Notifications: os estados do badge e as mensagens exatas** (`delta_settings_ui::system_notifications`). O nome do app entra no meio das mensagens; no binário ele aparece como um pedaço separado.

| Estado | Badge | Descrição |
|---|---|---|
| verificando | — | Checking notification permission in macOS… |
| não pedido | `Not Requested` | macOS hasn't asked whether Delta can show notifications. Send a test notification to choose. |
| permitido | `Allowed` (verde, screenshot) | macOS allows notifications from Delta. Focus and Do Not Disturb can still hide banners. |
| sem banners | `Banners Off` | macOS allows notifications from Delta but shows no banners. Choose Banners or Alerts in System Settings to see them. |
| negado | `Denied` | macOS blocks notifications from Delta and won't ask again. Allow them in System Settings. |
| erro de leitura | ? | Delta couldn't read its notification permission from macOS. |
| fora de bundle | ? | Notifications are unavailable because Delta is not running from a macOS app bundle. |

Mensagens durante e depois do teste:

- "Waiting for your answer to the macOS permission prompt…"
- "Sending test notification…"
- "macOS accepted the test notification. If no banner appeared, check Focus, Do Not Disturb, and the alert style."
- "macOS blocked the test notification. Allow notifications for Delta in System Settings."
- "Could not send a test notification: …"

A notificação de teste se chama "Test notification" (`delta-test-notification`). Os erros do botão `Open System Settings` são "Could not create the macOS notification settings link" e "Could not open macOS notification settings". As cores dos badges que não são `Allowed` não foram vistas.

### 4.2 Appearance (`appearance`)

| Seção | id | Título | Descrição exata | Chave | Controle e opções | Padrão |
|---|---|---|---|---|---|---|
| Theme | `appearance.color-mode` | não achei o título; nos destinos de navegação, o id vem sem título (provável "Color Mode" ou "Appearance") | Follow the system appearance, or always use light or dark mode. | `portable.appearance` | Dropdown `AppearanceMode`: **System** ("Follows the system appearance."), **Light** ("Always uses a light appearance."), **Dark** ("Always uses a dark appearance.") | `system` *obs.* |
| | `appearance.dark-theme` | Dark Theme | Choose the theme Delta uses in dark mode. | `portable.dark_theme` | Dropdown (`SharedString`); o único valor visto é `Delta One Dark` | `Delta One Dark` |
| | `appearance.diff-colors` | Diff Colors | Choose the colors marking added and deleted lines in diffs. | `portable.diff_color_scheme` | Picker visual `DiffColorSchemePicker`: **Green/Red**, **Blue/Orange** | `green_red` *obs.* |
| | `appearance.diff-markers` | Diff Markers | Show + and − markers on added and deleted diff lines. | `portable.diff_signs` | Picker `DiffSignsPicker`: **Hidden**, **Shown** | `false` *obs.* |
| Fonts | `appearance.ui-font` | **UI**: "Used for buttons, menus, sidebars, and other interface text." | — | — | Grupo com as duas linhas abaixo | — |
| | `appearance.ui-font-family` | UI Font Family | Font family for interface text and controls. | `portable.ui_font_family` | `FontFamilyDropdown` com busca ("Search fonts…", "No matches"); `None` = fonte embutida (IBM Plex Sans, média) | embutida |
| | `appearance.ui-font-size` | UI Font Size (px) | Set the size of interface text and controls. | `portable.ui_font_size` | `SettingNumberField` (− campo +) | 16 *obs.* |
| | `appearance.prose-font` | **Prose**: "Used for conversations and rendered Markdown." | — | — | Grupo | — |
| | `appearance.prose-font-family` | Prose Font Family | Font family for prose text in threads. | `portable.font_family` | `FontFamilyDropdown` | embutida |
| | `appearance.prose-font-size` | Prose Font Size (px) | Set the size of prose text in threads and Markdown. | `portable.prose_font_size` | Número | 15 *obs.* |
| | `appearance.code-font` | **Code**: "Used for source code, diffs, and terminal output." | — | — | Grupo | — |
| | `appearance.code-font-family` | não achei o título (provável "Code Font Family") | Monospace font family for code, diffs, and terminal output. | `portable.buffer_font_family` | `FontFamilyDropdown`; embutida Lilex (média) | embutida |
| | `appearance.code-font-size` | Code Font Size (px) | Set the size of code, diffs, and terminal output. | `portable.code_font_size_px` | Número | 15 *obs.* |
| | `appearance.font-ligatures` | Font Ligatures | Combine character sequences like `>=` and `->` into single glyphs. | `portable.ligatures` | Toggle | `true` *obs.* |
| Thread Layout | `appearance.content-width` | Content Width | Choose the default width for thread content. Dragging the ruler saves a custom default here. | `portable.thread_layout.width` | Dropdown `ThreadContentWidth`: **Default** ("Uses Delta's standard readable line width."), **Full** ("Allows content to span the full thread pane."), **Custom** ("Uses the custom width saved by the line-width ruler.") | `default` *obs.* |
| | `appearance.constrain-wide-content` | Constrain Wide Content | Keep code blocks, tool output, terminals, tables, and diagrams within the selected content width. | `portable.thread_layout.constrain_wide_content` | Toggle | `false` *obs.* |
| | `appearance.center-content` | Center Content | Center thread content by default. | `portable.thread_layout.centered` | Toggle | `false` *obs.* |
| (subpágina) | `appearance.app-icon` | Change Build Icon | Choose the logo Delta shows in its interface, dock, and taskbar. | `portable.app_icon` | Subpágina `AppIconSettingsPage` com uma grade de ícones: Default, Dev, Trunk, Nightly, Midnight, Vermillion, White; botão `reset-app-icon` | `default` *obs.* |

`appearance.show-thread-tag-names` (Show Tag Names) tem id de Appearance, mas o registro a põe na página Sidebar (seção 4.3).

### 4.3 Sidebar (`sidebar`)

O registro agrupa as linhas em `Organization` e `Visibility`. Esses são provavelmente os cabeçalhos de seção da tela (média).

| Seção | id | Título | Descrição exata | Chave | Controle e opções |
|---|---|---|---|---|---|
| Organization | (sem id próprio) | Group By | Group threads by project, time, state, owner, or tag. History always groups by time. | `portable.thread_list.group_by` | Dropdown `SidebarGrouping`: Project, Time, State, Owner, Tag |
| | `sidebar.sort-by` | Sort By | Order threads and their subthreads. Note that when grouping by Time, Manual sorting rolls back to Last Prompted. | `portable.thread_list.sort_by` | Dropdown `SidebarSort`: Creation (na sidebar, o rótulo é "Creation Time"), Last Prompted, Last Response, Manual |
| Visibility | `sidebar.threads-per-project` | Threads Per Project | Limit top-level threads in each project. Show more reveals all remaining threads without changing this preference. | `portable.thread_list.threads_per_project` | Dropdown `ThreadListLimit`: 5, 10, 25, 50, All |
| | `sidebar.subthreads-per-thread` | Subthreads Per Thread | Limit direct child threads, including subagents, under each parent. Show more reveals all remaining children without changing this preference. | `portable.thread_list.subthreads_per_thread` | Mesmo dropdown |
| | `sidebar.owners` | Owners | Show threads owned by anyone or only by you. | `portable.thread_list.owners` | Dropdown `SidebarOwners`: Anyone, Me |
| | `sidebar.subthreads` | Subthreads | Choose which kinds of child threads appear in the sidebar. | `portable.thread_list.subthreads` | Multisseleção em popover: Plain, Reviews, Merges, Subagents; com nada marcado, o texto é ", None selected" |
| | `sidebar.show-thread-diff-stats` | Show Branch Diff Stats | Show lines added and deleted against the default branch. | `native.show_thread_diff_stats` | Toggle |
| | `appearance.show-thread-tag-names` | Show Tag Names | Display assigned tag names under the thread title. | `native.show_thread_tag_names` | Toggle |
| Tags | `sidebar.manage-tags` | Manage All Tags | (abre o gerenciador de tags: create, rename, color, delete, favorite) | servidor | Botão |
| | `sidebar.tag-filter` | Tag Filter | (para o agente: "Tag UUIDs whose threads are visible. An empty list shows all tags.") | `portable.thread_list.tags` | Popover de filtro |
| (só para o agente) | — | Favorite Tags | Tag UUIDs shown as quick-access dots in thread context menus, in display order. Null preserves the default color shortcuts; an empty list shows no favorite dots. | `portable.thread_list.favorite_tags` | — |
| (só para o agente) | — | Hidden Projects | Normalized Git remote keys hidden from the sidebar; local-only projects use local:<repository UUID>. | `portable.thread_list.hidden_projects` | — |
| (fora da janela) | `sidebar.history-archived`, `sidebar.history-project` | Archived History Only, History Project | "This control lives in the History view, not the Settings window." | `portable.thread_list.history_*` | — |

Os rótulos das opções vêm de um bloco de strings colado: `AgentResponseNextUserMessageBranchUncommittedOffOnly When AskedMaxDefaultCustomLastPromptedLastResponseManualAnyoneMe ProjectStateOwnerTag5102550All`. Os rótulos com mais de uma palavra, como "Last Prompted", "Next User Message" e "Full Width", podem aparecer com espaço na tela: o `Display` pode inserir. **Não confirmei o texto exato com espaço**, exceto "Last Prompted", que aparece separado em `Last PromptedCreation TimeSort Threads`.

### 4.4 LLM Providers (`models`)

Esta página é montada pelo `delta_app::llm_providers_settings_page`, não pelo registro genérico.

- **Account and Subscription** (`models.account`): a conta e o plano. Strings: "Account Connected", "Sign In", "Signing In…", "Copy Code", "Copy this one-time code, then continue in your browser.", "Open Browser", "Sign Out", "Show account details" (`ProviderAccountTooltip`).
- **Providers embutidos** (`native.model_providers`). Cada um mostra:
  - o campo de API key: "Enter an API key.", "API Key Configured", "Reset Key", "Resetting…", "Paste API key from environment variable";
  - "Import Existing Key", com "Use a key from your existing OpenCode login on this computer.";
  - "This provider has no environment variable to import.";
  - no Anthropic: "Use an API key scoped to a specific workspace, not …", "This API key requires a workspace. Select one.", "This API key is not scoped to a workspace", "Workspaces are loading…";
  - no Copilot: "GitHub Enterprise URL", "Saved with this account. Leave blank for github.com.";
  - no OpenRouter: "Allowed Providers", "Comma-separated slugs of the OpenRouter providers that can serve requests from Delta. Leave blank to use your OpenRouter account defaults."; e "Provider Order", "How OpenRouter prioritizes the providers that can serve a request.", com as opções Default e Highest throughput;
  - "Additional Models", "Enter an exact model ID from this provider's catalog." e "Enter a model ID.";
  - o link `Copy Provider Link` (`provider-settings-link`).
- **Custom Providers** (`native.custom_providers`):
  - presets Ollama, LM Studio, LiteLLM, xAI, Baseten, Mistral, DeepSeek, OpenCode e Z.ai (média para a lista);
  - "Edit Provider", "Remove Provider";
  - API Mode (`open_ai_chat_completions`, `open_ai_responses`, `anthropic`);
  - headers: "Header Name", "Header Value", "No headers configured", "Use {thread_id} in a header value to identify the requesting thread.";
  - placeholder "e.g. deepinfra, fireworks";
  - por modelo: "Prompt Caching", com **Automatic** ("Caching is handled by the provider. Delta sends top level cache control markers. Provider must support 1-hour cache lifetime."), **Explicit** ("Delta marks explicit conversation cache points with a 5 minute lifetime. Use for endpoints that don't support automatic caching.") e Disabled ("Delta sends no prompt-cache markers."); os checkboxes "Interleaved Reasoning" e "Parallel Tool Calls"; e "Remove Model".
- **Model Preferences** (`ModelPreferencesView`):
  - "Models Shown in Picker", com o estado All Shown, Some Hidden ou All Hidden;
  - "Choose which of this provider's models appear in the model picker.";
  - "Show all … models in the model picker";
  - **Fast model** ("Used for thread titles, search summaries, turn summaries, and review verdict summaries. On desktop, also used for Ask in the command palette and the welcome thread.");
  - regras por perfil ("Choose which model runs each subagent profile when a thread on this provider delegates work. Profiles without a choice here use their Subagents settings."), com as opções Parent Model, Global e Delta.
- **Agent Connections** (`agents.registry-agents`): os agentes ACP do registro. "Sign In to Claude Agent", "Use your Claude subscription directly in Delta.", "Refresh Account", "Turn on the integration to sign in.", "Other apps that use this login on this computer are signed out too.", "Integration is off. Turn it on to check your account on this computer."
- **Summarize Claude Agent and Other Agent Threads** (`agents.acp-models`), tag "privacy": "Let Delta write short summaries of replies and code reviews, and help you find these threads in search. This sends thread content to a model connected in LLM Providers and may add usage charges." Toggle, chave `portable.delta_models_on_acp_threads`.
- Quando não há modelo: "No model is available. Go to the settings to configure an LLM provider."

### 4.5 Runners (`cloud-runner`)

| id | Título | Texto | Chave | Controle |
|---|---|---|---|---|
| `cloud-runner.this-machine` | Run Turns on This Machine | Allow your other desktops and web clients to send turns here while Delta is connected. | `portable.local_machine_runners.<máquina>` | Toggle (`toggle-local-machine-runner`) |
| | Machine Name | This name appears in the runner picker on your other devices. | idem `.name` | Campo de texto |
| `cloud-runner.size` | Preferred Runner Size | The size selected in the runner menu for new Cloud Runners. | `portable.cloud_runner_size` | Dropdown: small ("Two CPUs, four GiB memory, and 15 GiB free disk after preparation."), medium ("Four CPUs, eight GiB memory, and 30 GiB…"), large ("Eight CPUs, sixteen GiB memory, and 50 GiB…") |
| `cloud-runner.environment` | Environment Variables | (agente: "Runner environment variables. Values are redacted on reads; set, unset, or import them by name.") | `native.runners.env` | Adicionar variável (`add-environment-variables`) |
| `cloud-runner.environment-import` | Import from Files | "Import Variables from File": Pull variables from a .env file into encrypted user settings. Values are never shown again. Cloud Runners read these settings. Older Cloud-managed variables are not imported, listed, or used. | idem | Botão |
| `cloud-runner.configured-variables` | Configured Variables | "No environment variables are configured." / "1 variable" | idem | Lista |

### 4.6 Thread (`thread`)

| Seção | id | Título | Descrição exata | Chave | Controle |
|---|---|---|---|---|---|
| Messages (média) | `thread.send-with-modifier` | Send With Modifier | Dinâmica: "Send with `Command+Enter`; use `Enter` for a newline." (macOS) ou "Send with `Ctrl+Enter`; use `Enter` for a newline." | `portable.send_message_with_modifier` | Toggle |
| | `thread.cursor-after-send` | Cursor After Send | Choose whether the cursor lands in the agent response or the next user message after sending. | `portable.cursor_after_send` | Dropdown: Agent Response ("Leaves the cursor at the beginning of the agent response."), Next User Message ("Moves the cursor to the trailing user composer.") |
| | `thread.collapse-tools` | Collapse All Tools | Also collapse file edits and single actions, including while the agent is working. Standard tool grouping remains on when this is off. Expand any summary to see details. | `portable.collapse_tool_activity` | Toggle |
| | `thread.collapse-images` | Image Display | Show message images collapsed, as uncropped thumbnails, or at full width. Individual images can still be folded. Images in tables and comments stay expanded. | `portable.thread_layout.image_display` | Dropdown: Collapsed, Thumbnail, Full Width |
| Compaction | `thread.compaction` | Default Compaction Method | Soft compaction instantly frees up context by trimming old tool results while keeping most user and agent messages. It needs no LLM call and matches provider compaction on answer quality. Provider compaction uses an LLM to summarize the thread. | `portable.default_compaction_method` | Dropdown: Soft, Provider |
| Rules | `thread.global-rules` | Personal AGENTS.md | Rules that apply to every thread on this machine. Delta re-reads the file at the start of each turn and places it before project rules; project rules win on conflict. | arquivo | Botões `Open in Zed`, `Edit with Delta`; estado vazio "No non-empty personal rules file found." |
| | `thread.cloud-instructions` | Cloud Runner Rules | "Agent rules for when using Cloud Runners. Saved to your Delta account." Na subpágina: "Set coding preferences, preferred tools, and test commands for Cloud Runner agents. These rules save automatically to your account and are used instead of your personal AGENTS.md." | `portable.cloud_instructions` | Subpágina com editor; botões `Edit Cloud Runner Rules`, `Copy Personal AGENTS.md`, `Dismiss for now`, `Don't ask again`; estados de sync |
| | `thread.prepare-script` | `.agents/prepare` | A fast repository script that configures every managed checkout Delta creates. | arquivo do repo | Botão `Create with Delta` |
| | `thread.agent-thread-creation` | Agent Thread Creation | Allow agents to create independent top-level conversations on desktop. Does not affect subagent delegation. | `portable.agent_thread_creation` | Toggle |
| | `thread.open-in-delta` | Open in Delta Links | Ask agents to add a link to the shared Delta thread when opening a pull request. | `portable.pull_request_thread_links` | Toggle (`true` *obs.*) |
| | `thread.maximum-terminal-timeout` | Maximum Terminal Timeout (ms) | Maximum runtime for each terminal or PowerShell tool invocation, locally and on Cloud Runners. Agents may request a shorter timeout. Zero means no global limit. Changes apply to new invocations. | `portable.maximum_terminal_timeout_ms` | Número |
| | `thread.terminal-sandbox` | Terminal Sandbox | Run agent terminal commands inside an OS sandbox, which limits what they can do according to the preset below. Applies to every Mac signed in to this account. | `native.sandbox.enabled`, `.preset`, `.writable_paths`, `.allowed_hosts` | Toggle e "Sandbox Preset" (dropdown `SandboxPreset`). Presets: (1) "Commands can read files, but can only write inside the thread's worktrees and its temporary and scratch directories, and have no network access."; (2) "…use the network, but can only write inside the thread's worktrees, its temporary and scratch directories, and common package caches."; (3) "…use the network, and write anywhere except Git hooks and configuration and Delta's own database and settings.". Só o nome "Restricted" foi visto; os outros não. "Always-Allowed Writes" e "Always-Allowed Hosts", com estado vazio "None yet. When you choose 'Always Allow'…"; "Web Search", com "Remove Web Search" |
| Sharing | `thread.default-visibility` | Default Visibility | Choose who can access new threads when they are uploaded. Your organization is the organization selected at that time. | `portable.default_thread_visibility` | Dropdown: Private, Your organization |

### 4.7 Subagents (`subagents`)

| id | Título | Descrição exata | Chave | Controle |
|---|---|---|---|---|
| `subagents.delegation` | Delegation | How readily agents hand work to subagents. Higher levels use more tokens and time. | `portable.subagent_delegation_level` | Dropdown: Off ("Agents never use subagents."), Only When Asked ("Agents use subagents only when you ask them to."), um nível automático ("Agents delegate whenever they think it helps."; o rótulo exato não foi achado) e Max |
| `subagents.max-agents-per-thread` | Max Agents Per Thread | Maximum subagents running simultaneously for one thread, excluding the parent agent. Set to zero to pause new subagent work. | `portable.subagent_concurrency.maximum_per_parent` | Número (4 *obs.*) |
| `subagents.max-agents-overall` | Max Agents Overall | Maximum subagents running simultaneously across this Delta process, excluding parent agents. Set to zero to pause new subagent work. | `portable.subagent_concurrency.maximum_total` | Número (8 *obs.*) |
| `subagents.model-overrides` | Allow Model Overrides | Allow the parent agent to choose a different model than the profile specifies. | `portable.subagent_defaults.allow_parent_model_override` | Toggle (`true` *obs.*) |
| `subagents.profiles` | Agent Profiles | (lista de perfis worker, scout, reviewer e custom; cada um com nome, descrição, modelo, "Thinking Effort", "Thinking Effort Inherited from Subagents", "Model Default", e os papéis "Code changes", "Research and exploration" e "Code review"; botão `Copy Profile Link`) | `portable.subagents.profiles` | Lista com subpágina por perfil (`delta://settings/subagents/profile/<id>`) |

### 4.8 MCP (`mcp`)

- `mcp.enabled` **Enable MCP Servers** (`mcp-enabled`): toggle na chave `portable.mcp_enabled`. Não achei a descrição da linha.
- Catálogo de presets com a busca "Search MCP servers": Notion, Linear, Figma, Cloudflare, Atlassian, Sentry, PostHog, Hugging Face, Todoist, Stripe, GitHub, GitLab, LaunchDarkly, Zapier, Vercel, Buildkite, Axiom, Mobbin, PlanetScale, Firecrawl, Supabase, Context7, DeepWiki e Neon (palavras de busca da página).
- **Add Custom Server** (`add-custom-mcp-server`): "Connect public remote HTTPS MCP servers using OAuth 2.1, a bearer token, or no authentication. Please reach out to let us know if the MCP server you're trying to use does not work".
  - Campos: "Server URL" (placeholder `https://example.com/mcp`); autenticação no dropdown `McpAuthenticationMode`; "Client ID"; "Client secret (optional)"; "Your OAuth app may require this redirect URI:" com `Copy Redirect URI`; "Bearer token (without the Bearer prefix)"; `Add Header`.
  - Textos de ajuda: "Header values are stored encrypted." e "Stored encrypted in your Delta account."
- `Reload Servers` (`reload-mcp-servers`).
- Estados:
  - "This server is already installed."
  - "This server provides no tools."
  - "When its status changes to "Connected", its tools are available to the agent on the next turn."
  - "Authorization received. Return to Delta."
  - "Couldn't complete MCP authorization."
- Tooltip da descrição de cada tool: `McpToolDescriptionTooltip`.

### 4.9 Skills (`skills`)

Página `delta_app::skills_settings::SkillsSettingsPage`. Palavras de busca: `agents agent skills capabilities custom instructions global instructions slash commands`.

- Seletor de escopo `SkillScope`, um dropdown entre as skills globais e as do projeto.
- **Global**: "Skills in ~/.agents/skills are available to every Delta thread and to other compatible agent tools on this machine." Estado vazio: "No global skills installed." Botão `Open Folder in Zed` (`open-skills-directory-in-zed`).
- **Projeto**: estado vazio "No project skills installed."; erro "This project's local checkout is unavailable."
- Carregando: "Loading skills…".
- Ações por skill: `Delete Skill` e `Open in Zed`.
- Origens mostradas: "From Delta" e "From your global skills".

### 4.10 Integrations (`integrations`)

- `integrations.github` **GitHub**:
  - `integrations.github-account-access` **GitHub Account Access**: "Authorizing Delta with your GitHub account lets Cloud Runners push commits and open pull requests as you in repositories where the Delta GitHub App is installed."
  - `integrations.github-organizations` **GitHub Organizations**: as instalações do app, com "Organization", "Selected repositories", "All repositories", "Suspended", "suspended on GitHub", "Unknown account" e "No repository access"; botão `Copy GitHub Link`.

Tudo isso fica no servidor; não há chave no documento.

### 4.11 Pane (`editor` no registro; `pane.*` nos ids)

O item de navegação se chama **Pane**, mas o registro rotula o grupo como `editor`, com as seções `Files` e `Changes`.

| Seção | id | Título | Descrição exata | Chave | Controle |
|---|---|---|---|---|---|
| Files | `pane.line-numbers` | Line Numbers | Show line numbers in file tabs by default. | `portable.file_pane.line_numbers` | Toggle (`true` *obs.*) |
| | `pane.soft-wrap` | Soft Wrap | Soft-wrap file tabs by default. This applies only to file tabs, not the Changes tab. | `portable.file_pane.soft_wrap` | Toggle (`false` *obs.*) |
| Changes | `pane.diff-base` | Default Diff Base | Choose which changes comparison new threads show by default. | `portable.default_diff_base` | Dropdown: Branch ("Compares the worktree against its default branch."), Uncommitted ("Compares the worktree against its current head commit."), Last Turn ("Compares the worktree against the state recorded for the last assistant turn.") |

### 4.12 Experimental (`experimental`, oculta sem flag)

| id | Título | Descrição exata | Chave |
|---|---|---|---|
| `experimental.chat-mode` | Chat Mode | Hides others' live drafts behind typing indicators, sends only your own drafts along with everyone's finished comments, decides whether the agent responds from mentions and comments, and limits submitted-message edits to their original authors. | `portable.chat_mode` |
| `experimental.note-tools` | Note Tools | Let agents leave, read, and remove notes on files: a kind and a short note attached to lines of code, shared with everyone who has access to the repository. | `portable.note_tools` |
| `experimental.roundtable` | Roundtable | Take turns in shared threads: … Has no effect while Chat Mode is on. | `portable.roundtable` |
| `experimental.resume-after-usage-limit` | Resume After Usage Limits Reset | When a ChatGPT or Claude subscription reaches its five-hour usage limit, resume the turn once the limit resets. Turns run on this device; resuming a Claude turn may repeat its last actions. | `portable.resume_after_usage_limit` |
| `experimental.unread-section` | Unread Section | Gathers unread threads into a sidebar section below Pinned. A thread returns to its usual place once you have opened it and moved on. | `native.unread_section` |
| `experimental.read-file-annotations` | Line Annotations in File Reads | Let agents ask which threads wrote the lines of a file they read, and which notes are on them, alongside the lines. | `portable.read_file_annotations` |

## 5. A página Keymap

### 5.1 Layout e estados

- O título é `Keymap` (id `keymap-settings-page`).
- O campo de busca `Search actions or keybindings` (`keyboard-shortcuts-search`) filtra pelo nome da ação e pelo atalho. Não confirmei se a busca casa também o contexto, nem se aceita digitar teclas como `cmd-k`.
- Os grupos são `Default` e `Customized` (`DefaultCustomized`); o screenshot só mostra `Default`. Um atalho mudado provavelmente sai de Default e vai para Customized (média).
- Cada linha (`ShortcutRow`, montada em `KeymapSettingsPage::refresh_shortcuts` a partir de `BindingEntry`, ordenada por `ShortcutRow::sort_by`) tem ação, contexto e atalho.
- Clicar numa linha chama `KeymapSettingsPage::render_shortcut_row` com o handler de click e, em seguida, `edit_binding`, que abre o `BindingEditor`. Pelo decompilado: `listener … ClickEvent … render_shortcut_row/_closure_5_` e `edit_binding/_closure_2_`.
- Estado vazio da busca: `No keybindings found`.
- Uma ação default sem atalho aparece como `Unassigned` (`ProviderAccountTooltip::Unassigned` fica no mesmo bloco de strings; média).

### 5.2 Editar um atalho (`BindingEditor` e `KeybindingRecorder`)

| Elemento | Texto exato | id |
|---|---|---|
| Título do editor | Customize Keybinding | `keybinding-editor` |
| Voltar | (ícone) | `keybinding-back` |
| Atalho atual | Current Keybinding | `keybinding-current` |
| Onde vale | Where It's Used | `keybinding-context` |
| Outros usos da tecla | (lista) | `keybinding-uses`, `keybinding-other-use` |
| Gravador | Record Keybinding / Stop Recording / Stop Recording (Escape ×3) | `keybinding-recorder`, `keybinding-toggle-recording` |
| Estado do gravador | Press keys to record / No keybinding recorded | — |
| Limpar | Clear Recorded Keybinding | `keybinding-clear` |
| Cancelar | Cancel | `keybinding-cancel` |
| Salvar | Save; com conflito, Save Anyway | `keybinding-save` |
| Voltar ao padrão | Reset to Default | `keybinding-reset`, `keymap-reset-issue` |
| Toast | Keybinding saved | `keybinding-saved-toast` |
| Rótulo de prefixo | Sequence prefix | — |

Avisos de conflito, exatos:

- `Conflicting keybindings`
- "The original keybinding may still invoke this action in overlapping contexts."
- "More-specific contexts take precedence. Saving does not change that priority."
- "More-specific contexts take precedence. Saving does not change that priority. Sequence prefixes can delay shorter keybindings."
- "These contexts may be active together. A binding in a more-specific context can run instead of this shortcut, even after saving."
- Para o agente: "Contexts may be active together. More-specific bindings can take precedence, even after saving."

A gravação usa `App::intercept_keystrokes`: o recorder captura cada tecla, inclusive as que já têm ação (`KeybindingRecorder::begin_recording`). Escape três vezes para a gravação, pelo rótulo "(Escape ×3)". Um atalho tem de 1 a 3 acordes (`settings-reference.md`, 2.19). O erro de tecla inválida é `InvalidKeystrokeError`.

**Persistência**: `native.keymap`, um mapa por SO para uma lista de `BindingOverride {binding: BindingId {action, context, action_input, slot}, keystrokes}`. "Only this desktop OS is changed." `Reset` volta ao padrão atual, que pode ser "sem atalho" (seção 2.19 da `settings-reference.md`; as strings `BindingId with 4 elements` e `BindingOverride with 2 elements` confirmam).

Pelas tools `keymap_search`, `keymap_check`, `keymap_set` e `keymap_reset`, o agente faz o mesmo que a tela: "Search before editing and copy a returned binding ID unchanged. Check proposed keys before setting them. Competing bindings require user acceptance and allow_conflicts=true."

### 5.3 Contextos que aparecem nos atalhos padrão

Os predicados extraídos do decompilado, com o rótulo da tela quando conhecido, são:

- sem contexto → `Anywhere`;
- `ThreadView` → Thread;
- `DeltaWindow` → Delta Window;
- `FileViewer` → File pane;
- `DiffView` → Diff View;
- `Editor6` → Text editor (média);
- `TextInput` → Text field;
- `ProjectPanel` → Project panel;
- `ChangesPanel` → Changes panel;
- `CommandPalette` → Command palette;
- `SettingsWindow` → Settings window;
- `AboutWindow` → About window;
- e ainda `InviteMembersModal`, `FeedbackModal > TextInput`, `SettingsView > NavigationMenu`, `SettingsView > SettingsContent`, `SettingsView > search`, `DeltaInspector`, `HistoryInspector`, `HighlightsPanel`, `PermissionCard`, `Inbox`, `SearchBar > TextInput`, `SubthreadPicker`, `SubagentTab`, `ProjectPicker`, `WorktreeMenuSidecar`, `TextInput && WorktreeBranchPicker`, `TextInput && GitWorktreePicker`, `TextInput && BranchBasePicker`, `ThreadView && !FileViewer`, `!FileViewer`, `DiffView && !CommentCursor`, `DiffView && CommentCursor`, `DiffView && FoldedCursor`, `DiffView && !FoldedCursor`, `ProjectPanel && !editing`, `Editor6 && MermaidNode`, `Editor6 && formatter_intercepted && editor_has_non_empty_selection`, `CommentCursor` e `menu`.

O contexto de 33 bytes que começa por `E` (o Ghidra só decodificou o primeiro caractere) é o que a tela mostra como "Text editor and not (Embedded i…". Provavelmente é `Editor6 && !(EmbeddedInput …)`; não confirmei.

### 5.4 Tabela inteira dos atalhos padrão

São 634 bindings, extraídas das 34 funções `register_*key_bindings` do decompilado (0.26.1), uma linha por binding, como na tela. Leia com as ressalvas da seção 1.2:

- **Nome na lista**: o nome da paleta quando ele existe no binário; senão, o nome da ação separado em palavras. Nas ações com argumento (como `ActivatePane` com direção), a tela acrescenta o argumento ("Activate Pane Down"); a tabela não faz isso.
- **Ação**: com `trama_app` trocado de volta por `delta`.
- **Contexto**: `—` quer dizer sem contexto (`Anywhere`); `?` quer dizer contexto montado em runtime ou não resolvido.
- **Atalho (macOS)**: no formato GPUI, com `secondary-` trocado por `cmd-`. Quando o código tem um `if` de plataforma, o valor com `cmd` fica aqui e o outro vai para a coluna "Variante".
- As linhas com `?` na ação são vtables anônimas que não consegui ligar a uma ação.
- **Linhas do screenshot 5 que a tabela não reproduz direito**: as 4 "Activate Pane Down/Left/Right/Up — File pane — ⌘⇧K ⌘↓/←/→/↑" vêm de `KeyBinding::load` no `pane::register_key_bindings`, com teclas montadas em runtime (linhas 5 a 14 da tabela). Para elas, vale o screenshot: `cmd-shift-k cmd-down`, `cmd-shift-k cmd-left`, `cmd-shift-k cmd-right` e `cmd-shift-k cmd-up`, no contexto `FileViewer`.
- O screenshot mostra "Add Comment" em "Diff View" e em "Text editor". O `editor_actions::register_comment_key_bindings` recebe o contexto do chamador; a tabela mostra `?`.

| # | Nome na lista | Ação | Contexto (predicado) | Rótulo do contexto | Atalho (macOS) | Glifos | Variante de outro SO / alternativa | Registrado em | Observação |
|---|---|---|---|---|---|---|---|---|---|
| 1 | ? | `?` | `—` | Anywhere | `?` | ? |  | `delta_common::frame_overlay::register_frame_overlay_key_bindings` | atalho não resolvido (&DAT_10a4d7a60); ação não resolvida (vtable anônima) |
| 2 | ? | `?` | `—` | Anywhere | `?` | ? |  | `delta_common::frame_overlay::register_frame_overlay_key_bindings` | atalho não resolvido (&DAT_10a4d7a70); ação não resolvida (vtable anônima) |
| 3 | ? | `?` | `—` | Anywhere | `?` | ? |  | `delta::native_thread_view::action` | atalho não resolvido (&DAT_1095c5380); ação não resolvida (vtable anônima) |
| 4 | ? | `?` | `—` | Anywhere | `ctrl-alt-cmd-f` | ^⌥⌘F |  | `delta::native_thread_view::action` | ação não resolvida (vtable anônima) |
| 5 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_8c0); ação não resolvida (vtable anônima) |
| 6 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_720); ação não resolvida (vtable anônima) |
| 7 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_650); ação não resolvida (vtable anônima) |
| 8 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_580); ação não resolvida (vtable anônima) |
| 9 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_4b0); ação não resolvida (vtable anônima) |
| 10 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_3e0); ação não resolvida (vtable anônima) |
| 11 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_3c8); ação não resolvida (vtable anônima) |
| 12 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_3b0); ação não resolvida (vtable anônima) |
| 13 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_398); ação não resolvida (vtable anônima) |
| 14 | ? | `?` | `?` |  | `?` | ? |  | `pane` | contexto montado em runtime ou não resolvido; atalho não resolvido (local_380); ação não resolvida (vtable anônima) |
| 15 | ? | `?` | `?` |  | `cmd-f` | ⌘F |  | `pane` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 16 | ? | `?` | `?` |  | `cmd-g` | ⌘G |  | `pane` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 17 | ? | `?` | `?` |  | `cmd-shift-g` | ⌘⇧G |  | `pane` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 18 | ? | `?` | `?` |  | `cmd-shift-l` | ⌘⇧L | `alt-l` | `delta::native_thread_view::action` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 19 | ?anon_207 | `?anon_207` | `?` |  | `cmd-alt-shift-n` | ⌥⌘⇧N |  | `delta::app` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 20 | ?anon_208 | `?anon_208` | `?` |  | `cmd-alt-n` | ⌥⌘N |  | `delta::app` | contexto montado em runtime ou não resolvido; ação não resolvida (vtable anônima) |
| 21 | ?anon_225 | `?anon_225` | `?` |  | `?` | ? |  | `delta::app` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_1091dd2e2); ação não resolvida (vtable anônima) |
| 22 | ?anon_35 | `?anon_35` | `—` | Anywhere | `cmd-alt-i` | ⌥⌘I |  | `inspector` | ação não resolvida (vtable anônima) |
| 23 | ?anon_35 | `?anon_35` | `—` | Anywhere | `ctrl-shift-i` | ^⇧I |  | `inspector` | ação não resolvida (vtable anônima) |
| 24 | ?anon_36 | `?anon_36` | `—` | Anywhere | `cmd-alt-l` | ⌥⌘L | `ctrl-alt-l / ctrl-shift-d / alt-shift-d` | `pane` | ação não resolvida (vtable anônima) |
| 25 | ?anon_378 | `?anon_378` | `—` | Anywhere | `cmd-,` | ⌘, |  | `delta::app` | ação não resolvida (vtable anônima) |
| 26 | ?anon_378 | `?anon_378` | `—` | Anywhere | `ctrl-,` | ^, |  | `delta::app` | ação não resolvida (vtable anônima); ramo Linux/Windows do código (if/else de plataforma) |
| 27 | ?anon_382 | `?anon_382` | `—` | Anywhere | `alt-cmd-shift-l` | ⌥⌘⇧L |  | `delta::app` | ação não resolvida (vtable anônima) |
| 28 | ?anon_382 | `?anon_382` | `—` | Anywhere | `ctrl-shift-l` | ^⇧L |  | `delta::app` | ação não resolvida (vtable anônima); ramo Linux/Windows do código (if/else de plataforma) |
| 29 | ?anon_406 | `?anon_406` | `—` | Anywhere | `cmd-shift-p` | ⌘⇧P |  | `delta::app` | ação não resolvida (vtable anônima) |
| 30 | ?anon_406 | `?anon_406` | `—` | Anywhere | `ctrl-shift-p` | ^⇧P |  | `delta::app` | ação não resolvida (vtable anônima); ramo Linux/Windows do código (if/else de plataforma) |
| 31 | ?anon_407 | `?anon_407` | `—` | Anywhere | `cmd-shift-j` | ⌘⇧J |  | `delta::app` | ação não resolvida (vtable anônima) |
| 32 | ?anon_407 | `?anon_407` | `—` | Anywhere | `ctrl-shift-j` | ^⇧J |  | `delta::app` | ação não resolvida (vtable anônima); ramo Linux/Windows do código (if/else de plataforma) |
| 33 | Activate Menu Left | `delta::titlebar::application_menu::ActivateMenuLeft` | `?` |  | `left` | ← |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 34 | Activate Menu Right | `delta::titlebar::application_menu::ActivateMenuRight` | `?` |  | `?` | ? |  | `delta::app` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_1091dd2f4) |
| 35 | Add Comment | `editor_actions::AddComment` | `?` |  | `cmd-alt-m` | ⌥⌘M |  | `editor_actions::register_comment_key_bindings` | contexto montado em runtime ou não resolvido |
| 36 | Add Comment | `editor_actions::AddComment` | `?` |  | `cmd-alt-m` | ⌥⌘M | `ctrl-shift-m` | `editor_actions::register_comment_key_bindings` | contexto montado em runtime ou não resolvido |
| 37 | Add Email Field | `delta::invite_members_modal::AddEmailField` | `InviteMembersModal` | Invite Members Modal | `cmd-shift-enter` | ⌘⇧↵ |  | `delta::invite_members_modal` |  |
| 38 | Add Email Field | `delta::invite_members_modal::AddEmailField` | `InviteMembersModal` | Invite Members Modal | `ctrl-shift-enter` | ^⇧↵ |  | `delta::invite_members_modal` |  |
| 39 | Add Project | `delta::OpenProject` | `?` |  | `cmd-o` | ⌘O |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 40 | Address Draft To Agent | `thread_view::action::AddressDraftToAgent` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho DAT_10a070135 = "?" (certeza alta, pelo screenshot 5) |
| 41 | Archive Thread | `delta::ArchiveThread` | `?` |  | `ctrl-w` | ^W |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 42 | Archive Thread | `delta::ArchiveThread` | `DeltaWindow` | Delta Window | `cmd-w` | ⌘W |  | `delta::app` |  |
| 43 | Backspace | `editor_actions::Backspace` | `?` |  | `backspace` | ⌫ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 44 | Backspace | `editor_actions::Backspace` | `?` |  | `ctrl-h` | ^H |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 45 | Backspace | `editor_actions::Backspace` | `?` |  | `shift-backspace` | ⇧⌫ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 46 | Backspace | `editor_actions::Backspace` | `DiffView` | Diff View | `backspace` | ⌫ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 47 | Backspace | `editor_actions::Backspace` | `DiffView` | Diff View | `ctrl-h` | ^H |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 48 | Backspace | `editor_actions::Backspace` | `DiffView` | Diff View | `shift-backspace` | ⇧⌫ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 49 | Backspace | `text_input::Backspace` | `TextInput` | Text field | `backspace` | ⌫ |  | `text_input` |  |
| 50 | Backspace | `text_input::Backspace` | `TextInput` | Text field | `ctrl-h` | ^H |  | `text_input` |  |
| 51 | Backspace | `text_input::Backspace` | `TextInput` | Text field | `shift-backspace` | ⇧⌫ |  | `text_input` |  |
| 52 | Backtab | `pane::Backtab` | `?` |  | `shift-tab` | ⇧⇥ |  | `pane` | contexto montado em runtime ou não resolvido |
| 53 | Cancel | `menu::Cancel` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3041) |
| 54 | Cancel | `menu::Cancel` | `?` |  | `escape` | ⎋ |  | `delta::app` | contexto montado em runtime ou não resolvido; atalho DAT_1091dd2c0 = "escape" (certeza média) |
| 55 | Cancel | `menu::Cancel` | `?` |  | `escape` | ⎋ |  | `delta::app` | contexto montado em runtime ou não resolvido; atalho DAT_1091dd2c0 = "escape" (certeza média) |
| 56 | Cancel | `menu::Cancel` | `?` |  | `escape` | ⎋ |  | `delta_settings_ui` | contexto montado em runtime ou não resolvido; atalho DAT_10a0ee999 = "escape" (certeza alta) |
| 57 | Cancel | `menu::Cancel` | `?` |  | `escape` | ⎋ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 58 | Cancel | `menu::Cancel` | `?` |  | `escape` | ⎋ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 59 | Cancel | `menu::Cancel` | `ChangesPanel` | Changes panel | `escape` | ⎋ |  | `changes_panel` |  |
| 60 | Cancel | `menu::Cancel` | `HighlightsPanel` | Highlights Panel | `escape` | ⎋ |  | `thread_view::highlights` |  |
| 61 | Cancel | `menu::Cancel` | `PermissionCard` | Permission Card | `escape` | ⎋ |  | `delta_common::permission_controls` |  |
| 62 | Cancel | `menu::Cancel` | `ProjectPanel && !editing` | Project Panel and not editing | `escape` | ⎋ |  | `project_panel` |  |
| 63 | Cancel | `menu::Cancel` | `SettingsView` | Settings View | `escape` | ⎋ |  | `delta_settings_ui` | contexto DAT_10a0ee9a4 = "SettingsView" (certeza alta); atalho DAT_10a0ee999 = "escape" (certeza alta) |
| 64 | Cancel | `text_input::Cancel` | `TextInput` | Text field | `escape` | ⎋ |  | `text_input` |  |
| 65 | Cancel | `menu::Cancel` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4336) |
| 66 | Cancel Comment | `editor_actions::CancelComment` | `?` |  | `escape` | ⎋ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 67 | Cancel Comment | `editor_actions::CancelComment` | `DiffView` | Diff View | `escape` | ⎋ |  | `pane` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 68 | Cancel Comment | `editor_actions::CancelComment` | `DiffView` | Diff View | `escape` | ⎋ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 69 | Cancel Generation | `thread_view::action::CancelGeneration` | `?` |  | `escape` | ⎋ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a070110 = "escape" (certeza média) |
| 70 | Cancel Generation | `thread_view::action::CancelGeneration` | `ThreadView` | Thread | `escape` | ⎋ |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho DAT_10a070110 = "escape" (certeza média) |
| 71 | Choose Permission Option | `delta_common::permission_controls::ChoosePermissionOption` | `?` |  | `ctrl-shift-x / alt-shift-x` | ^⇧X / ⌥⇧X |  | `delta_common::permission_controls` | contexto montado em runtime ou não resolvido |
| 72 | Clear Selected Row | `inspector::ClearSelectedRow` | `DeltaInspector` | Delta Inspector | `escape` | ⎋ |  | `inspector` |  |
| 73 | Close | `inspector::Close` | `DeltaInspector` | Delta Inspector | `cmd-w` | ⌘W |  | `inspector` |  |
| 74 | Close | `inspector::Close` | `DeltaInspector` | Delta Inspector | `ctrl-w` | ^W |  | `inspector` |  |
| 75 | Close | `delta::history_inspector::Close` | `HistoryInspector` | History Inspector | `?` | ? |  | `delta::history_inspector` | atalho não resolvido (&_anon_cc3c2c8c59913e6ee169375a7fdb25a3_2170) |
| 76 | Close | `delta::history_inspector::Close` | `HistoryInspector` | History Inspector | `?` | ? |  | `delta::history_inspector` | atalho não resolvido (&_anon_cc3c2c8c59913e6ee169375a7fdb25a3_2171) |
| 77 | Close File | `pane::CloseFile` | `FileViewer` | File pane | `cmd-w` | ⌘W | `ctrl-w` | `delta::app` |  |
| 78 | Close Note | `editor_actions::CloseNote` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_dcf5682846ce86e8e99a0710f05951ca_268) |
| 79 | Close Note | `editor_actions::CloseNote` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar7) |
| 80 | Close Other Tabs | `pane::CloseOtherTabs` | `FileViewer` | File pane | `alt-cmd-t / cmd-;` | ⌥⌘T / ⌘; | `ctrl-shift-x / ctrl-alt-t` | `pane` |  |
| 81 | Close Right Sidebar | `delta_common::window_chrome::CloseRightSidebar` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a06ff45) |
| 82 | Close Window | `delta::CloseWindow` | `AboutWindow` | About window | `?` | ? |  | `delta::about` | atalho não resolvido (&_anon_cc3c2c8c59913e6ee169375a7fdb25a3_2170) |
| 83 | Close Window | `delta::CloseWindow` | `AboutWindow` | About window | `escape` | ⎋ |  | `delta::about` | literal "esca" com tamanho 6 no decompilado = "escape" |
| 84 | Close Window | `delta::CloseWindow` | `SettingsWindow` | Settings window | `cmd-w` | ⌘W |  | `delta::app` |  |
| 85 | Close Window | `delta::CloseWindow` | `SettingsWindow` | Settings window | `ctrl-w` | ^W |  | `delta::app` |  |
| 86 | Close Window | `delta::CloseWindow` | `SettingsWindow` | Settings window | `escape` | ⎋ |  | `delta::settings_window` | literal "esca" com tamanho 6 no decompilado = "escape" |
| 87 | Collapse All Entries | `project_panel::CollapseAllEntries` | `ProjectPanel && !editing` | Project Panel and not editing | `alt-cmd-left / cmd-alt-c / cmd-alt-w` | ⌥⌘← / ⌥⌘C / ⌥⌘W | `ctrl-shift-b / ctrl-shift-y / ctrl-shift-x` | `project_panel` |  |
| 88 | Collapse All Entries | `project_panel::CollapseAllEntries` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-alt-w` | ^⌥W |  | `project_panel` |  |
| 89 | Collapse Nav Entry | `delta_settings_ui::CollapseNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `left` | ← |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta) |
| 90 | Collapse Selected Entry | `changes_panel::CollapseSelectedEntry` | `ChangesPanel` | Changes panel | `left` | ← |  | `changes_panel` |  |
| 91 | Collapse Selected Entry | `project_panel::CollapseSelectedEntry` | `ProjectPanel && !editing` | Project Panel and not editing | `left` | ← |  | `project_panel` |  |
| 92 | Collapse Selected Entry And Children | `project_panel::CollapseSelectedEntryAndChildren` | `ProjectPanel && !editing` | Project Panel and not editing | `alt-cmd-left` | ⌥⌘← | `ctrl-shift-b` | `project_panel` |  |
| 93 | Confirm | `menu::Confirm` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3040) |
| 94 | Confirm | `menu::Confirm` | `?` |  | `?` | ? |  | `delta_common::elicitation_form` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a49ab8d) |
| 95 | Confirm | `menu::Confirm` | `?` |  | `enter` | ↵ |  | `delta::app` | contexto montado em runtime ou não resolvido; atalho DAT_1091dd2d4 = "enter" (certeza média) |
| 96 | Confirm | `menu::Confirm` | `?` |  | `enter` | ↵ |  | `delta_settings_ui` | contexto montado em runtime ou não resolvido; atalho DAT_10a0ee99f = "enter" (certeza alta) |
| 97 | Confirm | `menu::Confirm` | `PermissionCard` | Permission Card | `enter` | ↵ |  | `delta_common::permission_controls` |  |
| 98 | Confirm | `menu::Confirm` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4331) |
| 99 | Copy | `editor_actions::Copy` | `?` |  | `cmd-c` | ⌘C |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 100 | Copy | `editor_actions::Copy` | `?` |  | `ctrl-insert` | ^insert |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 101 | Copy | `editor_actions::Copy` | `?` |  | `ctrl-shift-c` | ^⇧C |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 102 | Copy | `editor_actions::Copy` | `Editor6 && formatter_intercepted && editor_has_non_empty_selection` | Editor6 and formatter_intercepted and editor_has_non_empty_selection | `ctrl-c` | ^C |  | `editor6` |  |
| 103 | Copy | `text_input::Copy` | `TextInput` | Text field | `cmd-c` | ⌘C |  | `text_input` |  |
| 104 | Copy | `text_input::Copy` | `TextInput` | Text field | `ctrl-c` | ^C |  | `text_input` |  |
| 105 | Copy | `text_input::Copy` | `TextInput` | Text field | `ctrl-shift-c` | ^⇧C |  | `text_input` |  |
| 106 | Copy Link To Location | `editor6::CopyLinkToLocation` | `?` |  | `cmd-alt-l` | ⌥⌘L | `ctrl-alt-l` | `pane` | contexto montado em runtime ou não resolvido |
| 107 | Copy Link To Location | `diff_view::CopyLinkToLocation` | `DiffView` | Diff View | `cmd-alt-l` | ⌥⌘L |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 108 | Copy Path | `project_panel::CopyPath` | `ProjectPanel && !editing` | Project Panel and not editing | `alt-cmd-left / cmd-alt-c` | ⌥⌘← / ⌥⌘C | `ctrl-shift-b / ctrl-shift-y` | `project_panel` |  |
| 109 | Copy Path | `project_panel::CopyPath` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-alt-c` | ^⌥C |  | `project_panel` |  |
| 110 | Copy Relative Path | `project_panel::CopyRelativePath` | `ProjectPanel && !editing` | Project Panel and not editing | `?` | ? |  | `project_panel` | atalho não resolvido (&DAT_109faed10) |
| 111 | Copy Relative Path | `project_panel::CopyRelativePath` | `ProjectPanel && !editing` | Project Panel and not editing | `cmd-alt-shift-c` | ⌥⌘⇧C |  | `project_panel` |  |
| 112 | Copy Share Link | `thread_view::action::CopyShareLink` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070194) |
| 113 | Copy Share Link | `thread_view::action::CopyShareLink` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070175) |
| 114 | Copy Thread Content | `thread_view::action::CopyThreadContent` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar10) |
| 115 | Copy Thread Content | `thread_view::action::CopyThreadContent` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a07016b) |
| 116 | Copy Value | `inspector::CopyValue` | `DeltaInspector` | Delta Inspector | `cmd-c` | ⌘C |  | `inspector` |  |
| 117 | Copy Value | `inspector::CopyValue` | `DeltaInspector` | Delta Inspector | `ctrl-c` | ^C |  | `inspector` |  |
| 118 | Create Inline Terminal | `thread_view::action::OpenInteractiveShell` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a07012e) |
| 119 | Create Review Thread | `thread_view::action::StartReview` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar11) |
| 120 | Cut | `editor_actions::Cut` | `?` |  | `cmd-x` | ⌘X |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 121 | Cut | `editor_actions::Cut` | `?` |  | `shift-delete` | ⇧⌦ |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 122 | Cut | `text_input::Cut` | `TextInput` | Text field | `cmd-x` | ⌘X |  | `text_input` |  |
| 123 | Cut | `text_input::Cut` | `TextInput` | Text field | `ctrl-x` | ^X |  | `text_input` |  |
| 124 | Cycle Cursor Position | `editor6::CycleCursorPosition` | `?` |  | `ctrl-l` | ^L |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 125 | Cycle Cursor Position | `editor6::CycleCursorPosition` | `Editor6` | Text editor | `cmd-alt-z cmd-alt-z` | ⌥⌘Z ⌥⌘Z |  | `editor6` |  |
| 126 | Cycle Cursor Position | `editor6::CycleCursorPosition` | `Editor6` | Text editor | `cmd-alt-z z` | ⌥⌘Z Z |  | `editor6` |  |
| 127 | Cycle Diff Base | `pane::CycleDiffBase` | `DiffView` | Diff View | `?` | ? |  | `delta::app` | contexto DAT_109580cb8 = "DiffView" (certeza alta); atalho não resolvido (&DAT_1091dd2db) |
| 128 | Cycle Favorite Models | `thread_view::action::CycleFavoriteModels` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070062) |
| 129 | Cycle Favorite Models | `thread_view::action::CycleFavoriteModels` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_1095c5380) |
| 130 | Cycle Thinking Effort | `delta_common::thread_view::thinking_selector::CycleThinkingEffort` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a06ffde) |
| 131 | Cycle Thinking Effort | `delta_common::thread_view::thinking_selector::CycleThinkingEffort` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a06ffde) |
| 132 | Cycle Thinking Effort | `delta_common::thread_view::thinking_selector::CycleThinkingEffort` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a06ffde) |
| 133 | Decrease Font Size | `buffer_font_size::DecreaseFontSize` | `DiffView` | Diff View | `cmd--cmd-0` | ⌘⌘-0 | `ctrl--` | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 134 | Decrease Font Size | `buffer_font_size::DecreaseFontSize` | `Editor6` | Text editor | `cmd--` | ⌘- |  | `editor6` |  |
| 135 | Delete | `editor_actions::Delete` | `?` |  | `ctrl-d` | ^D |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 136 | Delete | `editor_actions::Delete` | `?` |  | `delete` | ⌦ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 137 | Delete | `editor_actions::Delete` | `?` |  | `shift-delete` | ⇧⌦ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 138 | Delete | `editor_actions::Delete` | `DiffView` | Diff View | `ctrl-d` | ^D |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 139 | Delete | `editor_actions::Delete` | `DiffView` | Diff View | `delete` | ⌦ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 140 | Delete | `editor_actions::Delete` | `DiffView` | Diff View | `shift-delete` | ⇧⌦ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 141 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `backspace` | ⌫ |  | `project_panel` |  |
| 142 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `cmd-alt-backspace` | ⌥⌘⌫ |  | `project_panel` |  |
| 143 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `cmd-backspace` | ⌘⌫ |  | `project_panel` |  |
| 144 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `cmd-delete` | ⌘⌦ |  | `project_panel` |  |
| 145 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-backspace` | ^⌫ |  | `project_panel` |  |
| 146 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-delete` | ^⌦ |  | `project_panel` |  |
| 147 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `delete` | ⌦ |  | `project_panel` |  |
| 148 | Delete | `project_panel::Delete` | `ProjectPanel && !editing` | Project Panel and not editing | `shift-delete` | ⇧⌦ |  | `project_panel` |  |
| 149 | Delete | `text_input::Delete` | `TextInput` | Text field | `ctrl-d` | ^D |  | `text_input` |  |
| 150 | Delete | `text_input::Delete` | `TextInput` | Text field | `delete` | ⌦ |  | `text_input` |  |
| 151 | Delete | `text_input::Delete` | `TextInput` | Text field | `shift-delete` | ⇧⌦ |  | `text_input` |  |
| 152 | Delete To Line End | `text_input::DeleteToLineEnd` | `TextInput` | Text field | `cmd-delete` | ⌘⌦ |  | `text_input` |  |
| 153 | Delete To Line End | `text_input::DeleteToLineEnd` | `TextInput` | Text field | `shift-ctrl-delete` | ^⇧⌦ |  | `text_input` |  |
| 154 | Delete To Line Start | `editor_actions::DeleteToLineStart` | `?` |  | `cmd-backspace` | ⌘⌫ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 155 | Delete To Line Start | `editor_actions::DeleteToLineStart` | `DiffView` | Diff View | `cmd-backspace` | ⌘⌫ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 156 | Delete To Line Start | `editor_actions::DeleteToLineStart` | `DiffView` | Diff View | `shift-ctrl-backspace` | ^⇧⌫ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 157 | Delete To Line Start | `text_input::DeleteToLineStart` | `TextInput` | Text field | `cmd-backspace` | ⌘⌫ |  | `text_input` |  |
| 158 | Delete To Line Start | `text_input::DeleteToLineStart` | `TextInput` | Text field | `shift-ctrl-backspace` | ^⇧⌫ |  | `text_input` |  |
| 159 | Delete To Next Subword End | `editor_actions::DeleteToNextSubwordEnd` | `?` |  | `ctrl-alt-d` | ^⌥D |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 160 | Delete To Previous Subword Start | `editor_actions::DeleteToPreviousSubwordStart` | `?` |  | `ctrl-alt-h` | ^⌥H |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 161 | Delete To Word End | `text_input::DeleteToWordEnd` | `TextInput` | Text field | `alt-delete` | ⌥⌦ |  | `text_input` |  |
| 162 | Delete To Word End | `text_input::DeleteToWordEnd` | `TextInput` | Text field | `ctrl-delete` | ^⌦ |  | `text_input` |  |
| 163 | Delete To Word Start | `text_input::DeleteToWordStart` | `TextInput` | Text field | `alt-backspace` | ⌥⌫ |  | `text_input` |  |
| 164 | Delete To Word Start | `text_input::DeleteToWordStart` | `TextInput` | Text field | `ctrl-backspace` | ^⌫ |  | `text_input` |  |
| 165 | Delete To Word Start | `text_input::DeleteToWordStart` | `TextInput` | Text field | `ctrl-w` | ^W |  | `text_input` |  |
| 166 | Delete Word Left | `editor_actions::DeleteWordLeft` | `?` |  | `alt-backspace` | ⌥⌫ |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 167 | Delete Word Left | `editor_actions::DeleteWordLeft` | `?` |  | `alt-h` | ⌥H |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 168 | Delete Word Left | `editor_actions::DeleteWordLeft` | `?` |  | `ctrl-backspace` | ^⌫ |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 169 | Delete Word Left | `editor_actions::DeleteWordLeft` | `?` |  | `ctrl-w` | ^W |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 170 | Delete Word Right | `editor_actions::DeleteWordRight>(auStack_520,"alt-delete",10,param_2,param_3) ; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::DeleteWordRight` | `?` |  | `alt-d` | ⌥D |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 171 | Delete Word Right | `editor_actions::DeleteWordRight` | `?` |  | `ctrl-delete` | ^⌦ |  | `editor_actions::register_word_deletion_key_bindings` | contexto montado em runtime ou não resolvido |
| 172 | Dismiss | `delta::feedback_modal::Dismiss` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2328) |
| 173 | Dismiss | `delta::invite_members_modal::Dismiss` | `InviteMembersModal` | Invite Members Modal | `escape` | ⎋ |  | `delta::invite_members_modal` |  |
| 174 | Dismiss Sign In | `delta::agent_sign_in::DismissSignIn` | `?` |  | `?` | ? |  | `delta::agent_sign_in` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2328) |
| 175 | Exit Mermaid Diagram | `markdown::ExitMermaidDiagram` | `?` |  | `escape` | ⎋ |  | `editor6` | contexto montado em runtime ou não resolvido |
| 176 | Expand Excerpts | `diff_view::ExpandExcerpts` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `shift-enter` | ⇧↵ |  | `diff_view` |  |
| 177 | Expand Nav Entry | `delta_settings_ui::ExpandNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `right` | → |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9df = "right" (certeza alta) |
| 178 | Expand Selected Entry | `changes_panel::ExpandSelectedEntry` | `ChangesPanel` | Changes panel | `right` | → |  | `changes_panel` |  |
| 179 | Expand Selected Entry | `project_panel::ExpandSelectedEntry` | `ProjectPanel && !editing` | Project Panel and not editing | `right` | → |  | `project_panel` |  |
| 180 | Find | `editor_search_bar::Find` | `Editor6 \| Editor6 && !formatter_intercepted` | Editor6 \| Editor6 and not formatter_intercepted | `cmd-f` | ⌘F |  | `editor_search_bar` |  |
| 181 | Find Next | `editor_search_bar::FindNext` | `Editor6 \| Editor6 && !formatter_intercepted` | Editor6 \| Editor6 and not formatter_intercepted | `cmd-g` | ⌘G |  | `editor_search_bar` |  |
| 182 | Find Next | `editor_search_bar::FindNext` | `SearchBar > TextInput` | Search Bar > Text Input | `cmd-g` | ⌘G |  | `editor_search_bar` |  |
| 183 | Find Next | `editor_search_bar::FindNext` | `SearchBar > TextInput` | Search Bar > Text Input | `enter` | ↵ |  | `editor_search_bar` |  |
| 184 | Find Previous | `editor_search_bar::FindPrevious` | `Editor6 \| Editor6 && !formatter_intercepted` | Editor6 \| Editor6 and not formatter_intercepted | `cmd-shift-g` | ⌘⇧G |  | `editor_search_bar` |  |
| 185 | Find Previous | `editor_search_bar::FindPrevious` | `SearchBar > TextInput` | Search Bar > Text Input | `cmd-shift-g` | ⌘⇧G |  | `editor_search_bar` |  |
| 186 | Find Previous | `editor_search_bar::FindPrevious` | `SearchBar > TextInput` | Search Bar > Text Input | `shift-enter` | ⇧↵ |  | `editor_search_bar` |  |
| 187 | Focus First Nav Entry | `delta_settings_ui::FocusFirstNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `home` | Home |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_109f6282c = "home" (certeza média) |
| 188 | Focus Last Nav Entry | `delta_settings_ui::FocusLastNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `end` | End |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9ea = "end" (certeza alta) |
| 189 | Focus Next Field | `delta::feedback_modal::FocusNextField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2558) |
| 190 | Focus Next Field | `delta::feedback_modal::FocusNextField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2558) |
| 191 | Focus Next Field | `delta::feedback_modal::FocusNextField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2558) |
| 192 | Focus Next Field | `delta::invite_members_modal::FocusNextField` | `InviteMembersModal > TextInput` | Invite Members Modal > Text Input | `tab` | ⇥ |  | `delta::invite_members_modal` |  |
| 193 | Focus Next Nav Entry | `delta_settings_ui::FocusNextNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `?` | ? |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho não resolvido (&DAT_109f62828) |
| 194 | Focus Next Nav Entry | `delta_settings_ui::FocusNextNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `tab` | ⇥ |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9b0 = "tab" (certeza alta) |
| 195 | Focus Next Nav Entry | `delta_settings_ui::FocusNextNavEntry` | `SettingsView > search` | Settings View > search | `?` | ? |  | `delta_settings_ui` | contexto DAT_10a0ee9ca = "SettingsView > search" (certeza alta); atalho não resolvido (&DAT_109f62828) |
| 196 | Focus Next Nav Entry | `delta_settings_ui::FocusNextNavEntry` | `SettingsView > search` | Settings View > search | `tab` | ⇥ |  | `delta_settings_ui` | contexto DAT_10a0ee9ca = "SettingsView > search" (certeza alta); atalho DAT_10a0ee9b0 = "tab" (certeza alta) |
| 197 | Focus Next Pane | `inspector::FocusNextPane` | `DeltaInspector` | Delta Inspector | `tab` | ⇥ |  | `inspector` |  |
| 198 | Focus Next Root Nav Entry | `delta_settings_ui::FocusNextRootNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `pagedown` | PgDn |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_109f62830 = "pagedown" (certeza média) |
| 199 | Focus Permission Request | `delta_common::permission_controls::FocusPermissionRequest` | `ThreadView` | Thread | `ctrl-shift-x / alt-shift-x` | ^⇧X / ⌥⇧X |  | `delta_common::permission_controls` |  |
| 200 | Focus Previous Field | `delta::feedback_modal::FocusPreviousField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2559) |
| 201 | Focus Previous Field | `delta::feedback_modal::FocusPreviousField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2559) |
| 202 | Focus Previous Field | `delta::feedback_modal::FocusPreviousField` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2559) |
| 203 | Focus Previous Field | `delta::invite_members_modal::FocusPreviousField` | `InviteMembersModal > TextInput` | Invite Members Modal > Text Input | `shift-tab` | ⇧⇥ |  | `delta::invite_members_modal` |  |
| 204 | Focus Previous Nav Entry | `delta_settings_ui::FocusPreviousNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `shift-tab` | ⇧⇥ |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9b9 = "shift-tab" (certeza alta) |
| 205 | Focus Previous Nav Entry | `delta_settings_ui::FocusPreviousNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `up` | ↑ |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9c2 = "up" (certeza alta) |
| 206 | Focus Previous Root Nav Entry | `delta_settings_ui::FocusPreviousRootNavEntry` | `SettingsView > NavigationMenu` | Settings View > Navigation Menu | `pageup` | PgUp |  | `delta_settings_ui` | contexto DAT_10a0ee97c = "SettingsView > NavigationMenu" (certeza alta); atalho DAT_10a0ee9e4 = "pageup" (certeza alta) |
| 207 | Focus Thread Editor | `delta::FocusThreadEditor` | `?` |  | `cmd-1` | ⌘1 |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 208 | Go to File | `pane::ToggleFileFinder` | `—` | Anywhere | `cmd-p` | ⌘P |  | `delta::app` |  |
| 209 | Go to File | `pane::ToggleFileFinder` | `?` |  | `ctrl-p` | ^P |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 210 | Go to Thread | `delta::ToggleThreadFinder` | `—` | Anywhere | `cmd-t` | ⌘T |  | `delta::app` |  |
| 211 | Go to Thread | `delta::ToggleThreadFinder` | `?` |  | `ctrl-t` | ^T |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 212 | Hide | `delta::Hide` | `—` | Anywhere | `cmd-h` | ⌘H |  | `delta::app` |  |
| 213 | Hide Others | `delta::HideOthers` | `—` | Anywhere | `alt-cmd-h` | ⌥⌘H |  | `delta::app` |  |
| 214 | Highlight Selection With Note | `thread_view::action::HighlightSelectionWithNote` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar10) |
| 215 | Increase Font Size | `buffer_font_size::IncreaseFontSize` | `DiffView` | Diff View | `cmd-+cmd--cmd-0` | ⌘⌘+cmd--0 | `ctrl-+` | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 216 | Increase Font Size | `buffer_font_size::IncreaseFontSize` | `DiffView` | Diff View | `cmd-= / cmd-+cmd--cmd-0` | ⌘= / ⌘⌘+cmd--0 | `ctrl-=` | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 217 | Increase Font Size | `buffer_font_size::IncreaseFontSize` | `Editor6` | Text editor | `cmd-+` | ⌘+ |  | `editor6` |  |
| 218 | Increase Font Size | `buffer_font_size::IncreaseFontSize` | `Editor6` | Text editor | `cmd-=` | ⌘= |  | `editor6` |  |
| 219 | Indent List Item | `editor6::IndentListItem` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 220 | Indent List Item | `editor6::IndentListItem` | `?` |  | `tab` | ⇥ |  | `pane` | contexto montado em runtime ou não resolvido |
| 221 | Indent Message | `thread_view::action::IndentMessage` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 222 | Insert Tab | `pane::InsertTab` | `?` |  | `tab` | ⇥ |  | `pane` | contexto montado em runtime ou não resolvido |
| 223 | Manage Tags | `delta::ManageTags` | `?` |  | `?` | ? |  | `delta::tag_picker` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2538) |
| 224 | Mark All Inbox Notifications Read | `delta_common::inbox::MarkAllInboxNotificationsRead` | `Inbox` | Inbox | `cmd-shift-r` | ⌘⇧R |  | `delta::app` |  |
| 225 | Mark All Inbox Notifications Read | `delta_common::inbox::MarkAllInboxNotificationsRead` | `Inbox` | Inbox | `ctrl-shift-r` | ^⇧R |  | `delta::app` |  |
| 226 | Mention Picker Cancel | `thread_view::action::MentionPickerCancel` | `?` |  | `escape` | ⎋ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a070110 = "escape" (certeza média) |
| 227 | Mention Picker Confirm | `thread_view::action::MentionPickerConfirm` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_dcf5682846ce86e8e99a0710f05951ca_268) |
| 228 | Mention Picker Confirm | `thread_view::action::MentionPickerConfirm` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 229 | Mention Picker Confirm | `thread_view::action::MentionPickerConfirm` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 230 | Mention Picker Confirm And Send | `thread_view::action::MentionPickerConfirmAndSend` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar7) |
| 231 | Mention Picker Dismiss On Nav | `thread_view::action::MentionPickerDismissOnNav` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a0701db) |
| 232 | Mention Picker Dismiss On Nav | `thread_view::action::MentionPickerDismissOnNav` | `?` |  | `left` | ← |  | `thread_view::action` | contexto montado em runtime ou não resolvido |
| 233 | Mention Picker Invoke | `thread_view::action::MentionPickerInvoke` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a0701f8) |
| 234 | Mention Picker Next | `thread_view::action::MentionPickerNext` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_109f62828) |
| 235 | Mention Picker Next | `thread_view::action::MentionPickerNext` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a0701d5) |
| 236 | Mention Picker Prev | `thread_view::action::MentionPickerPrev` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a0701cf) |
| 237 | Mention Picker Prev | `thread_view::action::MentionPickerPrev` | `?` |  | `up` | ↑ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a0701cd = "up" (certeza média) |
| 238 | Move Down | `text_input::MoveDown` | `?` |  | `?` | ? |  | `text_input` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_109f62828) |
| 239 | Move Down | `editor_actions::MoveDown` | `?` |  | `?` | ? |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho não resolvido (&DAT_109f62828) |
| 240 | Move Down | `editor_actions::MoveDown` | `?` |  | `ctrl-n` | ^N |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 241 | Move Down | `editor_actions::MoveDown` | `DiffView` | Diff View | `?` | ? |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta); atalho não resolvido (&DAT_109f62828) |
| 242 | Move Down | `editor_actions::MoveDown` | `DiffView` | Diff View | `ctrl-n` | ^N |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 243 | Move Left | `editor_actions::MoveLeft` | `?` |  | `ctrl-b` | ^B |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 244 | Move Left | `editor_actions::MoveLeft` | `?` |  | `left` | ← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 245 | Move Left | `editor_actions::MoveLeft` | `DiffView` | Diff View | `ctrl-b` | ^B |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 246 | Move Left | `editor_actions::MoveLeft` | `DiffView` | Diff View | `left` | ← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 247 | Move Left | `text_input::MoveLeft` | `TextInput` | Text field | `left` | ← |  | `text_input` |  |
| 248 | Move Page Down | `editor_actions::MovePageDown` | `?` |  | `pagedown` | PgDn |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho DAT_109f62830 = "pagedown" (certeza média) |
| 249 | Move Page Down | `editor_actions::MovePageDown` | `DiffView` | Diff View | `pagedown` | PgDn |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta); atalho DAT_109f62830 = "pagedown" (certeza média) |
| 250 | Move Page Up | `editor_actions::MovePageUp` | `?` |  | `pageup` | PgUp |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 251 | Move Page Up | `editor_actions::MovePageUp` | `DiffView` | Diff View | `pageup` | PgUp |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 252 | Move Right | `editor_actions::MoveRight` | `?` |  | `ctrl-f` | ^F |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 253 | Move Right | `editor_actions::MoveRight` | `?` |  | `right` | → |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 254 | Move Right | `editor_actions::MoveRight` | `DiffView` | Diff View | `ctrl-f` | ^F |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 255 | Move Right | `editor_actions::MoveRight` | `DiffView` | Diff View | `right` | → |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 256 | Move Right | `text_input::MoveRight` | `TextInput` | Text field | `right` | → |  | `text_input` |  |
| 257 | Move To Document End | `editor_actions::MoveToDocumentEnd` | `?` |  | `cmd-down` | ⌘↓ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 258 | Move To Document End | `editor_actions::MoveToDocumentEnd` | `?` |  | `ctrl-end` | ^End |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 259 | Move To Document End | `editor_actions::MoveToDocumentEnd` | `DiffView` | Diff View | `cmd-down` | ⌘↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 260 | Move To Document End | `editor_actions::MoveToDocumentEnd` | `DiffView` | Diff View | `ctrl-end` | ^End |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 261 | Move To Document Start | `editor_actions::MoveToDocumentStart` | `?` |  | `cmd-up` | ⌘↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 262 | Move To Document Start | `editor_actions::MoveToDocumentStart` | `?` |  | `ctrl-home` | ^Home |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 263 | Move To Document Start | `editor_actions::MoveToLineEnd>(&local_b88,"cmd-right",9,&DAT_109580cb8,8) ; local_b88 = 0x100000001; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::MoveToDocumentStart` | `DiffView` | Diff View | `cmd-up` | ⌘↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 264 | Move To Document Start | `editor_actions::MoveToDocumentStart` | `DiffView` | Diff View | `ctrl-home` | ^Home |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 265 | Move To End | `text_input::MoveToEnd` | `TextInput` | Text field | `cmd-right` | ⌘→ |  | `text_input` |  |
| 266 | Move To End | `text_input::MoveToEnd` | `TextInput` | Text field | `ctrl-e` | ^E |  | `text_input` |  |
| 267 | Move To End | `text_input::MoveToEnd` | `TextInput` | Text field | `end` | End |  | `text_input` |  |
| 268 | Move To Line End | `editor_actions::MoveToLineEnd` | `?` |  | `cmd-right` | ⌘→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 269 | Move To Line End | `editor_actions::MoveToLineEnd` | `?` |  | `ctrl-e` | ^E |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 270 | Move To Line End | `editor_actions::MoveToLineEnd` | `?` |  | `end` | End |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 271 | Move To Line End | `editor_actions::MoveToLineEnd` | `DiffView` | Diff View | `ctrl-e` | ^E |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 272 | Move To Line End | `editor_actions::MoveToLineStart>(&local_3580,&DAT_109f6282c,4,&DAT_109580cb8,8) ; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::MoveToLineEnd` | `DiffView` | Diff View | `end` | End |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 273 | Move To Line Start | `editor_actions::MoveToLineStart` | `?` |  | `cmd-left` | ⌘← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 274 | Move To Line Start | `editor_actions::MoveToLineStart` | `?` |  | `ctrl-a` | ^A |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 275 | Move To Line Start | `editor_actions::MoveToLineStart` | `?` |  | `home` | Home |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho DAT_109f6282c = "home" (certeza média) |
| 276 | Move To Line Start | `editor_actions::MoveToLineStart` | `DiffView` | Diff View | `cmd-left` | ⌘← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 277 | Move To Line Start | `editor_actions::MoveToLineStart` | `DiffView` | Diff View | `ctrl-a` | ^A |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 278 | Move To Next File | `diff_view::MoveToNextFile` | `DiffView` | Diff View | `alt-]` | ⌥] |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 279 | Move To Next File | `diff_view::MoveToNextFile` | `DiffView` | Diff View | `cmd-]` | ⌘] |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 280 | Move To Next Paragraph End | `editor_actions::MoveToNextParagraphEnd` | `?` |  | `alt-down` | ⌥↓ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 281 | Move To Next Paragraph End | `editor_actions::MoveToNextParagraphEnd` | `DiffView` | Diff View | `alt-down` | ⌥↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 282 | Move To Next Subword End | `editor_actions::MoveToNextSubwordEnd` | `?` |  | `ctrl-alt-f` | ^⌥F |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 283 | Move To Next Table Cell | `editor6::MoveToNextTableCell` | `?` |  | `tab` | ⇥ |  | `editor6` | contexto montado em runtime ou não resolvido |
| 284 | Move To Prev Message | `thread_view::action::MoveToPrevMessage` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar11) |
| 285 | Move To Prev Message | `thread_view::action::MoveToPrevMessage` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070207) |
| 286 | Move To Previous File | `diff_view::MoveToPreviousFile` | `DiffView` | Diff View | `alt-[` | ⌥[ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 287 | Move To Previous File | `diff_view::MoveToPreviousFile` | `DiffView` | Diff View | `cmd-[` | ⌘[ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 288 | Move To Previous Paragraph Start | `editor_actions::MoveToPreviousParagraphStart` | `?` |  | `alt-up` | ⌥↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 289 | Move To Previous Paragraph Start | `editor_actions::MoveToPreviousParagraphStart` | `DiffView` | Diff View | `alt-up` | ⌥↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 290 | Move To Previous Subword Start | `editor_actions::MoveToPreviousSubwordStart` | `?` |  | `ctrl-alt-b` | ^⌥B |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 291 | Move To Previous Table Cell | `editor6::MoveToPreviousTableCell` | `?` |  | `shift-tab` | ⇧⇥ |  | `editor6` | contexto montado em runtime ou não resolvido |
| 292 | Move To Start | `text_input::MoveToStart` | `TextInput` | Text field | `cmd-left` | ⌘← |  | `text_input` |  |
| 293 | Move To Start | `text_input::SelectToWordEnd>(auStack_c70,"alt-shift-right",0xf,"TextInput",9) ; <gpui::keymap::binding::KeyBinding>::new:: <text_input::MoveToStart` | `TextInput` | Text field | `ctrl-a` | ^A |  | `text_input` |  |
| 294 | Move To Start | `text_input::MoveToStart` | `TextInput` | Text field | `home` | Home |  | `text_input` | atalho DAT_109f6282c = "home" (certeza média) |
| 295 | Move To Text End | `text_input::MoveToTextEnd` | `?` |  | `cmd-down` | ⌘↓ | `ctrl-end` | `text_input` | contexto montado em runtime ou não resolvido |
| 296 | Move To Text Start | `text_input::MoveToTextStart` | `?` |  | `cmd-up / cmd-shift-up / cmd-shift-down` | ⌘↑ / ⌘⇧↑ / ⌘⇧↓ | `ctrl-home` | `text_input` | contexto montado em runtime ou não resolvido |
| 297 | Move To Word End | `text_input::MoveToWordEnd` | `TextInput` | Text field | `alt-right` | ⌥→ |  | `text_input` |  |
| 298 | Move To Word End | `text_input::MoveToWordEnd` | `TextInput` | Text field | `ctrl-right` | ^→ |  | `text_input` |  |
| 299 | Move To Word Start | `text_input::MoveToWordStart` | `TextInput` | Text field | `alt-left` | ⌥← |  | `text_input` |  |
| 300 | Move To Word Start | `text_input::MoveToWordStart` | `TextInput` | Text field | `ctrl-left` | ^← |  | `text_input` |  |
| 301 | Move Up | `editor_actions::MoveUp` | `?` |  | `ctrl-p` | ^P |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 302 | Move Up | `text_input::MoveUp` | `?` |  | `up` | ↑ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 303 | Move Up | `editor_actions::MoveUp` | `?` |  | `up` | ↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 304 | Move Up | `editor_actions::MoveUp` | `DiffView` | Diff View | `ctrl-p` | ^P |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 305 | Move Up | `editor_actions::MoveUp` | `DiffView` | Diff View | `up` | ↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 306 | Move Word Left | `editor_actions::MoveWordLeft` | `?` |  | `alt-b` | ⌥B |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 307 | Move Word Left | `editor_actions::MoveWordLeft` | `?` |  | `alt-left` | ⌥← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 308 | Move Word Left | `editor_actions::MoveWordLeft` | `?` |  | `ctrl-left` | ^← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 309 | Move Word Left | `editor_actions::MoveWordLeft` | `DiffView` | Diff View | `alt-b` | ⌥B |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 310 | Move Word Right | `editor_actions::MoveWordRight` | `?` |  | `alt-f` | ⌥F |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 311 | Move Word Right | `editor_actions::MoveWordRight` | `?` |  | `alt-right` | ⌥→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 312 | Move Word Right | `editor_actions::MoveWordRight` | `?` |  | `ctrl-right` | ^→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 313 | Move Word Right | `editor_actions::MoveWordRight` | `DiffView` | Diff View | `alt-f` | ⌥F |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 314 | Move Word Right | `editor_actions::MoveWordLeft>(auStack_2f50,"alt-left",8,&DAT_109580cb8,8) ; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::MoveWordRight` | `DiffView` | Diff View | `alt-right` | ⌥→ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 315 | Move Word Right | `editor_actions::MoveWordLeft>(&local_34d0,"ctrl-left",9,&DAT_109580cb8,8) ; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::MoveWordRight` | `DiffView` | Diff View | `ctrl-right` | ^→ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 316 | New Empty Thread | `delta::NewEmptyThread` | `?` |  | `cmd-shift-n` | ⌘⇧N |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 317 | New Thread | `delta::NewThread` | `?` |  | `cmd-n` | ⌘N |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 318 | Newline | `editor6::Newline` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_dcf5682846ce86e8e99a0710f05951ca_268) |
| 319 | Newline | `text_input::Newline` | `?` |  | `enter` | ↵ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 320 | Newline | `editor6::Newline` | `?` |  | `enter` | ↵ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 321 | Newline | `text_input::Newline` | `?` |  | `shift-enter` | ⇧↵ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 322 | Newline | `markdown::FocusMermaidDiagram>(auStack_21b0,"enter",5,local_3468,uStack_3460) ; <gpui::keymap::binding::KeyBinding>::new::<editor6::Newline` | `?` |  | `shift-enter` | ⇧↵ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 323 | Newline | `diff_view::Newline` | `DiffView && !FoldedCursor` | Diff View and not Folded Cursor | `enter` | ↵ |  | `diff_view` |  |
| 324 | Newline | `diff_view::Newline` | `DiffView && CommentCursor` | Diff View and Comment Cursor | `shift-enter` | ⇧↵ |  | `diff_view` |  |
| 325 | Next File Tab | `delta::ActivateNextFileTab` | `FileViewer` | File pane | `cmd-alt-right` | ⌥⌘→ |  | `delta::app` |  |
| 326 | Next File Tab | `delta::ActivateNextFileTab` | `FileViewer` | File pane | `cmd-}` | ⌘} | `ctrl-}` | `delta::app` |  |
| 327 | Next Message | `thread_view::action::MoveToNextMessage` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar10) |
| 328 | Next Message | `thread_view::action::MoveToNextMessage` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070202) |
| 329 | Next Recent Thread | `delta::ActivateNextRecentThread` | `—` | Anywhere | `ctrl-tab` | ^⇥ |  | `delta::app` | atalho DAT_109580cc0 = "ctrl-tab" (certeza média) |
| 330 | Next Recent Thread | `delta::ActivateNextRecentThread` | `—` | Anywhere | `ctrl-tab` | ^⇥ |  | `delta::app` | atalho DAT_109580cc0 = "ctrl-tab" (certeza média) |
| 331 | Next Thread | `delta::ActivateNextThread` | `!FileViewer` | not File Viewer | `alt-cmd-right` | ⌥⌘→ |  | `delta::app` |  |
| 332 | Next Thread | `delta::ActivateNextThread` | `!FileViewer` | not File Viewer | `ctrl-alt-right` | ^⌥→ |  | `delta::app` |  |
| 333 | Next Thread | `delta::ActivateNextThread` | `ThreadView && !FileViewer` | Thread View and not File Viewer | `cmd-}` | ⌘} |  | `delta::app` |  |
| 334 | Next Thread | `delta::ActivateNextThread` | `ThreadView && !FileViewer` | Thread View and not File Viewer | `ctrl-}` | ^} |  | `delta::app` |  |
| 335 | Open | `changes_panel::Open` | `ChangesPanel` | Changes panel | `enter` | ↵ |  | `changes_panel` |  |
| 336 | Open | `thread_view::highlights::SelectLast>(auStack_3b0,"end",3,"HighlightsPanel",0xf) ; <gpui::keymap::binding::KeyBinding>::new:: <thread_view::highlights::Open` | `HighlightsPanel` | Highlights Panel | `enter` | ↵ |  | `thread_view::highlights` |  |
| 337 | Open | `project_panel::Open` | `ProjectPanel && !editing` | Project Panel and not editing | `enter` | ↵ |  | `project_panel` |  |
| 338 | Open As Primary | `thread_view::action::OpenAsPrimary` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar10) |
| 339 | Open As Primary | `thread_view::action::OpenAsPrimary` | `SubagentTab` | Subagent Tab | `cmd-w / cmd-enter` | ⌘W / ⌘↵ | `ctrl-w / ctrl-enter` | `delta::app` |  |
| 340 | Open File | `diff_view::OpenFile` | `DiffView` | Diff View | `alt-enter` | ⌥↵ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 341 | Open Interactive Shell At Line Start | `thread_view::action::OpenInteractiveShellAtLineStart` | `ThreadView` | Thread | `!` | ! |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho DAT_10a070134 = "!" (certeza baixa) |
| 342 | Open Link At Cursor | `editor6::OpenLinkAtCursor` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_dcf5682846ce86e8e99a0710f05951ca_268) |
| 343 | Open Link At Cursor | `editor6::OpenLinkAtCursor` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070125) |
| 344 | Open Subagent As Primary | `delta_common::subagent_formatter::OpenSubagentAsPrimary` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070125) |
| 345 | Open Subagent In Tab | `delta_common::subagent_formatter::OpenSubagentInTab` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070116) |
| 346 | Open Subthread As Primary | `tools_ui::subthread_navigation::OpenSubthreadAsPrimary` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070125) |
| 347 | Open Subthread In Tab | `tools_ui::subthread_navigation::OpenSubthreadInTab` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070116) |
| 348 | Open Tool File At Cursor | `tools_ui::OpenToolFileAtCursor` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a070125) |
| 349 | Open With System | `project_panel::OpenWithSystem` | `ProjectPanel && !editing` | Project Panel and not editing | `?` | ? |  | `project_panel` | atalho não resolvido (&DAT_109faed00) |
| 350 | Outdent List Item | `editor6::OutdentListItem` | `?` |  | `shift-tab` | ⇧⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2d = "shift-tab" (certeza média) |
| 351 | Outdent List Item | `editor6::OutdentListItem` | `?` |  | `shift-tab` | ⇧⇥ |  | `pane` | contexto montado em runtime ou não resolvido |
| 352 | Outdent Message | `thread_view::action::OutdentMessage` | `?` |  | `shift-tab` | ⇧⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2d = "shift-tab" (certeza média) |
| 353 | Paste | `editor_actions::Paste` | `?` |  | `cmd-v` | ⌘V |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 354 | Paste | `editor_actions::Paste` | `?` |  | `ctrl-shift-v` | ^⇧V |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 355 | Paste | `editor_actions::Paste` | `?` |  | `shift-insert` | ⇧insert |  | `editor_actions::register_clipboard_key_bindings` | contexto montado em runtime ou não resolvido |
| 356 | Paste | `text_input::Paste` | `TextInput` | Text field | `cmd-v` | ⌘V |  | `text_input` |  |
| 357 | Paste | `text_input::Paste` | `TextInput` | Text field | `ctrl-shift-v` | ^⇧V |  | `text_input` |  |
| 358 | Paste | `text_input::Paste` | `TextInput` | Text field | `ctrl-v` | ^V |  | `text_input` |  |
| 359 | Paste Into Sign In | `delta::agent_sign_in::PasteIntoSignIn` | `?` |  | `?` | ? |  | `delta::agent_sign_in` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar2) |
| 360 | Previous File Tab | `delta::ActivatePreviousFileTab` | `FileViewer` | File pane | `cmd-alt-left` | ⌥⌘← |  | `delta::app` |  |
| 361 | Previous File Tab | `delta::ActivatePreviousFileTab` | `FileViewer` | File pane | `cmd-{` | ⌘{ | `ctrl-{` | `delta::app` |  |
| 362 | Previous Mermaid Node | `markdown::NextMermaidNode>(&local_2ec0,"tab",3,"Editor6 && MermaidNode",0x16) ; <gpui::keymap::binding::KeyBinding>::new:: <markdown::PreviousMermaidNode` | `Editor6 && MermaidNode` | Editor6 and Mermaid Node | `shift-tab` | ⇧⇥ |  | `editor6` |  |
| 363 | Previous Recent Thread | `delta::ActivatePreviousRecentThread` | `—` | Anywhere | `ctrl-shift-tab` | ^⇧⇥ |  | `delta::app` |  |
| 364 | Previous Recent Thread | `delta::ActivatePreviousRecentThread` | `—` | Anywhere | `ctrl-shift-tab` | ^⇧⇥ |  | `delta::app` |  |
| 365 | Previous Thread | `delta::ActivatePreviousThread` | `!FileViewer` | not File Viewer | `alt-cmd-left` | ⌥⌘← |  | `delta::app` |  |
| 366 | Previous Thread | `delta::ActivatePreviousThread` | `!FileViewer` | not File Viewer | `ctrl-alt-left` | ^⌥← |  | `delta::app` |  |
| 367 | Previous Thread | `delta::ActivatePreviousThread` | `ThreadView && !FileViewer` | Thread View and not File Viewer | `cmd-{` | ⌘{ |  | `delta::app` |  |
| 368 | Previous Thread | `delta::ActivatePreviousThread` | `ThreadView && !FileViewer` | Thread View and not File Viewer | `ctrl-{` | ^{ |  | `delta::app` |  |
| 369 | Quit | `delta::Quit` | `—` | Anywhere | `cmd-q` | ⌘Q |  | `delta::app` |  |
| 370 | Quit | `delta::Quit` | `?` |  | `ctrl-q` | ^Q |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 371 | Redo | `editor_actions::Redo` | `?` |  | `cmd-shift-z` | ⌘⇧Z |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 372 | Redo | `editor_actions::Redo` | `?` |  | `ctrl-shift-z` | ^⇧Z |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 373 | Redo | `editor_actions::Redo` | `?` |  | `ctrl-y` | ^Y |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 374 | Redo | `editor_actions::Redo` | `DiffView` | Diff View | `cmd-shift-z` | ⌘⇧Z |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 375 | Redo | `editor_actions::Redo` | `DiffView` | Diff View | `ctrl-shift-z` | ^⇧Z |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 376 | Redo | `editor_actions::Redo` | `DiffView` | Diff View | `ctrl-y` | ^Y |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 377 | Refresh | `delta::history_inspector::Refresh` | `HistoryInspector` | History Inspector | `cmd-r` | ⌘R |  | `delta::history_inspector` |  |
| 378 | Refresh | `delta::history_inspector::Refresh` | `HistoryInspector` | History Inspector | `ctrl-r` | ^R |  | `delta::history_inspector` |  |
| 379 | Rename Thread | `delta::RenameThread` | `—` | Anywhere | `?` | ? |  | `delta::app` | atalho não resolvido (&DAT_1091dd2d9) |
| 380 | Reopen Archived Thread | `delta::ReopenArchivedThread` | `DeltaWindow` | Delta Window | `cmd-shift-t` | ⌘⇧T |  | `delta::app` |  |
| 381 | Reopen Archived Thread | `delta::ReopenArchivedThread` | `DeltaWindow` | Delta Window | `ctrl-shift-t` | ^⇧T |  | `delta::app` |  |
| 382 | Reset Font Size | `buffer_font_size::ResetFontSize` | `DiffView` | Diff View | `cmd-0` | ⌘0 | `ctrl-0` | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 383 | Reset Font Size | `buffer_font_size::ResetFontSize` | `Editor6` | Text editor | `cmd-0` | ⌘0 |  | `editor6` |  |
| 384 | Reveal In File Manager | `project_panel::RevealInFileManager` | `ProjectPanel && !editing` | Project Panel and not editing | `cmd-alt-r` | ⌥⌘R |  | `project_panel` |  |
| 385 | Reveal In File Manager | `project_panel::RevealInFileManager` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-alt-r` | ^⌥R |  | `project_panel` |  |
| 386 | Revert Conversation To Cursor | `thread_view::action::RevertConversationToCursor` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar10) |
| 387 | Search All Palette Items | `delta::command_palette::SearchAllPaletteItems` | `CommandPalette` | Command palette | `cmd-1` | ⌘1 |  | `delta::app` |  |
| 388 | Search Palette Commands | `delta::command_palette::SearchPaletteCommands` | `CommandPalette` | Command palette | `cmd-3` | ⌘3 |  | `delta::app` |  |
| 389 | Search Palette Files | `delta::command_palette::SearchPaletteFiles` | `CommandPalette` | Command palette | `cmd-4` | ⌘4 |  | `delta::app` |  |
| 390 | Search Palette Threads | `delta::command_palette::SearchPaletteThreads` | `CommandPalette` | Command palette | `cmd-2` | ⌘2 |  | `delta::app` |  |
| 391 | Secondary Confirm | `menu::SecondaryConfirm` | `Inbox` | Inbox | `cmd-enter` | ⌘↵ |  | `delta::app` |  |
| 392 | Secondary Confirm | `menu::SecondaryConfirm` | `SubthreadPicker` | Subthread Picker | `cmd-enter` | ⌘↵ |  | `thread_view::subthread_picker::register_subthread_picker_key_bindings` |  |
| 393 | Select All | `editor_actions::SelectAll` | `?` |  | `cmd-a` | ⌘A |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 394 | Select All | `editor_actions::SelectAll` | `DiffView` | Diff View | `cmd-a` | ⌘A |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 395 | Select All | `editor_actions::SelectAll` | `DiffView` | Diff View | `ctrl-a` | ^A |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 396 | Select All | `text_input::SelectAll` | `TextInput` | Text field | `cmd-a` | ⌘A |  | `text_input` |  |
| 397 | Select All | `text_input::SelectAll` | `TextInput` | Text field | `ctrl-a` | ^A |  | `text_input` |  |
| 398 | Select Child | `menu::SelectChild` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3039) |
| 399 | Select Child | `menu::SelectChild` | `ProjectPicker` | Project Picker | `tab` | ⇥ |  | `thread_view::project_picker` |  |
| 400 | Select Child | `menu::SelectChild` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d432c) |
| 401 | Select Down | `editor_actions::SelectDown` | `?` |  | `ctrl-shift-n` | ^⇧N |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 402 | Select Down | `text_input::SelectDown` | `?` |  | `shift-down` | ⇧↓ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 403 | Select Down | `editor_actions::SelectDown` | `?` |  | `shift-down` | ⇧↓ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 404 | Select Down | `editor_actions::SelectUp>(&local_6b8,"ctrl-shift-p",0xc,&DAT_109580cb8,8) ; local_6b8 = 0x100000001; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::SelectDown` | `DiffView` | Diff View | `ctrl-shift-n` | ^⇧N |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 405 | Select Down | `editor_actions::SelectDown` | `DiffView` | Diff View | `shift-down` | ⇧↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 406 | Select First | `changes_panel::SelectFirst` | `ChangesPanel` | Changes panel | `home` | Home |  | `changes_panel` | atalho DAT_109f6282c = "home" (certeza média) |
| 407 | Select First | `thread_view::highlights::SelectFirst` | `HighlightsPanel` | Highlights Panel | `home` | Home |  | `thread_view::highlights` |  |
| 408 | Select First | `project_panel::SelectFirst` | `ProjectPanel && !editing` | Project Panel and not editing | `home` | Home |  | `project_panel` | atalho DAT_109f6282c = "home" (certeza média) |
| 409 | Select Last | `changes_panel::SelectLast` | `ChangesPanel` | Changes panel | `end` | End |  | `changes_panel` |  |
| 410 | Select Last | `project_panel::SelectLast` | `ProjectPanel && !editing` | Project Panel and not editing | `end` | End |  | `project_panel` |  |
| 411 | Select Left | `editor_actions::SelectLeft` | `?` |  | `ctrl-shift-b` | ^⇧B |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 412 | Select Left | `editor_actions::SelectLeft` | `?` |  | `shift-left` | ⇧← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 413 | Select Left | `editor_actions::SelectLeft` | `DiffView` | Diff View | `ctrl-shift-b` | ^⇧B |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 414 | Select Left | `editor_actions::SelectLeft` | `DiffView` | Diff View | `shift-left` | ⇧← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 415 | Select Left | `text_input::SelectLeft` | `TextInput` | Text field | `shift-left` | ⇧← |  | `text_input` |  |
| 416 | Select Next | `menu::SelectNext` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3037) |
| 417 | Select Next | `menu::SelectNext` | `?` |  | `?` | ? |  | `delta::organization_overview` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2585) |
| 418 | Select Next | `menu::SelectNext` | `?` |  | `?` | ? |  | `delta_common::onboarding::register_llm_provider_onboarding_key_bindings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a4d71a9) |
| 419 | Select Next | `menu::SelectNext` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 420 | Select Next | `menu::SelectNext` | `?` |  | `tab` | ⇥ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 421 | Select Next | `menu::SelectNext` | `?` |  | `tab` | ⇥ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 422 | Select Next | `changes_panel::SelectNext` | `ChangesPanel` | Changes panel | `?` | ? |  | `changes_panel` | atalho não resolvido (&DAT_109f62828) |
| 423 | Select Next | `changes_panel::SelectNext` | `ChangesPanel` | Changes panel | `ctrl-n` | ^N |  | `changes_panel` |  |
| 424 | Select Next | `thread_view::highlights::SelectNext` | `HighlightsPanel` | Highlights Panel | `ctrl-n` | ^N |  | `thread_view::highlights` |  |
| 425 | Select Next | `thread_view::highlights::SelectNext` | `HighlightsPanel` | Highlights Panel | `down` | ↓ |  | `thread_view::highlights` |  |
| 426 | Select Next | `menu::SelectNext` | `PermissionCard` | Permission Card | `?` | ? |  | `delta_common::permission_controls` | atalho não resolvido (&DAT_109f62828) |
| 427 | Select Next | `menu::SelectNext` | `PermissionCard` | Permission Card | `right` | → |  | `delta_common::permission_controls` |  |
| 428 | Select Next | `menu::SelectNext` | `PermissionCard` | Permission Card | `tab` | ⇥ |  | `delta_common::permission_controls` |  |
| 429 | Select Next | `project_panel::SelectNext` | `ProjectPanel && !editing` | Project Panel and not editing | `?` | ? |  | `project_panel` | atalho não resolvido (&DAT_109f62828) |
| 430 | Select Next | `project_panel::SelectNext` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-n` | ^N |  | `project_panel` |  |
| 431 | Select Next | `menu::SelectNext` | `SettingsView > SettingsContent` | Settings View > Settings Content | `?` | ? |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho não resolvido (&DAT_109f62828) |
| 432 | Select Next | `menu::SelectNext` | `SettingsView > SettingsContent` | Settings View > Settings Content | `ctrl-n` | ^N |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho DAT_10a0ee9b3 = "ctrl-n" (certeza alta) |
| 433 | Select Next | `menu::SelectNext` | `SettingsView > SettingsContent` | Settings View > Settings Content | `tab` | ⇥ |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho DAT_10a0ee9b0 = "tab" (certeza alta) |
| 434 | Select Next | `menu::SelectNext` | `SettingsWindow` | Settings window | `tab` | ⇥ |  | `delta::settings_window` |  |
| 435 | Select Next | `menu::SelectNext` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_109f62828) |
| 436 | Select Next | `menu::SelectNext` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4320) |
| 437 | Select Next | `menu::SelectNext` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4326) |
| 438 | Select Next Directory | `project_panel::SelectNextDirectory` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-down` | ^↓ |  | `project_panel` |  |
| 439 | Select Next Row | `inspector::SelectNextRow` | `DeltaInspector` | Delta Inspector | `?` | ? |  | `inspector` | atalho não resolvido (&DAT_109f62828) |
| 440 | Select Page Down | `editor_actions::SelectPageDown` | `?` |  | `shift-pagedown` | ⇧PgDn |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 441 | Select Page Down | `editor_actions::SelectPageDown` | `DiffView` | Diff View | `shift-pagedown` | ⇧PgDn |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 442 | Select Page Up | `editor_actions::SelectPageUp` | `?` |  | `shift-pageup` | ⇧PgUp |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 443 | Select Page Up | `editor_actions::SelectPageUp` | `DiffView` | Diff View | `shift-pageup` | ⇧PgUp |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 444 | Select Parent | `menu::SelectParent` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3038) |
| 445 | Select Parent | `menu::SelectParent` | `?` |  | `left` | ← |  | `thread_view::project_picker` | contexto montado em runtime ou não resolvido |
| 446 | Select Parent | `menu::SelectParent` | `?` |  | `shift-tab` | ⇧⇥ |  | `thread_view::project_picker` | contexto montado em runtime ou não resolvido |
| 447 | Select Parent | `menu::SelectParent` | `TextInput && BranchBasePicker` | Text Input and Branch Base Picker | `left` | ← |  | `pane` |  |
| 448 | Select Parent | `menu::SelectParent` | `TextInput && GitWorktreePicker` | Text Input and Git Worktree Picker | `left` | ← |  | `delta::native_thread_view::action` |  |
| 449 | Select Parent | `menu::SelectParent` | `TextInput && WorktreeBranchPicker` | Text Input and Worktree Branch Picker | `left` | ← |  | `delta::native_thread_view::action` |  |
| 450 | Select Parent | `menu::SelectParent` | `WorktreeMenuSidecar` | Worktree Menu Sidecar | `left` | ← |  | `delta::native_thread_view::action` |  |
| 451 | Select Prev | `changes_panel::SelectPrev` | `ChangesPanel` | Changes panel | `ctrl-p` | ^P |  | `changes_panel` |  |
| 452 | Select Prev | `changes_panel::SelectPrev` | `ChangesPanel` | Changes panel | `up` | ↑ |  | `changes_panel` |  |
| 453 | Select Prev | `project_panel::SelectPrev` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-p` | ^P |  | `project_panel` |  |
| 454 | Select Prev | `project_panel::SelectPrev` | `ProjectPanel && !editing` | Project Panel and not editing | `up` | ↑ |  | `project_panel` |  |
| 455 | Select Prev Directory | `project_panel::SelectPrevDirectory` | `ProjectPanel && !editing` | Project Panel and not editing | `ctrl-up` | ^↑ |  | `project_panel` |  |
| 456 | Select Previous | `menu::SelectPrevious` | `?` |  | `?` | ? |  | `delta::worktree_settings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_82a9879090728bb37ddbcfe4ba324408_3036) |
| 457 | Select Previous | `menu::SelectPrevious` | `?` |  | `?` | ? |  | `delta::organization_overview` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2586) |
| 458 | Select Previous | `menu::SelectPrevious` | `?` |  | `?` | ? |  | `delta_common::onboarding::register_llm_provider_onboarding_key_bindings` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a4d71ac) |
| 459 | Select Previous | `menu::SelectPrevious` | `?` |  | `shift-tab` | ⇧⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2d = "shift-tab" (certeza média) |
| 460 | Select Previous | `menu::SelectPrevious` | `?` |  | `shift-tab` | ⇧⇥ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 461 | Select Previous | `menu::SelectPrevious` | `?` |  | `shift-tab` | ⇧⇥ |  | `delta_common::elicitation_controls` | contexto montado em runtime ou não resolvido |
| 462 | Select Previous | `thread_view::highlights::SelectPrevious` | `HighlightsPanel` | Highlights Panel | `ctrl-p` | ^P |  | `thread_view::highlights` |  |
| 463 | Select Previous | `thread_view::highlights::SelectPrevious` | `HighlightsPanel` | Highlights Panel | `up` | ↑ |  | `thread_view::highlights` |  |
| 464 | Select Previous | `menu::SelectPrevious` | `PermissionCard` | Permission Card | `left` | ← |  | `delta_common::permission_controls` |  |
| 465 | Select Previous | `menu::SelectPrevious` | `PermissionCard` | Permission Card | `shift-tab` | ⇧⇥ |  | `delta_common::permission_controls` |  |
| 466 | Select Previous | `menu::SelectPrevious` | `PermissionCard` | Permission Card | `up` | ↑ |  | `delta_common::permission_controls` |  |
| 467 | Select Previous | `menu::SelectPrevious` | `SettingsView > SettingsContent` | Settings View > Settings Content | `ctrl-p` | ^P |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho DAT_10a0ee9c4 = "ctrl-p" (certeza alta) |
| 468 | Select Previous | `menu::SelectPrevious` | `SettingsView > SettingsContent` | Settings View > Settings Content | `shift-tab` | ⇧⇥ |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho DAT_10a0ee9b9 = "shift-tab" (certeza alta) |
| 469 | Select Previous | `menu::SelectPrevious` | `SettingsView > SettingsContent` | Settings View > Settings Content | `up` | ↑ |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta); atalho DAT_10a0ee9c2 = "up" (certeza alta) |
| 470 | Select Previous | `menu::SelectPrevious` | `SettingsWindow` | Settings window | `shift-tab` | ⇧⇥ |  | `delta::settings_window` |  |
| 471 | Select Previous | `menu::SelectPrevious` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4312) |
| 472 | Select Previous | `menu::SelectPrevious` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d4314) |
| 473 | Select Previous | `menu::SelectPrevious` | `menu` | Menu | `?` | ? |  | `delta_common::register_menu_key_bindings` | atalho não resolvido (&DAT_10a4d431a) |
| 474 | Select Previous Row | `inspector::SelectPreviousRow` | `DeltaInspector` | Delta Inspector | `up` | ↑ |  | `inspector` |  |
| 475 | Select Right | `editor_actions::SelectRight` | `?` |  | `ctrl-shift-f` | ^⇧F |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 476 | Select Right | `editor_actions::SelectRight` | `?` |  | `shift-right` | ⇧→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 477 | Select Right | `editor_actions::SelectRight` | `DiffView` | Diff View | `ctrl-shift-f` | ^⇧F |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 478 | Select Right | `editor_actions::SelectRight` | `DiffView` | Diff View | `shift-right` | ⇧→ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 479 | Select Right | `text_input::SelectRight` | `TextInput` | Text field | `shift-right` | ⇧→ |  | `text_input` |  |
| 480 | Select To Document End | `editor_actions::SelectToDocumentEnd` | `?` |  | `cmd-shift-down` | ⌘⇧↓ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 481 | Select To Document End | `editor_actions::SelectToDocumentEnd` | `?` |  | `ctrl-shift-end` | ^⇧End |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 482 | Select To Document End | `editor_actions::SelectToDocumentEnd` | `DiffView` | Diff View | `cmd-shift-down` | ⌘⇧↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 483 | Select To Document End | `editor_actions::SelectToDocumentEnd` | `DiffView` | Diff View | `ctrl-shift-end` | ^⇧End |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 484 | Select To Document Start | `editor_actions::SelectToDocumentStart` | `?` |  | `cmd-shift-up` | ⌘⇧↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 485 | Select To Document Start | `editor_actions::SelectToDocumentStart` | `?` |  | `ctrl-shift-home` | ^⇧Home |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 486 | Select To Document Start | `editor_actions::SelectToDocumentStart` | `DiffView` | Diff View | `cmd-shift-up` | ⌘⇧↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 487 | Select To Document Start | `editor_actions::SelectToDocumentStart` | `DiffView` | Diff View | `ctrl-shift-home` | ^⇧Home |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 488 | Select To End | `text_input::SelectToEnd` | `TextInput` | Text field | `cmd-shift-right` | ⌘⇧→ |  | `text_input` |  |
| 489 | Select To End | `text_input::SelectToEnd` | `TextInput` | Text field | `shift-end` | ⇧End |  | `text_input` |  |
| 490 | Select To Line End | `editor_actions::SelectToLineEnd` | `?` |  | `cmd-shift-right` | ⌘⇧→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 491 | Select To Line End | `editor_actions::SelectToLineEnd` | `?` |  | `ctrl-shift-e` | ^⇧E |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 492 | Select To Line End | `editor_actions::SelectToLineEnd` | `?` |  | `shift-end` | ⇧End |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 493 | Select To Line End | `editor_actions::SelectToLineEnd` | `DiffView` | Diff View | `cmd-shift-right` | ⌘⇧→ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 494 | Select To Line End | `editor_actions::SelectToLineEnd` | `DiffView` | Diff View | `ctrl-shift-e` | ^⇧E |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 495 | Select To Line End | `editor_actions::SelectToLineEnd` | `DiffView` | Diff View | `shift-end` | ⇧End |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 496 | Select To Line Start | `editor_actions::SelectToLineStart` | `?` |  | `cmd-shift-left` | ⌘⇧← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 497 | Select To Line Start | `editor_actions::SelectToLineStart` | `?` |  | `ctrl-shift-a` | ^⇧A |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 498 | Select To Line Start | `editor_actions::SelectToLineStart` | `?` |  | `shift-home` | ⇧Home |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 499 | Select To Line Start | `editor_actions::SelectToLineStart` | `DiffView` | Diff View | `cmd-shift-left` | ⌘⇧← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 500 | Select To Line Start | `editor_actions::SelectToLineStart` | `DiffView` | Diff View | `ctrl-shift-a` | ^⇧A |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 501 | Select To Line Start | `editor_actions::SelectToLineStart` | `DiffView` | Diff View | `shift-home` | ⇧Home |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 502 | Select To Next Paragraph End | `editor_actions::SelectToNextParagraphEnd` | `?` |  | `alt-shift-down` | ⌥⇧↓ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 503 | Select To Next Paragraph End | `editor_actions::SelectToNextParagraphEnd` | `DiffView` | Diff View | `alt-shift-down` | ⌥⇧↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 504 | Select To Next Subword End | `editor_actions::SelectToNextSubwordEnd` | `?` |  | `?` | ? |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho não resolvido (&DAT_1095c5380) |
| 505 | Select To Previous Paragraph Start | `editor_actions::SelectToPreviousParagraphStart` | `?` |  | `alt-shift-up` | ⌥⇧↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 506 | Select To Previous Paragraph Start | `editor_actions::SelectToPreviousParagraphStart` | `DiffView` | Diff View | `alt-shift-up` | ⌥⇧↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 507 | Select To Previous Subword Start | `editor_actions::SelectToPreviousSubwordStart` | `?` |  | `?` | ? |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho não resolvido (&DAT_10a4fa670) |
| 508 | Select To Start | `text_input::SelectToStart` | `TextInput` | Text field | `cmd-shift-left` | ⌘⇧← |  | `text_input` |  |
| 509 | Select To Start | `text_input::SelectToStart` | `TextInput` | Text field | `shift-home` | ⇧Home |  | `text_input` |  |
| 510 | Select To Text End | `text_input::SelectToTextStart>(&uStack_14b0,pcVar6,uVar11,local_b8,uStack_b0) ; <gpui::keymap::binding::KeyBinding>::new:: <text_input::SelectToTextEnd` | `?` |  | `cmd-shift-down` | ⌘⇧↓ | `ctrl-shift-end` | `text_input` | contexto montado em runtime ou não resolvido |
| 511 | Select To Word End | `text_input::SelectToWordEnd` | `TextInput` | Text field | `?` | ? |  | `text_input` | atalho não resolvido (&DAT_10a086530) |
| 512 | Select To Word Start | `text_input::SelectToWordStart` | `TextInput` | Text field | `alt-shift-left` | ⌥⇧← |  | `text_input` |  |
| 513 | Select To Word Start | `text_input::SelectToWordStart` | `TextInput` | Text field | `ctrl-shift-left` | ^⇧← |  | `text_input` |  |
| 514 | Select Up | `editor_actions::SelectUp` | `?` |  | `ctrl-shift-p` | ^⇧P |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 515 | Select Up | `text_input::SelectUp` | `?` |  | `shift-up` | ⇧↑ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 516 | Select Up | `editor_actions::SelectUp` | `?` |  | `shift-up` | ⇧↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 517 | Select Up | `editor_actions::SelectUp` | `DiffView` | Diff View | `shift-up` | ⇧↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 518 | Select Word Left | `editor_actions::SelectWordLeft` | `?` |  | `alt-shift-b` | ⌥⇧B |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 519 | Select Word Left | `editor_actions::SelectWordLeft` | `?` |  | `alt-shift-left` | ⌥⇧← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 520 | Select Word Left | `editor_actions::SelectWordLeft` | `?` |  | `ctrl-shift-left` | ^⇧← |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 521 | Select Word Left | `editor_actions::SelectWordLeft` | `DiffView` | Diff View | `alt-shift-b` | ⌥⇧B |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 522 | Select Word Left | `editor_actions::SelectWordLeft` | `DiffView` | Diff View | `alt-shift-left` | ⌥⇧← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 523 | Select Word Left | `editor_actions::SelectWordLeft` | `DiffView` | Diff View | `ctrl-shift-left` | ^⇧← |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 524 | Select Word Right | `editor_actions::SelectWordRight` | `?` |  | `?` | ? |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho não resolvido (&DAT_10a086530) |
| 525 | Select Word Right | `editor_actions::SelectWordRight` | `?` |  | `alt-shift-f` | ⌥⇧F |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 526 | Select Word Right | `editor_actions::SelectWordRight` | `?` |  | `alt-shift-right` | ⌥⇧→ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 527 | Select Word Right | `editor_actions::SelectWordRight` | `DiffView` | Diff View | `?` | ? |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta); atalho não resolvido (&DAT_10a086530) |
| 528 | Select Word Right | `editor_actions::SelectWordRight` | `DiffView` | Diff View | `alt-shift-f` | ⌥⇧F |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 529 | Select Word Right | `editor_actions::SelectWordRight` | `DiffView` | Diff View | `alt-shift-right` | ⌥⇧→ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 530 | Send Message | `thread_view::action::SendMessage` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_dcf5682846ce86e8e99a0710f05951ca_268) |
| 531 | Send Message | `thread_view::action::SendMessage` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar7) |
| 532 | Send Message to Fork | `thread_view::action::SendMessageToSubthread` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar7) |
| 533 | Send Message to Fork | `thread_view::action::SendMessageToSubthread` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar8) |
| 534 | Share Thread | `thread_view::action::ShareThread` | `—` | Anywhere | `cmd-shift-s` | ⌘⇧S |  | `delta::app` |  |
| 535 | Share Thread | `thread_view::action::ShareThread` | `?` |  | `ctrl-shift-s` | ^⇧S |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 536 | Show All Inbox Notifications | `delta_common::inbox::ShowAllInboxNotifications` | `Inbox` | Inbox | `cmd-2` | ⌘2 |  | `delta::app` |  |
| 537 | Show Bookmarked Threads | `delta::ToggleBookmarkedThreads` | `—` | Anywhere | `alt-cmd-b` | ⌥⌘B |  | `delta::app` |  |
| 538 | Show Unread Inbox Notifications | `delta_common::inbox::ShowUnreadInboxNotifications` | `Inbox` | Inbox | `cmd-1` | ⌘1 |  | `delta::app` |  |
| 539 | Submit | `delta::feedback_modal::Submit` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2553) |
| 540 | Submit | `delta::feedback_modal::Submit` | `?` |  | `?` | ? |  | `delta::feedback_modal` | contexto montado em runtime ou não resolvido; atalho não resolvido (&_anon_2f15c787f37310bc1c5660adde79f4c6_2554) |
| 541 | Submit | `delta_common::elicitation_form::Submit` | `?` |  | `?` | ? |  | `delta_common::elicitation_form` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a49ab7e) |
| 542 | Submit | `delta_common::elicitation_form::Submit` | `?` |  | `?` | ? |  | `delta_common::elicitation_form` | contexto montado em runtime ou não resolvido; atalho não resolvido (&DAT_10a49ab8d) |
| 543 | Submit | `text_input::Submit` | `?` |  | `cmd-enter` | ⌘↵ |  | `text_input` | contexto montado em runtime ou não resolvido |
| 544 | Submit | `delta::invite_members_modal::Submit` | `InviteMembersModal` | Invite Members Modal | `cmd-enter` | ⌘↵ |  | `delta::invite_members_modal` |  |
| 545 | Submit | `delta::invite_members_modal::Submit` | `InviteMembersModal` | Invite Members Modal | `ctrl-enter` | ^↵ |  | `delta::invite_members_modal` |  |
| 546 | Submit | `text_input::Submit` | `TextInput` | Text field | `enter` | ↵ |  | `text_input` |  |
| 547 | Toggle Actor Filter Menu | `inspector::ToggleActorFilterMenu` | `DeltaInspector` | Delta Inspector | `cmd-shift-f` | ⌘⇧F |  | `inspector` |  |
| 548 | Toggle Actor Filter Menu | `inspector::ToggleActorFilterMenu` | `DeltaInspector` | Delta Inspector | `ctrl-shift-f` | ^⇧F |  | `inspector` |  |
| 549 | Toggle Archived Subthreads | `thread_view::subthread_picker::ToggleArchivedSubthreads` | `SubthreadPicker` | Subthread Picker | `tab` | ⇥ |  | `thread_view::subthread_picker::register_subthread_picker_key_bindings` |  |
| 550 | Toggle Background Shell | `tools_ui::terminal_actions::ToggleBackgroundShell` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070004) |
| 551 | Toggle Background Shell | `tools_ui::terminal_actions::ToggleBackgroundShell` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a06fffa) |
| 552 | Toggle Background Shell | `tools_ui::terminal_actions::ToggleBackgroundShell` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar6) |
| 553 | Toggle Changes Panel Focus | `delta_common::window_chrome::ToggleChangesPanelFocus` | `—` | Anywhere | `cmd-shift-d` | ⌘⇧D |  | `delta::app` |  |
| 554 | Toggle Changes Panel Focus | `delta_common::window_chrome::ToggleChangesPanelFocus` | `—` | Anywhere | `ctrl-shift-d` | ^⇧D |  | `delta::app` | ramo Linux/Windows do código (if/else de plataforma) |
| 555 | Toggle Changes Panel Focus | `delta_common::window_chrome::ToggleChangesPanelFocus` | `ChangesPanel` | Changes panel | `cmd-w` | ⌘W | `ctrl-w` | `delta::app` |  |
| 556 | Toggle Command Palette | `delta::ToggleCommandPalette` | `?` |  | `cmd-k` | ⌘K |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 557 | Toggle Command Palette | `delta::ToggleCommandPalette` | `?` |  | `ctrl-k` | ^K |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 558 | Toggle Comment Mode | `pane::ToggleCommentMode` | `FileViewer` | File pane | `cmd-shift-o / cmd-alt-c` | ⌘⇧O / ⌥⌘C | `ctrl-shift-o / ctrl-alt-c` | `pane` |  |
| 559 | Toggle Comment Visibility | `pane::ToggleCommentVisibility` | `FileViewer` | File pane | `cmd-alt-v` | ⌥⌘V | `ctrl-alt-v` | `pane` |  |
| 560 | Toggle Delivered Comments | `editor_actions::ToggleDeliveredComments` | `?` |  | `cmd-shift-m` | ⌘⇧M | `ctrl-shift-v / alt-shift-v` | `editor_actions::register_comment_key_bindings` | contexto montado em runtime ou não resolvido |
| 561 | Toggle Fast Mode | `thread_view::action::ToggleFastMode` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070059) |
| 562 | Toggle Fast Mode | `thread_view::action::ToggleFastMode` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a06ffe4) |
| 563 | Toggle Fast Mode | `thread_view::action::ToggleFastMode` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar5) |
| 564 | Toggle File Pane Focus | `delta::ToggleFilePaneFocus` | `—` | Anywhere | `cmd-?` | ⌘? |  | `delta::app` |  |
| 565 | Toggle File Pane Focus | `delta::ToggleFilePaneFocus` | `—` | Anywhere | `ctrl-?` | ^? |  | `delta::app` | ramo Linux/Windows do código (if/else de plataforma) |
| 566 | Toggle Focus Nav | `delta_settings_ui::ToggleFocusNav` | `SettingsView` | Settings View | `cmd-shift-e` | ⌘⇧E | `ctrl-shift-e` | `delta_settings_ui` | contexto DAT_10a0ee9a4 = "SettingsView" (certeza alta); atalho não resolvido (puVar2); puVar2 = UNK_10a0ee947 (11 bytes, macOS) ou DAT_10a0ee952 (12 bytes): "cmd-shift-e" / "ctrl-shift-e", pelo alinhamento do pool (certeza média) |
| 567 | Toggle Focus Nav | `delta_settings_ui::ToggleFocusNav` | `SettingsView > SettingsContent` | Settings View > Settings Content | `left` | ← |  | `delta_settings_ui` | contexto DAT_10a0ee95e = "SettingsView > SettingsContent" (certeza alta) |
| 568 | Toggle Fold | `document_ui::ToggleFold` | `?` |  | `tab` | ⇥ |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho DAT_10a06ff2a = "tab" (certeza média) |
| 569 | Toggle Fold | `document_ui::ToggleFold` | `?` |  | `tab` | ⇥ |  | `editor6` | contexto montado em runtime ou não resolvido |
| 570 | Toggle Fold | `diff_view::ToggleFold` | `DiffView` | Diff View | `tab` | ⇥ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 571 | Toggle Fold | `diff_view::ToggleFold` | `DiffView && FoldedCursor` | Diff View and Folded Cursor | `enter` | ↵ |  | `diff_view` |  |
| 572 | Toggle Fold All | `diff_view::ToggleFoldAll` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `shift-tab` | ⇧⇥ |  | `diff_view` |  |
| 573 | Toggle Kind Filter Menu | `inspector::ToggleKindFilterMenu` | `DeltaInspector` | Delta Inspector | `cmd-f` | ⌘F |  | `inspector` |  |
| 574 | Toggle Kind Filter Menu | `inspector::ToggleKindFilterMenu` | `DeltaInspector` | Delta Inspector | `ctrl-f` | ^F |  | `inspector` |  |
| 575 | Toggle Line Numbers | `pane::ToggleLineNumbers` | `FileViewer` | File pane | `cmd-;` | ⌘; | `ctrl-;` | `pane` |  |
| 576 | Toggle Model Picker Pane | `thread_view::model_picker::ToggleModelPickerPane` | `?` |  | `shift-tab` | ⇧⇥ |  | `thread_view::model_picker` | contexto montado em runtime ou não resolvido |
| 577 | Toggle Model Picker Pane | `thread_view::model_picker::ToggleModelPickerPane` | `?` |  | `tab` | ⇥ |  | `thread_view::model_picker` | contexto montado em runtime ou não resolvido |
| 578 | Toggle Model Picker Sources | `thread_view::model_picker::ToggleModelPickerSources` | `?` |  | `cmd-b` | ⌘B |  | `thread_view::model_picker` | contexto montado em runtime ou não resolvido |
| 579 | Toggle Model Selector | `thread_view::action::ToggleModelSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070035) |
| 580 | Toggle Model Selector | `thread_view::action::ToggleModelSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a07000d) |
| 581 | Toggle Model Selector | `thread_view::action::ToggleModelSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar11) |
| 582 | Toggle Outline | `pane::ToggleOutline` | `FileViewer` | File pane | `cmd-shift-o` | ⌘⇧O | `ctrl-shift-o` | `pane` |  |
| 583 | Toggle Palette Ask Mode | `delta::command_palette::TogglePaletteAskMode` | `CommandPalette` | Command palette | `tab` | ⇥ |  | `delta::app` |  |
| 584 | Toggle Project Panel Focus | `delta_common::window_chrome::ToggleProjectPanelFocus` | `—` | Anywhere | `cmd-shift-e` | ⌘⇧E |  | `delta::app` |  |
| 585 | Toggle Project Panel Focus | `delta_common::window_chrome::ToggleProjectPanelFocus` | `—` | Anywhere | `ctrl-shift-e` | ^⇧E |  | `delta::app` | ramo Linux/Windows do código (if/else de plataforma) |
| 586 | Toggle Project Panel Focus | `delta_common::window_chrome::ToggleProjectPanelFocus` | `ProjectPanel` | Project panel | `cmd-w` | ⌘W | `ctrl-w` | `delta::app` |  |
| 587 | Toggle Right-Side Drawer | `delta_common::window_chrome::ToggleRightSidebar` | `—` | Anywhere | `cmd-r` | ⌘R |  | `delta::app` |  |
| 588 | Toggle Right-Side Drawer | `delta_common::window_chrome::ToggleRightSidebar` | `?` |  | `ctrl-r` | ^R |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 589 | Toggle Runner Selector | `thread_view::action::ToggleRunnerSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a07003e) |
| 590 | Toggle Runner Selector | `thread_view::action::ToggleRunnerSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070017) |
| 591 | Toggle Runner Selector | `thread_view::action::ToggleRunnerSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar10) |
| 592 | Toggle Seen | `diff_view::ToggleSeen` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `cmd-alt-y` | ⌥⌘Y |  | `diff_view` |  |
| 593 | Toggle Seen | `diff_view::ToggleSeen` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `ctrl-alt-y` | ^⌥Y |  | `diff_view` |  |
| 594 | Toggle Seen All | `diff_view::ToggleSeenAll` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `cmd-shift-y` | ⌘⇧Y |  | `diff_view` |  |
| 595 | Toggle Seen All | `diff_view::ToggleSeenAll` | `DiffView && !CommentCursor` | Diff View and not Comment Cursor | `ctrl-shift-y` | ^⇧Y |  | `diff_view` |  |
| 596 | Toggle Selected Row | `inspector::ToggleSelectedRow` | `DeltaInspector` | Delta Inspector | `alt-enter` | ⌥↵ |  | `inspector` |  |
| 597 | Toggle Selected Row | `inspector::ToggleSelectedRow` | `DeltaInspector` | Delta Inspector | `enter` | ↵ |  | `inspector` |  |
| 598 | Toggle Sidebar | `delta::ToggleSidebar` | `?` |  | `ctrl-b` | ^B |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 599 | Toggle Sidebar | `delta::ToggleSidebar` | `DeltaWindow` | Delta Window | `cmd-b` | ⌘B |  | `delta::app` |  |
| 600 | Toggle Soft Wrap | `pane::ToggleSoftWrap` | `FileViewer` | File pane | `cmd-;` | ⌘; | `ctrl-; / ctrl-shift-w / alt-z` | `pane` |  |
| 601 | Toggle Thinking | `delta_common::thread_view::thinking_selector::ToggleThinking` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070047) |
| 602 | Toggle Thinking | `delta_common::thread_view::thinking_selector::ToggleThinking` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070021) |
| 603 | Toggle Thinking | `delta_common::thread_view::thinking_selector::ToggleThinking` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar7) |
| 604 | Toggle Thinking Selector | `delta_common::thread_view::thinking_selector::ToggleThinkingSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a070050) |
| 605 | Toggle Thinking Selector | `delta_common::thread_view::thinking_selector::ToggleThinkingSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (&DAT_10a07002b) |
| 606 | Toggle Thinking Selector | `delta_common::thread_view::thinking_selector::ToggleThinkingSelector` | `ThreadView` | Thread | `?` | ? |  | `thread_view::action` | contexto DAT_10a06ffd4 = "ThreadView" (certeza média); atalho não resolvido (puVar8) |
| 607 | Toggle Thread Bookmarked | `delta::ToggleThreadBookmarked` | `?` |  | `cmd-d` | ⌘D |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 608 | Toggle Thread History | `delta::ToggleThreadHistory` | `—` | Anywhere | `cmd-y` | ⌘Y |  | `delta::app` |  |
| 609 | Toggle Thread Pinned | `delta::ToggleThreadPinned` | `?` |  | `cmd-alt-p` | ⌥⌘P |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 610 | Toggle Thread Read Status | `delta::ToggleThreadUnread` | `DeltaWindow` | Delta Window | `cmd-shift-u` | ⌘⇧U |  | `delta::app` |  |
| 611 | Toggle Thread Read Status | `delta::ToggleThreadUnread` | `DeltaWindow` | Delta Window | `ctrl-shift-u` | ^⇧U |  | `delta::app` |  |
| 612 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `DiffView` | Diff View | `cmd-alt-shift-t` | ⌥⌘⇧T |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 613 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `DiffView` | Diff View | `f14` | f14 |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 614 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `DiffView` | Diff View | `scrolllock` | scrolllock |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 615 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `Editor6` | Text editor | `cmd-alt-shift-t` | ⌥⌘⇧T |  | `editor6` |  |
| 616 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `Editor6` | Text editor | `f14` | f14 |  | `editor6` |  |
| 617 | Toggle Typewriter Mode | `editor_actions::ToggleTypewriterMode` | `Editor6` | Text editor | `scrolllock` | scrolllock |  | `editor6` |  |
| 618 | Toggle Zoom | `pane::ToggleZoom` | `FileViewer` | File pane | `shift-escape` | ⇧⎋ |  | `pane` |  |
| 619 | Turn Comment Into Note | `editor_actions::TurnCommentIntoNote` | `?` |  | `?` | ? |  | `thread_view::action` | contexto montado em runtime ou não resolvido; atalho não resolvido (puVar10) |
| 620 | Typewriter Down | `editor_actions::TypewriterDown` | `DiffView` | Diff View | `cmd-alt-down` | ⌥⌘↓ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 621 | Typewriter Page Down | `editor_actions::TypewriterPageDown` | `?` |  | `?` | ? |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…"); atalho não resolvido (&DAT_10a086520) |
| 622 | Typewriter Page Down | `editor_actions::TypewriterPageDown` | `DiffView` | Diff View | `?` | ? |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta); atalho não resolvido (&DAT_10a086520) |
| 623 | Typewriter Page Up | `editor_actions::TypewriterDown>(auStack_29f0,"cmd-alt-down",0xc,"E",0x21) ; <gpui::keymap::binding::KeyBinding>::new:: <editor_actions::TypewriterPageUp` | `?` |  | `cmd-alt-pageup` | ⌥⌘PgUp |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 624 | Typewriter Page Up | `editor_actions::TypewriterPageUp` | `DiffView` | Diff View | `cmd-alt-pageup` | ⌥⌘PgUp |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 625 | Typewriter Up | `editor_actions::TypewriterUp` | `?` |  | `cmd-alt-up` | ⌥⌘↑ |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 626 | Typewriter Up | `editor_actions::TypewriterUp` | `DiffView` | Diff View | `cmd-alt-up` | ⌥⌘↑ |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 627 | Undo | `editor_actions::Undo` | `?` |  | `cmd-z` | ⌘Z |  | `editor6` | contexto: string de 33 bytes começada por "E" (provável Editor && !(…), rótulo "Text editor and not (Embedded i…") |
| 628 | Undo | `editor_actions::Undo` | `DiffView` | Diff View | `cmd-z` | ⌘Z |  | `diff_view` | contexto DAT_109580cb8 = "DiffView" (certeza alta) |
| 629 | Use Selection For Find | `editor_search_bar::UseSelectionForFind` | `Editor6 \| Editor6 && !formatter_intercepted` | Editor6 \| Editor6 and not formatter_intercepted | `cmd-e` | ⌘E |  | `editor_search_bar` |  |
| 630 | View All Subthreads | `thread_view::subthread_picker::ViewAllSubthreads` | `?` |  | `cmd-j` | ⌘J |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 631 | View All Subthreads | `thread_view::subthread_picker::ViewAllSubthreads` | `?` |  | `ctrl-j` | ^J |  | `delta::app` | contexto montado em runtime ou não resolvido |
| 632 | View Comment | `editor6::ViewComment` | `CommentCursor` | Comment Cursor | `alt-enter` | ⌥↵ |  | `editor6` |  |
| 633 | View Keymap | `delta::ToggleKeyboardShortcuts` | `—` | Anywhere | `cmd-/` | ⌘/ |  | `delta::app` |  |
| 634 | View Keymap | `delta::ToggleKeyboardShortcuts` | `?` |  | `ctrl-/` | ^/ |  | `delta::app` | contexto montado em runtime ou não resolvido |

## 6. Cruzamento com o Trama

Referências do lado do Trama: `settings.schema.json`, `docs/settings.md` e `CONTEXT.md`. Do lado da referência: as chaves da seção 4.

### 6.1 Settings da referência que o Trama já tem (ou tem equivalente)

| Referência (tela) | Chave da referência | No Trama | Diferença |
|---|---|---|---|
| New Thread Checkout | `native.new_thread_checkouts.<projeto>` (`isolated` \| `local` \| `git_worktree`) | `workspace.new_thread_checkout` (`local` \| `isolated`), mais `workspace.isolated_checkout_dir`, `isolated_idle_days` e `prepare_timeout_secs` | Na referência, o valor é por projeto e editado num menu "Configure…". No Trama, vale por arquivo (instância ou workspace). O Trama não tem a opção "usar um git worktree existente". |
| Delta Worktree Starting Branch | `portable.repository_settings.<repo>.default_worktree_branch` | `git.starting_branch` (objeto por repositório; branch, tag ou commit) | Equivalente; o Trama aceita mais tipos de ref |
| Maximum Terminal Timeout (ms) | `portable.maximum_terminal_timeout_ms` | `terminal.max_timeout_ms` | Mesma semântica (0 ou ausente = sem limite) |
| Terminal Sandbox | `native.sandbox.enabled` (+ preset, writable_paths, allowed_hosts) | `sandbox.enabled` | O Trama não tem presets nem as listas "Always-Allowed" |
| Default Compaction Method | `portable.default_compaction_method` (`soft` \| `provider`) | `compaction.method` (`reference` \| `jev`), mais `summary_request`, `avoid_long_context` e `jev.*` | Valores diferentes; o Trama tem mais opções |
| Resume After Usage Limits Reset (experimental) | `portable.resume_after_usage_limit` | `auto_resume` (padrão `true`) | Mesma ideia; no Trama não é experimental |
| Enable MCP Servers | `portable.mcp_enabled` | `mcp.enabled`, mais `mcp.servers` e os timeouts | Na referência, os servidores ficam na conta (servidor) e só aceitam HTTPS remoto; o Trama os põe no arquivo e aceita stdio |
| Providers embutidos e custom | `native.model_providers`, `native.custom_providers` | `providers.<id>`; credenciais no cofre | Equivalente. Prompt Caching por modelo custom: o Trama tem `models.<id>` (ver `docs/settings.md`, "Cache do prompt") |
| Agent Connections | `native.registry_agents.<id>` | `agents.<id>` (`command`, `args`, `env`) | A referência instala agentes de um registro; o Trama só declara o comando (#71) |
| `.agents/prepare` | arquivo | `.trama/prepare` ou `.agents/prepare` | Equivalente |
| Skills (página) | arquivos `~/.agents/skills`, `.agents/skills` | `skills.directories`, `skills.listing_budget` | O Trama tem setting; a referência só lê caminhos fixos |
| Runners › Environment Variables | `native.runners.env` | `environments.<nome>` e o cofre `secrets` | Outra semântica: a referência injeta variáveis no runner de nuvem; o Trama define ambientes remotos (ssh/docker) |
| Keymap | `native.keymap` | nada | — |

### 6.2 Settings da referência que faltam no Trama e fazem sentido na interface do M6

| Página | Título | Chave da referência | Por que faz sentido |
|---|---|---|---|
| General | Default Shell | `native.default_shell` | O M6 terá terminal interativo (a proposta da `settings-reference.md` é `terminal.shell`) |
| General | Agent Notifications, Agent Completion Sound | `native.os_notifications`, `native.play_sound_when_agent_done` | Notificação de fim de turno no desktop |
| General | System Notifications (só UI) | — | Estado da permissão do macOS e o teste |
| General | Keep Computer Awake | `native.prevent_system_sleep` | Turnos longos |
| General | Proxy | `native.proxy` | Rede corporativa. A dúvida é se o runtime do Trama respeita proxy hoje |
| General | Restart to Update When Inactive | `native.automatic_update_restart` | Só se o Trama tiver auto-update |
| Appearance | Color mode, Dark Theme, Diff Colors, Diff Markers | `portable.appearance`, `dark_theme`, `diff_color_scheme`, `diff_signs` | A interface precisa disso |
| Appearance | UI, Prose e Code: família e tamanho; Font Ligatures | `ui_font_*`, `font_family`, `prose_font_size`, `buffer_font_family`, `code_font_size_px`, `ligatures` | Idem |
| Appearance | Content Width, Constrain Wide Content, Center Content | `thread_layout.*` | Layout da thread |
| Sidebar | Group By, Sort By, Threads Per Project, Subthreads Per Thread, Subthreads, Show Branch Diff Stats | `thread_list.*`, `show_thread_diff_stats` | Sidebar de projetos e threads (screenshots 2, 3, 6) |
| Sidebar | Hidden Projects | `thread_list.hidden_projects` | Idem |
| LLM Providers | Model picker: Hidden Models, favoritos, Additional Models | `model_picker.*` | Seletor de modelo no composer (screenshot 3, "kimi-for-coding") |
| LLM Providers | Fast model | `model_preferences.provider_roles` | Títulos de thread e resumos. Hoje o Trama gera títulos? Não verifiquei |
| Thread | Send With Modifier, Cursor After Send, Collapse All Tools, Image Display | `send_message_with_modifier`, `cursor_after_send`, `collapse_tool_activity`, `thread_layout.image_display` | Composer e transcript |
| Thread | Personal AGENTS.md | arquivo | O Trama lê regras pessoais? Não verifiquei nesta pesquisa |
| Thread | Agent Thread Creation | `agent_thread_creation` | Se o agente do Trama puder criar threads |
| Subagents | Delegation, Max Agents Per Thread/Overall, Allow Model Overrides, Agent Profiles | `subagent_*`, `subagents.profiles` | O Trama tem threads filhas (M5/M5b), mas não perfis de subagente |
| Pane | Line Numbers, Soft Wrap, Default Diff Base | `file_pane.*`, `default_diff_base` | Painel de arquivos e diff (screenshots 6 e 7) |
| Keymap | página inteira | `native.keymap` | Pedido explícito de interface igual |

### 6.3 Settings da referência que não fazem sentido no Trama (hoje)

| Título | Chave | Motivo |
|---|---|---|
| Sync Threads Across Devices | `native.account_thread_sync` | O Trama não tem conta na nuvem |
| Default Visibility | `portable.default_thread_visibility` | Sem upload nem organização |
| Mention and Invitation Notifications | `native.mention_notifications` | Sem colaboração multiusuário |
| Owners (sidebar) | `thread_list.owners` | Uma pessoa só |
| Tag Filter, Manage All Tags, Show Tag Names, Favorite Tags | `thread_list.tags`, `favorite_tags`, `show_thread_tag_names` | Só se o Trama adotar tags; hoje o vocabulário não tem tag |
| Runners: Run Turns on This Machine, Machine Name, Preferred Runner Size, Cloud Runner Rules | `local_machine_runners`, `cloud_runner_size`, `cloud_instructions` | Sem cloud runner (os ambientes do Trama são outra coisa) |
| Integrations › GitHub App | servidor | Sem GitHub App |
| Account and Subscription, Usage (staff), Production Database | servidor | Sem conta nem staff |
| Change Build Icon | `portable.app_icon` | Canais de build da referência (dev/trunk/nightly) |
| Chat Mode, Roundtable | `chat_mode`, `roundtable` | Colaboração em tempo real |
| Note Tools, Line Annotations in File Reads | `note_tools`, `read_file_annotations` | Recursos da referência ligados ao histórico dela; só se o Felipe quiser |
| Unread Section | `native.unread_section` | Experimental; pode entrar com a sidebar, se o Felipe quiser |
| Open in Delta Links | `pull_request_thread_links` | Depende de link compartilhável da thread |
| Node Executable | `native.node_path` | O Trama não instala agentes ACP por npm (#71) |
| Desktop notifications (web) | — | Sem cliente web |

### 6.4 Settings que o Trama tem e a referência não

`model` (modelo padrão de thread nova), `hooks.*` e os campos do Claude Code (`disableAllHooks`, `enabledPlugins`…), `redaction.*`, `external_edits.*`, `machine.*` (monitor da máquina), `permissions.allow`, `usage.retention_days`, `secrets`, `workspace.members` (workspace virtual) e `compaction.jev.*`.

A tela de Settings do Trama precisa de páginas para elas, ou elas ficam só no JSON. Isso é uma decisão de produto.

## 7. O que não consegui confirmar

1. **A ordem das linhas em cada página**, exceto a parte visível da General. O registro no binário segue outra ordem (na General, começa por Updates). A ordem das seções abaixo de Notifications na General é desconhecida.
2. **O título exato** de `appearance.color-mode` e `appearance.code-font-family`: os destinos de navegação os listam sem título.
3. **Os rótulos de opção com espaço** ("Full Width", "Next User Message", "Only When Asked"…): as strings vêm coladas. "Only When Asked", "Last Prompted" e "Creation Time" aparecem com espaço; os outros, não sei. Também não achei o rótulo do nível automático de Delegation.
4. **Os nomes dos presets do Terminal Sandbox**, além de "Restricted".
5. **A descrição da linha Enable MCP Servers.**
6. **O comportamento exato da busca** (substring, prefixo ou fuzzy) e se ela abre a página ou mostra resultados de várias páginas juntos. O componente de destaque existe.
7. **O `View Docs`**: assumi que abre `https://delta.dev/docs`. O `Share Feedback`: assumi que abre o `FeedbackModal`.
8. **O ícone de link do topo**: o texto `Copy Link for Settings Window` vem das strings; não vi o tooltip.
9. **O Keymap**:
   - 133 linhas da tabela têm atalho não resolvido, e 234 têm contexto montado em runtime ou não resolvido; essas são as do `delta_app::app`, do `thread_view::action` e as de contexto `E…` do `editor6`;
   - 32 linhas têm a ação numa vtable anônima não ligada;
   - **o decompilado é da 0.26.1, e o app do Felipe é 0.28.x**: atalhos podem ter mudado entre as versões;
   - não confirmei se a busca do Keymap casa o contexto, se `Unassigned` aparece para ações sem atalho, nem o layout do `BindingEditor` (modal, painel ou linha expandida);
   - não vi o grupo `Customized`.
10. **As cores exatas**: as que estão na seção 2 são estimativas do PNG, não valores do tema. O tema `Delta One Dark` está no binário, mas não extraí a paleta.
11. **As páginas** LLM Providers, Runners, MCP, Skills, Integrations e Pane só foram vistas pelas strings. Não há screenshot delas, então layout, ícones e espaçamento são desconhecidos.
