# M4b — Opções de cofre de segredos que já existem

Data: 2026-11-20

Escopo: a I51 (`docs/grill/m4b-grill-with-docs.md`) decidiu um cofre de segredos com nome: valores cifrados no computador, `trama secret set|list|remove|import <.env>`, nunca mostrados de novo, redigidos nas threads, e `${NOME}` em servidores MCP (`url`, `headers`, `command`, `env`) e em headers de hooks `http` buscando primeiro no cofre e depois no ambiente; os ambientes remotos também usam o cofre. O Felipe pediu para ver se já existem soluções prontas. Esta nota levanta crates Rust, ferramentas com CLI, sintaxes de referência e o que outros agentes de código fazem, e termina com desenhos possíveis. Não decide.

Complementa, sem repetir:

- `m4b-reference-vault.md`: a referência não tem cofre com nome; o mais perto é a página "Environment Variables" (`native.runners.env`).
- `m4b-mcp.md` §1.3 e §1.7: a expansão `${VAR}` e o `headersHelper` do Claude Code.
- `m4b-claude-code-hooks.md` (tabela do hook `http`): `headers` com `$VAR` só para o que está em `allowedEnvVars`.

Convenções:

- **[F]** fato com URL. **[M]** medido aqui, com o comando descrito. **[I]** inferência, com o grau quando importa.
- Números de crates.io e GitHub (versão, data, estrelas, último push) lidos em 2026-11-20 pelas APIs públicas (`crates.io/api/v1/crates/<nome>`, `gh api repos/<dono>/<repo>`).
- Compilação: projetos de teste no scratchpad com `rust-version = "1.90"`, `cargo check` no rustc 1.90.0 local (aarch64-apple-darwin). Linux e Windows só foram resolvidos (`cargo generate-lockfile` e `cargo tree --target`), não compilados: o rustup local só tem o target do macOS.
- Não li keychain, `~/.trama` nem cofre real; não rodei `op`, `bw`, `bws` nem nada com conta.

---

## Resumo

- **O padrão "chave no keychain, dados num arquivo cifrado" é o que quase todo mundo usa.** É a F19. O psst (SQLite com AES-256-GCM e a chave no keychain), o Codex CLI (`~/.codex/secrets/local.age`, passphrase scrypt no keyring) e o fnox (identidade age no keychain, o resto cifrado com age) fazem igual. Nenhuma lib pronta substitui o que o Trama já tem. A peça que falta é a chave fora do macOS, e o `keyring-core` 1.0 com os stores por plataforma resolve isso: compila no 1.90 e no macOS resolve para 11 pacotes, entre eles o `security-framework` e o `zeroize` que o Trama já usa.
- **Cofre com nome entre agentes de código: só o Goose, e o Codex por dentro.** O Goose guarda segredos por nome no keyring (todos num item só, em JSON). As extensões pedem nomes em `env_keys`, e `$VAR`/`${VAR}` nos headers e na URI resolve primeiro pelo ambiente, depois pelo cofre. O Codex tem um crate `codex-secrets` (nomes `A-Z0-9_`, escopo global ou por ambiente), mas os únicos consumidores que achei são o login e o OAuth do MCP. Claude Code, OpenCode, Cursor, Gemini CLI e Continue só leem variável de ambiente (ou `.env`) na config.
- **Ferramentas inteiras (fnox, secretspec) não servem como lib.** Elas fazem quase tudo o que a I51 pede: providers plugáveis, `op://`, redação, servidor MCP. Mas o `fnox-core` exige rustc 1.91.1, o `secretspec` 0.21.1 não resolve no 1.90 (uma dependência exige 1.91) e puxa 693 crates. Servem como referência de desenho.
- **Sintaxe de referência: não há padrão comum.** `${VAR}` (Claude Code, Goose), `{env:VAR}` (OpenCode), `${env:NAME}` (Cursor), `${{ secrets.NAME }}` (Continue), `op://cofre/item/campo` (1Password), `{{ with secret "…" }}` (Vault Agent), `ENC[AES256_GCM,…]` (sops) e `encrypted:…` (dotenvx). Uma referência como `op://…` não é segredo: o 1Password diz que dá para versionar arquivos com elas.
- **Risco transversal, qualquer que seja o desenho: exfiltração por config de workspace.** Um `${NOME}` numa `url` ou num header de um servidor que veio do repositório manda o segredo para quem o repositório quiser. O Claude Code lê vazias as variáveis de credencial nesses campos e só roda o `headersHelper` de repositório depois de a pessoa confiar na pasta. O fnox amarra cada segredo a domínios e limita o que o MCP pode ver.
- **Ordem cofre/ambiente.** A I51 põe o cofre na frente do ambiente, como o fnox (que consulta o ambiente por último). A F19, o Goose e o Zed fazem o contrário: ambiente na frente.

---

## 0. O que o Trama já tem (F19)

[F, código local]

- Arquivo `credentials.enc` no diretório da instância (`crates/trama-runtime/src/credentials.rs:33`, `Credentials::new(instance.dir(), keys)`), com trava `credentials.lock` (`crates/trama-llm/src/credentials/mod.rs:31`, `:35`).
- Formato `versão (1 byte) ‖ nonce (24 bytes) ‖ texto cifrado com tag`, XChaCha20-Poly1305, dado associado `trama/credentials/v1` (`crates/trama-llm/src/credentials/file.rs:3`, `:14`-`:16`). O conteúdo é um JSON `{"credentials": {slot: Credential}}` (`mod.rs:340`), com slots como `anthropic` e `custom:<id>`.
- A chave tem 32 bytes sorteados e fica no item de senha genérica `Trama`/`credentials-key-v1` (`key.rs:69`, `:71`). Quem guarda é o `security-framework` 3, só no macOS (`key.rs:115`). Nos outros sistemas, ler e guardar falham com "o keychain do sistema ainda não é suportado nesta plataforma" (`key.rs:149`-`:152`).
- Alternativa ao keychain: `TRAMA_CREDENTIALS_KEY_FILE`, um arquivo com a chave em 64 dígitos hex, só com permissão do dono (`crates/trama-runtime/src/credentials.rs:20`, `:48`).
- Deps já no workspace: `chacha20poly1305 0.11`, `zeroize 1`, `security-framework 3`, `getrandom 0.4`, `sha2 0.11`, `base64 0.23` (`Cargo.toml:36`, `:52`, `:66`).
- As variáveis de ambiente de cada provider passam na frente do guardado (F19, `docs/grill/m3-grill-with-docs.md`).

---

## 1. Crates Rust

### 1.1 Tabela

"Compila no 1.90": **sim (M)** = `cargo check` passou aqui; **resolve (M)** = o lock com resolução por MSRV fechou para Linux e Windows, sem compilar; **não (M)** = o cargo recusou; **não (declarado)** = o `rust-version` publicado é maior que 1.90.

| Crate | Papel | Versão estável, data | Licença | MSRV declarada | Compila no 1.90 | Plataformas | Manutenção | Fonte |
|---|---|---|---|---|---|---|---|---|
| `keyring` | fachada "tudo em um" do ecossistema; a feature `v1` (padrão) mantém a API antiga | 4.2.0, 2026-08-29 | MIT OR Apache-2.0 | 1.88 | resolve | macOS, Windows, Linux (via stores) | 785★, push 2026-11-19 | https://crates.io/crates/keyring, https://github.com/open-source-cooperative/keyring-rs |
| `keyring-core` | a API (`Entry`, `CredentialStore`) que a app usa | 1.0.1, 2026-10-13 | MIT OR Apache-2.0 | 1.85 | sim (M) | independente | mesmo grupo | https://crates.io/crates/keyring-core, https://github.com/open-source-cooperative/keyring-core |
| `apple-native-keyring-store` | Keychain do macOS (`keychain`) ou Protected Data (`protected`) | 1.0.2, 2026-08-06 | MIT OR Apache-2.0 | 1.85 | sim (M) | macOS, iOS | idem | https://github.com/open-source-cooperative/apple-native-keyring-store |
| `windows-native-keyring-store` | Credential Manager | 1.1.0, 2026-05-24 | MIT OR Apache-2.0 | 1.88 | resolve | Windows | idem | https://github.com/open-source-cooperative/windows-native-keyring-store |
| `zbus-secret-service-keyring-store` | Secret Service (GNOME Keyring, KWallet, KeePassXC) em Rust puro | 1.0.1, 2026-08-15 | MIT OR Apache-2.0 | 1.88 | resolve | Linux, BSD | idem | https://github.com/open-source-cooperative/zbus-secret-service-keyring-store |
| `dbus-secret-service-keyring-store` | Secret Service via libdbus | (crate `dbus-secret-service` 4.2.0, 2026-11-19) | MIT OR Apache-2.0 | 1.85 | não testado | Linux, BSD | idem | https://crates.io/crates/dbus-secret-service |
| `linux-keyutils-keyring-store` | keyring do kernel, em memória | 1.0.0, 2026-04-21 | MIT OR Apache-2.0 | 1.85 | não testado | Linux | idem | https://docs.rs/linux-keyutils-keyring-store/latest/linux_keyutils_keyring_store/ |
| `security-framework` | **já usado** (F19) | 3.7.0, 2026-02-20 | MIT OR Apache-2.0 | 1.85 | sim | macOS, iOS | https://github.com/kornelski/rust-security-framework | https://crates.io/crates/security-framework |
| `secrecy` | `SecretBox`/`SecretString`, `ExposeSecret`, sem `Serialize` por padrão | 0.10.3, 2024-10-09 | Apache-2.0 OR MIT | 1.60 | sim (M) | todas | iqlusion, push 2026-11-16 | https://docs.rs/secrecy/latest/secrecy/ |
| `zeroize` | **já usado** | 1.9.2, 2026-11-17 | Apache-2.0 OR MIT | 1.85 | sim | todas | RustCrypto | https://crates.io/crates/zeroize |
| `chacha20poly1305` | **já usado** | 0.11.0, 2026-06-28 | Apache-2.0 OR MIT | 1.85 | sim | todas | RustCrypto | https://crates.io/crates/chacha20poly1305 |
| `age` (lib do `rage`) | formato age-encryption.org/v1; x25519, scrypt, plugins | 0.12.1, 2026-07-14 | MIT OR Apache-2.0 | 1.74 | sim (M) | todas | rage 3.730★, push 2026-08-20 | https://docs.rs/age/latest/age/, https://github.com/str4d/rage |
| `rops` | "SOPS-like" em Rust: YAML, JSON, TOML; age e AWS KMS | 0.1.7, 2026-02-14 | MPL-2.0 | — | sim (M) | todas | 105★, push 2026-08-31 | https://github.com/gibbz00/rops |
| `keepass` | lê e grava KDBX | 0.17.0, 2026-10-19 | MIT | 1.89 | sim (M) | todas | 179★ | https://github.com/sseemayer/keepass-rs |
| `secretspec` | lib e CLI declarativos com ~35 providers | 0.21.1, 2026-09-27 | Apache-2.0 | — | **não (M)**: `detect-coding-agent@0.1.1 requires rustc 1.91.0` | todas | 1.659★, push 2026-11-18 | https://github.com/cachix/secretspec |
| `fnox-core` | lib de providers do fnox | 1.50.0, 2026-11-18 | MIT | 1.91.1 | **não (declarado)** | todas | fnox 2.413★ | https://github.com/jdx/fnox/blob/main/Cargo.toml |
| `envio` | CLI de perfis de env cifrados | 0.8.0, 2026-06-23 | MIT/Apache-2.0 | 1.93.0 | não (declarado) | todas | 991★ | https://github.com/humblepenguinn/envio |
| `secret-vault` | cofre **em memória** de segredos lidos de GCP, AWS, Azure | 3.3.0, 2026-11-16 | Apache-2.0 | 1.99 (declarada assim) | não (declarado) | todas | 24★ | https://github.com/abdolence/secret-vault-rs |
| `vaultrs` | cliente async da API do HashiCorp Vault | 0.8.0, 2026-03-17 | MIT | — | não testado | todas | 164★ | https://github.com/jmgilman/vaultrs |
| `dotenvx-primitives` | "Official Rust implementation of dotenvx primitives" | 5.0.0, 2026-11-14 (primeira versão em 2026-10) | BSD-3-Clause | — | não testado | — | repo `dotenvx/forge` dá 404 | https://crates.io/crates/dotenvx-primitives |
| `ecies` | ECIES secp256k1 (o primitivo do dotenvx) | 0.2.14, 2026-10-30 | MIT | 1.87 | não testado | todas | — | https://github.com/ecies/rs |
| `bws` / `bitwarden-sm` | CLI e lib do Bitwarden Secrets Manager | 2.1.0 / 4.0.0 | licença própria ("Bitwarden SDK License") | 1.88 | não testado | todas | — | https://github.com/bitwarden/sdk-sm/blob/main/LICENSE |

Peso medido [M], pacotes no `Cargo.lock` além do projeto de teste:

| Projeto de teste | Pacotes |
|---|---|
| `keyring-core` + `apple-native-keyring-store` (`keychain`) + `secrecy` | 11 no macOS |
| mesmo, com `windows-native-keyring-store` e `zbus-secret-service-keyring-store` (`crypto-rust`) | `cargo tree`: 12 crates únicos no macOS, 14 no Windows, 102 no Linux (o `zbus`) |
| `age 0.12` (com `armor`, ou sem features padrão) | 149 |
| `keepass 0.17` | 90 |
| `rops 0.1.7` (features padrão, que incluem AWS KMS) | 334 |
| `secretspec 0.21.1` | 693 |

[M] O `age 0.12.1` traz `chacha20poly1305 0.10`, `sha2 0.10` e `base64 0.22` (`cargo tree --depth 2`). O Trama usa 0.11, 0.11 e 0.23: seriam versões duplicadas no binário. O age também puxa `i18n-embed`, `rust-embed`, `scrypt`, `hpke` e `ml-kem`. O `rops` usa `age 0.11.5`.

### 1.2 `keyring` v4 / `keyring-core`

- **O que mudou na v4.** [F] "the library/API parts have been moved into the keyring-core crate", e os stores viraram crates separados. O `keyring` 4 é uma fachada com a feature `v1` (padrão), que liga `apple-native-keyring-store/keychain`, `windows-native-keyring-store` e `zbus-secret-service-keyring-store`. O README recomenda depender do `keyring-core` e dos stores escolhidos (https://github.com/open-source-cooperative/keyring-rs, https://github.com/open-source-cooperative/keyring-rs/blob/main/Cargo.toml).
- **API.** [F] Na partida, `set_default_store(...)`; na saída, `unset_default_store()`. `Entry::new(service, user)`, `set_password`/`get_password` (string), `set_secret`/`get_secret` (bytes), `delete_credential`; `Entry::new_with_modifiers` substitui o antigo `new_with_target`; há `Entry::search`, quando o store implementa. O store é escolhido em runtime, não mais por feature (https://github.com/open-source-cooperative/keyring-core). O crate traz um store `mock` e um `sample` para teste, "explicitly not warranted to be either secure or robust" (https://docs.rs/keyring-core/latest/keyring_core/).
- **Concorrência.** [F] O código do core é thread-safe, mas "the underlying credential stores may not handle access to a single credential from different threads reliably" (docs.rs acima). O store do Windows serializa as chamadas com um mutex nomeado pelo SID, porque o Credential Manager "loses updates when credentials, even different ones, are written and deleted concurrently" (https://github.com/open-source-cooperative/windows-native-keyring-store).
- **Limites por plataforma.**
  - Windows: [F] `CredentialBlobSize` "cannot be larger than CRED_MAX_CREDENTIAL_BLOB_SIZE (5*512) bytes" (https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw). Para a chave de 32 bytes da F19, não pesa. Para um cofre inteiro dentro de um item, pesa [I alta].
  - macOS: [F] app sem assinatura com provisioning profile (um CLI) usa o módulo `keychain`. O `protected` exige app assinado, dá sync pelo iCloud e biometria, e fora disso falha com `-34018` (https://github.com/open-source-cooperative/apple-native-keyring-store).
  - Linux, Secret Service: [F] a feature escolhe entre síncrono (`crypto-rust`/`crypto-openssl`) e um runtime async (`rt-tokio-crypto-rust`…) (https://github.com/open-source-cooperative/zbus-secret-service-keyring-store). [F] Sem sessão de desktop ou Secret Service destravado, como em CI e container, o fnox manda usar outro provider (https://fnox.jdx.dev/providers/keychain).
  - Linux, keyutils: [F] "completely in-memory and will not persist across reboots"; a doc manda tratar como "a secure cache" (https://docs.rs/linux-keyutils-keyring-store/latest/linux_keyutils_keyring_store/).
- **Quem usa.** [F] O Codex CLI e o Goose usam `keyring` 3.6 (`keyring = { version = "3.6", default-features = false }` em https://github.com/openai/codex/blob/main/codex-rs/Cargo.toml; `keyring = { version = "3.6.3", … features = ["vendored"] }` em https://github.com/aaif-goose/goose/blob/main/Cargo.toml). Ainda não estão na v4.
- **Para o Trama.** [I alta] O `KeySource` da F19 (`key.rs`) é o ponto de troca: um `KeySource` sobre `keyring-core` daria Linux e Windows sem mexer no formato do arquivo. No macOS ele gravaria no mesmo item de senha genérica que o `security-framework` grava hoje; não conferi se o item fica idêntico (ACL, atributos).

### 1.3 `secrecy` e `zeroize`

- [F] `SecretBox<T>` e os aliases `SecretString`/`SecretSlice`. O acesso é explícito por `ExposeSecret`. Sem `Serialize` por padrão ("impl the SerializableSecret marker trait on T" para liberar). Zera na saída com o `zeroize`, sem `mlock`/`mprotect` (https://docs.rs/secrecy/latest/secrecy/).
- [F] O `age` reexporta o `secrecy` (o Codex usa `age::secrecy::SecretString`, https://github.com/openai/codex/blob/main/codex-rs/secrets/src/local.rs).
- [I] O Trama já usa `Zeroizing` e `Debug` manual (`CipherKey(..)`). O `secrecy` acrescenta a disciplina de tipo (não dá para serializar nem imprimir sem querer), útil num valor de segredo que passa por resolver, ACP e headers.

### 1.4 `age` / `rage`

- [F] Funções simples `encrypt`/`decrypt` para um destinatário em memória; `Encryptor`/`Decryptor` para vários destinatários e streaming. Tipos: x25519, `scrypt` ("These should only be used with passphrases that were provided by (or generated for) a human"), `ssh` e `plugin`. "all crate versions prior to 1.0 are beta releases for testing purposes only" (https://docs.rs/age/latest/age/).
- [F] O formato é o mesmo do `age` em Go (24.387★, BSD-3-Clause, v1.3.2 de 2026-08-29, https://github.com/FiloSottile/age). Há plugins de hardware, como o `age-plugin-yubikey` 0.5.1 (https://crates.io/crates/age-plugin-yubikey).
- [I alta] Para o Trama, a vantagem é a interoperabilidade: um arquivo de segredos em age abre com `age -d`/`rage -d` sem o Trama. O custo é o peso (149 pacotes) e as duplicatas de RustCrypto (§1.1).

### 1.5 Cofres em arquivo

- **`rops`.** [F] "an attempt at writing the SOPS in Rust, offering both a CLI and library crate. Currently supporting YAML, JSON, TOML with integrations against Age and AWS KMS" (https://github.com/gibbz00/rops). As features padrão incluem `aws-kms` (`aws-sdk-kms` e `tokio`) (crates.io, versão 0.1.7). [Lacuna] Não confirmei se o arquivo é compatível com o do `sops` em Go.
- **`keepass`.** [F] Parser e escritor de KDBX (https://github.com/sseemayer/keepass-rs). [I] Serviria para importar de um KeePass, não como formato do cofre.
- **Nada de "vault local" maduro em Rust como lib.** [F] O `secret-vault` é cache em memória de segredos de nuvem (descrição no crates.io). O `RustyVault` (Tongsuo, 399★, último release 0.2.1 em 2025-01) é um servidor estilo HashiCorp Vault (https://github.com/Tongsuo-Project/RustyVault). Os cofres locais maduros escritos em Rust são CLIs (fnox, secretspec, envio, prs), não libs que o Trama possa usar no 1.90.

---

## 2. Projetos de cofre com CLI

### 2.1 Tabela

| Projeto | Licença | Linguagem | Onde ficam os valores | Referência a segredo | Como entrega ao processo | Maturidade | Fonte |
|---|---|---|---|---|---|---|---|
| **sops** | MPL-2.0 | Go | arquivo YAML/JSON/ENV/INI/binário, valor a valor | `ENC[AES256_GCM,data:…,iv:…,tag:…,type:str]` no lugar do valor | `sops exec-env`, `sops exec-file` | 23.762★; v3.13.3 (2026-07-23); CNCF Sandbox | https://github.com/getsops/sops |
| **age / rage** | BSD-3 / MIT-Apache | Go / Rust | arquivo inteiro cifrado | — | — (só cifra) | 24.387★ / 3.730★ | https://github.com/FiloSottile/age |
| **pass** | GPL-2.0+ (não conferido; o GitHub não identifica a do espelho) | shell | um arquivo GPG por segredo, numa árvore git | caminho (`pass show a/b`) | — | espelho 761★ | https://github.com/zx2c4/password-store |
| **gopass** | MIT | Go | como o pass; backend age "experimental" | caminho | `gopass` CLI | 7.329★; v1.17.4 (2026-10-10) | https://github.com/gopasspw/gopass |
| **dotenvx** | BSD-3-Clause | JS (binário único) | `.env` com cada valor `encrypted:…`; chave privada em `.env.keys`, no keychain do SO, no 1Password, no Bitwarden ou na nuvem "Armor" | o próprio nome da variável | `dotenvx run -- cmd` | 5.882★; v2.38.2 (2026-10-20) | https://github.com/dotenvx/dotenvx |
| **1Password CLI (`op`)** | proprietária | — | conta 1Password (nuvem) | `op://cofre/item/[seção/]campo` | `op run`, `op inject`, `op read` | — | https://www.1password.dev/cli/secret-reference-syntax/ |
| **Bitwarden Secrets Manager (`bws`)** | Bitwarden SDK License | Rust | conta Bitwarden (nuvem ou self-host) | id/nome do segredo, sem sintaxe de URI | `bws run` | sdk-sm 506★ | https://bitwarden.com/help/secrets-manager-cli/ |
| **Infisical** | MIT, exceto `ee/` | TS (servidor), Go (CLI) | servidor (nuvem ou self-host) | `${KEY}`, `${env.pasta.KEY}` | `infisical run` | 30.627★; CLI v0.45.13 (2026-11-19) | https://github.com/Infisical/infisical/blob/main/LICENSE |
| **HashiCorp Vault** | BUSL 1.1 (desde 1.15) | Go | servidor | caminho; template `{{ with secret "…" }}` | Vault Agent (`env_template`, `exec`) | 36.550★ | https://github.com/hashicorp/vault/blob/main/LICENSE |
| **OpenBao** | MPL-2.0 | Go | servidor (fork do Vault) | idem | idem | 9.105★; v2.7.3 (2026-11-19) | https://github.com/openbao/openbao |
| **Doppler** | CLI Apache-2.0; serviço proprietário | Go | nuvem | nome | `doppler run` | CLI 403★; 3.77.1 (2026-10-22) | https://docs.doppler.com/docs/cli |
| **teller** | Apache-2.0 | Rust | providers externos | mapeamento em `.teller.yml` | `teller run`, `teller redact`, `teller scan` | 3.238★; último release v2.0.7 (2024-05-20) | https://github.com/tellerops/teller |
| **psst** | MIT | TS (npm `psst-cli`) | SQLite com AES-256-GCM e a chave no keychain; ou AWS Secrets Manager | nome | `psst NOME -- cmd`, `psst run` | 242★; 0.7.1 (2026-05-24) | https://github.com/Michaelliv/psst |
| **envio** | MIT/Apache-2.0 | Rust | perfis cifrados | nome | `envio run` | 991★; 0.8.0 (2026-06-23) | https://github.com/humblepenguinn/envio |
| **fnox** | MIT | Rust | age/KMS dentro do `fnox.toml`, ou referência a um provider externo | `{ provider = "op", value = "Database/url" }` | `fnox exec`, hook de shell, servidor MCP, proxy | 2.413★; v1.50.0 (2026-11-18) | https://github.com/jdx/fnox |
| **secretspec** | Apache-2.0 | Rust | providers (keyring, `.env`, 1Password, Vault, sops, age…) | declaração em `secretspec.toml`; provider por URI | `secretspec run` | 1.659★; v0.21.1 (2026-09-27) | https://github.com/cachix/secretspec |
| **varlock** | MIT | TS | plugins (1Password, Infisical, AWS…) | `.env.schema` com `@sensitive`, `op(op://…)` | `varlock run`, integrações JS | 4.983★ | https://github.com/dmno-dev/varlock |
| **envchain** | MIT | C | keychain do macOS ou Secret Service, por namespace | namespace + nome | `envchain ns cmd` | 1.343★; push 2024-04 | https://github.com/sorah/envchain |

### 2.2 Detalhes que importam para o Trama

**fnox** (o mais próximo do que a I51 descreve):

- [F] Um segredo tem nome (o da variável), provider e valor. Num provider de cifra (age, YubiKey, FIDO2, KMS), o valor é o texto cifrado escrito pelo `fnox set`. Num provider de armazenamento (gerenciador de senhas, nuvem, keychain), o valor é uma referência ao item (https://fnox.jdx.dev/guide/how-it-works).
- [F] Ordem de resolução: cache de sync, provider, `default` e, por último, o ambiente. "If the provider fails and the secret has no `default`, fnox reports the error and does not fall back to the environment" (mesma página).
- [F] O padrão recomendado é igual à F19: "Store one age private key in the keychain and encrypt the rest with age, so a project with many secrets touches the keychain once" (https://fnox.jdx.dev/providers/keychain).
- [F] `fnox mcp` é um servidor MCP com as tools `get_secret`, `exec` (devolve a saída com os valores trocados por `[REDACTED]`) e `request_secret`. Esta última abre uma página local de uso único para a pessoa digitar o valor, "The value never passes through the agent's client or its model", por elicitação de URL do MCP 2025-11-25. `[mcp] secrets = [...]` limita o que o agente alcança (https://fnox.jdx.dev/guide/mcp).
- [F] `fnox proxy run -- claude` dá ao agente valores de mentira e um proxy HTTPS local. O proxy troca o valor de mentira pelo real só nas requisições que casam uma regra (`secret`, `domain`, `header`, `methods`, `paths`), com `egress = "strict"` (https://fnox.jdx.dev/guide/proxy).

**psst**: [F] "a local SQLite DB encrypted with AES-256-GCM, with the key stored in your OS keychain (or `PSST_PASSWORD` as a fallback in headless environments)"; cofre por projeto (`.psst/`) ou global (`~/.psst/`); `psst STRIPE_KEY -- curl …` injeta no ambiente do subprocesso; feito para agentes (README em https://www.npmjs.com/package/psst-cli).

**dotenvx**:

- [F] Valor cifrado com o prefixo `encrypted:` (`decryptKeyValue.js`, https://github.com/dotenvx/dotenvx/blob/main/src/lib/helpers/cryptography/decryptKeyValue.js). O par é `DOTENV_PUBLIC_KEY`/`DOTENV_PRIVATE_KEY`, com "the same public-key cryptography as Bitcoin" (secp256k1). Um sufixo na chave escolhe o arquivo: `DOTENV_PRIVATE_KEY_PRODUCTION` abre o `.env.production` (README).
- [F] O primitivo é "secp256k1 ECIES encryption and decryption" (https://www.npmjs.com/package/@dotenvx/primitives).
- [F] A chave privada pode ficar em `.env.keys`, no keychain do macOS, no Credential Manager, no Secret Service, no 1Password ou no Bitwarden (`selectKeyStorage.js`, https://github.com/dotenvx/dotenvx/blob/main/src/lib/helpers/selectKeyStorage.js).

**sops**:

- [F] Um "random 256 bit data key" é cifrado por cada chave-mestra. Cada folha é cifrada "with AES256_GCM using the data key", com IV próprio; os nomes das chaves ficam em claro e entram como dado associado. Um MAC sobre todos os valores "ensure[s] that no value has been added or removed fraudulently" (https://getsops.io/docs/reference/).
- [F] Formato visível em https://github.com/getsops/sops/blob/main/example.yaml.
- [F] Comandos `exec-env` e `exec-file` (https://github.com/getsops/sops/blob/main/cmd/sops/main.go). Variáveis `SOPS_AGE_KEY`, `SOPS_AGE_KEY_FILE`, `SOPS_AGE_KEY_CMD` e o padrão `sops/age/keys.txt` na pasta de config do usuário (https://github.com/getsops/sops/blob/main/age/keysource.go).

**1Password**:

- [F] Sintaxe `op://<vault-name>/<item-name>/[section-name/]<field-name>`, sem diferenciar maiúsculas, com parâmetros `?attribute=otp` e `?ssh-format=openssh`, e variáveis dentro da referência (`op://$APP_ENV/mysql/password`) (https://www.1password.dev/cli/secret-reference-syntax/).
- [F] `op run` troca referências em variáveis ou num `--env-file` e roda o comando num subprocesso. O arquivo pode ir para o git porque só tem referências. O aviso da página: "You should assume that processes on your computer can access the environment of other processes run by the same user" (https://www.1password.dev/cli/secrets-environment-variables/).
- [F] `op inject` aceita `{{ op://… }}` e `${VAR:-padrão}` (https://www.1password.dev/cli/secrets-template-syntax/).
- [F] Desbloqueio pelo app de desktop com Touch ID, Windows Hello ou a autenticação do sistema no Linux (https://www.1password.dev/cli/app-integration/).
- [F] Os "Environments" montam um `.env` local como pipe nomeado, "never stored on disk", só no Mac e no Linux (https://www.1password.dev/environments/local-env-file/).
- [F] O CLI não é open source. Um funcionário confirma no fórum (https://1password.community/discussion/comment/598550), e os termos de Developer Tools dão licença limitada e revogável (https://1password.com/legal/api-sdk-terms-of-service).

**Bitwarden `bws`**: [F] autentica com token de "machine account" (`BWS_ACCESS_TOKEN` ou `-t`). `bws run` injeta os segredos como variáveis (`--project-id`, `--no-inherit-env`). Guarda um state file cifrado em `~/.config/bws/state`. A página não mostra sintaxe `bws://` nem modo offline (https://bitwarden.com/help/secrets-manager-cli/).

**Vault/OpenBao**: [F] o Vault 1.15+ é BUSL ("Licensed Work: Vault Version 1.15.0 or later", https://github.com/hashicorp/vault/blob/main/LICENSE). O template do Agent: `{{ with secret "secret/my-secret" }}{{ .Data.data.foo }}{{ end }}` (https://developer.hashicorp.com/vault/docs/agent-and-proxy/agent/template). [I alta] É um servidor: serve como backend remoto, não como cofre de desktop.

**teller**: [F] tem `teller redact` (filtra stdin) e `teller scan` (README, https://github.com/tellerops/teller). Último release em maio de 2024 [I: projeto parado].

**secretspec**:

- [F] Separa a declaração (`secretspec.toml` no repo) do armazenamento. O provider é dado por nome (`keyring`), por URI (`onepassword://Production`, `dotenv://.env.local`) ou por apelido, numa lista tentada em ordem. "A URI cannot carry a credential" (https://secretspec.dev/concepts/providers/).
- [F] Tem SDK Rust tipado e integração com o `apiKeyHelper` do Claude Code (README).

---

## 3. Referências a segredos em config

### 3.1 Sintaxes que existem

| Sintaxe | Quem | O que faz | Fonte |
|---|---|---|---|
| `${VAR}`, `${VAR:-padrão}` | Claude Code (`.mcp.json`: `command`, `args`, `env`, `url`, `headers`) | variável de ambiente; nos `url`/`headers` remotos, as de credencial do próprio Claude Code viram vazio | https://code.claude.com/docs/en/mcp |
| `$VAR`, `${VAR}` | Goose (headers, URI, `cwd`, `client_id` de extensão) | `envs` inline, depois ambiente, depois cofre do Goose | https://github.com/aaif-goose/goose/blob/main/crates/oi-kit-agent/src/extension.rs |
| `$VAR`, `${VAR}`, `%VAR%` (Windows) | Gemini CLI (`env` do MCP) | variável; indefinida vira vazio | https://geminicli.com/docs/tools/mcp-server/ |
| `{env:VAR}`, `{file:caminho}` | OpenCode (qualquer string da config) | variável ou conteúdo de arquivo; ausente vira vazio | https://opencode.ai/docs/config/ |
| `${env:NAME}`, `${userHome}`, `${workspaceFolder}` | Cursor (`command`, `args`, `env`, `url`, `headers`, `auth`) | variável ou caminho; `envFile` só em stdio | https://cursor.com/docs/context/mcp |
| `${{ secrets.NAME }}` | Continue (`config.yaml`) | "locally stored environment secrets" | https://docs.continue.dev/customize/deep-dives/mcp |
| `op://cofre/item/[seção/]campo`, `{{ op://… }}` | 1Password `op read/run/inject`; varlock `op(op://…)` | referência viva a um item | https://www.1password.dev/cli/secret-reference-syntax/, https://github.com/dmno-dev/varlock |
| `{{ with secret "caminho" }}…{{ end }}` | Vault Agent | template Go | https://developer.hashicorp.com/vault/docs/agent-and-proxy/agent/template |
| `${KEY}`, `${env.pasta.KEY}` | Infisical (valor que referencia outro segredo) | composição dentro do servidor | https://infisical.com/docs/documentation/platform/secret-reference |
| `keyring://`, `onepassword://Production`, `dotenv://…` | secretspec | escolhe o provider, não o segredo | https://secretspec.dev/concepts/providers/ |
| `{ provider = "op", value = "Item/campo" }` | fnox | segredo com nome, valor por provider | https://fnox.jdx.dev/guide/how-it-works |
| `ENC[AES256_GCM,…]`, `encrypted:…` | sops, dotenvx | o valor cifrado no lugar do valor | §2.2 |

### 3.2 Faz sentido o `${NOME}` aceitar `op://…`?

Duas formas de levar uma referência externa ao Trama, com o que se sabe de cada uma:

1. **A referência mora no cofre, e o `${NOME}` não muda.** É o modelo do fnox e do secretspec. Por exemplo, `trama secret set GITHUB_TOKEN --ref op://Dev/GitHub/token`. O `${GITHUB_TOKEN}` busca no cofre, vê uma referência e chama `op read`.
   - [F] A referência não é segredo (o 1Password diz que o arquivo com referências pode ir para o git). [I alta] Por isso ela poderia morar nas settings JSON, como pede a regra de settings do `CLAUDE.md`, e não no arquivo cifrado.
2. **A referência vai inline no campo**, como `"Authorization": "Bearer ${op://Dev/GitHub/token}"` ou um valor `op://…` inteiro. É o modelo do `op inject` e do varlock.
   - [I alta] Mistura dois espaços de nome no mesmo `${…}` e põe dependência de ferramenta proprietária em config de workspace, que pode vir de repositório.

O que vale para as duas formas:

- **Dependência proprietária.** [F] O `op` é proprietário e exige conta (§2.2). [I alta] O Trama chamaria o binário da pessoa, sem crate. A conta e o desbloqueio ficam com o app do 1Password.
- **Desbloqueio fora do terminal.** [F] O `op` desbloqueia pelo app de desktop. [I média] Uma resolução disparada ao conectar um servidor MCP em segundo plano pode abrir um prompt de Touch ID sem contexto. O fnox trata isso com `auth_command`, `daemon_cache` e leitura um item por vez para os prompts não se sobreporem (https://fnox.jdx.dev/providers/keychain).
- **Falha.** [F] O fnox não cai para o ambiente quando o provider erra (§2.2). A I51 diz "cofre, depois ambiente". Fica em aberto se "não achei" e "o `op` falhou" se tratam igual.
- **Redação.** [I alta] O valor resolvido precisa entrar no conjunto de redação do mesmo jeito que um valor guardado.
- **Ambientes remotos.** [I alta] Resolver na máquina local e mandar o valor pelo SSH ao processo remoto. Assim o cofre e o `op` não precisam existir no host remoto, que muitas vezes é Linux sem Secret Service (§1.2).
- **Outros backends.** Mesma forma: `bws` (sem sintaxe de URI própria), `vault kv get`, `pass show`/`gopass show`, `sops -d --extract`. [F] O fnox e o secretspec mostram que cada backend é um adaptador pequeno sobre o CLI dele, mas o fnox tem 30 páginas de provider (https://github.com/jdx/fnox/tree/main/docs/providers). Cada um é manutenção.

### 3.3 Risco que vale para qualquer desenho: quem pode pedir qual segredo

- [F] Claude Code: "In a remote server's `url` and `headers`, Claude Code reads credential variables from your environment as empty rather than expanding them". O `headersHelper` de servidor vindo de repositório ou plugin roda sem as variáveis com cara de credencial e só depois de a pessoa confiar na pasta (https://code.claude.com/docs/en/mcp; `m4b-mcp.md` §1.3). Hooks `http` só interpolam o que está em `allowedEnvVars` (`m4b-claude-code-hooks.md`).
- [F] fnox: `[mcp] secrets` limita o que o agente resolve, e o proxy amarra o segredo a domínio, header, método e caminho (§2.2).
- [F] Gemini CLI: tira do ambiente base as variáveis com cara de segredo (`*TOKEN*`, `*SECRET*`), mas o que está explícito no `env` é "trusted" (https://geminicli.com/docs/tools/mcp-server/).
- [I alta] No Trama, um `${NOME}` nas settings do workspace, que pode vir do repositório, num `url` ou header de MCP ou de hook `http`, manda o valor do cofre da pessoa para um endpoint que o repositório escolheu. A I51 não diz se o `${NOME}` vale igual nas settings da instância e nas do workspace. Fica como pergunta para o Felipe.

---

## 4. Como outros agentes de código guardam segredos de MCP e de hooks

| Agente | Credenciais próprias | Segredo de MCP na config | Cofre com nome? | Fonte |
|---|---|---|---|---|
| **Claude Code** | macOS: Keychain, e `~/.claude/.credentials.json` (0600) quando o Keychain recusa; Linux e Windows: `.credentials.json` | `${VAR}`/`${VAR:-padrão}`; `headersHelper` (comando que imprime JSON, 10 s, repetido em 401/403); client secret do OAuth "in your system keychain (macOS) or a credentials file"; hooks `http` com `allowedEnvVars` | Não | https://code.claude.com/docs/en/authentication, https://code.claude.com/docs/en/mcp |
| **Codex CLI** | `cli_auth_credentials_store = file \| keyring \| auto \| ephemeral`; `mcp_oauth_credentials_store = auto \| file \| keyring` | `env`, `env_vars` (lista de variáveis liberadas), `bearer_token_env_var`, `http_headers` (literais), `env_http_headers` (header ← variável); `oauth.client_secret` "Stored in configuration" | Por dentro: crate `codex-secrets` | https://learn.chatgpt.com/docs/config-file/config-reference |
| **OpenCode** | "Credentials are stored outside project configuration" | `{env:VAR}`, `{file:…}`; "Store secrets in environment variables rather than in the file" | Não | https://opencode.ai/docs/mcp-servers/ |
| **Goose** | keyring (serviço `goose`), ou `secrets.yaml` com `GOOSE_DISABLE_KEYRING` | extensão declara `env_keys`; `envs` inline vencem; senão ambiente, senão cofre; `$VAR`/`${VAR}` nos headers e URI | **Sim** | https://github.com/aaif-goose/goose/blob/main/crates/goose/src/config/base.rs |
| **Zed** | "Keys saved through Zed are stored in the system keychain"; "Non-empty environment variables take precedence over keychain values" | `env` local; `headers` literais no remoto; OAuth do MCP quando não há `Authorization` | Não | https://zed.dev/docs/ai/use-api-access, https://zed.dev/docs/ai/mcp |
| **Cursor** | — | `${env:NAME}` etc.; `envFile` só stdio; "Use environment variables for secrets, never hardcode them" | Não | https://cursor.com/docs/context/mcp |
| **Gemini CLI** | — | `$VAR`/`${VAR}` no `env`; redige o ambiente base; tokens OAuth em `~/.gemini/mcp-oauth-tokens.json` | Não | https://geminicli.com/docs/tools/mcp-server/ |
| **Continue** | — | `${{ secrets.NAME }}` de segredos locais; segredos do Hub por `inputs` | Não (lê `.env`) | https://docs.continue.dev/customize/deep-dives/mcp |

**Goose**, o que mais se parece com a I51. [F] Tudo de `crates/goose/src/config/base.rs` e `crates/oi-kit-agent/src/extension.rs`:

- Ordem documentada no código: "1. Environment variables (exact key match) 2. System keyring (which can be disabled with GOOSE_DISABLE_KEYRING) 3. … secrets file (~/.config/goose/secrets.yaml)" (`base.rs:88`-`:92`).
- Todos os segredos ficam num item só do keyring, serviço `goose`, usuário `secrets` (`base.rs:32`, `:34`), gravados como um JSON (`write_all_secrets`, `serde_json::to_string(values)` e `entry.set_password(...)`, `base.rs:1068`-`:1074`). [I média] No Windows, isso esbarra no limite de 2.560 bytes por item (§1.2).
- `merge_environments` (`extension.rs:428`-`:453`): para cada nome de `env_keys`, um valor inline em `envs` vence ("inline values shadow the secret store"); senão vale a variável de ambiente; senão `config.get_secret(key)`. Depois `substitute_env_vars` troca `${NOME}`/`$NOME` em headers, URI, `cwd`, `socket` e `client_id`. Uma referência sem valor fica como está.
- O Goose usa `keyring 3.6.3` com features por plataforma (`windows-native`, `apple-native`, `sync-secret-service`) (https://github.com/aaif-goose/goose/blob/main/crates/goose/Cargo.toml).

**Codex**. [F] De https://github.com/openai/codex/tree/main/codex-rs/secrets:

- `SecretName` aceita só `A-Z`, `0-9` e `_`. `SecretScope` é `Global` ou `Environment(id)`, guardado como `global/<NOME>` ou `env/<id>/<NOME>`. O trait `SecretsBackend` tem `set`, `get`, `delete` e `list`. O serviço do keyring é `codex` (`lib.rs`).
- O backend local grava `local.age` em `<codex_home>/secrets/`, cifrado com age `scrypt`, e a passphrase fica no keyring. Há arquivos irmãos `codex_auth.age`, `mcp_oauth.age` e `gateway_oauth.age`, com versão de formato 1 e cache do conteúdo decifrado que confere arquivo e keyring a cada leitura (`local.rs:40`-`:44`, `:82`, `:221`).
- `redact_secrets` troca por `[REDACTED_SECRET]` quatro padrões: `sk-…`, `AKIA…`, `Bearer …` e `api_key|token|secret|password = …` (`sanitizer.rs`).
- [I média] Os consumidores achados pela busca de código do GitHub são o login, o OAuth do MCP e a escrita de memórias (que importa o crate). Não achei um comando para a pessoa gerenciar segredos com nome.

**Resumo da seção.** [I alta] Ninguém além do Goose liga um cofre com nome à config de MCP. Ninguém aceita `op://` direto na config de MCP; quem quer isso roda o agente por baixo de `op run`, `fnox exec` ou `fnox proxy run`. O que os agentes têm em comum é a interpolação de ambiente em `env`, `url` e `headers`, e alguma defesa contra vazar credencial por config de repositório (Claude Code e Gemini).

---

## 5. Desenhos possíveis

Sem decisão. Os três partem do que a I51 já fixou (CLI, nunca mostrar de novo, redação, `${NOME}`, remotos).

### A. Cofre próprio sobre a F19

O cofre usa a chave que já está no keychain e o código de `credentials/` (trava, versão, "não decifra", zeroize). Duas variantes:

- **A1.** Slots novos `secret:<NOME>` no mesmo `credentials.enc`, como os `custom:<id>` de hoje.
- **A2.** Um arquivo irmão, `secrets.enc`, com o mesmo formato e outro dado associado, `trama/secrets/v1`.

Opcional nas duas: trocar o `Keychain` só-macOS por um `KeySource` sobre `keyring-core` e os stores, para ter Linux e Windows. Hoje, fora do macOS, só há o `TRAMA_CREDENTIALS_KEY_FILE`.

- **Prós.**
  - Nenhuma cripto nova. É o mesmo desenho de psst, Codex e fnox (§2.2, §4).
  - Sem dependência nova, se ficar só no macOS. Com Linux e Windows, entram `keyring-core` e três stores: 11 pacotes no macOS, cerca de 100 no Linux por causa do `zbus` (§1.1).
  - O `import <.env>` cabe num parser de `.env`, que o Trama já precisaria. O `dotenvy` 0.15.7 é MIT, com MSRV 1.56.1, mas sem release desde 2023-03 (https://crates.io/crates/dotenvy).
- **Contras.**
  - Formato próprio: nada fora do Trama abre o cofre.
  - Sem sync (F19).
  - Linux sem sessão gráfica (servidor SSH, container) continua dependendo do arquivo de chave.
- **A1 contra A2.**
  - A1 é uma escrita só e uma chave só, mas mistura credencial de provider com segredo de MCP, e a trava passa a ser disputada pelos dois.
  - A2 separa o raio de estrago e deixa o `trama secret list` sem tocar nas credenciais de provider. O custo é um arquivo e uma trava a mais.
- **Pergunta aberta.** O nome e a opção de redação de cada segredo podem morar nas settings JSON, como manda o `CLAUDE.md` (dá para listar sem decifrar, e o agente lê e edita). Ou podem morar só no arquivo cifrado (o nome também é informação).
- **Custo** [I]: pequeno. Os slots ou o arquivo, a CLI, o resolvedor de `${NOME}` nos quatro campos do MCP e nos headers do hook `http`, a entrada no conjunto de redação e os testes. O `KeySource` multiplataforma é um ticket à parte.

### B. Cofre A com backends por referência

Igual ao A, mas um segredo pode guardar uma referência no lugar do valor: `op://…` primeiro; depois, talvez, `bws`, `vault`, `pass`/`gopass` e `sops`. A referência é resolvida na hora do uso, pelo CLI do backend, e fica em memória durante a sessão. É o modelo do fnox e do secretspec (§3.2, forma 1).

- **Prós.**
  - Quem já usa 1Password não duplica segredo e troca a chave num lugar só.
  - Como a referência não é segredo, ela pode ficar nas settings JSON.
  - Nenhuma crate nova: o Trama roda o binário da pessoa.
- **Contras.**
  - Depende de CLI proprietário, de prompt de desbloqueio em segundo plano e da latência de cada `op read` (não medida).
  - Falta definir o que acontece quando o backend falha (§3.2).
  - Cada backend precisa de um falso nos testes e é manutenção.
  - No remoto, resolve local e manda o valor.
- **Custo** [I]: médio. O A, mais um adaptador por backend (começando só pelo `op`), mais cache e tratamento de erro.

### C. Adotar um formato existente

Três variantes, com o que cada uma traz:

- **C1. Arquivo age no estilo Codex.** Um `secrets.age`, com passphrase `scrypt` ou identidade x25519 guardada no keychain.
  - Prós: abre com `age`/`rage` sem o Trama (recuperação) e permite vários destinatários, como uma YubiKey por plugin.
  - Contras: 149 pacotes; versões duplicadas de `chacha20poly1305`, `sha2` e `base64` (§1.1); o crate se diz beta antes da 1.0; e a F19 continuaria com outro formato.
- **C2. `.env` cifrado no formato do dotenvx** (`encrypted:` por valor, ECIES secp256k1).
  - Prós: `dotenvx run` e `dotenvx decrypt` abrem o arquivo, e o `import <.env>` vira quase identidade.
  - Contras: o crate oficial `dotenvx-primitives` é de 2026-10, teve várias versões maiores em semanas e o repositório não está público (§1.1). A alternativa é o `ecies` 0.2.14 e reimplementar o formato. A chave privada continua precisando do keychain, e os nomes ficam em claro.
- **C3. sops (com age).** Pela lib `rops` ou pelo binário `sops`.
  - Prós: formato muito usado (23.762★, CNCF), com MAC sobre o conjunto, vários destinatários e KMS de nuvem.
  - Contras: o `rops` é 0.1.x, com 105★, compatibilidade com o sops não verificada e AWS SDK nas features padrão (334 pacotes). Chamar o binário `sops` exige Go instalado ou distribuir o binário.

Fora da lista: usar o fnox ou o secretspec como lib. Não compilam no 1.90 (§1.1) e trariam centenas de crates. Como ferramenta externa, a pessoa já pode rodar o Trama por baixo de `fnox exec` ou `op run`, sem nada do Trama.

### Tabela comparativa

| | A (F19) | B (A + referências) | C1 (age) | C2 (dotenvx) | C3 (sops) |
|---|---|---|---|---|---|
| Deps novas | nenhuma; ou `keyring-core` + 3 stores | idem; CLIs externos opcionais | `age` (149 pacotes) | `ecies` ou `dotenvx-primitives` | `rops` (334) ou binário `sops` |
| Formato aberto por outra ferramenta | não | não (o valor); sim (a referência) | `age`, `rage` | `dotenvx` | `sops` (o `rops`, não verificado) |
| Mesma chave da F19 | sim | sim | não, outra identidade | não, outro par de chaves | não, outra identidade |
| Funciona offline | sim | só os valores guardados | sim | sim | sim com age; KMS não |
| Custo [I] | pequeno | médio | médio | médio | médio a alto |
| Quem faz parecido | psst, Codex, Goose | fnox, secretspec | Codex | dotenvx | sops, rops |

Pontos que valem para qualquer desenho e que a I51 ainda não responde:

1. A ordem cofre→ambiente da I51 difere da F19 (ambiente→guardado), do Goose e do Zed, e coincide com o fnox (§2.2, §4).
2. Se o `${NOME}` nas settings do workspace pode ler qualquer segredo do cofre (§3.3).
3. Onde ficam o nome e a opção de redação de cada segredo, dada a regra de settings do `CLAUDE.md` (desenho A).
4. Nos remotos, resolver na máquina local e mandar o valor ao processo remoto (§3.2).

---

## Lacunas

- **Compilação fora do macOS.** Linux e Windows só foram resolvidos (lock com resolução por MSRV: "Locking 128 packages to latest Rust 1.90 compatible versions"), não compilados. O `dbus-secret-service-keyring-store` e o `linux-keyutils-keyring-store` não entraram no teste.
- **`keyring-core` no macOS.** Não conferi se o item que o `apple-native-keyring-store` grava é idêntico ao que o `security-framework` grava hoje (atributos, ACL), nem se dá para migrar sem prompt.
- **Auditoria.** Não consultei o RustSec nem o `cargo audit` para os crates candidatos.
- **Codex.** Não achei comando para a pessoa gerenciar segredos com nome. Os consumidores vieram da busca de código do GitHub, que pode estar desatualizada.
- **Goose.** A página de docs (`block.github.io/goose/docs/guides/config-files`) deu 404. Os fatos vieram do código, que mudou de dono (`aaif-goose/goose`). O limite de 2.560 bytes no Windows aplicado ao blob do Goose é inferência.
- **Continue.** O caminho `~/.continue/.env` aparece só em resultado de busca; a página oficial diz apenas "locally stored environment secrets".
- **Doppler e Zed.** No Doppler, onde fica o token e quais são as flags de fallback ficaram sem confirmação. No Zed, onde ficam os tokens OAuth do MCP.
- **dotenvx-primitives.** O repositório do crate Rust (`dotenvx/forge`) dá 404. A cifra concreta (ECIES secp256k1 com qual AEAD) não foi conferida no código.
- **rops.** Compatibilidade com arquivos do `sops` não verificada.
- **`op`.** Latência de `op read`, comportamento do prompt de desbloqueio com o Trama em segundo plano e custo de chamar `op` por segredo: não medidos (sem conta, por regra).
- **pass.** A licença (GPL-2.0+) não foi conferida numa fonte; o GitHub não identifica a do espelho.
