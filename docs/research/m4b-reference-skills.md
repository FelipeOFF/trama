# M4b — Skills no app de referência

Data: 2026-11-19

Escopo: como a referência descobre, lista e carrega skills (`SKILL.md`). Só referência de comportamento (ADR 0001): descrevo com minhas palavras e cito evidência, sem transcrever código. Complementa, sem repetir:

- `m4-reference-runtime.md` §2 e §5 (tool `skill` com `name`/`worktree`; seção `.skills` do prompt);
- `settings-reference.md` §2.14 (sem chave de setting; pastas; página Skills com `SkillScope`);
- `m4b-reference-hooks.md` §11 (campos reconhecidos do frontmatter) e o parágrafo "Skills" do §3 (watcher global).

Convenções:

- **[F]** é fato visto no decompilado ou nas strings. **[I]** é inferência.
- Evidência relativa a `~/Projects/delta/decompiled/`, no formato `arquivo:linha`. No corpus os crates aparecem como `trama_*`; no binário, as strings dizem `delta`. Cito as strings como estão no binário.
- `str@0x…` é offset no dump de strings do `delta-app` (`offset = addr − 0x100000000`).
- Layout do `Skill` (0xb8 bytes), lido de `parse_skill` e `Skill::render`: nome em +0x28, descrição em +0x40, corpo em +0x58, frontmatter cru em +0x70, origem em +0x88, rótulo do worktree em +0xa0, `user-invocable` no byte +0xb0, `disable-model-invocation` no byte +0xb1.
- Busca: o `jg` achou 3 arquivos na primeira pergunta (`_agent_skills`). Reformulado em `_trama_runner`, voltou "0 relevant files". O resto saiu do índice de nomes, do dump de strings, do `rg` e do grafo. Li 8 bytes do `__DATA_CONST` com `xxd` para resolver um ponteiro (seção 1.4). Não rodei o app nem o CLI.

---

## Resumo

- **Três fontes, mais as embutidas.** Pessoal em `~/.agents/skills`. Do projeto, em cada worktree, `.agents/skills` e `.delta/skills`. Mais 8 skills embutidas no binário.
- **As duas varreduras são recursivas.** A busca desce na árvore até achar uma pasta com `SKILL.md`, e não desce além dela.
- **O nome vem do frontmatter, nunca da pasta.** A pasta só serve para casar uma skill quebrada com o nome pedido.
- **Precedência.**
  - No worktree, `.delta/skills` vence `.agents/skills` pelo `name` do frontmatter.
  - No catálogo, uma skill do projeto esconde a pessoal de mesmo nome.
  - Nome repetido dentro da mesma fonte derruba todas as cópias.
- **Symlink.**
  - A varredura pessoal segue symlink de pasta e de `SKILL.md`, inclusive para fora de `~/.agents/skills`. Ela deduplica pelo caminho real e observa os alvos.
  - A varredura do projeto lê a árvore replicada do worktree e ignora symlinks.
- **Limites.**
  - `SKILL.md` pessoal até 100 KiB.
  - Até 1000 diretórios na varredura pessoal.
  - `name` com até 64 bytes; `description` com até 1024 bytes.
  - A seção do catálogo no prompt tem até 51.200 bytes, e o que passa disso é descartado em silêncio.
- **A tool `skill`.**
  - Devolve só o corpo, sem frontmatter e com escape XML, dentro de `<skill_content>`. Os arquivos auxiliares não vêm junto.
  - Sem `worktree`, procura só nas embutidas e depois nas pessoais.
  - Skill com `disable-model-invocation` não existe para o modelo.
- **Turnos ACP não recebem nada disso.** O catálogo e a tool `skill` existem só no harness nativo, no headless e nos subagentes anexados. O Claude Agent usa as skills dele.

---

## 1. Pastas varridas, ordem, precedência e nome

### 1.1 Pessoal (global)

- [F] A pasta é `<home>/.agents/skills`. Ela é montada juntando `.agents` e `skills` ao `dirs::home_dir()`.
  - `_misc/global_skills_directory_07103068.c:21-41`; `str@0xb3a86b8` (`.agents`) e `str@0xb3a86bf` (`skills`).
  - Não há variável de ambiente nem setting que troque a pasta.
- [F] A varredura é uma busca em largura com fila de pares (caminho lógico sob a raiz, caminho real).
  - `_misc/enqueue_skill_directory_07102ef0.c:59-84` (`VecDeque<(AbsPathBuf, AbsPathBuf)>`).
- [F] Cada entrada é classificada (`classify_skill_entry`, `_misc/_closure_0__07100abc.c:33-121`):
  - arquivo chamado exatamente `SKILL.md`: vira candidato a skill;
  - qualquer outro arquivo: é ignorado;
  - pasta: entra na fila;
  - symlink: veja a seção 2.
- [I] Uma pasta que tem `SKILL.md` é tratada como skill. A busca não desce além dela, como na varredura do projeto (seção 1.2). Não confirmei o ponto exato do corte no laço global (`_misc/_closure_0__070febc4.c`).
- [F] Só existe onde há máquina local. A tool consulta `global_skills_installed` antes de procurar skill pessoal (`_misc/global_skills_installed_07103188.c:30-61`; uso em `_misc/_closure_0__04268398.c:615`).
  - A skill embutida `create-skill` avisa: "Global skills require access to the local machine and are not available in the browser or on a Cloud Runner just because a project has them." (`str@0x959b251`).

### 1.2 Projeto

- [F] Há duas raízes por worktree, `.agents/skills` e `.delta/skills`, nessa ordem no rodata (`str@0x9594258`, `0x9d377f7`, `0x9f98046`).
  - `discover_project_skills` dispara as duas em paralelo, com um array de 2 futures (`_agent_skills/discover_project_skills/_closure_0___03484f68.c:20`).
- [F] A busca desce em profundidade, com pilha (`_misc/poll_03a3bfe4.c:186-460`):
  - lista a raiz; para cada diretório, lista as entradas;
  - se uma entrada for o arquivo `SKILL.md`, registra `<dir>/SKILL.md` e não desce mais (`:428-460`, `entries_contain_skill_file`, `skill_file_path_for_directory`);
  - se não for, empilha os subdiretórios (filtro `skill_directories`).
  - Logo, `.agents/skills/grupo/foo/SKILL.md` é achada, e `.agents/skills/foo/sub/SKILL.md` some quando `foo/SKILL.md` existe.
- [F] A fonte é a árvore replicada do worktree no tramadb (`Worktree::entries_in_directory` e `read_file`), não o disco local.
  - Vale também para worktree remoto ou de Cloud Runner.
  - Erros possíveis: "invalid skills directory path" (`_misc/poll_03a3bfe4.c:169`) e "skill file no longer exists" / "file not found" (`str@0x959377a`).
- [F] Não há busca em pastas aninhadas fora da raiz: o caminho é sempre `<raiz do worktree>/.agents/skills` e `<raiz>/.delta/skills`. Não procura em `packages/x/.agents/skills` nem em ancestrais.
- [F] Cada worktree da thread é descoberto à parte. O resultado leva o rótulo do worktree (`load_project_available_skills`, `Vec<OrderWrapper<(WorktreeLabel, Result<SkillDiscovery>)>>` em `_misc/poll_01de4c38.c:207`).

### 1.3 Precedência

- **`.delta` × `.agents` no mesmo worktree.**
  - [F] `merge_project_skills` (`_misc/merge_project_skills_070e60e0.c:45-69`):
    - monta o conjunto dos `name` válidos de uma das listas;
    - remove da outra lista toda skill com nome nesse conjunto;
    - concatena as duas e concatena as falhas das duas.
  - [F] A skill embutida `create-skill` diz que uma skill válida em `.delta/skills` com o mesmo nome de frontmatter vence a de `.agents/skills` (`str@0x959b0f4`).
  - [I] Pela ordem das raízes, a lista que vence é a de `.delta`.
  - Detalhe: só uma skill válida em `.delta` esconde a de `.agents`. Se a de `.delta` for inválida, a de `.agents` continua, e a falha aparece separada.
  - Isso inverte o prepare script, em que `.delta/prepare` é testado primeiro e vence por existência (`m4b-reference-hooks.md` §3).
- **Ordenação.** [F] Depois do merge, as skills são ordenadas pelo caminho do arquivo e as falhas pelo caminho (`merge_project_skills_070e60e0.c:87-116`).
- **Nome repetido dentro do worktree (depois do merge).**
  - [F] No catálogo, todas as cópias saem. O log diz "skipping duplicate project skill `X`; skill names must be unique within a worktree" (`str@0xb67bc58`).
    - Primeiro conta os nomes, depois filtra (`_misc/available_skills_from_project_discovery_02d08d60.c:54-133`; filtro em `_core/.../available_skills_from_project_discovery/_closure_0___.../AvailableSkill__02ddffd0.c:200-224`).
  - [F] Na tool, o erro é "multiple skills named `X` are available in worktree `W`" (`str@0xb699da1`).
- **Mesmo nome em worktrees diferentes.** [F] As duas entram no catálogo, cada uma com o seu `<worktree>`. A contagem é por worktree.
- **Pessoal × projeto.** [F] No catálogo, a skill pessoal com o mesmo nome de uma do projeto (de qualquer worktree) é removida.
  - `load_skills` monta o conjunto de nomes do projeto e filtra as pessoais (`_misc/poll_01de4c38.c:283-331`).
- **Nome repetido entre pessoais.**
  - [F] No catálogo, todas saem com o log "skipping duplicate global skill `X`; global skill names must be unique" (`str@0xb67bc0f`).
  - [F] Na tool, o erro é "multiple global skills named `X` are available" (`str@0xb699cc0`).
- **Embutidas.**
  - [F] Entram no fim do catálogo, sem dedupe contra as outras fontes (`_misc/poll_01de4c38.c:332-370`).
  - [F] Na tool sem `worktree`, a embutida é procurada antes da pessoal (`_misc/_closure_0__04268398.c:610-632`).
  - [I] Uma skill pessoal chamada `delta-threads`, por exemplo, aparece duas vezes no catálogo, e a tool sempre carrega a embutida.

### 1.4 Nome: frontmatter, não pasta

- [F] O `name` sai do frontmatter. `parse_skill` não compara o nome com a pasta (`_misc/parse_skill_070e368c.c:86-203`).
- [F] A pasta só é usada para falhas. `SkillLoadFailure::skill_directory_name` devolve o nome da pasta pai quando o arquivo é `SKILL.md` (`_misc/skill_directory_name_070e6d28.c:15-55`).
  - Por isso, pedir à tool um nome cuja pasta tem `SKILL.md` inválido dá "couldn't be loaded" em vez de "no skill named".
- [F] O "caminho de origem" exibido varia:
  - projeto: caminho relativo à raiz do worktree, por exemplo `.agents/skills/foo/SKILL.md`;
  - pessoal: o prefixo literal `~/.agents/skills/` mais o caminho relativo dentro da raiz (`_misc/source_071019cc.c:35-61`). O ponteiro em `0x10bccb1d0` resolve para `str@0xb3a870e` (`~/.agents/skills/`, 17 bytes).
  - embutida: sem caminho.

---

## 2. Symlinks e deduplicação

### 2.1 Pessoal (segue)

- [F] Em `classify_skill_entry`, um symlink, com o modo de varredura que permite segui-lo, ganha `metadata` do alvo e depois `canonicalize` (`_misc/_closure_0__07100abc.c:61-121`):
  - alvo é arquivo e o nome da entrada é `SKILL.md`: vira skill com o caminho canônico;
  - alvo é diretório: entra na fila com o caminho real e a marca "via symlink";
  - outro tipo, ou erro de metadata: é ignorado.
- [F] Os alvos de symlink de diretório vão para uma lista de alvos a observar (`enqueue_skill_directory_07102ef0.c:26-57`).
- [F] `minimize_watch_targets` ordena e deduplica essa lista. Também descarta alvos dentro de outros e dentro da própria raiz (`_misc/minimize_watch_targets_07102bc0.c:72-90, 160-187`).
- [F] Há watcher por alvo (`watch_global_skill_target`, `GlobalSkillsStore::replace_symlink_watches`).
- [F] Uma skill fora de `~/.agents/skills` por symlink entra.
  - O comentário-invariante "`..` components only enter the queue via symlink targets" (`str@0x91da176`) confirma que alvos fora da raiz entram na fila.
- [F] **Dedupe por caminho real.** Antes de ler um diretório, o laço insere o caminho canônico num conjunto de visitados e pula se ele já estava lá (`_misc/_closure_0__070febc4.c:856-880`). Isso evita ciclo e leitura dupla da mesma pasta.
  - [I] Duas entradas de symlink para a mesma pasta de skill geram uma skill só.
  - [I] Duas pastas diferentes com o mesmo `name` continuam duplicadas e caem na regra da seção 1.3.
- [I] Não verifiquei o caminho de origem quando o `SKILL.md` é ele próprio um symlink para fora da raiz. Nesse caso o arquivo vem canônico, e `SkillScanMode::source` tenta tirar o prefixo da raiz. Há um caminho de erro (`source::{closure#1}`) se o prefixo não bate.

### 2.2 Projeto (ignora)

- [F] O tramadb modela entradas como `File`, `Dir` e `Symlink` (`_misc/fmt_073a0b74.c:13-24`, `EntryPath`).
  - A descida só aceita `Dir`: o filtro `skill_directories` mantém o discriminante 1 (`_core/.../EntryPath__agent_skills.../skill_directories...:47`).
  - O teste de `SKILL.md` só aceita `File`: `entries_contain_skill_file` exige o discriminante 0 (`_misc/entries_contain_skill_file_070e6418.c:18-22`).
  - Logo, pasta-symlink e `SKILL.md`-symlink no repositório são ignorados, sem erro.
- [I] Uma skill de projeto por symlink para fora do repositório não entra. Se o symlink estiver no git, ela não entra nem no worktree local.

---

## 3. Quando varre, cache, watcher e limites

### 3.1 Pessoal: store com cache e watcher

- [F] `GlobalSkillsStore` é instalado na criação do app (`install_global_skills`, chamado de `AppState::new`, `_misc/new_001e168c.c`; grafo).
- [F] `load` devolve o snapshot em cache: um clone de `Vec<Skill>` e `Vec<SkillLoadFailure>`. Sem cache, devolve a tarefa de varredura compartilhada (`_misc/load_07102530.c:33-52`).
- [F] `invalidate` derruba o cache (`_misc/invalidate_07101b9c.c:20-32`).
- [F] Há contador de geração ("global skills generation overflowed", `str@0xb3a8725`).
- [F] O watcher é `watch_global_skills` / `register_skills_watch`.
  - `select_skills_watch` sobe pelos ancestrais de `~/.agents/skills` até achar um que exista e observa esse. Assim a criação da pasta também é notada.
  - Sem candidato, o erro é "no global skills watch candidate exists" (`_misc/_closure_0__070fd254.c:41-90`; `str@0xb3a85e8`).
- [F] Mudança no disco leva a invalidar e varrer de novo em segundo plano (`refresh_global_skills_inner`, `scan_global_skills_in_background`). A thread aberta e a página Skills observam o store (`observe_global_skills<NativeThreadView|SkillsSettingsPage>`).
- [F] A versão no browser e no Cloud Runner não tem store ("global skills were not installed with the application filesystem", `str@0xb3a8725`).

### 3.2 Projeto: sob demanda, sem cache próprio

- [F] A descoberta roda de novo a cada uso:
  - a cada montagem do system prompt (`load_project_available_skills` dentro de `SystemPromptContext::load`, chamado por `turn_environment::build_system_prompt`) — [I] uma vez por turno, como o AGENTS.md pessoal (`m4-reference-runtime.md` §5);
  - a cada chamada da tool com `worktree` (`_misc/_closure_0__04268398.c:772-906`, `discover_project_skills_in_root` e `merge_project_skills`);
  - ao atualizar o menu `/` e de novo antes de enviar (`ThreadView::discover_invocable_skills_then<refresh_invocable_skills|send_with_model_load_grace>`);
  - na descoberta do botão Merge, que observa mudanças em arquivos de skill (`land::is_project_skill_change`, `refresh_land_skills`).
- [I] O "cache" é a própria réplica do worktree. Uma edição no `SKILL.md` vale no próximo turno sem watcher dedicado.

### 3.3 Limites

| Limite | Valor | Evidência | |
|---|---|---|---|
| Tamanho do `SKILL.md` pessoal | 102.400 bytes (`0x19000`); acima disso a skill vira falha "SKILL.md file exceeds maximum size of N bytes" | `_misc/poll_070d337c.c:118-127`; `str@0xb726b06` | [F] |
| Tamanho do `SKILL.md` do projeto | não achei teste de tamanho na leitura pelo tramadb | `_misc/poll_02ec6de0.c` | lacuna |
| Diretórios visitados na varredura pessoal | 1000; ao bater, para e registra uma falha com o número | `_misc/_closure_0__070febc4.c:145-155, 813-848` | [F] (texto da mensagem não achado) |
| `name` | 1 a 64 bytes; só `a-z`, `0-9` e `-` | `_misc/parse_skill_070e368c.c:121-203` | [F] |
| `description` | não vazia depois do trim; até 1024 bytes (medido sem trim) | `_misc/parse_skill_070e368c.c:135-183` | [F] |
| Quantidade de skills | sem teto explícito; o teto efetivo é o orçamento do catálogo | — | [I] |
| Seção do catálogo no prompt | 51.200 bytes (`0xc800`) somando cabeçalho (391 B), entradas e rodapé (644 B) | `_misc/new_02cfd9d4.c:536-540, 641-660` | [F] |

- [F] O orçamento do catálogo corta em silêncio, sem log, na ordem da lista:
  - a entrada que estoura e todas as seguintes saem;
  - se nem a primeira couber, a seção inteira sai (`_misc/new_02cfd9d4.c:709-716`).
- [F] A ordem da lista é: projeto, depois pessoais, depois embutidas (`_misc/poll_01de4c38.c:312-370`).
  - [I] Sob pressão, as embutidas são as primeiras a sumir, inclusive `delta-help` e `create-skill`.

---

## 4. Formato do bloco `<available_skills>`

[F] O bloco é montado em `SystemPrompt::new` (`_misc/new_02cfd9d4.c:427-691`), com textos em `str@0x9ffcaf6` a `0x9ffcf29` e tags em `str@0xb67904a` a `0xb6790cf`.

Estrutura, nesta ordem:

1. Título `## Agent Skills`.
2. Parágrafo de abertura. Diz que as skills são capacidades modulares e que o modelo deve usar a tool `skill` quando o pedido casa com a descrição. Termina com "Only invoke skills listed here; prior skill invocations or references in other instructions do not establish availability."
3. `<available_skills>`, com um `<skill>` por entrada. Cada campo fica em uma linha, indentado, nesta ordem:
   - `<name>`: o `name` do frontmatter.
   - `<description>`: a descrição.
   - `<source>`: `builtin`, `global` ou `project` (tabela `PTR_s_builtin`).
   - `<worktree>`: só para `project`, com o rótulo do worktree (`WorktreeLabel` formatado).
   - `<source_path>`: para `global`, `~/.agents/skills/<rel>/SKILL.md`; para `project`, o caminho relativo ao worktree; ausente para `builtin`.
4. `</available_skills>`.
5. Rodapé "To use a Skill:" com quatro passos:
   - identificar quando o pedido casa com a descrição;
   - chamar `skill` com o `<name>`, sempre com `<worktree>` quando a entrada tem esse campo;
   - seguir as instruções;
   - caminhos citados pela skill são relativos à pasta da skill (o pai de `<source_path>`). Com `source=project`, ler com `read_file` e rodar com `terminal`. Com `source=global`, usar sempre o terminal.

Detalhes:

- [F] Todo texto de campo passa por `escape_xml`, que escapa `&`, `<`, `>`, `"` e `'` (`_misc/escape_xml_070e324c.c:48-143`).
- [F] "Origem" é o `SkillSource`: embutida, global (com o caminho exibido) ou projeto (com caminho relativo e worktree). "Worktree" é o rótulo legível do worktree, o mesmo que a tool aceita no parâmetro `worktree`.
- [F] Sem skills, a seção inteira some. O `if` testa se a lista tem itens (`_misc/new_02cfd9d4.c:427-428`).
  - [I] Na prática a seção sempre aparece, porque as embutidas com invocação pelo modelo ligada estão sempre lá. A exceção é o corte por orçamento.
- [F] Ficam fora do catálogo:
  - skills com `disable-model-invocation: true`, de qualquer fonte (filtro no byte +0xb1 em `available_skills_from_project_discovery_02d08d60.c:56`, `..._global_discovery_02d08ae8.c:56` e `call_mut_01dc1070.c:22`);
  - `user-invocable` não pesa no catálogo.
- [F] As 8 embutidas (nomes e flags em `str@0xb396ec2` a `0xb3a5545`):

| Nome | `user-invocable` | `disable-model-invocation` | No catálogo |
|---|---|---|---|
| `create-skill` | padrão (sim) | não | sim |
| `report-landed` | false | não | sim |
| `set-up-land` | false | true | não |
| `explain-change` | padrão (sim) | true | não |
| `change-guide-format` | false | não | sim |
| `delta-threads` | padrão (sim) | não | sim |
| `cloud-runner-preview` | false | não | sim |
| `delta-help` | false | não | sim |

- [F] A thread de boas-vindas usa outro prompt, com um catálogo fixo de uma entrada (`delta-help`, `<source>builtin</source>`, sem `source_path`) (`str@0x9f90349`, `0x9f93440`, `0x9ff6b53`).

---

## 5. A tool `skill`

**Entrada.** [F] Dois campos (`str@0xa0a876a`, `0xa0a8854`):

- `name`: "Skill name from the `<available_skills>` catalog."
- `worktree`: "Worktree label from the skill's `<worktree>` catalog field. Only provide this when the skill catalog entry has a `<worktree>` field. When provided, only that worktree is searched."
- A descrição da tool é "Loads a skill in the current conversation."
- O título na UI é "Load skill <nome>" (`_misc/_closure_0__04268398.c:450-481`).

**Resolução.** [F] Em `_misc/_closure_0__04268398.c`:

1. Sem `name`, o erro é "skill requires `name`" (`:425`).
2. Na thread de boas-vindas, só `delta-help` é aceito ("Only the built-in delta-help skill is available in the welcome thread", `:656-671`).
3. Com `worktree` não vazio, a tool resolve o rótulo para um worktree carregado e roda a descoberta do projeto só nele, com as duas raízes e o merge (`:530-560, 772-906`). Procura só ali.
4. Sem `worktree`:
   - `delta-help` tem caminho próprio: baixa o guia de `https://delta.dev/docs/delta-101.md`, exige Markdown e embrulha em "## Delta product guide" (`:927-1304`; `str@0xa0959a4`).
   - As outras: procura nas embutidas, depois nas pessoais se o store existe, e senão dá erro (`:610-632`).
   - [F] Uma skill de projeto chamada sem `worktree` não é achada. Por isso o rodapé do catálogo manda sempre passar `<worktree>`.

**Erros.** [F] Textos em `str@0xb699c02` a `0xb699dba`:

- "no skill named `X` is available";
- "no global skill named `X` is available";
- "no skill named `X` is available in worktree `W`";
- "multiple global skills named `X` are available" / "multiple skills named `X` are available in worktree `W`";
- "the global skill `X` couldn't be loaded from `P`: <erro>. The user must fix that file before the skill can be used.", com variante "the skill `X` in worktree `W` …". Essa falha casa pelo nome da pasta (seção 1.4).

**`disable-model-invocation`.** [F] As três buscas (embutidas, pessoais e projeto) pulam skills com o byte +0xb1 ligado:

- `____core/.../find_skill/_closure_0_/_closure_2__/...Skill___044d20c4.c:57`;
- `_core/.../find_skill/_closure_0_/_closure_3___...Skill__041b5544.c:131`;
- `_core/.../find_project_skill/_closure_0_/_closure_0___...Skill__041b571c.c:131`.

Para o modelo, uma skill assim dá "no skill named … is available", como se não existisse. Não há mensagem específica.

**Saída.** [F] `Skill::render` (`_misc/render_070e7384.c:35-216`) produz, nesta ordem:

1. `<skill_content name="…">`;
2. `<worktree>…</worktree>`, só para projeto;
3. `<source>builtin|global|project</source>`;
4. `<source_path>…</source_path>`, para global e projeto;
5. o corpo, seguido de `</skill_content>`.

- O corpo é o texto depois do frontmatter, sem as linhas em branco do começo e do fim (`parse_skill_070e368c.c:231-325`). Ele passa por `escape_xml`, então `<` no corpo chega ao modelo como `&lt;`.
- O frontmatter não vai. Ele fica guardado cru no `Skill` (+0x70) e não é renderizado.
- Os arquivos auxiliares (`references/`, scripts) não vêm nem são listados. O modelo os acha pelo `source_path` e pela regra do rodapé do catálogo.

**Transcript.** [F] O resultado vai para um `Register<Option<SkillOutput>>` replicado (`tools_ui::skill_state`). A UI mostra uma seção dobrável (`SkillFormatter`, `SkillSnapshot`). [I] O conteúdo fica no histórico como resultado de tool comum e não é reinjetado nos turnos seguintes. Não achei reinjeção depois de compactação.

---

## 6. `user-invocable`, slash e argumentos

- [F] O padrão é aparecer no menu `/` e poder ser escolhida pelo agente. `user-invocable: false` esconde do menu; `disable-model-invocation: true` deixa só a pessoa invocar (`str@0x959b792`).
- [F] O menu `/` é montado por `discover_invocable_skills_then` (`_misc/_closure_0__0349e90c.c`):
  - junta embutidas (`:176-177`), pessoais (`:208`) e projeto (`:518`);
  - mantém só `user-invocable` verdadeiro (`:300-327`);
  - [I] tira nomes repetidos: há contagem por nome seguida de `retain` em `:460` e `:839`, mas não confirmei se sai a cópia extra ou todas;
  - ordena pelo nome (`:1078-1083`).
  - `disable-model-invocation` não tira a skill do menu.
- [F] Ao escolher, `insert_skill_draft` / `insert_slash_command` põe `/<nome>` no rascunho e anexa a skill ao trecho com `Thread::attach_skill`.
  - O atalho "Inserts a selected skill and submits the composed message." envia na hora (`str@0xa070afc`, `MentionPickerConfirmAndSend`).
  - `skill_command_range` reconhece o `/<nome>` no texto, seguido de espaço ou fim.
- [F] No envio, `reconcile_skill_commands` revalida os `/<nome>` contra as skills invocáveis atuais.
  - Se alguma não carrega, o envio é bloqueado com "The skill `/X` couldn't be loaded …, so your message wasn't sent. Fix the skill file, then send again." (`str@0xb688186`-`0xb6881ab`).
- [F] A skill anexada vira um aviso do agente, montado em `RequestMessageCollector::collect` com `Skill::render` (`_misc/collect_06cce494.c:3500-3560`). Ele vem com "The user attached the following agent skills. Their instructions are already included below. Follow them directly; do not call the skill tool to load them again:" (`str@0xb3856c0`).
  - Para skill anexada pelo app (botão Merge), o texto é "The application has attached the following agent skill. You do not need to reread it:" (`str@0xb385669`).
  - [I] O `Skill` fica guardado na thread num mapa ancorado no transcript (`OrderedTypedMap<BufferAnchor, Skill>`, `ThreadSnapshot::skills_in_range`). Por isso o conteúdo é o do momento do anexo e é renderizado de novo a cada request.
- [F] Não há substituição de argumentos: nenhuma string `$ARGUMENTS` ou `{{args}}` no binário. [I] O texto depois de `/<nome>` segue como mensagem normal da pessoa.
- [F] `metadata.delta-action: land` marca uma skill para o botão Merge (`skill_action`; `str@0x959cef5`). O nome `land` continua aceito por compatibilidade. Isso é fora do escopo do M4b, só registro.

---

## 7. Validação e o que a pessoa vê

**Parse.** [F] `parse_frontmatter`, `_misc/parse_frontmatter_070e4cf4.c`:

- pula espaço em branco no começo e exige `---` (`:117-174`);
- considera como fechamento cada linha `---` seguida de `\n`, `\r\n` ou fim de arquivo (`:180-211`);
- desserializa o YAML com `serde_yaml_ng` (`:240-360`).
- [I] A primeira candidata que fecha um documento YAML válido é usada.
- Campos aceitos: `name`, `metadata`, `description`, `user-invocable`, `disable-model-invocation`. Os outros são ignorados (`m4b-reference-hooks.md` §11). Booleano com tipo errado dá erro do serde ("invalid type: …, expected a boolean").

**Erros e mensagens.** [F] Textos de `SkillParseError` (`_misc/fmt_070e8ee4.c:19-63`) e `SkillLoadError` (`_misc/fmt_070e8c5c.c:15-51`; `str@0xb726ae9`-`0xb726c28`):

- "missing YAML frontmatter";
- "missing closing YAML frontmatter delimiter";
- "invalid YAML frontmatter: <erro>";
- "frontmatter field `<campo>` must not be empty";
- "frontmatter field `<campo>` must be at most N bytes";
- "frontmatter field `name` must contain only lowercase ASCII letters, numbers, and hyphens";
- "failed to read skill file: …";
- "SKILL.md file exceeds maximum size of N bytes";
- "SKILL.md must contain only valid UTF-8 text".

Regras:

- [F] Hífen no começo ou no fim do `name` e hífens duplos passam. A checagem é só de charset e tamanho.
- [F] Uma skill inválida vira `SkillLoadFailure`, com caminho e erro, e não derruba as outras.
- [F] Nome repetido não é erro de validação. As cópias somem do catálogo, com log, e a tool dá erro "multiple …" (seção 1.3).

**Onde a pessoa vê.**

- **Página Skills.** [F] Seletor "Skill Scope" (`SkillScope`) com `Global` e `Project` (`str@0x95abb82`).
  - Global: "Skills in ~/.agents/skills are available to every Delta thread and to other compatible agent tools on this machine." ou "No global skills installed." (`str@0x95b9aae`).
  - Project: "No project skills installed." ou "This project's local checkout is unavailable." (`str@0x95b9b90`).
  - Linhas `skill-row` e `skill-failure-row`.
  - Ações: "Open in Zed", "Open Folder in Zed" e "Delete Skill". A última move para a Lixeira; a falha é "Delta couldn't move the skill at … to the Trash" (`str@0x95945ea`, `0x95938af`).
  - Erros: "Delta couldn't load your global skills: …" e "Delta couldn't load skills for …" (`str@0x9593908`, `0x959394a`).
  - [I] O escopo Project lê o checkout local em disco (`global_skills::discover_project_skills_in_root` / `discover_project_skills_from_directory`, `SkillScanMode` de projeto) e recarrega quando a janela volta ao foco (`observe_window_activation`). O resultado pode diferir do que o agente vê pela réplica.
- **Log.** [F] Falhas globais saem em warning a cada montagem do prompt: "failed to load global skill `P`: <erro>" (`_misc/poll_01de4c38.c:245-276`).
- **Envio com `/`.** Bloqueio com mensagem (seção 6).
- **Tool.** Erro "couldn't be loaded … The user must fix that file" (seção 5).
- **Botão Merge.** [F] O agente recebe `<land_skill_diagnostics>` com `<failure>`, `<path>`, `<error>`, `<worktree_name>` e `<link>`. A instrução é listar os erros à pessoa antes de seguir (`str@0xb3a7d1e`-`0xb3a8186`, `0xb72690e`-`0xb726968`).

---

## 8. Turnos ACP (Claude Agent)

- [F] O catálogo e a tool `skill` vêm de `SystemPrompt::new`. Os únicos chamadores são:
  - o harness nativo (`TramaHarness`);
  - `LocalTurns::system_prompt`;
  - o headless (`turn_tools_and_system_prompt`);
  - os subagentes anexados (`run_attached_turn_attempt`).
  - Nenhum é do harness ACP (`rg` por `SystemPrompt>::new`). As strings do catálogo só são usadas por esse caminho e pelo prompt de boas-vindas.
- [F] O app manda a pessoa para a pasta do Claude: "Open Claude's personal configuration folder on this machine. Add skills and other settings there. Delta's skills are managed separately." (`m3b-reference-acp.md` §11; `str@0x958dcdc`).
  - O Claude Code carrega as skills dele via `settingSources: ["user","project","local"]`, com cwd no mount, e o plugin `delta@zed-industries` (`m3b-reference-acp.md` §10-11).
- [F] O Claude Code embutido (2.1.323) cita `.agents/skills` e `~/.agents/skills` só no importador de configuração do Cursor. Ali ele copia para `.claude/skills` e pula symlinks "for safety".
  - [I] Ele não descobre `.agents/skills` sozinho. Então as skills de projeto do Delta não chegam ao Claude Agent, a não ser que a pessoa importe.
- [F] No menu `/` de uma thread ACP, `offered_skill_filter` troca a lista: entram as embutidas e os comandos que o agente anunciou (`available_commands_update` → `Thread::acp_agent_commands`) (`_misc/offered_skill_filter_035737d0.c:21-56`).
  - [I] As skills pessoais e de projeto do Delta não aparecem nesse menu.
- [F] O cliente ACP consulta `session.systemPrompt` (`check_system_prompt`, "system prompt content"). [I] Não achei o catálogo de skills nesse conteúdo.

---

## Lacunas

- **Texto do limite de 1000 diretórios.** A falha é criada com o número, mas não achei a string de formato.
- **Tamanho máximo do `SKILL.md` de projeto.** Não achei teste na leitura pelo tramadb. Pode existir um limite geral do `read_file` do worktree.
- **`SKILL.md`-symlink pessoal para fora da raiz.** Não sei qual `source_path` sai, nem se cai no erro de `SkillScanMode::source::{closure#1}`.
- **Corte da descida na varredura pessoal.** Confirmei no projeto que a busca para numa pasta com `SKILL.md`. No laço global (1717 linhas) não isolei o ponto.
- **Escolha da candidata de fechamento.** Com várias linhas `---`, inferi "primeira que forma YAML válido" pela forma do laço, sem confirmar.
- **Falhas de projeto no log do prompt.** Vi o log só para as globais.
- **Skill embutida escolhida no `/` de thread ACP.** Não achei o caminho que leva o conteúdo ao agente ACP. O `RequestMessageCollector`, que renderiza skills anexadas, é do harness nativo.
- **Conteúdo do `session.systemPrompt` ACP.** Não decodifiquei.
- **Reinjeção depois de compactação.** Não verifiquei se skills anexadas ou resultados da tool `skill` sobrevivem à compactação.
- **Embutida condicional.** A tabela de embutidas pode ter 9 entradas (laço até `0x288` com passo `0x48`), mas só achei 8 frontmatters. Pode haver uma embutida condicional, por exemplo só em Cloud Runner.
