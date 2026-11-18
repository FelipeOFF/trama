# Grill do M4 (runtime e `trama run`)

Decisões do Felipe para o M4. As do M1 estão em `m1-grill-with-docs.md`, as do M2 em `m2-grill-with-docs.md` e as do M3 em `m3-grill-with-docs.md`. A pesquisa no app de referência está em `docs/research/m4-reference-runtime.md`, e o mapa das APIs do Trama em `docs/research/m4-trama-seams.md`.

"Como na referência" quer dizer o comportamento observado no app de referência (ADR 0001), reescrito, sem copiar estrutura.

## Rodada 1

| Id | Decisão |
|---|---|
| H01 `runtime-crate` | Um crate novo, `trama-runtime`, executa o turno: grava estados e mensagens, faz a ponte entre o `trama-db` síncrono e os providers e o ACP assíncronos, e roda as tools e a fila. O `trama-cli` só lê argumentos e mostra eventos; a UI do M6 reaproveita o runtime. |
| H02 `backends` | O `trama run` executa qualquer provider da M3a, com a credencial que o Trama já resolve (env na frente do que está guardado), e o Claude Agent pelo ACP. |
| H03 `one-turn-per-call` | `trama run "<prompt>"` abre uma thread nova no workspace do diretório atual, mostra o turno em streaming e sai. `--thread <id>` ou `--continue` (a última thread do checkout) manda o prompt para uma thread existente. |
| H04 `tool-loop` | O turno segue enquanto o modelo pede tools: o runtime roda cada tool, devolve o tool result e chama o modelo de novo até ele parar. As tools e as permissões seguem a referência (rodada seguinte). |

## Rodada 2

| Id | Decisão |
|---|---|
| H05 `instance-home` | O banco da instância fica em `~/.trama/trama.db`, junto das credenciais. `TRAMA_HOME` troca o diretório inteiro, para testes e para uma segunda instância no mesmo computador. O CLI e a UI abrem o mesmo banco. |
| H06 `cli-output` | O texto do assistente sai no stdout conforme chega; thinking, tools, retries e avisos vão para o stderr em linhas curtas. `--json` imprime só o resultado no fim (thread, turno, estado, motivo de parada ou falha, uso), como o `--json` global do CLI da referência. |
| H07 `cli-waiting` | Com o turno em `waiting`, o processo continua aberto, mostra no stderr o horário da volta e retoma o turno nele, como a retomada automática (D17). Ctrl-C cancela o turno. |
| H08 `cli-queue` | Um `trama run --thread X` com turno aberto na thread X põe a mensagem na fila (D15) e sai dizendo que ela ficou na fila; o processo dono do turno a lê na próxima pausa. `--now` é o enviar agora (D16). |
| H09 `cli-commands` | Além do `run`, o CLI tem `trama auth login\|logout\|status <provider>`, para chaves, assinaturas e o Claude Agent, e `trama thread list\|show`, para as threads e o transcript do workspace atual. |
| H10 `turn-lease` | O processo que executa um turno o reserva no banco e renova a reserva enquanto roda. Quem encontra um turno aberto com a reserva vencida o encerra como `failed` (`Internal`, "interrompido"), com o parcial gravado, e a fila abre o turno seguinte normalmente. |
| H11 `subagent-threads` | Os subagentes do Claude Agent viram threads filhas já no M4: o banco liga a thread mãe à filha, cada subagente grava o seu transcript na filha, o `trama run` mostra o progresso delas recuado no stderr e o `trama thread show` mostra a árvore. |

## Rodada 3

| Id | Decisão |
|---|---|
| H12 `native-tools` | As tools nativas são a base da referência: `read_file`, `list_directory`, `grep` e `read_tool_output` (saídas longas paginadas); `edit_file` ou `apply_patch`, conforme o modelo aceite tool call livre; `terminal`, sem background, porque o processo sai no fim do turno; e `fetch`. Os limites seguem a referência (grep com 50 resultados por padrão e teto de 200, fetch até 512 KiB). Ficam fora as tools que dependem da conta ou da nuvem da referência: web_search, MCP, notas, settings, merge de worktrees e mensagens entre agentes. |
| H15 `repeat-guard` | Como na referência: sem teto fixo de rodadas. A mesma tool com a mesma entrada por 3 rodadas seguidas, sem mudança no disco, gera um aviso no transcript; mais 2 rodadas sem edição bem-sucedida encerram o turno como `completed`, com o aviso. |
| H16 `instruction-files` | Projeto como na referência: na raiz de cada repositório do workspace, o primeiro arquivo não vazio de `.rules`, `.cursorrules`, `.windsurfrules`, `.clinerules`, `.github/copilot-instructions.md`, `AGENT.md`, `AGENTS.md`, `CLAUDE.md` e `GEMINI.md`. Os `AGENTS.md` aninhados das pastas lidas ou editadas são anexados pelas tools. Os pessoais vêm de `~/.trama` (`AGENT.md` antes de `AGENTS.md`) e também de `~` e `~/.claude` (`CLAUDE.md`, `AGENTS.md`, `AGENT.md`), como na G16, sem repetir o mesmo arquivo, inclusive por symlink. São relidos a cada turno e vão antes dos do projeto. |
| H17 `model-choice` | `--model provider/model-id[effort=LEVEL]`, como na referência, grava o modelo na thread. Sem a flag, vale o modelo da thread; depois, o padrão das settings da instância (`~/.trama/settings.json`); depois, o padrão fixo do primeiro provider com credencial, numa tabela local. O `max_tokens` é o máximo de saída do catálogo do provider. |
| H18 `compaction` | A compactação entra no M4 como na referência: gatilho em cerca de 75% da janela útil, arredondado para 10k, com piso de min(janela, 50k) e teto na janela menos 10k; também quando o request passa de 4 MiB. Anthropic e OpenAI usam a compactação nativa; os outros providers recebem um resumo de até 64 KiB. Além disso, a pessoa pode configurar o fast-jev-compaction (`tamaratran/fast-jev-compaction`, MIT) como método: o Jev decide quais tool calls e resultados antigos saem ou são truncados, e o resto fica literal. Os detalhes vão na rodada seguinte. Substitui, para a compactação, a parte da D23 que a deixava fora da fase 1; os eventos de hook dela continuam no M4b. |
| H19 `thread-title` | Como na referência: a cada envio, um pedido em paralelo com o turno gera `title` (imperativo, até 7 palavras), `summary`, `keywords` e `intents`, guardados na thread. Usa o modelo da thread; num provider sem pedido auxiliar (assinatura ChatGPT, custom), o modelo padrão. Na thread do Claude Agent, vale o título que o agente manda. O `trama run` espera o pedido terminar antes de sair. |
| H20 `stream-persistence` | Como na referência, em lote: o parcial é gravado a cada lote curto (por exemplo 250 ms) e no fim de cada bloco, atualizando a mensagem no lugar. Outro processo vê o turno andando, e um crash perde no máximo o último lote. |
| H21 `queue-between-rounds` | A fila é lida entre rodadas: quando as tools de uma rodada terminam e antes do request seguinte, as mensagens da fila viram mensagens `user` no turno aberto. Se o modelo para sem pedir tool, o que sobrou abre junto o próximo turno (D15). |
| H22 `ctrl-c` | O primeiro Ctrl-C cancela o turno como na referência: o stream cai, a tool que está rodando recebe a saída de cancelamento ("Command was interrupted by the user"), o parcial fica e o turno termina `cancelled`. O segundo sai na hora, e a reserva vencida encerra o turno depois (H10). O processo sai com 0 em `completed`, 1 em `failed`, 130 em `cancelled` e 2 em erro de uso. |
| H23 `acp-requests-cli` | Num terminal interativo, o `trama run` mostra o pedido de permissão do Claude Agent com as opções dele e lê a escolha; Esc ou Ctrl-D responde `cancelled`. A elicitation de form pergunta campo a campo; a de url mostra o link e espera confirmação. Sem TTY (pipe ou `--json`), os dois pedidos respondem `cancelled`. |

## Rodada 3, continuação (pesquisa em `docs/research/m4-reference-tools-deep.md`)

| Id | Decisão |
|---|---|
| H13 `tool-permissions` | Como na referência: nenhuma tool nativa pede aprovação, e o freio é o system prompt. O sandbox do terminal é a setting `sandbox.enabled` (ou `--sandbox`), desligada por padrão, e só vale para o terminal. Só existe no macOS (seatbelt): lê tudo, acessa a rede livre e escreve só no checkout, no temp e nos caches de pacote; config, hooks e attributes do git ficam só leitura. Ligado onde não há sandbox, o terminal recusa rodar. As tools de arquivo recusam symlink que sai do checkout e criar caminho com `.git` ou `.jj`. O `fetch` não bloqueia endereço local nem privado. |
| H14 `tool-start` | Como na referência: cada tool age assim que o input dela fecha, ainda durante o stream, em paralelo e sem limite, e os resultados voltam na ordem dos `tool_use`. Quando o stream falha e é refeito, as tools ainda rodando são canceladas, as que terminaram ficam no transcript com o resultado, a call sem saída chega ao modelo como "Tool call did not complete." e a tentativa nova parte do transcript. Ajusta a F21: o texto parcial da tentativa que falhou continua descartado, mas as tools concluídas ficam. |

## Rodada 4 (fast-jev-compaction)

| Id | Decisão |
|---|---|
| H24 `jev-port` | O fast-jev-compaction é portado para Rust com o `rust-anything`: a lib TypeScript é gravada caso a caso, e o porte só fica pronto quando todos os casos gravados batem e o gate dele passa. O porte implementa o mesmo algoritmo: pares tool_use/result, com a primeira mensagem e as mais novas fixas; estado ajustado em estágios; duas perguntas `noul` por call, em lotes concorrentes; decisão por limiar. A chamada vai direto ao System One (`POST https://api.typesafe.ai/v1/systemone`, Bearer). A licença MIT e o crédito ficam no código. |
| H25 `jev-config` | `compaction.method` nas settings: `reference` por padrão, ou `jev`, que vale para todos os providers no lugar da nativa e do resumo. A chave vem de `TYPESAFE_API_KEY` ou de uma credencial guardada (`trama auth login typesafe`). Se o Jev falha, a chave falta, o estado não cabe ou a redução fica abaixo de 25%, o turno usa o método da referência. |
| H26 `jev-options` | Os padrões da lib, todos ajustáveis nas settings: `keepThreshold` 0,5, `preserveRecentMessages` 6, `maxStateTokens` 25k, `maxRequestTokens` 30k, `truncateHeadChars` 300 e o modelo `jev-latest`. |
| H27 `compaction-marker` | O transcript guardado fica inteiro. A compactação é gravada no turno como um marcador com o bloco nativo, o resumo ou as calls removidas e truncadas pelo Jev; os requests seguintes partem do marcador, e o `trama thread show` o mostra. |

## Rodada 5

| Id | Decisão |
|---|---|
| H28 `round-term` | Como na referência, que chama de *round* a unidade dentro do turno (`run_rounds`, `finish_round`, `discard_interrupted_round`): **Rodada** é um request ao modelo e as tools que ele pediu, dentro de um turno. Entra no glossário e sai dos sinônimos a evitar de **Turno**. |
| H29 `cwd-workspace` | O `trama run` usa o workspace do marcador do diretório ou o que o contém. Sem nenhum, abre o diretório como workspace novo, como o "abrir ou criar workspace" (grava `.trama/`), e avisa no stderr. |
| H30 `system-prompt` | Como na referência: base escrita pelo Trama (ADR 0001), o modelo, a raiz do checkout e os repositórios do workspace, as regras (H16) e o ambiente local. Sem data, sistema operacional nem estado do git. |
| H31 `settings-scope` | `~/.trama/settings.json` vale para a instância, e `<workspace>/.trama/settings.json` sobrescreve por chave. As flags do CLI passam na frente das duas. |
| H32 `one-spec` | O M4 tem uma spec só, que cobre runtime e CLI, tools, Claude Agent, threads filhas, compactação e Jev. O M4b continua sendo os hooks. |

Fechamento confirmado pelo Felipe: o grill do M4 vai para o `/to-spec`.
