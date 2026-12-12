# Trama

Harness desktop local-first de agentes de codificação, em Rust. Threads persistentes em que agentes trabalham nos diretórios da pessoa.

## Crates

| Crate | Papel |
|---|---|
| `trama-core` | Tipos e regras, sem I/O: ids UUID v4, instantes em milissegundos UTC, workspaces, threads, a máquina de estados do turno, mensagens em blocos tipados e os 33 eventos de hook do Claude Code. |
| `trama-db` | Banco local em SQLite (`rusqlite` com a SQLite embarcada, API síncrona): migrations versionadas, WAL, foreign keys e mutações em `BEGIN IMMEDIATE`; abre qualquer diretório como workspace, com ou sem git, e guarda threads, turnos e o transcript. |
| `trama-llm` | Providers de modelo, assíncrono sobre tokio: o request com o transcript vai ao provider e a resposta volta aos pedaços num stream que termina concluído, cancelado ou com falha. Guarda as credenciais cifradas em `~/.trama/`, com a chave de cifra no keychain. |
| `trama-acp` | Agentes externos pelo ACP v2, assíncrono sobre tokio: sobe o processo do agente, abre uma sessão por thread no checkout montado e entrega o turno aos pedaços, em eventos externos do `trama-core`, até o fim concluído, cancelado ou com falha. |
| `trama-jev` | Porte do [fast-jev-compaction](https://github.com/tamaratran/fast-jev-compaction): o Jev, da TypeSafe, decide quais tool calls antigas e quais resultados saem da thread ou ficam truncados, e o resto fica literal. Fala com o System One por um transporte injetável e não conhece o runtime. |

## Instalar o app no macOS

O `scripts/install_app.sh` usa Cargo e Python 3 para compilar o `trama-app` em release, montar o `Trama.app` (o `Info.plist` com a versão do workspace, o ícone e o binário com os assets embutidos), assinar o pacote ad hoc e instalá-lo em `~/Applications`. Depois disso, o Trama abre pelo Dock, pelo Finder ou pelo Spotlight. Aberto assim, ele herda o ambiente do login shell, como a referência: o `PATH` e as variáveis que o perfil e o rc exportam, como as chaves de API. Um shell que falha ou não responde no prazo de `login_shell.timeout` (padrão 10 s, nas settings da instância) não impede a abertura: o app segue com o ambiente que tem e registra um aviso no log. Aberto pelo terminal, o app usa o ambiente do terminal. Para atualizar, rode o script de novo: o pacote novo só substitui o antigo depois de a assinatura ser verificada. Se o app estiver aberto, feche e abra de novo para usar a versão nova.

```sh
scripts/install_app.sh
```

O script não abre o app nem mexe na instância (`~/.trama`). Antes do build de release, ele confere o disco no diretório de build informado pelo Cargo e para com menos de 20 GiB livres; `TRAMA_APP_MIN_FREE_GIB=<n>` muda esse limite. O build limpo leva cerca de 10 minutos nesta máquina.

A assinatura ad hoc (`codesign -s -`) vale para abrir o app no Mac que o compilou, sem o aviso de app danificado; `codesign --verify --strict ~/Applications/Trama.app` a confere. A assinatura com conta de desenvolvedor e a notarização ficam para quando o app for distribuído.

O `Info.plist` e o ícone ficam em `scripts/macos/`. O `AppIcon.icns` sai do `AppIcon.svg`, com o [librsvg](https://gitlab.gnome.org/GNOME/librsvg) e o `iconutil`:

```sh
cd scripts/macos && mkdir AppIcon.iconset
for n in 16 32 128 256 512; do
  rsvg-convert -w $n -h $n AppIcon.svg -o AppIcon.iconset/icon_${n}x${n}.png
  rsvg-convert -w $((n * 2)) -h $((n * 2)) AppIcon.svg -o AppIcon.iconset/icon_${n}x${n}@2x.png
done
iconutil -c icns AppIcon.iconset -o AppIcon.icns && rm -r AppIcon.iconset
```

## Importar do Delta

No macOS, feche o Delta e rode `trama import delta` dentro do projeto em que as threads devem entrar. O comando copia os dados do Delta para uma pasta temporária e lê a cópia pelo CLI do Delta, num sandbox sem escrita na pasta original e sem rede. Depois grava no workspace do diretório atual cada thread do Delta, do motor dele e dos agentes ACP, com a tag "Delta". Os caminhos do executável e dos dados ficam nas [settings da instância](docs/settings.md#importar-do-delta).

- **O que entra:** as mensagens da pessoa e do agente, o thinking e as tool calls (input, saída e status), na ordem do transcript e com os horários do Delta. Entram também o título, o resumo, as keywords e os intents. Cada turno mostra o modelo que usou no Delta. Ao continuar a thread, o Trama usa o mesmo modelo se algum provider configurado o oferece; se nenhum oferece, usa o modelo padrão.
- **Imagens:** cada imagem citada numa mensagem da pessoa (`![…](delta-img://…)`) vira um anexo de imagem dessa mensagem. O CLI do Delta só dá o `oid` da imagem, então os bytes saem da tabela `local_history_blobs` da cópia do `data.sqlite`, aberta só para leitura e com o WAL aplicado. É a única leitura direta do banco do Delta, e só da cópia. Uma imagem fica de fora quando não tem os bytes na cópia, quando o tipo dela não tem suporte ou quando a referência está fora de uma mensagem da pessoa, e o relatório separa os três motivos, dizendo em que variante de segmento do Delta está a referência (`AssistantTurn` no texto do agente).
- **Comentários:** os comentários do Delta entram como comentários do Trama, com o autor e o horário. Cada um fica preso à mesma mensagem e ao mesmo trecho, e a mensagem da pessoa que os entregou ao agente guarda a cadeia, com as respostas do agente. Se a âncora do Delta não resolve, o importador procura o contexto da citação entregue no texto anterior à mensagem. O relatório separa os comentários sobre arquivos, os sem trecho localizado num texto importado, os sobre uma resposta do agente a outro comentário, os que nunca foram entregues ao agente e os que o Delta não exportou inteiros. Uma citação de ponto ou truncada, sem âncora utilizável, conta como trecho não localizado.
- **Filhas e forks:** pelo `thread tree`, ou pelo `parent` do `thread data` quando a árvore não diz, uma filha que o Delta abriu como subagente (`agent_spawned`) entra como subagente nativo da mãe: aparece abaixo dela na sidebar e como card na tool que a abriu, com o status do último turno e sem trabalho vivo. No primeiro prompt novo da pessoa, o `worker` recebe uma cópia isolada do checkout da mãe. As mudanças da filha só voltam à mãe por um `merge_checkout` explícito (L103). Se a cópia falhar, o prompt é recusado e pode ser reenviado. As filhas de sessão criadas pelo Claude Agent no Trama compartilham o checkout da mãe (L82). As outras filhas entram como forks da mãe. O `buffer` de um fork já começa com o transcript que ele herdou da mãe, até o `inherited_transcript_end`, e esse trecho entra uma vez, no fork, sem cópia dos turnos da mãe. O import grava as filhas antes das mães, e liga cada filha à mãe depois de gravar as threads. Uma mãe que entra depois da filha, na mesma execução ou numa seguinte, liga do mesmo jeito, e rodar de novo não duplica a ligação. A ligação fica de fora, com o motivo, quando a mãe não entrou no Trama, quando a filha já está ligada a outra thread ou quando as duas estão em workspaces diferentes.
- **Mensagens entre agentes:** o relatório final de um subagente (`AgentMessage` do tipo `Completion`) entra na mãe como o `<subagent-completion from="…" status="…">` do Trama, com o id da filha no Trama quando ela entrou, e o transcript mostra "Subthread completed". Uma mensagem direta (`Direct`) entra como o `<agent-message>` do `send_agent_message`. A mensagem que abriu um turno da mãe fica no começo desse turno, mesmo numa thread importada antes dela. As mensagens da sessão ACP com outra thread (`SessionMessage`) ficam de fora, porque o Trama só as troca com uma sessão viva do agente, e o relatório diz isso.
- **Rodar de novo:** a thread guarda o id que tinha no Delta, e cada trecho do transcript, cada imagem e cada entrega de comentários guardam uma chave própria. Uma thread sem novidade fica como está. Uma que cresceu no Delta recebe só os trechos novos, e uma importada antes das imagens e dos comentários recebe só eles.
- **Threads de agentes ACP:** a thread do `claude-acp` do Delta entra como thread do Claude Agent, com as mensagens, o thinking e as tool calls (com o título, o tipo e o status que o agente deu). A thread de outro agente entra no agente declarado nas settings com o mesmo id (`agents.<id>`). Cada turno mostra o modelo que o Delta guardou para aquele turno. O primeiro prompt abre uma sessão nova no modelo configurado do agente, que recebe a conversa importada como texto, como numa thread que troca de agente. O aviso "Claude Agent hasn't seen this conversation" aparece no fim da conversa importada antes desse prompt. Uma thread de um agente que o Trama não roda entra somente leitura, com o motivo no aviso "This thread is read-only" e na recusa do prompt. Uma nova importação preserva esse bloqueio. A prévia usa os agentes das settings da instância. A gravação usa também os do workspace de destino.
- **O que ainda fica de fora:** os trechos de mensagens da sessão ACP, avisos, edições externas, shells e drafts. O relatório conta cada um por thread, com o motivo quando o import sabe dizer.
- **`--dry-run`:** verifica quais imagens e comentários da cópia podem entrar e indica o que fica de fora, com o motivo. A prévia não grava nem consulta o workspace de destino.
- **`--json`:** imprime um registro por linha, um por thread, e os totais na última. Na gravação, cada linha traz `thread` (o id no Delta), `title`, `archived` e `status`. O `status` é `imported`, `updated`, `unchanged` ou `skipped`. Uma thread pulada traz `reason` e `detail`. As outras trazem `trama_thread`, `turns`, `segments`, `images`, `comments` e `left_out`. `images` e `comments` contam o que entrou nesta execução, e `left_out` conta o que ficou de fora. Em `left_out.images`, `total` soma os motivos: `missing` (sem os bytes na cópia), `unsupported` (tipo sem suporte), `outside_user_message` (a contagem por variante do segmento em que está a referência), `unreferenced` (sem referência no transcript) e `unwritten` (o Trama não gravou o asset). Em `left_out.comments`, `total` soma `file` (sobre um arquivo, alvo `Diff`), `unresolved` (sobre o transcript, sem o trecho num texto importado), `in_reply` (sobre o texto de uma resposta do agente a outro comentário, que o Trama mostra na cadeia daquele comentário), `undelivered` (pendente ou nunca entregue ao agente) e `unreadable` (o Delta não exportou o comentário inteiro). `left_out.segments` conta os segmentos por variante, e `left_out.segment_reasons` diz o motivo das variantes que o tem. `left_out.unlinked` traz a ligação com a mãe que não entrou (`parent`, `kind` e `reason`), ou `null`. Uma filha traz também `parent`, com `thread` (o id da mãe no Delta), `kind` (`subagent` ou `fork`), `inherited_transcript_end`, `trama_parent` e `linked` (`new`, `unchanged` ou `null` quando a ligação ficou de fora). Uma thread de agente ACP traz também `acp`, com `delta_agent`, `trama_agent` (o agente que a continua, ou `null`) e `read_only` (o motivo, ou `null`). Na prévia, essas contagens refletem o que pode entrar a partir da cópia. Na gravação, `totals` traz também `links` (as filhas ligadas à mãe no Trama), `linked` (as ligadas nesta execução) e `left_out.unlinked`. A linha de totais traz `totals`, `images_error` (a primeira falha ao ler ou gravar as imagens, ou `null`), `not_imported` e `dry_run`.

## Desenvolvimento

O portão local usa Rust estável, Python 3.9+ (somente biblioteca padrão) e estas ferramentas de desenvolvimento:

```sh
rustup component add clippy rustfmt llvm-tools-preview
cargo install --locked cargo-llvm-cov --version 0.9.1
cargo install --locked cargo-nextest --version 0.9.128
cargo install --locked cargo-mutants --version 27.1.0
cargo install --locked rust-code-analysis-cli --version 0.0.25
```

Prepare os arquivos no staged antes de validar o commit. O modo `commit` recusa mudanças fora do staged e arquivos não rastreados: assim os testes verificam o conteúdo que será commitado, sem esconder alterações com stash. Os relatórios ficam em `target/quality/<data-hora>/`.

```sh
python3 scripts/quality.py commit
python3 scripts/quality.py full         # mutantes nas linhas do staged
python3 scripts/quality.py full --all   # mutantes de todo o workspace
```

O hook está versionado, mas sua ativação é manual. **Só ative depois que todas as frentes estiverem prontas:** esta configuração é compartilhada pelas worktrees do repositório.

```sh
git config core.hooksPath .githooks
```

O modo `commit` verifica formatação, clippy em todos os targets, complexidade e testes instrumentados pelo `cargo llvm-cov nextest`. A suíte roda uma vez. Tanto as linhas executáveis de produção dos crates do escopo (abaixo) quanto as linhas adicionadas/alteradas no diff do staged precisam de **90%**, sem arredondamento para aprovar. Linhas removidas, comentários e linhas sem instrumentação não entram no denominador do diff; diff sem linhas executáveis é informado como tal. A medição vale para a plataforma e as features compiladas nesta execução.

**Escopo do `commit`.** O `commit` valida só os crates que o staged afeta (`git diff --cached --name-only`; no commit de um merge, a diferença para o primeiro pai). Logo no começo, o portão mostra quais crates vai validar e por quê, e grava o escopo em `resultado.json` e `resultado.md`.

| Arquivo no staged | Efeito |
|---|---|
| `crates/<nome>/…` | `<nome>` entra como **tocado**. |
| Arquivo que um crate embute ou lê: `include_str!`, `include_bytes!`, `#[path]`, string que começa por `../` (os testes rodam no diretório do crate) ou caminho montado a partir do `CARGO_MANIFEST_DIR` | O crate que o embute entra por **arquivo embutido**, por exemplo o `trama-runtime` com `settings.schema.json` e `docs/settings.md`. |
| `scripts/` e `.githooks/` | Nenhum crate. Os testes Python do portão rodam em todo commit. |
| `docs/` e qualquer `.md` que nenhum crate embute | Nenhum crate. |
| `Cargo.toml` e `Cargo.lock` da raiz, `rust-toolchain*`, `.cargo/`, `clippy.toml`, `rustfmt.toml`, diretório de `crates/` fora do workspace e qualquer outro arquivo | **Workspace inteiro**, mesmo que algum crate leia o arquivo. |

Cada crate tocado ou com arquivo embutido leva junto os **dependentes** do workspace, diretos e transitivos, por dependência normal, de build ou de dev: um teste do crate X que usa o Y roda quando o Y muda. O grafo sai do `cargo metadata`. Clippy e `cargo llvm-cov` rodam com um `-p` por crate do escopo e as mesmas flags. Sem crate afetado, os dois ficam de fora; formatação, complexidade de todo o workspace, testes Python e a recusa de mudanças fora do staged continuam.

Alguns testes sobem binários de outro crate do workspace e os acham pelo nome, ao lado do próprio executável: os testes do CLI e do runtime usam o `trama-acp-fake-agent` e o `trama-mcp-fake-server`. O `cargo nextest run -p`, como o `cargo test -p`, só compila os binários dos crates escolhidos. Por isso, quando o dono do binário fica fora do escopo, o portão o compila no build instrumentado antes dos testes. Ele compila o primeiro teste de integração do crate dono com `cargo llvm-cov --no-report -p <dono> --test <teste> -- --list`, que só lista os testes. O build é o mesmo do `cargo llvm-cov nextest`, que compila os testes pelo `cargo test --no-run`. Os testes do dono não rodam, e o dono não entra no escopo. Os binários saem de uma varredura das strings dos testes do escopo, comparadas aos binários do `cargo metadata`, e ficam em `resultado.json`, na chave `binários`.

Os vínculos de arquivo embutido saem, a cada execução, de uma varredura das strings do código Rust de cada crate (comentários não contam), e não de uma lista fixa. Um arquivo lido por um caminho calculado de outro jeito escapa da varredura; nesse caso, ou na dúvida, `QUALITY_SCOPE=workspace python3 scripts/quality.py commit` força o workspace inteiro. O modo `full` valida sempre o workspace inteiro.

**Testes pelo nextest.** O portão roda os testes pelo `cargo nextest`: `cargo llvm-cov nextest` com a cobertura e `cargo nextest run` com ela adiada, os dois com `--no-fail-fast` e `--no-tests=warn`. O nextest roda cada teste num processo próprio, e um teste não vaza estado (variáveis de ambiente, diretório atual, porta, `static`) para outro do mesmo binário. O `--no-fail-fast` mostra todas as falhas numa execução, e um escopo sem testes passa, como no `cargo test`. Os aprovados e os ignorados saem da linha `Summary` do nextest, que conta os ignorados como `skipped`. O nextest não roda doctests, e o `cargo llvm-cov` também não rodava: hoje o workspace não tem nenhum. Um doctest novo pede um `cargo test --doc` no portão.

**Cobertura no fim do ticket.** A instrumentação do `cargo llvm-cov` é a parte cara do `commit`. Por isso a cobertura mínima é medida uma vez por ticket, no último commit, sobre tudo o que o ticket mudou. Duas variáveis escolhem a medição; sem elas, o `commit` mede a cobertura do staged, como acima.

- `QUALITY_COVERAGE=defer`, nos commits do meio do ticket. Formatação, clippy, complexidade e testes Python rodam como sempre, e os testes dos crates do escopo rodam com `cargo nextest run`, sem instrumentação. O escopo por crate afetado, os binários de outro crate compilados antes dos testes (com `cargo test -p <dono> --test <teste> -- --list`) e os critérios de falha são os mesmos. A saída e o `resultado.md` dizem que a cobertura foi adiada, e o `resultado.json` grava `"medição": {"estado": "adiada"}`.
- `QUALITY_COVERAGE_BASE=<ref>`, no último commit do ticket. As linhas mudadas e o escopo de crates saem do `git diff --cached <merge-base>`, em que o merge-base é o da `<ref>` com o commit em preparo: entram os crates e as linhas que o ticket mudou nos commits anteriores. Num merge, o cálculo leva o `MERGE_HEAD` em conta (`git merge-base <ref> HEAD MERGE_HEAD`). No merge da ponta da integração, o merge-base é a própria ponta, e o que a integração traz não conta como mudança do ticket. A saída e o `resultado.md` mostram a base e o merge-base, a cobertura das linhas aparece como `Cobertura desde <ref>`, e o diff fica em `base.diff`.

Um commit de merge (com `MERGE_HEAD`) recusa `QUALITY_COVERAGE=defer`: o merge é o ponto de medir a cobertura, com `QUALITY_COVERAGE_BASE`. O portão também para com qualquer outro valor de `QUALITY_COVERAGE`, com uma ref que não resolve para commit, com as duas variáveis juntas e com qualquer uma delas no modo `full`.

O `git merge` que commita sozinho não chama o `pre-commit`; por isso o `.githooks/pre-merge-commit` roda o mesmo portão nesse caso. Como esse hook não recebe variáveis por commit, faça o merge da ponta da integração com `--no-commit` e commite em seguida, com a base:

```sh
QUALITY_COVERAGE=defer git commit            # commits do meio do ticket
git merge --no-ff --no-commit feat/<integração>
QUALITY_COVERAGE_BASE=feat/<integração> git commit
```

**Um binário de testes de integração por crate.** Os testes de integração de cada crate formam um binário só, `tests/integration/main.rs`, com um `mod` por arquivo de `tests/integration/`. Os módulos de apoio (`tests/common/`, `tests/spike/`, `tests/server/`, `tests/replay/`) entram uma vez, no `main.rs`, por `#[path]`; os arquivos de teste os usam com `use crate::common;`. Um arquivo de teste novo entra em `tests/integration/` com o seu `mod` no `main.rs`. Os binários auxiliares (`trama-acp-fake-agent`, `trama-mcp-fake-server`) continuam em `tests/support/`, declarados no `Cargo.toml` do crate. Um binário por crate linka o crate uma vez, em vez de uma vez por arquivo. O nome de um teste ganha o arquivo como prefixo: `cargo nextest run -p trama-db -E 'test(/^threads::/)'` roda os de `threads.rs`, e um teste ignorado roda com `cargo test -p <crate> --test integration -- --ignored <arquivo>::`.

**Testes sem o gitconfig de quem roda.** O `.config/nextest.toml` ativa `scripts/nextest_git_config.sh` para todos os testes do workspace. O script define `GIT_CONFIG_GLOBAL=/dev/null` e `GIT_CONFIG_NOSYSTEM=1` e põe `scripts/nextest-bin/git` na frente do `PATH`. O wrapper reaplica o isolamento quando o runtime descarta as variáveis `GIT_*` antes de rodar o Git. Ele permite que o runtime leia o gitconfig do `HOME` temporário do harness, inclusive para testar assinatura, e dá ao Git um e-mail de fallback para commits de fixtures sem identidade configurada. O isolamento é ativado pelo nextest, inclusive via `cargo llvm-cov nextest`. Fora da suíte, o produto segue a configuração da pessoa, inclusive a de assinatura.

A prova de isolamento roda `cargo nextest run --workspace` com `HOME` numa pasta temporária. No `.gitconfig` dessa pasta, use `commit.gpgsign=true`, `gpg.format=ssh`, `gpg.ssh.program=false` e `user.signingkey` apontando para um arquivo fictício. Mantenha `CARGO_HOME` e `RUSTUP_HOME` apontando para os diretórios originais para reaproveitar o toolchain e as dependências.

Testes ignorados nunca são habilitados. O código de teste fica em `tests/` ou em arquivos `*_tests.rs`, excluídos da cobertura. Preserve essa organização ao criar testes unitários; o corpo de um teste ignorado também fica fora da conta. Código de produção usado apenas por testes ignorados continua no denominador.

| Check | Limite e motivo |
|---|---|
| Clippy | `all`, `pedantic`, `nursery` e restrições em `[workspace.lints]`; `-D warnings` reprova avisos. Exceções têm justificativa junto à configuração. |
| Ciclomática | Máximo 15 por função/closure, medido pelo parser Rust do `rust-code-analysis-cli`, contando caminhos de decisão; funções acima disso precisam separar responsabilidades. Não usa a complexidade cognitiva como substituto. |
| Cognitiva | 20: limita o custo de acompanhar decisões aninhadas. |
| Tamanho | 100 linhas: permite um fluxo completo, mas exige separar suas fases maiores. |
| Argumentos | 7: acima disso, um tipo deve dar nome aos dados da operação. |
| Cobertura | Pelo menos 90% no staged e nos crates validados (no `full`, o workspace; com `QUALITY_COVERAGE_BASE`, nas linhas desde o merge-base; com `QUALITY_COVERAGE=defer`, adiada); exige exercício dos caminhos, mas não prova a qualidade das asserções. |
| Mutação | Zero sobreviventes no código alterado. Timeouts e execução incompleta também reprovam. Mutantes equivalentes exigem justificativa específica, nunca exclusão genérica do módulo. |

Os mesmos lints e limites do clippy valem no comando manual:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
```

O `scripts/checks.sh` roda esses 3 comandos uma vez por árvore de git. Quando a árvore está limpa e passa, ele grava o resultado em `target/checks/<árvore>`. Uma chamada depois, sobre a mesma árvore, só informa o resultado anterior e não compila nada. Uma árvore com mudanças fora de commit, inclusive arquivo novo sem `git add`, roda os checks e não grava nada. `CHECKS_FORCE=1` roda os checks numa árvore que já passou.

O `full` acrescenta `cargo-mutants --in-diff` e Miri quando um nightly já está instalado. A primeira varredura revelou 2.090 mutantes possíveis; por isso a mutação fica fora de cada commit. Em `--all`, a ordem é `trama-core`, `trama-sync`, `trama-db`, `trama-llm`. Os membros são descobertos pelo Cargo; novos crates entram em seguida, na estrutura `crates/<nome>`. Cada mutante roda os testes do workspace inteiro pelo nextest (`--test-tool nextest`): as integrações do banco também exercitam o sync. Cada crate tem orçamento padrão de duas horas (`--mutation-budget <segundos>`); atingir o limite não vira aprovação. A suíte sem mutação não é repetida: `--baseline skip` só é usado depois dos testes instrumentados aprovarem. As execuções de cada mutante são necessárias para medir se os testes o detectam.

Para inventariar todos os lints mesmo quando um crate dependente falha, o `full` coleta diagnósticos com `--cap-lints warn` e reprova qualquer warning/error. O `commit` mantém `-D warnings` sem esse ajuste. Ambos retornam código diferente de zero quando algum portão falha.

`unsafe_code` é proibido; os lints verificam guards de lock/RefCell atravessando `await`, escopos de drops e sincronização inadequada. Miri roda os testes de `trama-core`, sem SQLite, rede nem keychain; nightly é ferramenta opcional, não muda o compilador do projeto. Para habilitá-lo, instale separadamente `rustup toolchain install nightly --component miri`. Sem nightly, o relatório registra a etapa não executada. Rust seguro impede data races; nenhum destes checks prova ausência de race lógica como check-then-act, deadlocks ou erros em caminhos não executados. O restante do workspace ainda requer uma campanha com TSan em ambiente compatível.

Antes de compilações e mutações, o script mostra `df -h` e exige 10 GiB livres. Com menos de 15 GiB livres, ele apaga o `target/llvm-cov-target` da worktree antes da primeira compilação. Uma worktree compila por vez. A mutação usa cópias temporárias próprias, apagadas também em interrupções; logs e resultados permanecem no diretório do relatório. Nunca use `--ignored` nesta rotina: os testes reais consomem contas e assinaturas.

As regressões do próprio portão podem ser executadas com `python3 -m unittest discover -s scripts -p 'test_*.py'`.

O `trama-remote` que o Trama leva aos ambientes remotos sai do `scripts/build_remote.py`, que compila Linux x86_64 e aarch64 pelo `cargo zigbuild` (estático, com o musl) e macOS, e grava os binários `trama-remote-<sistema>-<arquitetura>` na pasta do `trama` do mesmo perfil, onde o Trama os procura. Ele precisa do [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild), do Zig e dos targets do `rustup`, e não roda no portão: o portão só confere o script com um `cargo` falso.

```sh
python3 scripts/build_remote.py                # target/release/
python3 scripts/build_remote.py --profile dev  # target/debug/, ao lado do trama do cargo build
```

Com o app desktop aberto, o `trama run` passa por ele (L02): o app é dono do socket `app.sock` no diretório da instância, roda o turno no runtime dele e o mostra ao vivo na janela, e o CLI mostra o andamento como quando roda sozinho. Com o app fechado, com um socket que um app morto deixou para trás, com um app que não responde ou com `--sandbox`, o CLI abre o próprio runtime, como antes. Os comandos de thread (`archive`, `unarchive`, `delete`, `rename`, `tags` e `fork`) seguem a mesma regra. O CLI que roda sozinho ainda mostra no app os pedidos que esperam a pessoa (#138): enquanto um pedido espera, ele procura o app no socket, avisa cada pedido que abre e fecha, e o app pode respondê-lo, inclusive quando abre depois do pedido. O pedido tem uma resposta só: vale a primeira, do terminal ou do app. O protocolo é o JSON-RPC por linha do protocolo remoto, e os tipos ficam em `trama_runtime::ipc`.

As telas do app desktop saem do `scripts/app_screenshots.sh`, que abre uma instância temporária com dados de exemplo (nunca o `~/.trama`) e grava, fora da tela, o estado vazio (`empty-state.png`), a sidebar com uma thread aberta no transcript e nas ações agrupadas (`thread.png`) o compositor com um rascunho (`composer.png`), um pedido de permissão como card no transcript (`request.png`) e a espera pelo limite de uso com o horário da retomada (`usage-limit.png`), entre outras, para a revisão comparar com as telas da referência (L21). Os comentários pendentes (#196) têm as suas: a pilha acima do compositor com um comentário e com três (`pending-comments-one.png` e `pending-comments-three.png`), a pilha dobrada (`pending-comments-folded.png`) e o turno só de comentários (`comment-only-turn.png`).

No transcript, a pessoa deixa vários comentários pendentes em trechos diferentes. Cada um tem o cartão sob o trecho e um item na pilha acima do compositor, na ordem do documento, e a thread guarda todos até o envio. A tecla de enviar, no compositor, num cartão ou num item da pilha, manda o texto do compositor com todos os pendentes; com o compositor vazio, manda um turno só de comentários. ⌥↩ vai do cartão ao item e do item ao trecho, ⎋ no cartão ou no item tira só aquele comentário e ⌘Z o traz de volta, enquanto o rascunho estiver igual. Interromper o turno antes da resposta devolve a mensagem ao rascunho e os comentários à pilha. O renderizador é o do GPUI, então as imagens saem sem a moldura da janela e sem o semáforo.

```sh
scripts/app_screenshots.sh                     # target/screenshots/
scripts/app_screenshots.sh /tmp/telas          # outra pasta
```

O desenho do M1 está em `docs/plan-m1.md`, o vocabulário em `CONTEXT.md` e as decisões difíceis de reverter em `docs/adr/`.

## Licença

O Trama inteiro sai sob a GPL-3.0-or-later, a licença dos crates de UI do Zed que a interface usa (ADR 0009): veja `LICENSE`. O `trama-jev` deriva do fast-jev-compaction, publicado sob MIT, e também sai sob a GPL-3.0-or-later; o aviso de copyright e a licença originais ficam em `crates/trama-jev/LICENSE-fast-jev-compaction`, como a MIT exige.
