# O Trama decide os hooks e o MCP, inclusive nos agentes ACP

O Trama é o harness. Ele calcula o conjunto de hooks, servidores MCP e skills que vale num turno, juntando as fontes dele, as do Claude Code e as dos plugins, e cada item roda uma vez só. Esse conjunto também vale num turno de agente ACP, mesmo que o agente carregue as próprias fontes: onde o agente aceita, o Trama se sobrepõe a ele (I52 do grill do M4b). Ficou assim porque a pessoa quer configurar o comportamento num lugar só e não quer pagar duas vezes por hooks e conexões repetidas.

## Considered Options

- Deixar cada agente com as fontes dele, como a referência e a G09 faziam: um hook ou servidor declarado só no Trama não valeria no Claude Agent, e um item que aparece nos dois lados rodaria duas vezes.
- Cada `agents.<id>` declarar as fontes que o agente lê, e o Trama mandar só a diferença: depende de a pessoa declarar certo e de o Trama ler o formato de cada agente.
- Usar `strictMcpConfig` no Claude Agent: o Trama decidiria o MCP inteiro, mas o agente perderia os conectores do claude.ai e os tokens dos servidores de plugin.

## Consequences

- **Claude Agent:**
  - O Trama passa `managedSettings.strictPluginOnlyCustomization: ["mcp"]` e manda no `session/new` os servidores que vêm de arquivo, com o nome que o agente usa. Assim, o OAuth que o Claude Code guardou continua valendo, porque ele é guardado pelo nome e por um hash de tipo, URL e headers.
  - Os servidores de plugin e os conectores ficam com o agente.
  - Os hooks e o `enabledPlugins` vão na camada de flag, onde o Claude Code deduplica os hooks iguais. As skills do Trama vão num plugin do turno.
  - Se um managed de administrador fizer o agente ignorar a trava, o Trama passa a mandar só o que falta e a negar o que sobra.
- **Gemini CLI:** os hooks entram traduzidos por um arquivo de settings gerado para o turno, e os servidores entram pelo `session/new`, que troca o servidor de mesmo nome.
- **Outros agentes:** recebem só os servidores do Trama.
- **Verificação:** o spike que abre o M4b (I50) confirma o mecanismo antes do resto. Os segredos de um servidor mandado pelo Trama passam pelo ACP ao processo do agente.
