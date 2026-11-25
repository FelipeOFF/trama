# Decompilado só como referência de comportamento

O Trama se inspira num app comercial baseado no Zed, analisado por engenharia reversa em `~/Projects/delta/`. O código decompilado serve só para responder dúvidas de comportamento: nada dele é transcrito e nenhuma estrutura é copiada. Código traduzido seria obra derivada, e o Trama sai sob `MIT OR Apache-2.0`.

## Consequences

Código do Zed entra só como dependência oficial sob Apache-2.0, como o `gpui` no M6. Crates do Zed sob GPL ficam fora, porque obrigariam o Trama inteiro a sair sob GPL.

Esta consequência foi substituída pelo ADR 0009: o Trama passou para a GPL-3.0-or-later e usa os crates de UI do Zed. A decisão principal, de usar o decompilado só como referência de comportamento, continua.
