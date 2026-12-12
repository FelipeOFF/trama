//! Os argumentos do `trama`.

use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use trama_core::{MessageId, ThreadId};
use trama_runtime::ModelSpec;
use trama_runtime::auth::{AuthTarget, CLAUDE_AGENT, ENVIRONMENT_PREFIX, PROVIDERS, provider_name};
use trama_runtime::environments::EnvironmentName;
use trama_runtime::secrets::SecretName;

/// Harness local de agentes de codificação.
#[derive(Debug, Parser)]
#[command(name = "trama", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manda um prompt numa thread nova do workspace do diretório atual, ou numa thread que já
    /// existe, e mostra a resposta conforme ela chega.
    Run(RunArgs),
    /// Mostra as threads do workspace atual e o transcript delas.
    Thread(ThreadArgs),
    /// Cuida das chaves de API, dos logins por assinatura e do login do Claude Agent.
    Auth(AuthArgs),
    /// Confere os arquivos de settings da instância e do workspace atual.
    Settings(SettingsArgs),
    /// Guarda, lista e apaga os segredos do cofre, que as settings citam por `${NOME}`.
    Secret(SecretArgs),
    /// Mostra as skills que o modelo e a pessoa podem invocar no diretório atual.
    Skills(SkillsArgs),
    /// Mostra os hooks que um turno no diretório atual rodaria, com a origem de cada um.
    Hooks(HooksArgs),
    /// Mostra os plugins que o Claude Code instalou, se estão ligados e o que cada um traz.
    Plugins(PluginsArgs),
    /// Mostra, grava e testa os servidores MCP que um turno no diretório atual usaria.
    Mcp(McpArgs),
    /// Grava, lista e tira os ambientes remotos onde as tools de um turno podem rodar, sem
    /// conectar a nenhum.
    Env(EnvArgs),
    /// Cria um workspace virtual, que junta pastas em caminhos quaisquer numa thread só.
    Workspace(WorkspaceArgs),
    /// Lista e apaga os checkouts isolados das threads, as cópias que cada uma usa para não
    /// mexer na pasta original até o merge.
    Checkout(CheckoutArgs),
    /// Mostra o uso dos modelos nos últimos dias: os requests, os tokens, as leituras e a
    /// gravação de cache e o custo, pelos preços embutidos e pelos de `models.<id>.pricing`.
    Usage(UsageArgs),
    /// Traz o histórico de threads de outro app.
    Import(ImportArgs),
    /// O servidor MCP `trama-env` da thread, que o agente ACP sobe pelo stdio (J37).
    #[command(name = "env-mcp", hide = true)]
    EnvMcp(EnvMcpArgs),
}

/// O `trama workspace`.
#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    #[command(subcommand)]
    pub command: WorkspaceCommand,
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceCommand {
    /// Cria um workspace virtual com os membros dados: a pasta gerenciada fica em
    /// `~/.trama/workspaces/<id>/`, e a lista de membros, na setting `workspace.members` do
    /// `.trama/settings.json` dela, que é pessoal. O `trama run` num membro abre o workspace
    /// virtual inteiro, com o membro como principal.
    Create {
        /// O nome do workspace.
        name: String,
        /// Os membros, `apelido=caminho`, com ou sem git; o caminho relativo parte do diretório
        /// atual.
        #[arg(value_name = "APELIDO=CAMINHO", value_parser = crate::workspace::member)]
        members: Vec<(String, std::path::PathBuf)>,
    },
}

/// O `trama checkout`.
#[derive(Debug, Args)]
pub struct CheckoutArgs {
    #[command(subcommand)]
    pub command: CheckoutCommand,
}

#[derive(Debug, Subcommand)]
pub enum CheckoutCommand {
    /// Os checkouts isolados da instância: a thread, a pasta, as branches, o tamanho com os
    /// ignorados, como o `target/`, medido agora, o último turno e o que falta mesclar.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
    /// Apaga os checkouts isolados fora de uso: os de thread arquivada e os sem turno há
    /// `workspace.isolated_idle_days` dias. Um checkout com trabalho não mesclado fica, salvo com
    /// --discard. A thread volta à pasta original.
    Prune {
        /// Apaga também os checkouts com trabalho não mesclado, descartando a branch e a cópia.
        #[arg(long)]
        discard: bool,
    },
}

/// O modo de checkout de uma thread nova.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CheckoutArg {
    /// Direto na pasta.
    Local,
    /// Numa cópia só da thread: um git worktree num repositório com git, uma linha do tempo
    /// montada numa pasta sem git.
    Isolated,
}

impl From<CheckoutArg> for trama_runtime::CheckoutMode {
    fn from(mode: CheckoutArg) -> Self {
        match mode {
            CheckoutArg::Local => Self::Local,
            CheckoutArg::Isolated => Self::Isolated,
        }
    }
}

/// O `trama import`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    #[command(subcommand)]
    pub command: ImportCommand,
}

#[derive(Debug, Subcommand)]
pub enum ImportCommand {
    /// Importa as threads do motor do Delta para o workspace do diretório atual, com a tag
    /// "Delta": copia a pasta de dados do Delta numa pasta temporária e lê a cópia pelo CLI do
    /// Delta, num sandbox sem escrita na pasta original e sem rede. Recusa rodar com o Delta
    /// aberto. Rodar de novo não duplica nada: uma thread que cresceu recebe só o que é novo.
    Delta(DeltaImportArgs),
}

/// O `trama import delta`.
#[derive(Debug, Args)]
pub struct DeltaImportArgs {
    /// Só mostra a prévia, sem gravar nada no Trama.
    #[arg(long)]
    pub dry_run: bool,
    /// Imprime o relatório em JSON: uma linha por thread e uma com os totais.
    #[arg(long)]
    pub json: bool,
}

/// O `trama env-mcp`, escondido: a thread cujo turno aberto diz os ambientes das chamadas.
#[derive(Debug, Args)]
pub struct EnvMcpArgs {
    pub thread: ThreadId,
}

/// O `trama usage`: o uso registrado, agrupado, ou o `clear`, que o apaga.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct UsageArgs {
    #[command(subcommand)]
    pub command: Option<UsageCommand>,
    /// Quantos dias locais mostrar, contando hoje: um inteiro positivo. O padrão é 30; com
    /// `--thread`, sem ele, a thread aparece desde o primeiro registro.
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub days: Option<u32>,
    /// Como agrupar: `day`, o dia local; `model`, o modelo do vendor, como
    /// `anthropic/claude-opus-5-5`; `provider`, o provider de acesso, com o provider do modelo ao
    /// lado; `purpose`, o propósito do request, como `conversation` ou `title`; ou `thread`, a
    /// thread, com o custo que o agente ACP informou nas threads de agente.
    #[arg(long, value_enum, value_name = "GRUPO", default_value_t = UsageBy::Model, conflicts_with = "thread")]
    pub by: UsageBy,
    /// Abre esta thread por modelo e por propósito, com os pedidos auxiliares dela.
    #[arg(long, value_name = "ID")]
    pub thread: Option<ThreadId>,
    /// Imprime o uso em JSON, com as duas parcelas da gravação de cache ao lado do total, o custo
    /// por moeda com a qualidade, o `tracking_since`, o período e as contagens de faixa aproximada
    /// e de sem preço.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Subcommand)]
pub enum UsageCommand {
    /// Apaga o uso registrado (a tabela diária e os registros por request) e recomeça a
    /// registrar agora.
    Clear,
}

/// Os agrupamentos do `trama usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum UsageBy {
    Day,
    Model,
    Provider,
    Purpose,
    Thread,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("existing").args(["thread", "resume"])))]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Cada bool é uma flag independente do CLI, lida pelo clap como está."
)]
pub struct RunArgs {
    /// O prompt. Sem ele, o prompt é lido do stdin.
    pub prompt: Option<String>,
    /// Manda o prompt para esta thread.
    #[arg(long, value_name = "ID", conflicts_with = "resume")]
    pub thread: Option<ThreadId>,
    /// Manda o prompt para a última thread do checkout do diretório atual.
    #[arg(long = "continue", id = "resume")]
    pub resume: bool,
    /// Envia agora: cancela o turno aberto da thread, mantendo o que ele já respondeu, e abre um
    /// turno novo com a fila da thread e o prompt. Sem ele, o prompt para uma thread com turno
    /// aberto fica na fila, e quem executa o turno o lê na próxima pausa.
    #[arg(long, requires = "existing")]
    pub now: bool,
    /// O modelo do turno, `provider/model-id[effort=LEVEL]`, que fica sendo o da thread. Sem ele,
    /// uma thread nova fica em "Default": cada turno usa a setting `model` e, sem ela, o padrão do
    /// catálogo do primeiro provider com credencial; numa thread com modelo escolhido, vale o do
    /// último turno dela. A thread guarda o esforço de cada modelo. No Claude Agent,
    /// `claude-agent/<modelo>` usa
    /// um dos modelos que o agente oferece; num agente ACP declarado em `agents.<id>` nas
    /// settings, `<id>/<modelo>`.
    #[arg(long, value_name = "PROVIDER/MODEL")]
    pub model: Option<ModelSpec>,
    /// Imprime só o resultado no fim, em JSON: thread, turno, estado, motivo de parada ou falha
    /// e uso, numa linha por turno executado; o prompt que fica na fila imprime a thread e a
    /// mensagem na fila.
    #[arg(long)]
    pub json: bool,
    /// Roda os comandos do terminal no sandbox do macOS, como a setting `sandbox.enabled`: eles
    /// leem tudo e usam a rede, mas só escrevem no checkout, na pasta temporária e nos caches de
    /// pacote. Onde não há sandbox, o terminal não roda. Numa thread com turno aberto, o prompt
    /// só entra na fila, e o turno que o lê roda com as settings do processo que o executa: o
    /// --sandbox não vale para ele.
    #[arg(long)]
    pub sandbox: bool,
    /// Num membro de um workspace virtual, abre só o membro, sem os outros: a thread nova
    /// trabalha nele, e o `--continue` pega a última thread dele. Sem a flag, o `trama run` num
    /// membro abre o workspace virtual inteiro, com o membro como principal.
    #[arg(long, conflicts_with = "thread")]
    pub only_here: bool,
    /// Onde a thread nova trabalha, no lugar da setting `workspace.new_thread_checkout`: `local`,
    /// direto na pasta, ou `isolated`, numa cópia só dela, que volta à pasta original pelo
    /// `trama thread merge`.
    #[arg(long, value_enum, value_name = "MODO", conflicts_with = "existing")]
    pub checkout: Option<CheckoutArg>,
}

#[derive(Debug, Args)]
pub struct ThreadArgs {
    #[command(subcommand)]
    pub command: ThreadCommand,
}

#[derive(Debug, Subcommand)]
pub enum ThreadCommand {
    /// As threads do workspace do diretório atual, da mais recente para a mais antiga.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
    /// O transcript de uma thread.
    Show {
        /// A thread.
        #[arg(value_name = "ID")]
        thread: ThreadId,
        /// Imprime o transcript em JSON.
        #[arg(long)]
        json: bool,
    },
    /// Isola uma thread que trabalha direto na pasta: cria a cópia dela e imprime a pasta. Só vai
    /// de local para isolado; a volta é pelo merge e pelo arquivamento.
    Isolate {
        #[arg(value_name = "ID")]
        thread: ThreadId,
    },
    /// Mescla o checkout isolado da thread na pasta original: `git merge --no-ff` da branch da
    /// thread num repositório com git, ou a linha do tempo numa pasta sem git, com os arquivos que
    /// os dois lados mexeram.
    Merge {
        #[arg(value_name = "ID")]
        thread: ThreadId,
    },
    /// Arquiva a thread e apaga a cópia dela; o trabalho não mesclado fica na branch ou no Trama.
    Archive {
        #[arg(value_name = "ID")]
        thread: ThreadId,
    },
    /// Brings the thread back from the archive and mounts its isolated checkout again, with the
    /// work the archive kept on the branch or in Trama.
    Unarchive {
        #[arg(value_name = "ID")]
        thread: ThreadId,
    },
    /// Apaga a thread e as filhas dela, com a cópia. Com trabalho não mesclado, mostra o que se
    /// perde e só apaga com --discard.
    Delete {
        #[arg(value_name = "ID")]
        thread: ThreadId,
        /// Apaga mesmo com trabalho não mesclado, descartando a branch e a cópia.
        #[arg(long)]
        discard: bool,
    },
    /// Renomeia uma thread.
    Rename {
        #[arg(value_name = "ID")]
        thread: ThreadId,
        title: String,
    },
    /// Lista as tags aplicadas à thread.
    Tags {
        #[arg(value_name = "ID")]
        thread: ThreadId,
    },
    /// Cria um fork com o transcript até a mensagem indicada ou o último turno concluído.
    Fork {
        #[arg(value_name = "ID")]
        thread: ThreadId,
        #[arg(long, value_name = "MESSAGE_ID")]
        through: Option<MessageId>,
    },
}

#[derive(Debug, Args)]
pub struct SettingsArgs {
    #[command(subcommand)]
    pub command: SettingsCommand,
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// Confere, sem rodar turno, os arquivos de settings da instância e do workspace do diretório
    /// atual contra o schema e, se eles valem, as settings mescladas como um turno as leria. Sai
    /// com 0 quando elas valem e com 2 apontando cada problema.
    Check,
}

#[derive(Debug, Args)]
pub struct HooksArgs {
    #[command(subcommand)]
    pub command: HooksCommand,
}

#[derive(Debug, Subcommand)]
pub enum HooksCommand {
    /// Os hooks das settings do Trama e dos arquivos do Claude Code que um turno de provider no
    /// diretório atual rodaria, da fonte que vale mais para a que vale menos, com o evento, o
    /// matcher, o tipo e a origem de cada um. Um hook igual a outro anterior roda uma vez com ele.
    /// O que ficou de fora sai no stderr. Só lê.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct PluginsArgs {
    #[command(subcommand)]
    pub command: PluginsCommand,
}

#[derive(Debug, Subcommand)]
pub enum PluginsCommand {
    /// Os plugins que o Claude Code instalou para o checkout atual, em ordem de id, com se estão
    /// ligados e onde isso foi decidido, a versão, a pasta e o que cada um traz: hooks, skills e
    /// commands, servidores MCP e os agents, que o Trama não carrega. O que ficou de fora sai no
    /// stderr. Só lê: o Trama não instala nem habilita plugin.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub command: McpCommand,
}

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Os servidores MCP que um turno de provider no diretório atual usaria, da fonte mais
    /// próxima para a mais distante: as settings do Trama, o `~/.claude.json`, o `.mcp.json` e os
    /// plugins habilitados. Cada linha traz o nome, o transporte, o endereço e o arquivo de onde
    /// o servidor vem, e uma linha recuada traz os outros nomes do mesmo endpoint, que conecta uma
    /// vez. O que ficou de fora sai no stderr. Só lê, e não conecta.
    List {
        /// Imprime a lista em JSON, com os nomes das variáveis e dos headers, sem os valores.
        #[arg(long)]
        json: bool,
    },
    /// Grava um servidor em `mcp.servers` das settings da instância, ou nas do workspace com
    /// --workspace: um servidor http com --url, ou um stdio com o comando e os argumentos depois
    /// de `--`. Um nome que já está no arquivo é recusado.
    Add(McpAddArgs),
    /// Tira um servidor de `mcp.servers` das settings da instância, ou das do workspace com
    /// --workspace. Os servidores dos arquivos do Claude Code e dos plugins não mudam.
    Remove {
        /// O nome do servidor.
        #[arg(value_name = "NOME")]
        name: String,
        /// Tira das settings do workspace do diretório atual.
        #[arg(long)]
        workspace: bool,
    },
    /// Conecta ao servidor como um turno no diretório atual, mesmo com `mcp.enabled` desligado,
    /// e lista as tools dele, pelo id que o modelo cita. Sai com 1 quando ele não conecta.
    Test {
        /// O nome do servidor, ou outro nome do mesmo endpoint.
        #[arg(value_name = "NOME")]
        name: String,
    },
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("endpoint").required(true).args(["url", "command"])))]
pub struct McpAddArgs {
    /// O nome do servidor, que entra no id das tools.
    #[arg(value_name = "NOME")]
    pub name: String,
    /// O endereço de um servidor que fala Streamable HTTP.
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
    /// Um header de cada request ao servidor http, `Nome: valor`, como `Authorization: Bearer
    /// ${TOKEN}`. Repita para mais de um.
    #[arg(long = "header", value_name = "NOME: VALOR", requires = "url")]
    pub headers: Vec<String>,
    /// Uma variável do ambiente do servidor stdio, `NOME=valor`. Repita para mais de uma.
    #[arg(long = "env", value_name = "NOME=VALOR", conflicts_with = "url")]
    pub env: Vec<String>,
    /// Grava nas settings do workspace do diretório atual.
    #[arg(long)]
    pub workspace: bool,
    /// O comando de um servidor stdio e os argumentos dele, depois de `--`.
    #[arg(last = true, value_name = "COMANDO")]
    pub command: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub command: SkillsCommand,
}

#[derive(Debug, Subcommand)]
pub enum SkillsCommand {
    /// As skills pessoais e, num workspace, as do projeto do checkout atual, uma por nome, com a
    /// origem e o `SKILL.md` de cada uma. O que está errado nos arquivos sai no stderr.
    List {
        /// Imprime a lista em JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct AuthArgs {
    #[command(subcommand)]
    pub command: AuthCommand,
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Guarda a chave de API do provider, entra na assinatura dele ou entra no Claude Agent. Num
    /// env:<nome>, guarda cifrada a senha do ambiente, lida sem eco num terminal ou da primeira
    /// linha do stdin, ou a chave privada dele com --private-key.
    Login {
        /// O provider: anthropic, openai, google, openrouter, opencode, opencode-go, chatgpt,
        /// grok, copilot, custom:<id>, claude-agent ou env:<nome> para um ambiente.
        #[arg(value_name = "PROVIDER", value_parser = target)]
        target: AuthTarget,
        /// Num env:<nome>, guarda a chave privada deste arquivo no lugar da senha; `-` lê a chave
        /// do stdin.
        #[arg(long, value_name = "ARQUIVO")]
        private_key: Option<PathBuf>,
    },
    /// Remove a credencial guardada do provider ou do ambiente, ou sai da conta do Claude Agent.
    Logout {
        /// O provider, como no login.
        #[arg(value_name = "PROVIDER", value_parser = target)]
        target: AuthTarget,
    },
    /// Mostra, por provider, se há credencial e de onde ela vem, e o login do Claude Agent.
    Status,
}

/// O provider pelo nome, ou o motivo com os nomes conhecidos.
fn target(name: &str) -> Result<AuthTarget, String> {
    if let Some(environment) = name.strip_prefix(ENVIRONMENT_PREFIX) {
        return environment
            .parse::<EnvironmentName>()
            .map(AuthTarget::Environment)
            .map_err(|error| error.to_string());
    }
    AuthTarget::parse(name).ok_or_else(|| {
        let known: Vec<String> = PROVIDERS.iter().map(provider_name).collect();
        format!(
            "provider desconhecido; use {}, custom:<id>, {CLAUDE_AGENT} ou env:<nome>",
            known.join(", ")
        )
    })
}

#[derive(Debug, Args)]
pub struct SecretArgs {
    #[command(subcommand)]
    pub command: SecretCommand,
}

#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Guarda o valor do segredo no cofre, no lugar do que houver, lido sem eco num terminal ou da
    /// primeira linha do stdin. Um valor que começa por `op://`, como `op://Dev/GitHub/token`, é
    /// uma referência do 1Password, resolvida pelo `op read` na hora do uso. O valor nunca é
    /// mostrado.
    Set {
        /// O nome, com letras, dígitos e `_`, começando por letra ou `_`.
        #[arg(value_name = "NOME")]
        name: SecretName,
    },
    /// Mostra os segredos do cofre e os declarados em `secrets.<NOME>` nas settings da instância,
    /// com a descrição e os pendentes, sem os valores.
    List,
    /// Apaga o valor do segredo do cofre. As opções em `secrets.<NOME>` ficam, e o segredo
    /// declarado nelas fica pendente.
    Remove {
        /// O nome do segredo.
        #[arg(value_name = "NOME")]
        name: SecretName,
    },
    /// Libera o segredo para o workspace do diretório atual: o `${NOME}` das settings do
    /// workspace, do `.claude/` e do `.mcp.json` dele passa a expandir o valor do cofre. A raiz do
    /// workspace entra em `secrets.<NOME>.workspaces` das settings da instância.
    Allow {
        /// O nome do segredo.
        #[arg(value_name = "NOME")]
        name: SecretName,
    },
    /// Guarda no cofre as variáveis de um arquivo `.env`, cada uma no lugar do segredo de mesmo
    /// nome. As variáveis sem valor ficam de fora, e um arquivo com uma linha que não vale não
    /// guarda nada.
    Import {
        /// O arquivo `.env`.
        #[arg(value_name = "ARQUIVO")]
        file: PathBuf,
    },
}

#[derive(Debug, Args)]
pub struct EnvArgs {
    #[command(subcommand)]
    pub command: EnvCommand,
}

#[derive(Debug, Subcommand)]
pub enum EnvCommand {
    /// Grava um ambiente em `environments.<nome>` das settings da instância, ou nas do workspace
    /// com --workspace: um destino SSH (`usuario@host` ou um alias do `~/.ssh/config`), um
    /// container que já está rodando ou a pasta de um devcontainer. Um nome que já está no
    /// arquivo é recusado. Nada conecta ao ambiente.
    Add(EnvAddArgs),
    /// Mostra cada ambiente com o tipo, o destino ou o container, o último teste, se a chave do
    /// host foi aceita, o caminho do checkout no workspace atual e se a conexão mestra está
    /// aberta.
    List,
    /// Grava o caminho do checkout do workspace atual no ambiente, em
    /// `environments.<nome>.paths` das settings da instância.
    Path {
        /// O nome do ambiente.
        #[arg(value_name = "NOME")]
        name: EnvironmentName,
        /// O caminho do checkout no ambiente.
        #[arg(value_name = "CAMINHO")]
        path: String,
    },
    /// Conecta ao ambiente: num ambiente ssh, mostra a impressão digital da chave do host e pede a
    /// confirmação num terminal; depois envia o trama-remote quando falta e mostra a versão e a
    /// plataforma dele. Sem terminal, nenhuma chave é aceita.
    Test {
        /// O nome do ambiente.
        #[arg(value_name = "NOME")]
        name: EnvironmentName,
    },
    /// Manda a conexão mestra do ambiente sair.
    Disconnect {
        /// O nome do ambiente.
        #[arg(value_name = "NOME")]
        name: EnvironmentName,
    },
    /// Fecha a conexão do ambiente e o tira das settings de onde ele vem, o caminho dele na
    /// instância, o estado dele no banco e a credencial env:<nome>.
    Remove {
        /// O nome do ambiente.
        #[arg(value_name = "NOME")]
        name: EnvironmentName,
    },
}

#[derive(Debug, Args)]
pub struct EnvAddArgs {
    /// O nome, com só letras, dígitos, `_` e `-`; `localmachine`, `env` e `file` são reservados.
    #[arg(value_name = "NOME")]
    pub name: EnvironmentName,
    /// O tipo do ambiente.
    #[arg(value_name = "TIPO")]
    pub kind: EnvKind,
    /// O destino SSH, o nome do container ou a pasta do devcontainer.
    #[arg(value_name = "DESTINO")]
    pub target: String,
    /// Num docker, a CLI compatível com o Docker, como `podman`.
    #[arg(long, value_name = "CLI")]
    pub docker_command: Option<String>,
    /// Grava nas settings do workspace do diretório atual.
    #[arg(long)]
    pub workspace: bool,
}

/// Os tipos que o `trama env add` grava.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EnvKind {
    Ssh,
    Docker,
    Devcontainer,
}
