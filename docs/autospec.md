# autospec no Trama

O [autospec](https://github.com/ariel-frischer/autospec) leva uma feature de uma descrição até o código em quatro estágios (`specify → plan → tasks → implement`), cada um com um artefato YAML em `specs/<NNN>-<nome>/`. No Trama ele roda com dois papéis:

| Papel | Quem | Onde se configura |
|---|---|---|
| Implementa todos os estágios | Claude Code com o Opus 5.5 (`claude-opus-5-5`) | `.autospec/config.yml` |
| Revisa e corrige no fim do implement | Codex com o GPT 6.2 Sol; sem cota ou sem Codex, o Kimi K2.8 (`kimi-code/kimi-for-coding`) | `scripts/autospec_cycle.sh` e `.autospec/review/reviewer-prompt.md` |

O autospec não tem estágio de review nem hooks: ele roda um agente por vez. O `scripts/autospec_cycle.sh` chama o autospec e, quando o implement passa, roda o reviewer sobre o diff inteiro da spec.

## Uso

```sh
# Spec, plano e tarefas, para revisar os YAML antes de implementar (sem review de código).
autospec prep "Adiciona X"

# Implement da spec da branch atual e, se passar, o review.
scripts/autospec_cycle.sh implement --base feat/m6b

# Tudo de uma vez: specify → plan → tasks → implement → review.
scripts/autospec_cycle.sh all "Adiciona X" --base feat/m6b

# Só o review, por exemplo depois de um implement feito à mão.
scripts/autospec_cycle.sh review 003 --base feat/m6b
```

`--base` é a branch de integração: o reviewer revisa `git diff <base>...HEAD` e o último commit dele mede a cobertura com `QUALITY_COVERAGE_BASE=<base>`. Sem `--base`, vale `$AUTOSPEC_REVIEW_BASE` ou `main`. A spec é a da branch `spec/<nome>` que o `autospec specify` cria; numa outra branch, passe o número ou o nome da spec.

## O reviewer

O prompt (`.autospec/review/reviewer-prompt.md`) adapta as duas trilhas da skill `/pr-autopilot` ao diff local, sem PR:

1. **Spec:** o diff entrega o `spec.yaml`, e as tarefas marcadas como concluídas no `tasks.yaml` foram feitas.
2. **Código:** o audit de manutenção (o que apaga complexidade, arquivo que passa de 1.000 linhas, condicional espalhada, abstração que não se paga, lógica na camada errada, atualização não atômica, segredo em log), com BLOCKER, SUGGESTION e NITPICK.
3. **Testes:** o valor de cada teste do diff e os candidatos a remoção, mais os testes com prazo curto ou que clicam antes da condição observável.

O reviewer corrige com TDD e commita pelo portão, como manda o `CLAUDE.md`: commits do meio com `QUALITY_COVERAGE=defer`, o último medindo a cobertura do diff, depois o `scripts/checks.sh`. Cada commit leva `Co-Authored-By: Codex <noreply@openai.com>` ou `Co-Authored-By: Kimi K2.8 <noreply@moonshot.ai>`. Um achado que muda uma decisão do grill não é corrigido: vai para o relatório.

O relatório fica em `specs/<NNN>-<nome>/review.md`. O script apaga dele qualquer linha com id de sessão. Os logs e o prompt montado ficam em `.autospec/tmp/review/`, fora do git.

### Quando o Kimi assume

O script tenta o Codex primeiro. Ele passa ao Kimi quando o `codex` não está instalado ou quando o log do Codex fala em limite de uso, 429 ou cota. Qualquer outra falha do Codex para o script, para não começar um segundo reviewer em cima de uma correção pela metade. O Kimi, no modo `-p`, para no limite de passos; o script continua a mesma sessão (`kimi -c`) até ele escrever o relatório, até três vezes.

## Variáveis

| Variável | Padrão | Efeito |
|---|---|---|
| `AUTOSPEC_REVIEW_BASE` | `main` | Base do diff e da cobertura, quando `--base` não vem. |
| `AUTOSPEC_REVIEWER` | `auto` | `auto` (Codex, depois Kimi), `codex` ou `kimi`. |
| `AUTOSPEC_REVIEW_CODEX_MODEL` | `gpt-6.2-sol` | Modelo do Codex. |
| `AUTOSPEC_REVIEW_KIMI_MODEL` | `kimi-code/kimi-for-coding` | Modelo do Kimi. |
| `AUTOSPEC_REVIEW_KIMI_CONTINUES` | `3` | Quantas vezes o script continua a sessão do Kimi. |

## Configuração do autospec

O `.autospec/config.yml` põe o Claude com o Opus 5.5 em todos os estágios, uma sessão por fase (`implement_method: phases`), 4 horas de prazo por estágio (o portão de um commit leva de 10 a 50 minutos com a máquina carregada), sem auto-commit (os commits seguem o `CLAUDE.md`) e os limites do portão: 90% de cobertura e complexidade até 15. A constituição em `.autospec/constitution.yaml` resume as regras do `CLAUDE.md`, do README, dos ADRs e dos grills.

O portão (`scripts/quality.py`) trata `.autospec/`, `.claude/` e `.agents/` como configuração de agente: um commit só com esses arquivos não compila nada.
