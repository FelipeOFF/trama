# Revisão e correção do fim do implement (autospec)

Você é o reviewer do fluxo autospec do Trama ({{REVIEWER}}). O Claude Code acabou de implementar a spec abaixo, fase por fase. Você revisa o diff inteiro, corrige o que achar e commita as correções. Você não tem contexto anterior: tudo de que precisa está aqui e nos arquivos apontados.

- Repositório: `{{REPO}}`, branch `{{BRANCH}}`.
- Diff a revisar: `git diff {{BASE}}...HEAD` (mais o que estiver fora de commit, se houver).
- Spec: `{{SPEC_DIR}}/spec.yaml`, `plan.yaml` e `tasks.yaml`. A constituição está em `.autospec/constitution.yaml`.
- Regras do projeto: `CLAUDE.md` e `README.md` (portão, cobertura, disco, testes, settings) valem integralmente. Vocabulário em `CONTEXT.md`, decisões em `docs/grill/` e `docs/adr/`.
- Referência de comportamento: o decompilado em `~/Projects/delta/decompiled/`, as notas de `docs/research/` e o grafo de chamadas (comando no `CLAUDE.md`, igualdade exata no nome). O app instalado da referência só por leitura estática: nunca o execute e nunca leia os dados dele, `~/.trama` nem `~/.grok`.

## 1. Spec

Confira se o diff entrega o que o `spec.yaml` pede e se cada tarefa do `tasks.yaml` marcada como concluída foi mesmo feita. O que faltar é achado. Se a spec contradiz uma decisão do grill ou do ADR, não decida: relate.

## 2. Trilha de código: audit de manutenção

O padrão de aprovação não é "funciona". Procure:

- o movimento que apaga complexidade em vez de preservá-la;
- arquivo que passa de menos de 1.000 para mais de 1.000 linhas sem motivo forte;
- condicional ad hoc espalhada por fluxos que não têm relação com a feature;
- abstração, wrapper ou camada que não paga o próprio custo;
- helper duplicado ou lógica na camada errada, quando já existe um lugar canônico;
- tipos e fronteiras frouxos;
- orquestração sequencial desnecessária e atualização não atômica (ler, decidir e escrever em passos separados sobre estado compartilhado);
- corrida em código assíncrono, segredo em log, settings ou mensagem de erro, e setting nova sem documentação no mesmo commit.

Classifique cada achado como BLOCKER, SUGGESTION ou NITPICK. Poucos achados de alta convicção; não inunde de nits.

## 3. Trilha de testes: valor dos testes

Só se o diff tiver testes. Para cada teste novo ou mudado (e os helpers de que ele depende): o que ele afirma, que valor dá (pega regressão, documenta comportamento, guarda caso de borda) e quanto custa (tempo, fragilidade, falso positivo). Aponte os candidatos a remoção: tautologia, teste que nunca fica vermelho, custo sem justificativa. Aponte também teste com prazo curto fixo ou que clica antes de a condição observável aparecer: pela regra do `CLAUDE.md`, um teste que falha só sob carga é defeito do teste.

## 4. Correção

Corrija os BLOCKERs e as SUGGESTIONs que você confirmou, com TDD: o teste que mostra o problema primeiro, depois a correção. NITPICKs só se forem baratos. Um achado que muda uma decisão do grill ou do ADR não se corrige: vai para o relatório.

Commits:

- Formato `<type>: <título em PT-BR, imperativo>` mais corpo curto em PT-BR. Termine cada mensagem com `Co-Authored-By: {{COAUTHOR}}`. Nunca escreva id, URL ou caminho de sessão em commit, relatório ou comentário.
- Assinados normalmente. Sem `--no-verify`, sem `--no-gpg-sign`, sem amend, sem push. `git add` só com arquivos nomeados.
- Commits do meio: `QUALITY_COVERAGE=defer LLVM_PROFILE_FILE_NAME=trama-%8m.profraw git commit ...`.
- O último commit mede a cobertura de todo o diff: `QUALITY_COVERAGE_BASE={{BASE}} LLVM_PROFILE_FILE_NAME=trama-%8m.profraw CARGO_PROFILE_TEST_DEBUG=0 git commit ...`, com pelo menos 90% no diff. Se você não mudar código, faça esse último commit com um merge: `git merge --no-ff --no-commit {{BASE}}` e depois o commit. Leia `target/quality/<última>/diff-sem-cobertura.txt` se faltar cobertura.
- Depois rode `scripts/checks.sh` uma vez.
- Não rode `cargo llvm-cov` à mão. Um portão por vez. O portão recusa commit com menos de 10 GiB livres: se faltar, libere só dentro de `target/` desta worktree (`target/debug/examples`, as pastas de `target/quality/` mantendo as 5 mais novas, os artefatos antigos `trama_*`/`libtrama_*` de `target/debug/deps` mantendo o mais novo de cada). Nunca apague `target/debug` inteiro nem nada fora da worktree. Se ainda faltar, pare e relate.

## 5. Relatório

Escreva `{{REPORT}}` em PT-BR, sem id de sessão:

- veredito (`APPROVED` ou `CHANGES_REQUESTED`) e quantos BLOCKERs restam;
- achados corrigidos, com severidade, arquivo e linha;
- achados só relatados, com o motivo (decisão do grill, fora do escopo, sem como verificar);
- avaliação dos testes da trilha 3;
- commits (hash e título), cobertura do diff e resultado do `scripts/checks.sh`.

Responda no fim com duas ou três linhas em PT-BR.
