# Grill da #72 (ambientes remotos nomeados)

Decisões do Felipe para a ideia #72: ambientes remotos como cidadãos de primeira classe, escolhidos por `#nome` e com credenciais guardadas. A pesquisa no app de referência está em `docs/research/remote-envs-reference.md`.

**Mudança posterior (I39, grill do M4b):** o símbolo da Referência passou a ser o `@` (`@minha_vps`, `@localmachine`, `@x`, `@servidor:uri`). Onde as decisões abaixo dizem `#`, vale `@`; as regras de cada uma continuam.

Na referência não há ambiente por SSH, nem credencial por máquina, nem `#nome`. Ali, o turno roda na máquina atual, noutra máquina da conta ou num sandbox na nuvem, e a escolha é feita por um seletor, com a nuvem entregando o turno. O que está aqui é uma divergência deliberada, porque o Trama não tem nuvem.

## Rodada 1

| Id | Decisão |
|---|---|
| R01 `term` | O termo é **Ambiente**: um lugar nomeado onde as tools de um turno rodam, como `#localmachine` ou `#ambiente-x`. Não é o Runner, que é quem executa o turno, nem uma Instância. |
| R02 `tools-only` | No ambiente remoto rodam só as tools (ler, editar, buscar, terminal). O loop do turno, o banco e as chaves de modelo ficam na máquina local. O agente transita entre os ambientes no mesmo turno e não fica preso a um. |
| R03 `kinds` | O primeiro corte tem SSH, containers, WSL e VMs. |
| R04 `per-turn` | O `#nome` no prompt vale só para o turno em que aparece. |

## Rodada 2

| Id | Decisão |
|---|---|
| R05 `tool-parameter` | Cada tool (`read_file`, `grep`, `edit_file`, `terminal` e as outras) ganha um parâmetro `ambiente`, como o `worktree` das tools da referência. O system prompt lista os ambientes do turno; sem o parâmetro, vale o ambiente principal do turno. O agente pode ler num ambiente e editar noutro na mesma rodada. |
| R06 `mentioned-only` | Num turno, o agente só alcança o `#localmachine` e os ambientes citados com `#` naquele prompt. Um ambiente cadastrado e não citado fica fora do alcance. |
| R07 `declared-path` | Cada ambiente guarda, por workspace, o caminho do checkout do outro lado. Antes do turno, o Trama confere ali o remote do git e o HEAD, e as tools não saem desse caminho, como no checkout local. |
| R08 `ssh-credentials` | Por padrão, o `ssh-agent` e o `~/.ssh/config`. Quando o ambiente precisar, uma chave própria ou uma senha fica cifrada como as credenciais de provider (F19). A chave do host é conferida no `known_hosts`; no primeiro acesso, o Trama mostra a impressão digital e pede confirmação. |

## Rodada 3

| Id | Decisão |
|---|---|
| R09 `main-environment` | O ambiente principal do turno é o primeiro `#nome` citado no prompt, e os outros citados também ficam disponíveis. Sem `#` no prompt, o principal é o `#localmachine`. |
| R10 `vm-wsl` | Uma VM local entra como um ambiente SSH comum, pelo IP ou pelo nome dela, sem integração por ferramenta. O WSL fica registrado como tipo para quando o Trama rodar no Windows, fora deste corte. |
| R11 `containers` | Um ambiente de container aponta um container que já está rodando, pelo nome, e as tools rodam por `docker exec`. Podman e OrbStack entram pela mesma CLI compatível, e um devcontainer pelo `devcontainer exec`. O Trama não sobe nem para containers. |
| R12 `system-ssh` | O Trama chama o `ssh` do sistema, que já entende `~/.ssh/config`, `ssh-agent`, ProxyJump e chaves de hardware, e reaproveita uma conexão aberta por ambiente (ControlMaster). A chave própria cifrada (R08) passa por um agente temporário. |

## Rodada 4

| Id | Decisão |
|---|---|
| R15 `outside-tree` | O checkout remoto não entra na árvore nem nas linhas do tempo. O transcript registra as tool calls de cada ambiente, e o git do remoto é a fonte da verdade lá. |
| R16 `sandbox-local` | O sandbox vale só no `#localmachine`. Num ambiente remoto, o terminal roda sem sandbox, e o system prompt diz isso ao modelo. Com o sandbox ligado, o stderr avisa que o remoto não tem. |
| R17 `settings-and-db` | A definição dos ambientes fica nas settings (`environments.<nome>`, da instância e do workspace), e o estado no banco da instância: chave do host aceita, último teste e o caminho por workspace (R07). Os segredos ficam nas credenciais cifradas. A configuração também precisa ser fácil pela interface; o Felipe detalha como no M6. |
| R18 `with-m6` | Os ambientes entram junto com o M6, a interface gráfica. |

**Reaberto pelo Felipe:** o `#` não é só para ambiente. Ele é uma referência a lugares em geral: um ambiente (`#minha_vps`) ou um arquivo (`#x`, completado para o caminho inteiro). A referência vale na interface gráfica e no CLI, inclusive num turno de agente ACP ("deploya em #minha_vps" a partir de um repositório local). A R13 (como reconhecer o `#`) e a R14 (agentes ACP) voltam para a rodada seguinte, com a pesquisa de como a referência faz menções a arquivos.

## Rodada 5

A pesquisa de menções na referência está em `docs/research/remote-envs-mentions-reference.md`. A referência usa `@` para menções, e o `#` não abre nada. O que segue é a forma do Trama.

| Id | Decisão |
|---|---|
| R13 `hash-reference` | O `#` só abre uma referência no início da linha ou depois de um espaço; `# título`, `#L42` e `#54` não disparam. O nome exato de um ambiente vence; se não houver, vale a busca fuzzy nos arquivos do checkout, e `#env:` ou `#file:` forçam o tipo. A referência é gravada como link no texto: `trama://env/<id>` para ambiente e `worktree://<id>/<caminho>` para arquivo. No CLI, uma referência ambígua sai com 2 e lista os candidatos. |
| R19 `file-link-only` | Um arquivo citado chega ao modelo só como link, com o caminho resolvido, como na referência; o modelo lê pelas tools. Num turno ACP vai como `resource_link`. |
| R14 `acp-ssh-config` | Num turno de agente ACP, o Trama abre a conexão de cada ambiente citado (ControlMaster) e grava um `ssh_config` do turno, com um alias por ambiente (`trama-<nome>`). O prompt diz ao agente para usar `ssh -F <arquivo> trama-<nome>`, e um container vira `docker exec <nome>`. Nenhum segredo entra no prompt, e o alias some quando o turno acaba. As tool calls do agente não passam pelo Trama. |

## Rodada 6

| Id | Decisão |
|---|---|
| R20 `unreachable` | Se um ambiente citado não responde (SSH fora do ar, container parado, ou checkout remoto com outro remote ou HEAD, R07), a conferência antes do turno falha, e o `trama run` sai com 1 dizendo qual ambiente e por quê, sem abrir o turno. Se a conexão cair no meio do turno, o Trama tenta reconectar uma vez; se não conseguir, aquela tool call volta como erro para o modelo, e o turno segue. |
| R21 `env-cli` | `trama env add <nome> ssh <destino>` ou `docker <container>`, `trama env list`, `remove`, `path <nome> <caminho>` (o checkout remoto do workspace, R07) e `test` (conecta, confirma a chave do host e confere o caminho). Os segredos entram por `trama auth login env:<nome>`. Tudo grava nas settings e no banco, como na R17. |

O grill fecha aqui: nenhuma decisão ficou pressuposta. Os ambientes entram junto com o M6 (R18), e a spec sai dessas decisões quando o M6 começar.
