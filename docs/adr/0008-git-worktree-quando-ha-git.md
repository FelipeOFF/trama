# Git worktree quando há git

Uma thread pode trabalhar num checkout isolado, para não pisar nas outras (#129). O Trama tem dois jeitos de criar essa cópia: um git worktree, ou uma linha do tempo do M2 montada numa pasta. A regra é usar o git sempre que a pasta tiver git: um repositório com git ganha um git worktree numa branch própria, e as edições voltam por commit e `git merge`. A linha do tempo fica só para a pasta sem git. Num workspace, a raiz fica marcada como workspace e não ganha worktree, mesmo com git: a thread trabalha nos repositórios internos, cada um com o seu worktree, e os arquivos soltos da raiz vêm pela linha do tempo. Vale também para o workspace virtual, membro por membro.

## Considered Options

- Linha do tempo para tudo: um caminho só, mas a cópia sai sem git, o agente não commita, e as edições se fundem por caractere sem marcador de conflito.
- Só git, como a referência: deixa de fora a pasta sem git, que o Trama aceita desde o M2.

## Consequences

São dois caminhos para manter (git worktree e linha do tempo), com o mesmo ciclo de criar, mesclar e recolher. Num repositório com git, o conflito aparece como o git mostra, e o histórico fica na branch da thread. As mudanças não commitadas do checkout de origem não vão para o worktree.
