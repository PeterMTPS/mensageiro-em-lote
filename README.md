# Mensageiro em Lote

Envia uma mensagem personalizada para vários contatos do seu WhatsApp, escolhendo
os contatos numa lista lida direto do seu WhatsApp. Feito em Rust (interface em egui).

## Download

Baixe o **`MensageiroEmLote.exe`** na página de
[Releases](../../releases/latest). Não precisa instalar: é só abrir.

Requisitos: Windows 10 ou 11 e o Google Chrome (ou Microsoft Edge) instalado.

> O Windows pode mostrar "O Windows protegeu o computador" na primeira vez, porque
> o programa não tem assinatura digital. Clique em **Mais informações > Executar assim mesmo**.

## Primeiro uso

O app abre em tela cheia e mostra a janela **Como usar** (importante ler).
Ela aparece toda vez, até marcar "Não mostrar ao abrir o app"; o botão
**Como usar** no topo reabre a qualquer momento.

1. Abra `MensageiroEmLote.exe`. Ele abre uma janela própria do WhatsApp Web
   (Chrome, ou Edge se não houver Chrome).
2. Na primeira vez, escaneie o QR code: no celular, **WhatsApp > Aparelhos
   conectados > Conectar um aparelho**. O login fica salvo; das próximas vezes
   ele conecta sozinho.
3. Os contatos aparecem na lista da esquerda.

## Enviando

1. **Escolha os contatos**: busque por nome ou número e marque. "Marcar todos"
   marca tudo o que está aparecendo (respeitando a busca e o filtro).
   - *Mostrar*: só contatos salvos na agenda, todos (inclui quem não está salvo,
     com `~` na frente), só os marcados, ou uma das suas listas.
   - **Salvar marcados como lista**: guarde grupos de clientes (ex.: "Rota Norte",
     "Supermercados") para marcar todos de uma vez da próxima vez.
   - Números que não estão nos contatos podem ser adicionados no rodapé.
2. **Escreva a mensagem** ou escolha um **modelo** (dá para salvar os seus).
   `{nome}` e `{primeiro_nome}` viram o nome de cada contato. A prévia mostra
   como fica para o primeiro marcado.
   - **Anexar imagem** (opcional): manda uma foto (JPG, PNG ou WEBP, até 16 MB)
     junto, com o texto como legenda. Dá para enviar só a imagem, sem texto.
3. **Envie** e confirme. As mensagens saem direto pelo WhatsApp Web, sem recarregar
   a página e sem mexer na tela: dá para usar o WhatsApp normalmente durante o envio
   (na própria janela, no celular ou no app do computador). Só não feche a janela
   do WhatsApp que o app abriu.

Quem recebeu é desmarcado; quem não recebeu (número sem WhatsApp, internet
lenta...) continua marcado para tentar de novo. A lista mostra a data do último
envio para cada contato.

## Histórico

A aba **Histórico de envios** mostra cada envio, quantos receberam e quem não
recebeu, com botões para remarcar os que falharam ou reutilizar a mensagem.

## Onde ficam os dados

`%LOCALAPPDATA%\MensageiroEmLote`: modelos, listas, histórico (`dados.json`) e
o perfil do navegador com o login do WhatsApp Web (`navegador`). Apagar a pasta
`navegador` desconecta o WhatsApp do app.

## Aviso

Use com clientes que conhecem você. Muitas mensagens seguidas, principalmente
para quem não tem seu número salvo, podem fazer o WhatsApp bloquear sua conta.
O intervalo entre mensagens (padrão 4 a 8 s) pode ser ajustado em
"Intervalo entre mensagens"; quanto menor, maior o risco.

Este projeto não é oficial nem tem ligação com o WhatsApp ou a Meta. Ele automatiza o
WhatsApp Web, o que vai contra os termos de uso do WhatsApp: use por sua conta e risco.

## Como funciona

O app abre o Chrome/Edge com um perfil próprio e controla a aba do WhatsApp Web pelo
Chrome DevTools Protocol (só em `127.0.0.1`). Os contatos são lidos da memória do
WhatsApp Web e as mensagens são enviadas pelas funções internas dele, sem recarregar a
página. Se essas funções mudarem, o app volta para o método reserva (abre a conversa por
link e aperta Enter) — isso vale só para texto: o envio de imagem depende das funções
internas e, se elas mudarem, o app avisa para enviar só texto.

| Arquivo | Responsabilidade |
| --- | --- |
| `src/main.rs` | Interface (egui) |
| `src/whatsapp.rs` | Conexão, leitura de contatos e envio |
| `src/navegador.rs` | Abrir o navegador e falar o protocolo DevTools |
| `src/dados.rs` | Modelos, listas e histórico salvos |
| `src/contatos.rs` | Telefones, personalização e utilidades |

## Compilar

Pré-requisitos: Rust com a toolchain `stable-x86_64-pc-windows-gnu` e o MinGW-w64
([WinLibs](https://winlibs.com/)) no PATH.

```powershell
rustup default stable-x86_64-pc-windows-gnu
cargo test
cargo build --release
```

O executável fica em `target\release\mensageiro-lote.exe`.

## Licença

MIT. Veja [LICENSE](LICENSE).
