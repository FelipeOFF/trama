# Blocos de estado no fim do contexto

O agente precisa saber de coisas que mudam durante a thread: os ambientes do turno (J48), as outras threads no mesmo checkout (K06), as edições feitas por fora (K23), os checkouts da thread isolada (K18) e o caminho do checkout da thread (K40). O system prompt não pode carregar esse estado, porque qualquer mudança nele quebra o prompt cache da thread inteira (J33). Por isso esse estado vai como um bloco com tag própria (`<execution-environment>`, `<checkout-threads>`, `<external-edits>`, `<isolated-checkout>`, `<checkout-path>`), numa mensagem no fim do contexto, só quando muda em relação ao último bloco mandado. O system prompt ganha, no máximo, uma seção fixa que explica o bloco. O bloco é gravado por turno e volta depois de uma compactação quando o agente ainda precisa dele. Num turno ACP, ele vai no texto do prompt, na abertura.

## Considered Options

- Pôr o estado no system prompt: quebra o cache a cada mudança, e o system prompt depende do runtime.
- Repetir o bloco em todo turno: gasta tokens em turnos em que nada mudou.
- Prefixar o prompt da pessoa: altera a mensagem gravada e o que o hook `UserPromptSubmit` vê.

## Consequences

O prefixo do cache fica estável e os tokens são gastos só na mudança. Cada bloco novo precisa de um gatilho de mudança, da regra de reenvio depois da compactação e de um teste do prefixo do cache. A referência faz o mesmo com o `<delta-environment>` e o `External changes:`.
