use trama_core::{EvolutionError, IdError, TreeId};

use crate::{
    ArchiveUnavailable, CompactUnavailable, MergeUnavailable, MountUnavailable,
    WorkspaceUnavailable,
};

/// Erros do banco local.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// O banco foi gravado por uma versão mais nova do Trama; o arquivo não foi alterado.
    #[error(
        "o banco tem schema na versão {found}, mais nova que a {supported} que este binário conhece"
    )]
    SchemaTooNew {
        /// A versão de schema gravada no banco.
        found: u32,
        /// A última versão de schema que este binário conhece.
        supported: u32,
    },
    /// Depois da migration, uma linha de `table` apontaria para uma linha que não existe; a
    /// migration não foi gravada.
    #[error(
        "a migration {version} deixaria uma linha de {table} apontando para uma linha que não existe"
    )]
    BrokenReference {
        /// A versão da migration recusada.
        version: u32,
        /// A tabela com a referência quebrada.
        table: String,
    },
    /// Um pragma da conexão não ficou com o valor exigido.
    #[error("a conexão não aceitou {pragma} = {expected}; ficou {actual}")]
    Pragma {
        /// O pragma configurado.
        pragma: &'static str,
        /// O valor exigido.
        expected: &'static str,
        /// O valor que a `SQLite` devolveu.
        actual: String,
    },
    /// O caminho aberto não é um diretório existente com caminho em UTF-8.
    #[error("{path} não pode ser aberto como workspace: {reason}")]
    InvalidDirectory {
        /// O caminho pedido.
        path: std::path::PathBuf,
        /// Por que ele foi recusado.
        reason: String,
    },
    /// A lista de membros só vale num workspace virtual.
    #[error("o workspace {workspace} não é virtual e não tem membros")]
    NotVirtual { workspace: String },
    /// O registro pedido não existe no banco.
    #[error("{entity} {id} não existe no banco")]
    NotFound {
        /// O tipo do registro.
        entity: &'static str,
        /// O id procurado.
        id: String,
    },
    /// A escrita declarou uma `mutation_version` diferente da atual; nada foi gravado.
    #[error("a thread {thread} está na mutation_version {actual}, e a escrita declarou {expected}")]
    Conflict {
        /// A thread da escrita.
        thread: String,
        /// A versão que a escrita declarou.
        expected: u64,
        /// A versão atual da thread.
        actual: u64,
    },
    /// A different view already edited or sent one of the pending comments.
    #[error("Os comentários pendentes mudaram. Confira a pilha e envie de novo.")]
    PendingCommentsChanged,
    /// A thread está arquivada e não aceita prompt até ser desarquivada.
    #[error("a thread {thread} está arquivada e não aceita prompt")]
    ThreadArchived { thread: String },
    /// A thread, ou uma filha dela, tem um turno aberto e não pode ser apagada; nada foi apagado.
    #[error("a thread {thread} tem um turno aberto e não pode ser apagada")]
    ThreadRunning { thread: String },
    /// Importing a new turn would put a final turn after the current open turn.
    #[error("a thread {thread} tem um turno aberto; tente importar novamente quando ele terminar")]
    ImportWhileRunning { thread: String },
    /// The family or its checkouts changed after the runtime checked for unmerged work.
    #[error("the family of thread {thread} changed while it was being deleted. Try again")]
    ThreadFamilyChanged { thread: String },
    /// The message belongs to the turn under way, which is not part of the submitted
    /// conversation yet, so the thread cannot be forked through it; nothing was written.
    #[error(
        "message {message} belongs to the turn under way, so the thread cannot be forked there"
    )]
    MessageNotForkable { message: String },
    /// The thread has an open turn, so its messages cannot be edited; nothing was written.
    #[error("thread {thread} has an open turn, so its messages cannot be edited")]
    EditWhileRunning { thread: String },
    /// Merge cannot fork a thread while it has an open turn.
    #[error("Wait for the current response to finish before running Merge.")]
    LandWhileRunning,
    /// The parent thread changed while Merge copied its checkout.
    #[error("The source thread changed while Merge was preparing its checkout. Try again.")]
    LandSourceChanged,
    /// The message is not a prompt of the person that opened a turn of the thread, so it cannot
    /// be edited; nothing was written.
    #[error("message {message} did not open a turn of the person, so it cannot be edited")]
    MessageNotEditable { message: String },
    /// The tag cannot have the name; nothing was written.
    #[error(transparent)]
    TagName(#[from] crate::TagNameRefusal),
    /// A highlight needs some text of the conversation; nothing was written.
    #[error("Select some text of the conversation to highlight.")]
    EmptyHighlight,
    /// The alias can't name a project attached to the thread; nothing was written.
    #[error("The alias `{alias}` can't name a project of the thread: {reason}.")]
    AttachmentAlias { alias: String, reason: String },
    /// The project is already part of the thread, as its own checkout, a member of its virtual
    /// workspace or another attachment; nothing was written.
    #[error("This project is already part of thread {thread}.")]
    AlreadyAttached { thread: String },
    /// O caminho registrado do checkout não existe mais. As threads dele voltam a aceitar prompt,
    /// e ele volta a sincronizar, quando a pessoa abre o checkout no caminho novo.
    #[error("o checkout {checkout} está indisponível")]
    CheckoutUnavailable { checkout: String },
    /// A checkout owned by an existing thread without a project cannot host a new thread.
    #[error("checkout {checkout} belongs to a thread without a project")]
    PrivateThreadCheckout { checkout: String },
    /// O diretório do checkout não é um repositório git; nada foi gravado.
    #[error("o checkout {checkout} não é um repositório git")]
    NotARepository { checkout: String },
    /// A revisão git não existe no repositório ou não aponta para um commit; nada foi gravado.
    #[error("a revisão {revision} não existe no repositório")]
    RevisionNotFound { revision: String },
    /// O turno já está num estado final e não recebe mensagens.
    #[error("o turno {turn} já terminou")]
    TurnClosed { turn: String },
    /// O fechamento do turno pediu um estado que não é final; nada foi gravado.
    #[error("o estado {state} não fecha o turno {turn}")]
    NotFinal {
        turn: String,
        /// O estado pedido.
        state: &'static str,
    },
    /// Outro processo reservou o turno para executá-lo (H10); nada foi gravado.
    #[error("o turno {turn} está reservado pelo processo {owner}")]
    TurnLeased {
        turn: String,
        /// O dono da reserva.
        owner: String,
    },
    /// A reserva do turno não é mais de quem a renova: o turno terminou, como quando outro
    /// processo o encerrou por reserva vencida, ou é de outro dono; nada foi gravado.
    #[error("a reserva do turno {turn} se perdeu: o turno terminou ou é de outro processo")]
    LeaseLost { turn: String },
    /// O turno não está em `waiting`, então não há o que retomar.
    #[error("o turno {turn} não está esperando a volta de um limite de uso")]
    NotWaiting { turn: String },
    /// Uma transição de estado que o turno não permite.
    #[error(transparent)]
    InvalidTransition(#[from] trama_core::InvalidTransition),
    /// O conteúdo gravado de uma mensagem não chegou à versão atual do formato; nada foi regravado.
    #[error("o conteúdo gravado da mensagem não pôde ser lido: {0}")]
    Content(#[from] EvolutionError),
    /// A ação "abrir ou criar workspace" não vale para o diretório; nada foi gravado.
    #[error(transparent)]
    WorkspaceUnavailable(#[from] WorkspaceUnavailable),
    /// A linha do tempo não pode ser montada no diretório; nada foi gravado.
    #[error(transparent)]
    MountUnavailable(#[from] MountUnavailable),
    /// A linha do tempo não pode ser mesclada na outra; nada foi gravado.
    #[error(transparent)]
    MergeUnavailable(#[from] MergeUnavailable),
    /// A linha do tempo não pode ser arquivada; nada foi gravado.
    #[error(transparent)]
    ArchiveUnavailable(#[from] ArchiveUnavailable),
    /// A árvore não pode ser compactada agora; nada foi gravado.
    #[error(transparent)]
    CompactUnavailable(#[from] CompactUnavailable),
    /// O pacote de mudanças é de outro epoch da árvore: as mudanças dele partem de um histórico
    /// que esta instância já descartou ou ainda não tem; nada foi gravado.
    #[error(
        "o pacote é do epoch {pack} da árvore {tree}, que nesta instância está no epoch {local}"
    )]
    OtherEpoch {
        /// A árvore do pacote.
        tree: TreeId,
        /// O epoch do pacote.
        pack: u64,
        /// O epoch da árvore nesta instância.
        local: u64,
    },
    /// O pacote de mudanças foi recusado inteiro; nada foi gravado.
    #[error("o pacote de mudanças foi recusado: {0}")]
    InvalidPack(#[from] trama_sync::PackError),
    /// Uma saída de tool sem nenhuma página para guardar; nada foi gravado.
    #[error("a saída de tool não tem nenhuma página para guardar")]
    EmptyToolOutput,
    /// Um nome vazio ou só com espaços.
    #[error("o nome não pode ficar vazio")]
    EmptyName,
    /// Um valor gravado no banco não é nenhum dos valores conhecidos.
    #[error("valor desconhecido em {column}: {value}")]
    UnknownValue {
        /// A coluna lida.
        column: &'static str,
        /// O valor encontrado.
        value: String,
    },
    /// Um id gravado no banco não é um UUID v4 de 16 bytes.
    #[error("o id gravado no banco é inválido: {0}")]
    InvalidId(#[from] IdError),
    /// A árvore, o disco do checkout ou o repositório git não puderam ser lidos, ou o disco não
    /// pôde ser escrito; nada foi gravado no banco.
    #[error(transparent)]
    Sync(#[from] trama_sync::SyncError),
    /// Erro da `SQLite`.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}
