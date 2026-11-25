# M6: tecnologia e visual da interface de referência (pesquisa para o grill)

> Nota posterior ao grill: as conclusões abaixo que proíbem os crates GPL do Zed valiam pelo ADR 0001 da época. O Felipe decidiu passar o Trama para a GPL e usar esses crates (L01 e L11 de `docs/grill/m6-grill-with-docs.md`, ADR 0009).

Convenções: `[F]` é fato lido na fonte citada. `[M]` é medida feita no pixel dos screenshots. `[I alta|média|baixa]` é inferência. Os caminhos do decompilado são relativos a `~/Projects/delta/decompiled/`. No decompilado, `delta` aparece trocado por `trama` (o crate `delta_appearance` aparece como `trama_appearance`) e `zed` por `jamal`. Os screenshots e o binário instalado usam os nomes reais.

Fontes usadas:

- `strings -a` do binário instalado `/Applications/Delta.app/Contents/MacOS/delta-app`, assinado em 20/11/2026 (Zed Industries, Inc., MQ55VZLNZQ). As citações `str:` deste documento vêm daí. **Atenção:** o binário decompilado em `~/Projects/delta/` é mais antigo (assinatura de 12/11/2026, `README.md` §2). Os nomes de crate e de tipo batem entre os dois, mas o commit do GPUI (§1.1) é o do binário instalado.
- O decompilado, os arquivos de `~/Projects/delta/` (`rust-crates-all.txt`, `internal-crates-by-src-paths.txt`, `DESIGN.md`, `symbols/`) e as notas `settings-reference.md` e `m4-reference-runtime.md`.
- Screenshots 2 a 8 do Felipe, com perfil Display P3. Converti cada um para sRGB (ImageCms) antes de amostrar as cores. Os screenshots 2, 3, 4, 5 e 6 estão em escala 2x: o botão vermelho do semáforo mede 28 px, ou seja, 14 pt. Os 7 e 8 estão reduzidos (o semáforo mede 18 px) e saíram cerca de 3 níveis mais escuros em todos os fundos (`#101214` contra `#131519`). Por isso as cores deles valem só como aproximação.
- Web: a API do crates.io, `raw.githubusercontent.com/zed-industries/zed/<commit>/…/Cargo.toml` e a API do GitHub para a data do commit.

Não rodei o app (ADR 0001). O único "uso" do binário foi ler as strings dele, o que é análise estática.

---

## 0. O que mais pesa na decisão

1. **O GPUI da referência é o do repositório do Zed, por dependência git, no commit `9925feb84c0cf10a63f1641b8f9789c11fada4de` (16/11/2026).** Não vem do crates.io. O `gpui` publicado no crates.io é o 0.2.2, de 22/10/2025, um ano mais velho, e ainda não tem a divisão em `gpui_platform`/`gpui_macos`/`gpui_apple` que a referência usa (§1, §2).
2. **A referência embute crates do Zed sob GPL-3.0-or-later:** `ui`, `theme`, `icons`, `menu`, `component` e `syntax_theme`. Pela ADR 0001, o Trama não pode usar nenhum deles. O Trama pode usar o `gpui` e os crates de plataforma, que são Apache-2.0. A camada de componentes (botão, label, toggle, lista, tooltip, menu de contexto, escalas Radix, tokens de tema) o Trama escreve do zero (§2.2).
3. **O tema é `Delta One Dark`/`Delta One Light`, um tema próprio que não é o One Dark do Zed.** A paleta medida no pixel está na §3.2. Fundo do conteúdo `#131519`, sidebar `#191c20`, borda `#25292f`, texto `#dee0e2`, texto secundário `#adb1b7`, placeholder `#878d96`, acento azul `#73ade8`, verde do badge `#7bd979`.
4. **Fontes embutidas:** IBM Plex Sans é a de UI e de prosa (`.ZedSans`), Lilex é a monoespaçada (`.ZedMono`) e os títulos de grupo das settings usam Lilex. As duas são OFL, então o Trama pode embutir. **Ícones:** o conjunto do Zed, derivado do Lucide (ISC), mais cerca de 90 ícones próprios do Delta (`icons/delta/*`), que são proprietários.
5. **A UI e o runtime rodam no mesmo processo.** O `delta-app` tem dentro o banco, o runner, o scheduler e os agentes, expostos como entidades GPUI. O CLI `delta` é só um cliente IPC, por socket Unix, do app. Se o app não está aberto, o CLI sobe uma instância sem janela (`--no-window --private-ipc --stdin-lease`) (§4).
6. **Custo de build:** a dependência git clona o repositório inteiro do Zed, e o shader Metal compila com o `xcrun metal` (o Xcode está instalado). O disco tem hoje 28 GiB livres, perto do limite de 20 GiB do portão. Não medi o tempo de compilar o GPUI (§2.3).

---

## 1. Framework de UI e versão

### 1.1 GPUI do repositório do Zed, por git

- [F] Os caminhos de fonte embutidos no binário instalado mostram duas fontes git do repositório do Zed, as duas no mesmo commit curto `9925feb` (str: `/Users/runner/.cargo/git/checkouts/zed-a70e2ad075855582/9925feb/crates/gpui/src/…`, 386 ocorrências, e `…/zed-22f10a09888369ba/9925feb/crates/scheduler/src/…`, 40 ocorrências). Dois hashes de checkout para o mesmo commit indicam duas URLs ou duas declarações do mesmo repositório no `Cargo.toml` deles [I média].
- [F] Commit completo: `9925feb84c0cf10a63f1641b8f9789c11fada4de`, "gpui_web: Drop Shift from symbol keystrokes (#67052)", de 2026-11-16T17:34:29Z (API do GitHub). No `crates/gpui/Cargo.toml` desse commit, a versão é `0.2.2` e a licença é `Apache-2.0`.
- [F] O binário decompilado (o mais antigo) traz o disambiguator `gpui[d341f75ff31d0e2d]` (por exemplo em `_gpui/key_dispatch/Replay__08a1db94.c`). Não dá para tirar o commit dele.
- [F] A renderização é Metal, pelos crates `gpui_macos` e `gpui_apple` (str: `…/9925feb/crates/gpui_macos/src/…` e `…/crates/gpui_apple/src/…`) e pelo `objc2_metal` (`rust-crates-all.txt`: 69 símbolos). O layout usa `taffy` (30 símbolos) e a acessibilidade usa `accesskit` e `accesskit_macos` (`DESIGN.md` §1). Os SVGs são rasterizados por `resvg`, `usvg` e `tiny_skia`.

### 1.2 Crates do Zed embutidos (do checkout `9925feb`)

Contagem de caminhos de fonte no binário instalado (str). A licença vem do `Cargo.toml` de cada crate no mesmo commit (raw.githubusercontent).

| Crate do Zed | Ocorrências | Licença | Papel |
|---|---:|---|---|
| `gpui` | 386 | Apache-2.0 | framework |
| `ui` | 105 | **GPL-3.0-or-later** | componentes: `button`, `label`, `toggle`, `context_menu`, `tooltip`, `list`, `tab`, `tab_bar`, `divider`, `keybinding`, `scrollbar`, `popover_menu`, `indent_guides`, `tree_view_item`, `chip`, `banner`, `callout`, `avatar`, `facepile`, `indicator`, `count_badge`, `diff_stat`, `data_table`, `notification`, `progress`, `disclosure`, `choice_card`, `redistributable_columns` (pastas em `_ui/components/`); estilos `animation`, `color`, `typography` (`_ui/styles/`) |
| `scheduler` | 40 | Apache-2.0 | executor |
| `gpui_macos` | 11 | Apache-2.0 | plataforma macOS |
| `theme` | 10 | **GPL-3.0-or-later** | `ThemeColors`, `GlobalTheme`, registro de temas, escalas Radix (`_theme/registry`, `_theme/scale`) |
| `gpui_apple` | 8 | Apache-2.0 | Metal/CoreText |
| `util`, `sum_tree`, `path`, `http_client` | 7, 5, 3, 3 | Apache-2.0 (`publish = false`) | utilitários |
| `gpui_tokio` | 2 | Apache-2.0 | ponte tokio ↔ executor do GPUI |
| `component`, `syntax_theme` | 1, 1 | **GPL-3.0-or-later** | registro de componentes e tema de sintaxe |
| `menu` | (44 símbolos em `rust-crates-all.txt`) | **GPL-3.0-or-later** | ações de menu (`menu::Confirm` etc.) |
| `icons` | (2 símbolos) | **GPL-3.0-or-later** | o enum `IconName` (`__icons/IconName_ui_…`) |
| `askpass`, `mermaid_render`, `copilot_chat`, `open_ai`, `anthropic`, `google_ai`, `language_model*`, `html_to_markdown`, `cloud_api_client`… | 2 a 5 | variadas | fora da UI |

O Zed também tem `markdown`, `picker`, `editor`, `workspace`, `project_panel` e `terminal_view`, e a referência **não** usa os do Zed. Os crates `markdown`, `picker` e `project_panel` dela são locais (§1.3), e não há `workspace`, `editor`, `terminal_view` nem `title_bar` do Zed no binário (`rust-crates-all.txt` não lista esses nomes; o único editor é o `editor6`). [F]

### 1.3 Crates de UI próprios da referência (caminho `crates/<nome>/src`, sem checkout)

[F] str, caminhos relativos `crates/…` (repositório próprio): `delta_app` (58), `delta_common` (101, com `thread_view` e `delta_theme`), `thread_view` (72), `editor6` (43, o editor próprio), `pane` (20), `delta_settings_ui` (24), `diff_view` (11), `markdown` (11, próprio), `picker` (5, próprio), `inspector` (7), `inline_terminal` (5), `terminal_display` (1), `project_panel` (1, próprio), `changes_panel` (1), `document_ui` (2), `image_viewer` (2), `text_input` (1), `editor_search_bar` (1), `selection` (1), `comment_set` (12), `log_viewer` (3), `licenses_ui` (1), `mobile_ui` (10), `delta_icons` (1), `delta_appearance` (1), `assets` (2).

Bibliotecas de terceiros ligadas à UI:

- **Terminal:** libghostty, por um crate git próprio `delta-terminal` (str: `…/checkouts/delta-terminal-ceddf2afbd07bf06/06991b1/src/…`; símbolos `ghostty_terminal_new`, `ghostty_terminal_vt_write`, `ghostty_terminal_grid_ref` em `rust-crates-all.txt`). Não é o `alacritty_terminal` do Zed. [F]
- **Fontes:** `font-kit` num fork por git (`…/checkouts/font-kit-2de8721bb3347bf4/94b0f28/…`), `core-text` e `core-foundation` por git (`…/core-foundation-rs-…/39a3955/…`), `fontdb` e `rustybuzz`. [F]
- **Markdown:** `pulldown_cmark`, `tree_sitter_markdown`, `html5ever` e `lol_html`. **Math:** `ratex_*` com as fontes KaTeX (str: `KaTeX_Fraktur-Regular.ttf`…). **Diagramas:** `merman_core`/`merman_render`, um render de Mermaid em Rust. **Árvore de sintaxe:** `tree-sitter` por git (`…/tree-sitter-…/803c6eb/…`). [F]

### 1.4 Janelas

- [F] Janela principal com titlebar custom e semáforos embutidos (screenshots 2, 3, 6, 7 e 8). Settings numa janela separada, com semáforos próprios (screenshots 4 e 5), módulo `delta_app::settings_window` (`_gpui/app/…/settings_window/registry_agents/…` em `_trama_settings_ui/components/SettingsRow__…`).
- [F] `DESIGN.md` §1: classe de janela própria `TramaZGPUWindow` e bounds persistidos em `window_bounds.json`.

---

## 2. Dá para usar o GPUI como dependência hoje?

### 2.1 Situação no crates.io (consultada em 24/11/2026)

| Crate | crates.io | Observação |
|---|---|---|
| `gpui` | **0.2.2**, de 22/10/2025, Apache-2.0 (as versões 0.2.0, 0.2.1 e 0.2.2 são de out/2025; a 0.1.0, de 2022, foi yanked e era MIT) | o commit `9925feb` ainda declara `0.2.2`, mas o código é um ano mais novo. Publicar não está desligado no `Cargo.toml` (não há `publish = false`) |
| `gpui_platform`, `gpui_apple`, `gpui_shared_string` | **não existem** | sem eles não há janela no macOS no GPUI atual. O `gpui_platform` aparece só como dev-dependency do `gpui`, e é o crate que monta a aplicação |
| `gpui_macos` | existe, mas **é de terceiros** (Rhein-Industries, "macOS design system for GPUI Kit", 0.1.1) | não é o do Zed |
| `gpui_util` | 0.2.2, de 22/10/2025 | — |
| `sum_tree`, `util`, `collections`, `refineable`, `gpui_macros`, `http_client` | `publish = false` no commit `9925feb` | dependências do `gpui`; vêm só pelo git |
| `scheduler` | o nome no crates.io é de outro projeto (2016) | o do Zed vem só pelo git |
| `gpui-component` (longbridge) | 0.11.0, de 23/11/2026, Apache-2.0 | depende de `gpui-pre =0.3.14`, uma republicação do GPUI por terceiros, e não do crate oficial |

Fontes: `https://crates.io/api/v1/crates/<nome>` e `raw.githubusercontent.com/zed-industries/zed/9925feb84c0c…/crates/<nome>/Cargo.toml`.

Conclusão [I alta]: há três caminhos.

- **(a) Git pinado num commit do Zed**, como a referência faz. O Trama ganha a mesma API e a mesma divisão de crates. O custo é o clone do repositório do Zed e a atualização manual do `rev`.
- **(b) O `gpui 0.2.2` do crates.io.** É um ano mais velho e não tem os crates de plataforma separados, então a API diverge da referência.
- **(c) `gpui-component`/`gpui-pre`.** Não é a dependência oficial que a ADR 0001 cita.

A ADR 0001 ("Código do Zed entra só como dependência oficial sob Apache-2.0, como o `gpui` no M6") cabe em (a) e em (b).

### 2.2 Licenças: o que o Trama pode e o que não pode usar

- [F] Apache-2.0, permitidos: `gpui`, `gpui_platform`, `gpui_macos`, `gpui_apple`, `gpui_util`, `gpui_shared_string`, `gpui_tokio`, `scheduler`, `sum_tree`, `util`, `collections`, `refineable`, `gpui_macros` e `http_client`.
- [F] GPL-3.0-or-later, proibidos pela ADR 0001: `ui`, `theme`, `icons`, `menu`, `component`, `syntax_theme`, `markdown` e `picker`.
- Consequência [I alta]: a parte "de design system" da referência (o `ui` e o `theme` do Zed) o Trama precisa escrever sem olhar o código deles. O mesmo vale para tokens de tema, componentes, enum de ícones, menu de contexto, tooltip, toggle e keybinding hint. Os ícones SVG do Zed vêm do Lucide (ISC, str: `icons/LICENSES`, conferido em `assets/icons/LICENSES` no commit), então o Trama pode usar o **Lucide direto**. Os ícones `icons/delta/*` e as imagens `images/delta/*` são da referência e não entram.
- [F] As fontes IBM Plex Sans (`fonts/ibm-plex-sans/license.txt`) e Lilex (`fonts/lilex/OFL.txt`) são OFL e podem ser embutidas.

### 2.3 Custo de compilar

O que confirmei:

- [F] No commit `9925feb`, o `gpui_apple/build.rs` gera bindings com `cbindgen` e, sem a feature `runtime_shaders`, compila os shaders Metal no build pelo `xcrun`. A máquina tem o Xcode completo (`xcode-select -p` → `/Applications/Xcode.app/Contents/Developer`). Com `runtime_shaders` (feature do `gpui_macos`/`gpui_apple`), o shader compila na hora de rodar, e o build dispensa o `xcrun metal`.
- [F] O `gpui` tem features `default = ["font-kit", "wayland", "x11", "windows-manifest"]`. As de Linux e Windows não pesam no macOS, porque ficam atrás de `cfg(target_os)`.
- [F] A lista de dependências do `gpui` é grande: `taffy`, `resvg`, `usvg`, `image`, `icu_segmenter`, `accesskit`, `lyon_path`, `ttf-parser`, `schemars`, `etagere`… No macOS, somam-se `objc2-*`, `async-tungstenite`, `dioxus-devtools-types` e `subsecond` (hot reload).
- [F] O Zed fixa o Rust `1.98.1` no `rust-toolchain.toml` do commit `9925feb`. O Trama compila com o `rustc 1.90.0`. Usar o GPUI desse commit deve exigir subir o toolchain do Trama [I média].
- [F] Disco livre agora: 28 GiB (`df -h ~`). O portão recusa commit abaixo de 20 GiB (`CLAUDE.md`).

O que não medi, e o grill precisa: o tempo de compilar o GPUI do zero e com sccache quente, o tamanho do `target/` e o tamanho do clone do Zed em `~/.cargo/git/db`. O clone traz o repositório inteiro, e a dependência git do cargo busca o histórico. A estimativa [I baixa] é de alguns GB e de vários minutos no primeiro build. Precisa de um spike medido como o `m4c-build-speed.md`.

Implicação para o portão [I alta]: o `scripts/quality.py` valida os crates que dependem do crate tocado. Se o crate da UI depender do `trama-runtime`, todo commit no runtime recompila e testa a UI, e o GPUI vai junto. Vale decidir se a UI fica num crate (ou binário) folha e se os testes dela entram no `commit` de crates não-UI.

---

## 3. Tema visual

### 3.1 Nome, formato e fallback

- [F] Os temas selecionáveis são `Delta One Dark` e `Delta One Light` (str: `delta_appearance::settings_integrationDelta One LightDelta One Dark`; `settings-reference.md` §2.1). Os fallbacks internos são `One Dark` e `Zed (Default)` (str ao lado de `ThemeNotFoundError`/`IconThemeNotFoundError`).
- [F] Os temas são arquivos JSON embutidos: `themes/delta-one.json` e `themes/one.json` (str: `…licenses.mdthemes/delta-one.jsonthemes/one.jsonfonts…`). O formato é o `ThemeFamilyDocument` → `ThemeDocument` do `delta_common::delta_theme` (`__trama_common/trama_theme/ThemeFamilyDocument_…`, `ThemeDocument_…`, `WindowBackgroundDocument_…`, `PlayerColorDocument_…`, `HighlightStyleDocument_…`, `DiffColorSchemesDocument_…`).
- [F] Os tokens do documento seguem o esquema de cores de tema do Zed (str, linha com `border border_variant border_focused border_selected border_transparent border_disabled elevated_surface_background surface_background element_background element_hover element_active element_selection_background drop_target_background ghost_element_* text_muted text_disabled text_accent icon_muted icon_disabled icon_accent status_bar_background title_bar_background title_bar_inactive_background toolbar_background tab_bar_background tab_inactive_background tab_active_background … panel_* pane_* scrollbar_* editor_* terminal_ansi_*`). A referência acrescenta `diff_color_schemes` (`green_red` e `blue_orange`; str "invalid diff_color_schemes in bundled theme") e `background.appearance` (`opaque` | `transparent` | `blurred`).
- [F] As escalas Radix inteiras estão em texto no binário: Slate, White, Bronze e as outras, em hex RGBA (str, linha com `#111113ff #18191bff #212225ff #272a2dff … Slate #ffffff0d … White …`). Elas vêm do `theme::scale` do Zed (`_theme/scale/ColorScales__04f28e60.c`).
- **Não consegui extrair o conteúdo de `delta-one.json`.** O nome aparece, mas o JSON não está em texto no binário (nem `"Delta One Dark"` dentro de um JSON, nem hex de tema). O asset parece comprimido [I média: o binário traz zstd e lz4_flex]. A paleta da §3.2 é então **medida no pixel**, não lida.
- [I média] A cor do texto e do fundo não parece ser a do One Dark do Zed, que é mais claro e azulado. Não conferi os valores do Zed, porque o binário dele também não traz o tema em texto.

### 3.2 Paleta medida (sRGB, screenshots 2, 3, 4, 5 e 6, os nítidos)

| Papel (nome de token provável) | Hex | Onde medi |
|---|---|---|
| Fundo do conteúdo, da thread e das settings (`background`/`editor_background`) | `#131519` | img 2, 3 e 4, área vazia; img 6, painel de arquivos |
| Fundo da sidebar esquerda (`panel_background`/`surface_background`) | `#191c20` | img 2, 3 e 4 |
| Titlebar sobre o conteúdo (`title_bar_background`) | `#17191d` | img 3 e 6, à direita do título |
| Titlebar sobre a sidebar | `#191c20` (igual à sidebar) | img 3 |
| Fundo do bloco de código/terminal no transcript | `#111216` | img 3 |
| Linha selecionada na sidebar (thread ativa) | `#272c32` | img 3, "Ask for current status in cortex" |
| Item selecionado na nav das settings | `#24282e` + borda 1 pt `#292d33` | img 4 ("General") e img 5 ("Keymap") |
| Item da nav com hover (cursor sobre o item) | `#262a30` | img 5 ("Integrations") [I média de que é hover] |
| Botão/elemento (`element_background`): Configure…, Send Test Notification, Update, send, chip de badge | `#212329` | img 3 e 4 |
| Chip de código inline no markdown | `#222429` | img 3 (`.gitmodules`) |
| Borda padrão (`border`): divisórias, bloco de código, botões, footer | `#25292f` | img 3 e 4 |
| Borda mais forte (`border_variant`/de input): search, input `/bin/zsh`, badge, divisória sidebar\|conteúdo nas settings | `#30343a` | img 4 |
| Divisória sidebar\|conteúdo e titlebar na janela principal | `#282c33` (o pixel central da linha antialiased) | img 3 |
| Divisória entre a nav e Keymap nas settings | `#282a30` | img 4 |
| Divisória sob o título de grupo ("Project Checkouts") | `#24282e` | img 4 |
| Texto primário (`text`) | `#dee0e2` | img 4, nítido. Na img 3 o texto parece `#eef0f2`, mas a img 3 foi reamostrada e o pico sai mais claro |
| Texto secundário (`text_muted`): descrições, nav não selecionada, chevrons, contexto do keymap, atalhos | `#adb1b7` | img 4 e 5 |
| Texto secundário da janela principal ("Projects", "Threads", "Thinking", "Ran 2 commands, thought", título da janela, saída de comando) | `#b8bcc2` a `#bec2c8` | img 3 (reamostrada; deve ser o mesmo `text_muted`) [I média] |
| Placeholder (`text_placeholder`): "Search settings...", `/bin/zsh`, "Search actions or keybindings" | `#878d96` | img 4 e 5 |
| Texto terciário pequeno ("18ms") | `#7e8086` | img 3 |
| Acento (`text_accent`/`icon_accent`): caret do input, ícone ativo no header do painel de arquivos | `#73ade8` | img 4 (caret) e img 6 (ícone de árvore ativo) |
| Trilho do toggle ligado | `#3a526c` (o acento escurecido, cerca de 40% de alfa sobre o fundo) | img 4, "Agent Notifications" |
| Bolinha do toggle | `#dee0e2` | img 4 |
| Badge "Allowed": texto | `#7bd979` (verde) | img 4 |
| Badge "Allowed": fundo e borda | `#212329` + borda `#30343a` | img 4 |
| Logo do estado vazio (traço) | `#26282e` a `#282a30` | img 2 |
| Botão de enviar com rascunho (ícone) | azul próximo de `#72a4ef` (img 8, escura) | img 8; vazio, cinza `#9ba2ab` (img 3) |
| Contorno da janela (macOS) | `#48494d` | img 4 |

O fundo do painel de arquivos (img 6) é igual ao do conteúdo, `#131519`. O cabeçalho dele usa a cor da titlebar, `#17191d`.

Screenshots 7 e 8 (escala reduzida e cerca de 3 níveis mais escuros): editor `#101214`, barra de abas `#141618`, aba ativa igual ao editor `#101214`, aba inativa igual à barra `#141618`, sem sublinhado na aba ativa. Linha selecionada no painel de arquivos `#222427` (img 7, `AGENTS.md`). Linha atual no editor `#14181a`. Bloco de código no editor `#0e1012`. Chip de código inline `#181b1e`. Somando cerca de 3 níveis, esses valores voltam à escala da tabela acima [I média].

### 3.3 Cores de sintaxe (img 7, bloco de shell num `.md`; valores aproximados)

| Classe (provável) | Hex aproximado | Exemplo na tela |
|---|---|---|
| comando/função | `#7bbafa` (azul) | `pip`, `uvicorn`, `pytest`, `alembic`, `docker`, `npm` |
| argumento/palavra | `#b6db91` (verde-claro) | `install -r requirements.txt`, `main:app` |
| string | `#aed28c` (verde) | `"test_name"`, `"description"`, `0.0.0.0` |
| número | `#cea171` (laranja) | `8000` |
| flag/constante | `#f0d08e` (amarelo) | `--reload`, `--autogenerate`, `--build` |
| comentário | `#606672` (cinza) | `# Install dependencies` |
| breadcrumb de símbolo markdown | `#de7a7f` (vermelho/rosa) | `# AGENTS.md` no breadcrumb |

### 3.4 Tipografia

- [F] Fontes embutidas (str): `fonts/ibm-plex-sans/IBMPlexSans-{Regular,Italic,Medium,MediumItalic,SemiBold,SemiBoldItalic,Bold,BoldItalic}.ttf` e `fonts/lilex/Lilex-{Regular,Italic,Bold,BoldItalic}.ttf`. Os aliases são `.ZedSans` e `.ZedMono` (str: `.ZedMono`, `.ZedSansSegoe UI`). Também vêm embutidas `SymbolsNerdFontMono-Regular.ttf` e as KaTeX. As fallbacks Noto (SC, KR, Devanagari, Gujarati…) são baixadas de `fonts.gstatic.com` sob demanda (`_assets/fallback_fonts/download_font`).
- [F] Settings de fonte: `ui_font_family`, `font_family` (prosa), `buffer_font_family` e os tamanhos `ui_font_size` 16, `prose_font_size` 15, `code_font_size_px` 15 e `ligatures` (`settings-reference.md` §2.1).
- [M] Pelo formato das letras, a UI e a prosa são IBM Plex Sans. Código, títulos de grupo das settings ("Project Checkouts", "Terminal", "Notifications"), o badge "Allowed" e os blocos de comando no transcript são Lilex, a única monoespaçada embutida além da Nerd Font [I alta].
- [M] Tamanhos estimados pela altura de maiúscula (cap height da Plex é 0,698 em), com margem de cerca de 1 pt:

| Elemento | Tamanho estimado | Leitura provável |
|---|---|---|
| Título da página de settings ("General", "Keymap") | ~16 a 17 pt | tamanho grande |
| Título de item ("New Thread Checkout"), ação do keymap | ~15 pt | — |
| Descrição de item, labels da nav, botões | ~14 pt | o "Default" do `ui` do Zed é 14 px quando `ui_font_size` é 16 [I média] |
| Sidebar principal ("Overview", "cortex", threads), título da janela | ~13,5 a 14 pt | idem |
| Título de grupo mono ("Project Checkouts") | ~12 a 13 pt | Lilex |
| Badge "Allowed" | ~11 a 12 pt | Lilex |
| Prosa do transcript | ~15 a 16 pt (o setting diz 15) | Plex |
| Código no bloco do transcript | ~15 pt | Lilex, `code_font_size_px` 15 |
| "18ms" | ~11 pt | — |

- [M] O espaço entre linhas da prosa é de cerca de 20,5 pt, perto de 1,4× o tamanho. A descrição das settings usa cerca de 19,5 pt.

### 3.5 Medidas de layout (pt, img 3 e 4 em 2x)

| Medida | Valor |
|---|---|
| Largura da sidebar principal | ~276 pt (img 3, de 114 a 664 px) |
| Largura da sidebar das settings | ~254 pt (img 4, de 114 a 622 px) |
| Altura da titlebar | ~30 a 32 pt (borda inferior 1 pt) |
| Altura do rodapé (usuário/Update; projeto/branch/modelo/enviar) | ~36 pt (borda superior 1 pt `#25292f`) |
| Altura de linha da sidebar (projeto, thread) | ~27 a 28 pt |
| Item da nav das settings | 28 pt com borda; o campo de busca tem ~32 pt |
| Botões Share Feedback e View Docs | 22 pt de altura, 6 pt entre eles |
| Largura da coluna de prosa (img 3) | começa ~50 pt depois da borda do conteúdo e quebra em ~700 pt. Com o painel de arquivos aberto (img 6), quebra mais cedo |
| Raio de borda: input, botão, item de nav | ~3 pt (curva de ~6 px em 2x) |
| Raio do badge | ~2 pt |
| Raio do bloco de código | ~4 a 5 pt |
| Borda | sempre 1 pt (2 px em 2x) |
| Logo do estado vazio | ~66 × 56 pt, centrado na horizontal e um pouco acima do centro vertical |

Todas as medidas desta tabela são [M].

### 3.6 Ícones

- [F] Há 287 SVGs embutidos (str `icons/…svg`). O conjunto base é o do Zed: `archive`, `arrow_*`, `at_sign`, `bell_ring`, `check`, `chevron_{down,left,right,up,up_down,down_up}`, `circle_help`, `clock`, `close`, `copy`, `download`, `ellipsis`, `eye`, `file`, `file_text_outlined`, `filter`, `folder`, `folder_add`, `folder_open`, `git_branch`, `git_commit`, `git_worktree`, `github`, `info`, `keyboard`, `link`, `list_todo`, `list_tree`, `load_circle`, `lock`, `magnifying_glass`, `maximize`, `menu`, `pencil`, `person`, `plus`, `send`, `server`, `settings`, `sparkle`, `split`, `star`, `stop`, `thinking_mode`, `threads_sidebar_{left,right}_{open,closed}`, `todo_{complete,pending,progress}`, `trash`, `undo`, `warning`, `x_circle` e os ícones de provider `ai_*`. A licença é Lucide ISC (str `icons/LICENSES`).
- [F] Ícones próprios do Delta, em `icons/delta/*`: `inbox`, `merge`, `merge_to_parent`, `fork`, `diffs`, `project_panel`, `highlight_panel`, `highlight_gutter`, `comment_{filled,outlined}`, `folder_{clone,git,link,local}`, `organization`, `subthreads`, `subagent`, `subagent_queued`, `terminal`, `terminal_{background,prefill,running}`, `thread_{failed,interrupted,sync_failed}`, `badge_{archive,browser,changes,failure,fork,land,merge,phone,review,subthread,success,unarchive}`, `cloud*`, `rocket`, `review`, `skills`, `notebook`, `mark_as_read`, `portal_*`, `picker_sidebar_{collapse,expand}`, `tab_plus`, `delta` e os de provider (`ai_kimi`, `ai_claude_code`, `ai_acp`, `ai_mistral`, `ai_qwen`, `ai_zai`, `ai_baseten`, `ai_lite_llm`). Também há ícones de arquivo por linguagem (`icons/file_icons/*`).
- Os screenshots com o nome provável de cada ícone [I média, por forma]:
  - **titlebar esquerda:** `threads_sidebar_left_open`, `magnifying_glass`, `clock` (histórico) e `delta/inbox`;
  - **org:** "Zed VIP" com `arrow_right_left` (trocar de organização);
  - **sidebar:** "Overview" com `delta/organization`; projeto "cortex" com `folder_open`; threads com `chevron_right` (expande os subthreads);
  - **titlebar direita:** `list_todo`, `delta/fork` (img 7), `delta/merge` com "Merge", `lock` com "Share" e `threads_sidebar_right_*`;
  - **rodapé:** projeto e branch com ícone de pasta, nova thread com `folder_add`/`delta/folder_clone`, `load_circle` (spinner), um balão (`chat`/`delta/chat_invisible`), o ícone do provider com o nome do modelo, e `send`;
  - **painel de arquivos:** `delta/project_panel`/`highlight_panel` à esquerda; `delta/diffs` (±), `list_tree` (azul, ativo) e o toggle da sidebar à direita; ícones de arquivo `file_icons/*` (pasta, git em `.gitignore`/`.gitmodules`, livro em `.md`, imagem, `{}` em JSON);
  - **editor (img 7):** `maximize`, `split`, `magnifying_glass`, `pencil` (azul, ativo), `delta/comment_outlined` (azul) e `ellipsis`;
  - **settings:** `chevron_right` por seção, `keyboard` (Keymap), `link` (copiar link da setting, no topo e no hover de cada item), `file_text_outlined` (View Docs) e um balão com pessoa (Share Feedback).
- [F] A cor dos ícones segue o texto secundário (`#adb1b7`). Ícone ativo fica em `#73ade8` [M].

### 3.7 O logo do estado vazio

- [M] Triângulo de contorno com um segundo triângulo dentro, em espiral (um "Δ" estilizado), só no traço, quase da cor da borda (`#26282e` a `#282a30` sobre `#131519`), com ~66 × 56 pt, no centro da área de conteúdo quando nenhuma thread está aberta (img 2).
- [F] Imagens embutidas: `images/delta/delta_logo.svg`, `images/delta/delta_logo_watermark.svg`, `images/delta/delta_wordmark.svg`, `images/delta/grid.svg` e `images/delta/add_folder.svg` (str). Elas aparecem pelo `delta_icons::delta_vectors::DeltaVector` (str; `_trama_icons/trama_vectors/TramaVector__00a8d578.c`, um `Div::child::<TramaVector>`).
- [I média] O estado vazio usa o `delta_logo_watermark.svg`. Não achei a função que o desenha, e o SVG não está em texto no binário. O logo é marca da referência, e o Trama precisa de um próprio.
- Os `icons/knockouts/triangle_{bg,fg}.svg` **não** são o logo: são decorações de ícone do `ui` do Zed (`_misc/path_08846670.c`, `KnockoutIconName::path`). [F]

### 3.8 Estados visuais observados

- **Selecionado:** na sidebar principal, o fundo cheio `#272c32` ocupa a largura toda, sem borda nem raio visível (img 3). Na nav das settings, fundo `#24282e`, borda 1 pt `#292d33`, raio ~3 pt e margem lateral (img 4). [M]
- **Hover:** fundo `#262a30` no item da nav (img 5) [I média]. Na lista de settings, o hover num item mostra um ícone `link` à esquerda do título ("Delta Worktree Starting Branch", img 4). O módulo é `copy_settings_link_to_clipboard` e o feedback é `CopiedSettingsLink` (`_trama_settings_ui/CopiedSettingsLink__04b15440.c`). [F]
- **Foco:** o input de busca com foco tem a borda `#30343a` e o caret azul `#73ade8` (img 4). Não vi anel de foco colorido. [M]
- **Toggle ligado:** trilho azul escurecido e bolinha clara à direita (img 4). Não vi o estado desligado.
- **Badge de status:** "Allowed" em verde mono, num chip escuro com borda (img 4).
- **Botão de enviar:** cinza com o composer vazio (img 3) e azul com rascunho (img 8).
- **Carregando:** spinner `load_circle` no rodapé durante o turno (img 3, 6 e 8). Os resumos "Thinking ›" e "Ran 2 commands, thought ›" aparecem em texto secundário com chevron para expandir.
- **Marcas de rolagem:** traços curtos à direita do transcript (img 3, x≈2160), em `#989a9d`. Parecem um minimapa de mensagens [I média].
- **Não vi:** erro, loading de lista vazia, menu de contexto, tooltip, modal, tema claro.

---

## 4. Como a UI fala com o runtime na referência

- [F] **Mesmo processo.** O `delta-app` (293,8 MB) contém o banco (`deltadb` com `SqliteRepository`), o `delta_runner`, o `scheduler`, os agentes (`agent`, `acp_client`, `acp_harness`) e as tools, todos lidos no mesmo binário (`internal-crates-by-src-paths.txt`; str `deltadb::client::repository::SqliteRepository`). O estado da UI vive em entidades GPUI que guardam tipos do app: `_gpui/app/entity_map/Entity_trama_app_…`, `Entity_thread_view_…`, `Entity_editor6_…`, `Entity_picker_…` e `Entity_trama_common_…`. O tokio entra pela ponte `gpui_tokio` (Zed, Apache-2.0).
- [F] **O CLI é um cliente IPC por socket Unix.** O crate `delta_ipc` tem `Listener`, `Acceptor::accept`, `Connection` (Read/Write com timeouts), `ownership_path`, `open_ownership_file` e `restrict_socket_permissions` (`symbols/trama_ipc-api.txt`). As mensagens são "another process owns the IPC endpoint" e "IPC listener is unavailable while borrowed" (str). Um processo só é dono do banco e do endpoint.
- [F] **Modo sem janela para o CLI:** `--no-window` ("Starts the application headless without creating a window for CLI requests"), `--private-ipc` ("Bind a private command endpoint for one in-memory CLI invocation"; "private IPC requires stateless storage", `DELTA_STATELESS`) e `--stdin-lease` ("Keep running at least until stdin closes…"). Ver também `m4-reference-runtime.md` §1.
- [F] **Remoto:** os runners em outra máquina ou na nuvem falam pelo `delta_remote`/`delta_remote_protocol` (`symbols/trama_remote_protocol-api.txt`). A UI vê essas threads pelo mesmo banco sincronizado.
- [F] Há um helper de PTY separado (`trama-pty-helper` em `README.md` §3.3; flag `--pty-watchdog` em str) e um sidecar de crash (`CRASH_HANDLER`, minidump).
- Leitura para o Trama [I alta]: a referência **embute o runtime na UI** e deixa o CLI como cliente do processo dono. O Trama tem hoje o `trama-runtime` como biblioteca e o `trama-cli`. Os dois caminhos são:
  - (a) a UI linka o `trama-runtime` e vira dona do estado; o CLI fala com ela por socket quando ela está aberta. É o modelo da referência.
  - (b) um daemon dono do runtime, com a UI e o CLI como clientes.

  (a) segue a referência e evita serializar o transcript. (b) separa o build do GPUI do runtime e sobrevive à janela fechada. A decisão é de grill.

---

## 5. O que não consegui confirmar

- O conteúdo de `themes/delta-one.json`, ou seja, os hex oficiais dos tokens. A §3.2 é medição no pixel de screenshots P3 convertidos, com erro de cerca de 1 a 2 níveis. As imagens 7 e 8 têm desvio sistemático.
- Os tokens do `Delta One Light`: não há screenshot claro.
- O SVG exato do logo vazio e dos ícones `icons/delta/*`: estão no binário, mas não em texto.
- A família de fonte efetiva, se o Felipe mudou `ui_font_family` ou `buffer_font_family`. Os screenshots batem com Plex e Lilex.
- Os tamanhos exatos em px de cada componente: estão estimados pela altura de maiúscula.
- O tempo de build, o tamanho do `target/` e o tamanho do clone git do Zed com o GPUI nesta máquina.
- Se o `gpui` do commit `9925feb` compila no Rust 1.90.0 do Trama. O Zed fixa `channel = "1.98.1"` no `rust-toolchain.toml` desse commit [F], e o Trama roda o `rustc 1.90.0` (sem `rust-toolchain` no repositório). É provável que precise de um toolchain mais novo [I média]. Não testei.
- Os estados de hover, pressionado, desabilitado e erro dos botões, além de menus de contexto, tooltips e modais: não aparecem nos screenshots, e não os reconstruí do decompilado.
