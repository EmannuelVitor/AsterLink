# Servidor do AsterLink

Um Worker da Cloudflare com um Durable Object. Guarda amizades, modpacks cifrados e, por até 3 dias, as mensagens de chat ainda não entregues; não consegue ler mensagens, nomes, listas de mods nem arquivos.

As regras estão em `crates/hub`; aqui fica só a ligação com a Cloudflare.

## Só quer usar?

Não precisa compilar: siga o [guia em PDF](../docs/guia/ASTERLINK-servidor-proprio.pdf) com o **AsterLink-servidor.zip** de Releases.

## Publicar a partir do código

Precisa de: Rust com o alvo `wasm32-unknown-unknown`, Node e `worker-build`.

```powershell
rustup target add wasm32-unknown-unknown
```

```powershell
cargo install worker-build --version 0.9.0
```

Dentro da pasta `server`:

```powershell
npm install
```

Confira em qual conta o `wrangler` está. Se for a conta de outro projeto, saia antes de entrar na certa:

```powershell
npx wrangler whoami
```

```powershell
npx wrangler logout
```

```powershell
npx wrangler login
```

```powershell
npx wrangler deploy
```

O último comando mostra um endereço parecido com `https://asterlink-server.SUA-CONTA.workers.dev`.

### A chave de convite

Sem chave o servidor não aceita ninguém. Gere uma, com 16 ou mais letras, números, `-` ou `_`:

```powershell
node -p "require('crypto').randomBytes(18).toString('base64url')"
```

```powershell
npx wrangler secret put CHAVE
```

No app de cada amigo, **Ajustes → Perfil e conexão → Endereço do servidor** leva o endereço com a chave no fim: `https://asterlink-server.SUA-CONTA.workers.dev/SUA-CHAVE`.

### GIFs no chat

Opcional. Crie uma chave em [partner.klipy.com](https://partner.klipy.com) (**API Keys**) e guarde no servidor, que a entrega a quem entrar com o convite:

```powershell
npx wrangler secret put KLIPY_KEY
```

### Instalador para os amigos

Com `server\convite.txt` (uma linha: o endereço com a chave; fica fora do git), o `installer\gerar.ps1` cria em `server\publico` um instalador que já vem configurado. Depois do `deploy`, ele sai em `https://.../baixar/SUA-CHAVE`.

## Rodar neste PC, sem publicar

```powershell
npx wrangler dev
```

Antes, crie `.dev.vars` com a linha `CHAVE=uma-chave-so-de-teste-123`. Responde em `http://127.0.0.1:8787`. Teste de ponta a ponta, na pasta raiz do projeto:

```powershell
cargo run -p modlink-hub --features native --example fumaca http://127.0.0.1:8787/uma-chave-so-de-teste-123
```

Para conferir o servidor publicado, o mesmo teste com o seu endereço:

```powershell
cargo run -p modlink-hub --features native --example fumaca https://asterlink-server.SUA-CONTA.workers.dev/SUA-CHAVE
```

## Limites do plano gratuito

100 mil requisições (20 mensagens numa conexão contam como uma) e 100 mil linhas gravadas por dia, 5 GB guardados. Passando do limite diário, o app mostra um aviso até o dia virar (00:00 UTC). Quem tiver o endereço com a chave consegue usar, dentro dos limites por pessoa.
