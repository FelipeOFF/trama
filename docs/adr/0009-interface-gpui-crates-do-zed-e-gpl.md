# Interface no GPUI com os crates do Zed, e o Trama na GPL

A interface do Trama é feita no GPUI, com os mesmos crates de UI do Zed que o app de referência embute: `ui`, `theme`, `icons`, `menu`, `component` e `syntax_theme`. Se o spike da L24 der certo, entra também o `editor` do Zed, com o `vim`. Os crates vêm por dependência git, pinados na release estável v1.29.3 do Zed (commit `d01b134cd`), e o Trama fixa o mesmo Rust que essa release fixa, o 1.98.1. Esses crates são GPL-3.0-or-later, então o repositório inteiro do Trama passa de "MIT OR Apache-2.0" para GPL-3.0-or-later (L01, L11, L33 do `docs/grill/m6-grill-with-docs.md`). Isso substitui a consequência do ADR 0001 que deixava de fora os crates do Zed sob GPL. A decisão principal do ADR 0001 continua: o decompilado da referência é só referência de comportamento. Os crates do Zed são código aberto, não o código da referência.

## Considered Options

- `gpui-component` (Apache-2.0) sobre o `gpui` do crates.io: mantém a licença, mas o visual e os componentes ficam diferentes dos da referência, e o `gpui` publicado (0.2.2) está atrás do Zed.
- Outro toolkit (egui, Iced, Tauri): sem relação com a referência, e cada tela teria que ser refeita para parecer com ela.
- O mesmo commit `9925feb` da referência: igual ao dela, mas mais velho que a release estável atual.

## Consequences

Todo o código do Trama passa a ser GPL-3.0-or-later. Quem redistribuir o Trama precisa entregar o código-fonte. O Trama acompanha o Zed por git, não por crates.io: cada troca de release do Zed é um ticket, com o toolchain junto. O build fica bem maior, e por isso a regra de disco passa a 10 GiB livres, com uma worktree compilando por vez (L22).
