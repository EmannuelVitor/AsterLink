# AsterLink

Gerenciador de mods em Rust para jogos da Thunderstore, inspirado no [r2modman](https://github.com/ebkr/r2modmanPlus) (MIT).

## Baixar

Em [Releases](../../releases/latest), baixe o **AsterLink-instalar.exe** (Windows 10 ou 11). Se o Windows avisar que o programa é desconhecido, clique em **Mais informações → Executar assim mesmo**: o instalador não tem assinatura digital.

## Usar

Os jogos instalados pela Steam aparecem sozinhos.

1. Escolha o jogo, abra **Buscar mods** e clique em **Instalar**.
2. Clique em **Jogar**. O jogo abre pela Steam, com os mods do perfil.

A aba **Modpacks** junta os perfis de todos os jogos, para abrir, jogar ou renomear. **Ctrl + P** busca um jogo, modpack, amigo ou ação.

Controles: setas ou direcional, Enter ou A, Esc ou B, Q/E ou LB/RB para trocar de aba, F11 para tela cheia. Para digitar, use o teclado.

## Amigos e modpack sincronizado

O ASTERLINK não tem servidor compartilhado: cada grupo de amigos cria o seu, de graça. Um servidor seu guarda quem é amigo de quem e a última versão de cada modpack compartilhado, tudo cifrado. Por isso dá para seguir o modpack de um amigo com o PC dele desligado. Até 50 amigos, e até 10 convidados por party.

### Uma vez: criar o servidor

Siga o guia [Crie o seu servidor de amigos (PDF)](docs/guia/ASTERLINK-servidor-proprio.pdf). Usa o **AsterLink-servidor.zip** de [Releases](../../releases/latest), uma conta gratuita da Cloudflare e o Node.js. No fim você tem um endereço `https://...workers.dev/sua-chave`, que só os seus amigos devem receber.

### Em cada PC

1. Instale o app.
2. Em **Ajustes → Conexão e avisos**, cole o endereço, com a chave no fim, em **Endereço do servidor** e salve.
3. Em **Amigos**, um manda o seu código (`XXXX-XXXX-XXXX`) e o outro clica em **Adicionar amigo** e cola. Quem recebe o pedido aceita depois de conferir que o número de 6 dígitos é igual nos dois PCs. O pedido chega mesmo que a pessoa abra o app depois.
4. Quem tem o modpack abre o jogo, vai em **Gerenciar perfis** e liga **Compartilhar com amigos**.
5. Os outros abrem **Modpacks dos amigos** e clicam em **Seguir**.

Quem compartilha com o jogo aberto envia a última versão estável: a cópia guardada com o jogo fechado, inclusive ao clicar em **Jogar**. O que mudar durante a partida vai quando o jogo fechar.

O perfil seguido atualiza sozinho quando o do amigo muda. Em **Meus mods** dá para desligar **Sincronizar automaticamente** ou usar **Copiar para um perfil meu**, que cria uma versão sua, livre para mexer.

O perfil seguido fica igual ao do dono: mods, versões, ligado ou desligado e configurações. Ele confere a cada 15 segundos e antes de jogar. Para mexer nele, use **Parar de seguir**. Com o jogo aberto, a atualização espera.

### Modpacks e mods

- Em **Modpacks** dá para criar um modpack, importar um código, abrir, jogar, renomear, duplicar e apagar. Dá para filtrar por jogo ou ver só os comunitários, e os convites que você ainda não seguiu aparecem ali.
- **Exportar código** gera um código do r2modman, para quem não usa o AsterLink. A lista de mods e as configurações ficam no servidor da Thunderstore, e quem tiver o código baixa. Mods instalados de um `.zip` não vão junto.
- Em **Meus mods** há busca, e **Versão** instala uma versão anterior de um mod. Ela fica presa: **Atualizar tudo** não mexe nela.
- **Configurações dos mods** edita os arquivos do BepInEx, criados na primeira vez que o jogo abre com os mods. Salve com o jogo fechado.
- **Buscar mods** filtra por categoria, e **Meus mods** filtra os ativos, os inativos e os que têm atualização.
- Ao desligar um mod de que outros dependem, o app pede confirmação. Em **Meus mods**, um mod ligado com uma dependência desligada ou faltando aparece com aviso e um botão para ligar ou instalar.

### Modpack comunitário

Para um modpack que o grupo monta junto, o dono abre **Gerenciar perfis** na tela do jogo, clica em **Convidar amigos** e marca quem pode mexer. O mesmo convite está em **Modpacks**, no botão **⋯**. O convidado clica em **Seguir modpack**, em **Modpacks**, ou em **Seguir** em **Modpacks dos amigos**, se ainda não seguia, e passa a poder pôr, tirar, trocar a versão, ligar e desligar mods e mudar as configurações deles. Nas configurações, o convidado muda as opções dos arquivos `.cfg` (a edição como texto é só do dono), e de cada opção vale a última escolha. Para ligar e desligar, o dono e o convidado precisam da versão 1.6.0 ou mais nova; para mudar configurações, o dono precisa da 1.5.0 ou mais nova.

Para os convidados também instalarem mods de um `.zip`, o dono marca **Aceitar .zip dos convidados** no convite. Vem desligado, porque são programas que vão rodar no PC dele. O arquivo vai do PC de quem pôs para o do dono, então os dois precisam estar com o app aberto. Os outros convidados só recebem o arquivo se marcaram que confiam nos arquivos do dono ao seguir.

A mudança aparece na hora para quem fez, e vale para todos depois que o app do dono a aplica, com o app aberto e o jogo fechado. Enquanto isso, a tela do convidado diz quantas estão esperando. O pedido espera no servidor por até 3 dias, como uma mensagem do chat, e o app de quem pediu manda de novo se não vier a confirmação. Dono e convidados precisam de uma versão do app que tenha essa função.

### Party

Na tela do jogo, **Criar party** chama os amigos que estão online. Quem entra ganha um perfil igual ao seu. Quando você clica em **Jogar**, o app confere os seus mods; se todos carregaram, o jogo abre no PC de cada um. Se algum não carregou, os convidados seguem esperando até você corrigir ou usar **Chamar assim mesmo**. Mod que só registrou erro aparece como aviso e não segura ninguém.

Para entrar sozinho na sua sala, o app pergunta à Steam instalada onde você está (os dois precisam ser amigos na Steam). É um uso não oficial, que uma atualização da Steam pode quebrar. O jeito de entrar varia por jogo:

- **Lethal Company:** o pedido vai quando o jogo chega ao menu.
- **Outros jogos:** o app abre o jogo apontando para a sala e mostra o botão **Entrar na sala**. Nem todo jogo aceita.

Se nada disso funcionar, o anfitrião escreve o código da sala e ele aparece para todos.

### Mods que não carregam

Com o jogo aberto, o app lê o registro do BepInEx e diz o nome do mod que não carregou ou deu erro. Durante a partida, se um mod repetir erro sem parar (o que costuma derrubar o FPS), vem um aviso do Windows com o nome dele. Isso vale para o jogo aberto pelo AsterLink, com o app aberto. Numa party, o anfitrião também fica sabendo. Se um mod do convidado não carregou, a entrada automática dele para, e o botão **Entrar na sala** continua valendo. Na tela da party, o aviso sai sozinho quando os mods do modpack mudam ou o jogo é aberto de novo.

### Quem está jogando

Em **Amigos**, a lista **Jogando com mods** mostra o jogo e o modpack de quem abriu um jogo com mods pelo AsterLink. Quem está invisível não aparece.

### Avisos e bandeja

Fechar a janela deixa o app na bandeja do Windows, avisando de mensagens, pedidos de amizade e convites. Para sair, clique com o botão direito no ícone e em **Sair**. As duas coisas podem ser desligadas em **Ajustes → Conexão e avisos**.

### Chat

Em **Amigos → Conversar**. A mensagem sai cifrada do seu PC e, se o amigo estiver fora, espera no servidor por até **3 dias**; depois de entregue (ou vencido o prazo) é apagada. O histórico fica só no PC de cada um.

Para sugerir um mod, use o avião de papel em **Buscar mods** ou em **Meus mods**. Ele chega na conversa como um cartão, e o amigo escolhe em qual modpack instalar. Os mods sugeridos também aparecem no alto de **Buscar mods**, em **Sugeridos por amigos**.

Os GIFs vêm do Klipy. Dá para marcar favoritos e separar em categorias, guardados só no seu PC. O dono do servidor cria uma chave gratuita em [partner.klipy.com](https://partner.klipy.com) e a guarda nele (`npx wrangler secret put KLIPY_KEY`); o passo a passo está no [guia do servidor](docs/guia/ASTERLINK-servidor-proprio.pdf). Sem chave, o chat é só texto.

### Perfil

Em **Ajustes → Conexão e avisos** você escolhe uma foto sua, a cor do cartão, uma frase e o jogo favorito. Os amigos veem na aba **Amigos**; sem foto, aparece a primeira letra do nome.

O perfil vai **só direto** de um PC ao outro, nunca pelo servidor. Por isso os dois precisam estar com o app aberto ao mesmo tempo para ele chegar. Depois fica guardado no PC do amigo. Se a sua rede não deixar a ligação direta, o amigo vê só a letra.

### Arquivos

Mods da Thunderstore cada PC baixa da Thunderstore. Marcando **Confio nos arquivos**, os mods de fora dela também vêm, do PC do amigo, com o app dele aberto:

- primeiro **direto** de um PC ao outro (rede local, VPN ou furando o roteador com ajuda dos servidores STUN do Google e da Cloudflare);
- se em 5 segundos não houver caminho, **pelo servidor**, cifrado e sem ser guardado, até 200 MB por arquivo.

Enquanto o amigo estiver fora, o resto do modpack entra e o que falta chega depois. O botão **Testar** mostra por onde a ligação passa. Só aceite arquivos de quem você confia: são programas que vão rodar no seu PC.

### O que o servidor vê

Quem é amigo de quem, quem está online, o tamanho e o horário do que passa (inclusive de quem para quem vai cada mensagem). Mensagens, nomes, listas de mods, configurações e arquivos vão cifrados com chaves que só os amigos têm, e o código de amizade vem da chave de cada PC, então o servidor não consegue trocar uma pessoa por outra sem o app perceber.

A identidade fica em `%APPDATA%\AsterLink\identity.key`. Ela não passa para um segundo PC: se abrir nos dois, só um fica conectado.

### Limites do plano gratuito

100 mil requisições por dia (20 mensagens dentro de uma conexão contam como uma), 100 mil linhas gravadas por dia e 5 GB guardados. Passando disso, o app avisa e volta a funcionar no dia seguinte.

## O que ainda não tem

Epic, Xbox, Linux e carregadores além de BepInEx e Lovely.

## Compilar

```powershell
cargo test
```

```powershell
cargo build --release -p asterlink --features custom-protocol
```

Para gerar o instalador (precisa do [NSIS](https://nsis.sourceforge.io)):

```powershell
powershell -ExecutionPolicy Bypass -File installer\gerar.ps1
```

### Lançar uma versão

O app avisa da versão nova e instala pelo botão **Atualizar**. Para isso ele baixa `versao.json` e `AsterLink-instalar.exe` do último lançamento, e só aceita o que foi assinado com a chave do projeto.

1. Suba o número da versão em `Cargo.toml`, `src-tauri/tauri.conf.json` e `installer/asterlink.nsi`.
2. Rode `installer/gerar.ps1`. Com a chave em `%USERPROFILE%\.asterlink-assinatura\chave.b64`, ele grava também `dist/versao.json`.
3. Anexe os dois ao lançamento.

Quem faz uma cópia do projeto precisa da própria chave (`cargo run -p modlink-core --example assinar -- nova <arquivo>`) e de trocar a chave pública e o endereço em `crates/core/src/update.rs`.

O servidor de amigos está em [server](server/README.md).

Os perfis ficam em `%APPDATA%\AsterLink`.

## Licença

[MIT](LICENSE). Inspirado no r2modman, de ebkr. Os mods e as capas vêm da Thunderstore; o ASTERLINK não é ligado à Thunderstore, à Valve nem aos jogos.
