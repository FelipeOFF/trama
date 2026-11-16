# Dependência do critério T03:ac-4 em relação ao T04

Registro da implementação do M1, 2026-11-16.

O T03 (threads) foi implementado na branch `feat/workspace_threads`, com os checks verdes. Na verificação dos critérios, T03:ac-1, ac-2, ac-3 e ac-5 saíram `verified` com 1,00, e T03:ac-4 saiu `unsupported` (0,70). O ac-4 diz: "Cada mutação persistida da thread, dos seus turnos e das suas mensagens sobe a mutation_version da thread."

Turnos e mensagens só passam a existir no T04 (turnos e transcript persistidos), que é bloqueado pelo T03. A parte do critério sobre turnos e mensagens depende de trabalho do T04: o grafo atual não permite cumpri-la no T03 nem começar o T04 antes de o T03 ter um draft verificado.

O que o T04 precisa declarar é que cada mutação persistida de um turno ou de uma mensagem sobe a mutation_version da thread. No T03 fica só a mutação da própria thread, que o T03 já implementa com `UPDATE … WHERE mutation_version = ?` e recusa a escrita com versão desatualizada.
