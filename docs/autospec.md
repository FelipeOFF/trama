# autospec no Trama

O [autospec](https://github.com/ariel-frischer/autospec) leva um ticket de uma descrição até o código integrado em quatro estágios (`specify → plan → tasks → implement`), cada um com um artefato YAML em `specs/<NNN>-<nome>/`. No Trama, um comando entrega o ticket de ponta a ponta:

```sh
cd ~/Projects/trama-wt/feat/shared_checkout_warning   # a worktree com build pronto
autospec run -a "Ticket #208: comentários em arquivo e diff"
```

Para seguir ticket atrás de ticket, o pedido "Próximo ticket do M6b" deixa o specify escolher o ticket, e um laço no terminal repete o `run -a` a partir da ponta da `feat/m6b` até não sobrar ticket:

```sh
while git switch -q --detach feat/m6b && autospec run -a "Próximo ticket do M6b"; do :; done
```

As issues do GitHub são o tracker. O specify escolhe o primeiro ticket da ordem do marco (no M6b, a da L173 e do spec #198) que está aberto, sem o rótulo `integrado` e com os "Blocked by" já integrados. A integração põe o rótulo `integrado` no ticket, que só fecha no fim do marco. Sem ticket disponível, o specify não escreve a spec, o `run` falha e o laço para. Quando o ticket integrado fecha uma fase do spec, a integração abre o PR da `feat/m6b` para a `main` com um `Closes #N` para cada ticket integrado e comenta a tabela de marcos no spec. O merge desse PR, e a instalação do app depois dele, ficam com o Felipe.

| Papel | Quem | Onde se configura |
|---|---|---|
| Spec, plano, tarefas e implement | Claude Code com o Opus 5.5 (`claude-opus-5-5`) | `.autospec/config.yml` |
| Revisão externa e correção | Codex com o GPT 6.2 Sol; sem Codex ou sem cota, o Kimi K2.8 (`kimi-code/kimi-for-coding`) | PRIN-013 da constituição e `.autospec/review/reviewer-prompt.md` |
| Integração na branch do marco, push e comentário no ticket | Claude Code, depois de validar a revisão | PRIN-013 |

## Como o review entra no `run -a`

O autospec não tem estágio de review nem hooks: ele roda um agente por vez. Mas todo estágio lê a constituição (`.autospec/constitution.yaml`) como regra obrigatória, e o implement executa as fases do `tasks.yaml` em ordem. O PRIN-013 manda todo `tasks.yaml` terminar com a fase **Revisão externa e integração**, com três tarefas:

1. **Revisão externa.** O Claude monta o prompt de `.autospec/review/reviewer-prompt.md` e roda o Codex sobre `git diff <integração>...HEAD`. Se o `codex` não existir ou o log falar em limite de uso, 429 ou cota, roda o Kimi com o mesmo prompt e continua a sessão dele (`kimi -c`) até ele escrever o relatório. Outra falha do Codex para a fase. O reviewer corrige com TDD, commita pelo portão com o `Co-Authored-By` dele, mede a cobertura no último commit e roda o `scripts/checks.sh`.
2. **Validação.** O Claude lê o `specs/<spec>/review.md`, apaga linhas com id de sessão e confere cada correção contra a spec, o ticket e o grill. O que contrariar volta ao mesmo reviewer. Um achado que muda uma decisão do grill para a integração até o Felipe decidir.
3. **Integração.** Commits assinados e sem trailer de sessão, merge na branch de integração (no M6b, `feat/m6b`), push, comentário no ticket com o que entrou, as pendências, a cobertura e qual modelo revisou, o rótulo `integrado` e o `Closes #N` no PR aberto da branch do marco para a `main`. O ticket fica aberto até o fim do marco e fecha com o merge desse PR. No último ticket de uma fase, também o `scripts/checks.sh`, o PR da branch do marco para a `main` com os `Closes` e a tabela de marcos no spec.

O prompt do reviewer adapta as duas trilhas da skill `/pr-autopilot` ao diff local, sem PR: a de código (o que apaga complexidade, arquivo que passa de 1.000 linhas, condicional espalhada, abstração que não se paga, lógica na camada errada, atualização não atômica, segredo em log) e a de testes (o valor de cada teste do diff, os candidatos a remoção e os testes com prazo curto ou que clicam antes da condição observável).

## Specify e dúvidas de produto

O specify lê o ticket pelo `gh`, o spec pai, as decisões do grill que ele cita, as notas de `docs/research/` e o decompilado da referência. O que o ticket já tem em commit não é refeito. Uma dúvida de produto que o grill não decide vai para as open questions da spec; o implement segue com o resto e deixa aquele ponto parado. O `run -a` não pergunta nada no caminho (`skip_confirmations: true`): as dúvidas aparecem no fim, na spec e no comentário do ticket.

## Configuração

O `.autospec/config.yml` põe o Claude com o Opus 5.5 em todos os estágios, uma sessão por fase (`implement_method: phases`), 8 horas de prazo por estágio (o portão de um commit leva de 10 a 50 minutos com a máquina carregada e a revisão externa leva horas), sem auto-commit (os commits seguem o `CLAUDE.md`) e os limites do portão: 90% de cobertura e complexidade até 15. A constituição resume as regras do `CLAUDE.md`, do README, dos ADRs e dos grills.

O portão (`scripts/quality.py`) trata `.autospec/`, `.claude/` e `.agents/` como configuração de agente: um commit só com esses arquivos não compila nada. Os logs e os prompts montados do review ficam em `.autospec/tmp/review/`, fora do git.
