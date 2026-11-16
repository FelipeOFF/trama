# Identidade do workspace por marcador local

A pessoa abre o Trama em qualquer diretório, com ou sem git, e quer poder mover a pasta sem perder as threads. Por isso, a identidade do checkout fica num marcador local em `.trama/`, ignorado pelo git. Ao abrir um diretório, o Trama procura o marcador; sem marcador, usa o git common dir para achar o workspace; sem os dois, cria um workspace novo e grava o marcador. Os caminhos de arquivo que o Trama guarda são relativos à raiz do checkout.

## Considered Options

- Caminho canônico como identidade: mover a pasta criaria um workspace novo e deixaria as threads para trás.
- Só o git common dir, como no app de referência: não cobre diretório sem git e perde a identidade quando o repositório é movido.

## Consequences

Um `cp -r` leva o marcador junto. Quando o original ainda existe no caminho registrado, com o mesmo marcador, a cópia ganha ids novos. Um diretório sem permissão de escrita fica com identidade pelo caminho canônico, com aviso.
