# Pesquisa M1 — documentação pública

Coletado em 2026-11-16.

## 1. SQLite `PRAGMA user_version`
- Fonte: https://www.sqlite.org/pragma.html#pragma_user_version
- Trecho:
  > The user_version pragma will get or set the value of the user-version integer at offset 60 in the database header. The user-version is an integer that is available to applications to use however they want. SQLite makes no use of the user-version itself.

## 2. SQLite partial index e UNIQUE partial index
- Fonte: https://www.sqlite.org/partialindex.html
- Trecho:
  > A partial index is an index over a subset of the rows of a table.

  > In partial indexes, only some subset of the rows in the table have corresponding index entries.

  > Create a partial index by adding a WHERE clause to the end of an ordinary CREATE INDEX statement.

  > A partial index definition may include the UNIQUE keyword. If it does, then SQLite requires every entry in the index to be unique. This provides a mechanism for enforcing uniqueness across some subset of the rows in a table.

## 3. SQLite `BEGIN IMMEDIATE` vs `DEFERRED`
- Fonte: https://www.sqlite.org/lang_transaction.html
- Trecho:
  > SQLite supports multiple simultaneous read transactions coming from separate database connections, possibly in separate threads or processes, but only one simultaneous write transaction.

  > Transactions can be DEFERRED, IMMEDIATE, or EXCLUSIVE. The default transaction behavior is DEFERRED.

  > DEFERRED means that the transaction does not actually start until the database is first accessed.

  > If the first statement after BEGIN DEFERRED is a SELECT, then a read transaction is started. Subsequent write statements will upgrade the transaction to a write transaction if possible, or return SQLITE_BUSY.

  > IMMEDIATE causes the database connection to start a new write immediately, without waiting for a write statement. The BEGIN IMMEDIATE might fail with SQLITE_BUSY if another write transaction is already active on another database connection.
- Observação: a página não diz literalmente "other connections cannot write"; isso decorre de "only one simultaneous write transaction" (seção 2.1).

## 4. SQLite foreign keys desligadas por padrão
- Fonte: https://www.sqlite.org/foreignkeys.html
- Trecho:
  > Assuming the library is compiled with foreign key constraints enabled, it must still be enabled by the application at runtime, using the PRAGMA foreign_keys command.

  > Foreign key constraints are disabled by default (for backwards compatibility), so must be enabled separately for each database connection.

## 5. SQLite WAL: leitores e escritor concorrentes
- Fonte: https://www.sqlite.org/wal.html
- Trecho:
  > WAL provides more concurrency as readers do not block writers and a writer does not block readers. Reading and writing can proceed concurrently.

## 6. rusqlite feature `bundled`
- Fonte: https://github.com/rusqlite/rusqlite (README.md, lido de https://raw.githubusercontent.com/rusqlite/rusqlite/master/README.md); versão conferida em https://docs.rs/rusqlite/latest/rusqlite/
- Trecho:
  > `bundled` causes us to automatically compile and link in an up to date version of SQLite for you. This avoids many common build issues, and avoids depending on the version of SQLite on the users system (or your system), which may be old or missing.

  > By default, `libsqlite3-sys` attempts to find a SQLite library that already exists on your system using pkg-config, or a Vcpkg installation for MSVC ABI builds.

  > If you use the `bundled`, `bundled-sqlcipher`, or `bundled-sqlcipher-vendored-openssl` features, `libsqlite3-sys` will use the cc crate to compile SQLite or SQLCipher from source and link against that. This source is embedded in the `libsqlite3-sys` crate and is currently SQLite 3.54.1 (as of `rusqlite` 0.43.0 / `libsqlite3-sys` 0.40.0).
- Versão mais recente vista: `rusqlite` 0.43.0 (docs.rs `latest` e README), que depende de `libsqlite3-sys` ^0.40.0.

## 7. RFC 9562 — UUID Version 7
- Fonte: https://www.rfc-editor.org/rfc/rfc9562 (texto lido de https://www.rfc-editor.org/rfc/rfc9562.txt), seções 5.7 e 6.11
- Trecho:
  > UUIDv7 features a time-ordered value field derived from the widely implemented and well-known Unix Epoch timestamp source, the number of milliseconds since midnight 1 Jan 1970 UTC, leap seconds excluded.

  > UUIDv6 and UUIDv7 are designed so that implementations that require sorting (e.g., database indexes) sort as opaque raw bytes without the need for parsing or introspection.

  > Time-ordered monotonic UUIDs benefit from greater database-index locality because the new values are near each other in the index. As a result, objects are more easily clustered together for better performance.
