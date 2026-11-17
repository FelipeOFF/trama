# M2: referência de repositórios (detecção, raiz, identidade)

Fonte: `~/Projects/delta`, arquivos em `decompiled/_misc/`. Só comportamento. Corrige a inferência de `m2-reference-workspace.md` de que o rev-parse sobe até o repo.

## 1. Repositório e raiz
- Abrir pasta: `RepositoryStore::open_git_worktree` → `open_git_worktree_for_target` → `open_local_checkout`. Após o filtro de WSL, só segue se `<pasta>/.git` existe (arquivo ou pasta). Sem `.git`: vazio, vira "sem repositório".
- `LocalGitWorktree::open` canonicaliza e roda `git --work-tree=. rev-parse --git-common-dir --absolute-git-dir` (cwd = pasta, `LC_ALL=C`). Linha 1 = common dir (relativo resolvido contra a pasta), linha 2 = git dir, ambos canonicalizados. "not a git repository" no stderr = NotGitRepositoryError.
- Raiz = a pasta aberta (`--work-tree=.`). Sem `--show-toplevel` nem `--is-bare-repository`.
- `.git` em arquivo (worktree ligado) conta igual.
- Bare: sem `.git`, não abre. Common dir bare (worktree ligado de repo bare) é aceito: `checkout_root_for_git_common_dir` dá o pai se o nome é `.git`, senão o próprio common dir. O app usa bare só no armazenamento gerenciado (`git init --bare`, `--separate-git-dir`, `core.worktree`, arquivo `gitdir:`).

Evidência: `open_git_worktree_025ebcac.c`, `_closure_0__025c0bec.c`, `_closure_0__025d6808.c`, `_closure_0__07c295f4.c`, `resolve_git_dirs_07c86210.c`, `checkout_root_for_git_common_dir_080dd18c.c`, `_closure_0__07d7d3c4.c`.
Confiança: alta no comando. Média no teste de `.git` (método inferido pelo slot, o mesmo usado em `.git/HEAD`) e no nome `--git-common-dir` (16 bytes + "printed no common dir").

## 2. Subpasta
Não sobe ao toplevel: subpasta sem `.git` falha. Exceção: blame (`--repository`) usa `open_enclosing_checkout`, que sobe pelos pais até o primeiro com `.git`.
Evidência: `_closure_0__025bfab4.c`; `cli-help.txt` l.67. Confiança: média-alta.

## 3. Submódulos
Sem tratamento como projeto. A pasta do submódulo tem `.git` (arquivo) e passa no fluxo da seção 1: dá o submódulo, raiz na pasta (inferência). No de fora, modo 160000 do `ls-tree` é tipo aceito (gitlink), sem descer no conteúdo. O sandbox do terminal percorre `.git/modules` (até 6 níveis), acha git dirs por `HEAD` e junta `config`, `hooks`, `info/attributes`, inclusive aninhados.
Evidência: `parse_ls_tree_entry_07c87f1c.c`, `submodule_git_configs_0447b3d4.c`. Confiança: média.

## 4. Aninhado e sobreposição
- Repo aninhado ignorado pelo de fora: abrir a interna dá o interno (git acha o `.git` mais próximo), a externa dá o externo. Sem checagem cruzada ao abrir (inferência).
- `paths_overlap(a,b)`: a começa com b ou b com a, por componente. Proibido: igual, dentro, contendo. `ensure_no_directory_mount_overlap` canonicaliza o destino pelo ancestral existente ("destination has no existing ancestor") e compara com todo mount com diretório explícito, menos o próprio. Erro "destination `…` overlaps an explicit …" (truncado).

Evidência: `paths_overlap_034667fc.c`, `_closure_0__013b37dc.c`, `next_01f8f4a4.c`, `_closure_0__0157c7c8.c`.
Confiança: alta no predicado, média no filtro.

## 5. Listagem local
Sem varredura de disco nem recentes; sem profundidade. `registered_git_worktrees` (CheckoutPicker, GitWorktreePicker): repos locais com o mesmo remote → common dirs persistidos, sem duplicata → `git worktree list` (4 args, inclui `-z`) em cada → ordena e tira duplicata por caminho. "Locate" = escolher pasta + `locate_checkout`, que exige remote normalizado igual.
Evidência: `registered_git_worktrees_025edc18.c`, `_closure_0__025d6adc.c`, `_closure_0__07c39dd8.c`, `_closure_0__025b9450.c`. Confiança: alta.

## 6. Mesmo repo em dois diretórios
- `normalize_git_remote`: URL, scp `host:path` ou caminho; `file:` e drive viram só caminho; host minúsculo; caminho sem `/` e `.git` finais, com `/` inicial. Chave = host + caminho. Alias SSH via `ssh -G`.
- `find_or_assign_local_repository` reusa o repo com upstream igual; `same_remote_repository_ids` agrupa; `canonical_repository_id` pega o menor; `is_checkout_of` compara remotes normalizados.
- Common dir persistido por repo: lista worktrees e gera "is no longer a Git repository" / "now contains a different Git repository".

Evidência: `normalize_git_remote_08396968.c`, `normalize_git_remote_path_0839740c.c`, `key_0838ba90.c`, `_closure_0__025d7708.c`, `_closure_0__025b8ee4.c`, `_closure_0__025e30a0.c`, `fmt_080e1570.c`.
Confiança: média.

## Não encontrado
`--show-toplevel`, `--is-bare-repository`, `--show-superproject-working-tree`, leitura de `.gitmodules`; varredura e recentes; texto completo do erro de overlap; se checkout adotado entra no overlap; repo aninhado no sync do de fora.
