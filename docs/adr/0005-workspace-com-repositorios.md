# Workspace explícito com repositórios internos

O app de referência só abre uma pasta que é repositório git com remote, e o workspace dele junta repositórios adicionados um a um. A pessoa quer abrir uma pasta sem git que tem vários repositórios dentro e trabalhar nela como um todo. Por isso o Trama tem uma ação "abrir ou criar workspace", que marca o diretório com `.trama/` e procura dentro dele as pastas com `.git` que não ficam dentro de outro repositório. O que conta como repositório segue a referência: `.git` direto na pasta, sem subir aos diretórios-pai.

## Considered Options

- Exigir git e remote, como a referência: deixa de fora a pasta de trabalho que a pessoa já tem.
- Procurar repositórios só no primeiro nível, ou até uma profundidade fixa: deixa de fora repositórios em pastas de agrupamento e cria um limite arbitrário.
- Deixar a pessoa marcar à mão o que é repositório: mais trabalho do que reconhecer o `.git`, que já diz isso.

## Consequences

Uma subpasta de repositório deixa de abrir como parte dele, como na referência, e o M1 precisa mudar a detecção, que hoje sobe pelos diretórios-pai. Um workspace com git na raiz também pode ter repositórios internos: a raiz conta como repositório e a busca desce por ela. Repositórios dentro de um repositório interno e submódulos ficam de fora do workspace.
