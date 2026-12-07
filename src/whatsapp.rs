//! Tudo que conversa com o WhatsApp Web roda numa thread separada,
//! dona da conexão com o navegador. A interface manda `Comando`s e recebe `Evento`s.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::contatos::{codificar_url, numero_do_id, personalizar};
use crate::navegador::{Navegador, URL_WHATSAPP};

#[derive(Clone, Debug, PartialEq)]
pub struct ContatoWa {
    pub nome: String,
    pub numero: String,
    /// Está salvo na agenda do celular (tem nome próprio).
    pub salvo: bool,
    /// Id interno do WhatsApp ("...@c.us" ou "...@lid"); vazio para números avulsos.
    pub wid: String,
}

#[derive(Clone)]
pub struct Destino {
    pub numero: String,
    pub nome: String,
    pub wid: String,
}

/// Imagem anexada ao envio (a mensagem vai como legenda).
pub struct Imagem {
    pub bytes: Vec<u8>,
    pub mime: String,
    pub nome: String,
}

pub struct Lote {
    pub destinos: Vec<Destino>,
    pub mensagem: String,
    pub imagem: Option<Imagem>,
    pub intervalo_min: f32,
    pub intervalo_max: f32,
}

pub enum Comando {
    CarregarContatos,
    MostrarJanela,
    Enviar(Lote),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Estado {
    Abrindo,
    Qr,
    Carregando,
    Conectado,
    Fechado(String),
}

pub enum Evento {
    Estado(Estado),
    Contatos(Result<Vec<ContatoWa>, String>),
    Log(String),
    Enviado { numero: String },
    Falhou { numero: String, motivo: String },
    Progresso { feitos: usize, total: usize },
    FimEnvio,
}

pub fn iniciar(perfil: PathBuf, parar: Arc<AtomicBool>, repintar: impl Fn() + Send + 'static) -> (Sender<Comando>, Receiver<Evento>) {
    let (tx_cmd, rx_cmd) = channel();
    let (tx_ev, rx_ev) = channel();
    std::thread::spawn(move || {
        let emitir = move |e: Evento| {
            let _ = tx_ev.send(e);
            repintar();
        };
        Trabalhador { perfil, parar, emitir: Box::new(emitir), nav: None, estado: None }.rodar(rx_cmd);
    });
    (tx_cmd, rx_ev)
}

struct Trabalhador {
    perfil: PathBuf,
    parar: Arc<AtomicBool>,
    emitir: Box<dyn Fn(Evento) + Send>,
    nav: Option<Navegador>,
    estado: Option<Estado>,
}

const JS_ESTADO: &str = r#"(() => {
  if (!location.host.includes('web.whatsapp.com')) return 'outra';
  const lista = document.querySelector('#pane-side, #side, [data-testid="chat-list"], div[aria-label="Lista de conversas"], div[aria-label="Chat list"]');
  if (lista) return 'conectado';
  const logado = !!localStorage.getItem('last-wid-md') || !!localStorage.getItem('last-wid');
  if (!logado && document.querySelector('canvas')) return 'qr';
  return 'carregando';
})()"#;

/// Lê os contatos que o WhatsApp Web mantém carregados na memória (lista mais completa).
const JS_CONTATOS_MEMORIA: &str = r#"(() => {
  let R, lista;
  try { R = window.require; lista = R('WAWebCollections').Contact.getModelsArray(); }
  catch (e) { return { indisponivel: String(e) }; }
  let api = null; try { api = R('WAWebApiContact'); } catch (e) {}
  const ser = w => (w ? String(w._serialized || w.toString()) : '');
  return { contatos: lista.map(c => {
    let tel = '';
    if (c.id && c.id.server === 'c.us') tel = ser(c.id);
    else if (c.phoneNumber) tel = ser(c.phoneNumber);
    else if (api) { try { tel = ser(api.getPhoneNumber(c.id)); } catch (e) {} }
    return { id: ser(c.id), tel, nome: c.name || '', curto: c.shortName || '', push: c.pushname || '',
             verificado: c.verifiedName || '', agenda: !!c.isAddressBookContact };
  }) };
})()"#;

/// Envia direto pelo WhatsApp Web, sem recarregar a página nem mexer na tela.
/// Argumentos: (número, id interno ou "", texto, comImagem).
/// Com imagem, usa a que foi carregada antes em `window.__mlImagem` e o texto vira legenda.
const JS_ENVIAR: &str = r#"(async (numero, widStr, texto, comImagem) => {
  let R, F, Q, Chat, Txt;
  try {
    R = window.require;
    F = R('WAWebWidFactory'); Q = R('WAWebQueryExistsJob');
    Chat = R('WAWebFindChatAction'); Txt = R('WAWebSendTextMsgChatAction');
  } catch (e) { return { indisponivel: String(e) }; }
  const prazo = (p, s) => Promise.race([p, new Promise((_, f) => setTimeout(() => f(new Error('tempo esgotado')), s * 1000))]);
  try {
    let wid = null;
    if (widStr) { try { wid = F.createWid(widStr); } catch (e) {} }
    if (!wid) {
      const q = await prazo(Q.queryPhoneExists('+' + numero), 20);
      if (!q || !q.wid) return { ok: false, motivo: 'número sem WhatsApp' };
      wid = q.wid;
    }
    const r = await prazo(Chat.findOrCreateLatestChat(wid), 20);
    const chat = r && r.chat ? r.chat : r;
    if (!chat || !chat.id) return { ok: false, motivo: 'não consegui abrir a conversa' };
    if (comImagem) {
      let O, P;
      try { O = R('WAWebMediaOpaqueData'); P = R('WAWebPrepRawMedia'); } catch (e) { return { indisponivel: String(e) }; }
      const arq = window.__mlImagem;
      if (!arq) return { ok: false, semImagem: true, motivo: 'a imagem não foi carregada' };
      const opaco = await prazo(O.createFromData(arq, arq.type), 30);
      const prep = P.prepRawMedia(opaco, {});
      const md = await prazo(prep.waitForPrep(), 60);
      const opcoes = { type: (md && md.type) || 'image', addEvenWhilePreparing: false };
      if (texto) opcoes.caption = texto;
      // Devolve { messageSendResult: 'OK' | 'ERROR_UPLOAD' | ... }; não lança erro quando falha.
      const res = await prazo(prep.sendToChat({ chat, options: opcoes }), 180);
      const st = res && res.messageSendResult;
      if (String(st) !== 'OK') {
        return { ok: false, motivo: 'o WhatsApp não aceitou a imagem (' + (st || 'sem resposta') + ')' };
      }
    } else {
      await prazo(Txt.sendTextMsgToChat(chat, texto, {}), 30);
    }
    return { ok: true };
  } catch (e) {
    return { ok: false, motivo: String(e && e.message || e).slice(0, 200) };
  }
})"#;

/// A imagem vai para a página em pedaços (fotos grandes não cabem bem numa mensagem só):
/// INICIO, várias PARTE(base64) e FIM(tipo, nome), que monta `window.__mlImagem`.
const JS_IMAGEM_INICIO: &str = "(() => { window.__mlPartes = []; delete window.__mlImagem; return true; })()";
const JS_IMAGEM_PARTE: &str = r#"((b64) => {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  window.__mlPartes.push(bytes);
  return bytes.length;
})"#;
const JS_IMAGEM_FIM: &str = r#"((tipo, nome) => {
  window.__mlImagem = new File(window.__mlPartes, nome, { type: tipo });
  delete window.__mlPartes;
  return window.__mlImagem.size;
})"#;
/// Bytes por pedaço (múltiplo de 3, para cada pedaço virar base64 completo).
const PEDACO_IMAGEM: usize = 768 * 1024;

/// Codifica bytes em base64 (para passar a imagem ao navegador).
fn base64(dados: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(dados.len().div_ceil(3) * 4);
    for bloco in dados.chunks(3) {
        let b = [bloco[0], *bloco.get(1).unwrap_or(&0), *bloco.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if bloco.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if bloco.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Lê a tabela de contatos que o próprio WhatsApp Web guarda no navegador.
const JS_CONTATOS: &str = r#"new Promise((ok, falha) => {
  const req = indexedDB.open('model-storage');
  req.onerror = () => falha('IndexedDB: ' + req.error);
  req.onsuccess = () => {
    const db = req.result;
    const tabelas = [...db.objectStoreNames];
    if (!tabelas.includes('contact')) { db.close(); ok({ erro: 'tabela contact não existe', tabelas }); return; }
    const tx = db.transaction('contact', 'readonly');
    const g = tx.objectStore('contact').getAll();
    g.onsuccess = () => {
      const s = v => (v == null ? '' : typeof v === 'object' ? String(v._serialized || v.user || '') : String(v));
      ok({ contatos: g.result.map(c => ({
        id: s(c.id), tel: s(c.phoneNumber), nome: s(c.name), curto: s(c.shortName),
        push: s(c.pushname), verificado: s(c.verifiedName), agenda: c.isAddressBookContact
      })) });
      db.close();
    };
    g.onerror = () => { db.close(); falha('leitura: ' + g.error); };
  };
})"#;

const JS_CAIXA: &str = r#"(() => {
  const caixa = document.querySelector('footer div[contenteditable="true"]');
  if (caixa && caixa.innerText.trim().length > 0) return 'pronto';
  for (const d of document.querySelectorAll('[role="dialog"], [data-animate-modal-popup="true"]')) {
    if (/inv[aá]lid/i.test(d.innerText)) return 'invalido';
  }
  if (!localStorage.getItem('last-wid-md') && !localStorage.getItem('last-wid') && document.querySelector('canvas')) return 'qr';
  return 'esperando';
})()"#;

const JS_FOCAR: &str = r#"(() => {
  const c = document.querySelector('footer div[contenteditable="true"]');
  if (c) c.focus();
  return !!c;
})()"#;

const JS_TEXTO_NA_CAIXA: &str = r#"(() => {
  const c = document.querySelector('footer div[contenteditable="true"]');
  return c ? c.innerText.trim().length : -1;
})()"#;

const JS_CLICAR_ENVIAR: &str = r#"(() => {
  const i = document.querySelector('footer span[data-icon="send"], footer span[data-icon="wds-ic-send-filled"], footer button[aria-label="Enviar"], footer button[aria-label="Send"]');
  const b = i && (i.closest('button') || i);
  if (b) { b.click(); return true; }
  return false;
})()"#;

enum Falha {
    /// Problema com este contato; segue para o próximo.
    Contato(String),
    /// A janela do WhatsApp fechou ou desconectou; interrompe o envio.
    Geral(String),
    /// A página recarregou e perdeu a imagem carregada; dá para carregar de novo.
    SemImagem,
}

impl Trabalhador {
    fn emitir(&self, e: Evento) {
        (self.emitir)(e);
    }

    fn log(&self, m: impl Into<String>) {
        self.emitir(Evento::Log(m.into()));
    }

    fn mudar_estado(&mut self, e: Estado) {
        if self.estado.as_ref() != Some(&e) {
            self.estado = Some(e.clone());
            self.emitir(Evento::Estado(e));
        }
    }

    fn rodar(mut self, rx: Receiver<Comando>) {
        let mut pendente: Option<Comando> = None;
        let mut contatos_carregados = false;
        let mut qr_mostrado = false;
        loop {
            if self.nav.is_none() {
                self.mudar_estado(Estado::Abrindo);
                match Navegador::abrir(&self.perfil) {
                    Ok(n) => {
                        self.nav = Some(n);
                        contatos_carregados = false;
                        qr_mostrado = false;
                    }
                    Err(e) => {
                        self.mudar_estado(Estado::Fechado(e));
                        // Espera o usuário pedir para abrir de novo.
                        match rx.recv() {
                            Ok(c) => pendente = Some(c),
                            Err(_) => return,
                        }
                        continue;
                    }
                }
            }

            let estado = match self.consultar_estado() {
                Ok(e) => e,
                // Erro de script enquanto a página recarrega: só está carregando.
                Err(e) if !e.contains("janela fechada") => Estado::Carregando,
                Err(_) => {
                    self.nav = None;
                    self.mudar_estado(Estado::Fechado("A janela do WhatsApp foi fechada.".into()));
                    match pendente.take().map(Ok).unwrap_or_else(|| rx.recv()) {
                        Ok(c) => pendente = Some(c),
                        Err(_) => return,
                    }
                    continue;
                }
            };
            if estado == Estado::Qr && !qr_mostrado {
                qr_mostrado = true;
                if let Some(n) = self.nav.as_mut() {
                    n.mostrar();
                }
            }
            if estado == Estado::Conectado && !contatos_carregados && pendente.is_none() {
                contatos_carregados = true;
                pendente = Some(Comando::CarregarContatos);
            }
            self.mudar_estado(estado.clone());

            let cmd = match pendente.take() {
                Some(c) => c,
                None => match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            };

            match cmd {
                Comando::MostrarJanela => {
                    if let Some(n) = self.nav.as_mut() {
                        n.mostrar();
                    }
                }
                Comando::CarregarContatos => {
                    if estado != Estado::Conectado {
                        self.log("Conecte o WhatsApp primeiro (escaneie o QR code).");
                        continue;
                    }
                    let r = self.ler_contatos();
                    if let Err(e) = &r {
                        if e.contains("janela fechada") {
                            self.nav = None;
                        }
                    }
                    self.emitir(Evento::Contatos(r));
                }
                Comando::Enviar(lote) => {
                    if estado != Estado::Conectado {
                        self.log("O WhatsApp não está conectado. Envio não iniciado.");
                        self.emitir(Evento::FimEnvio);
                        continue;
                    }
                    self.enviar_lote(lote);
                }
            }
        }
    }

    fn nav(&mut self) -> Result<&mut Navegador, String> {
        self.nav.as_mut().ok_or_else(|| "janela fechada".to_string())
    }

    fn consultar_estado(&mut self) -> Result<Estado, String> {
        let nav = self.nav()?;
        let v = nav.js(JS_ESTADO)?;
        Ok(match v.as_str().unwrap_or("") {
            "conectado" => Estado::Conectado,
            "qr" => Estado::Qr,
            "outra" => {
                nav.navegar(URL_WHATSAPP)?;
                Estado::Carregando
            }
            _ => Estado::Carregando,
        })
    }

    fn ler_contatos(&mut self) -> Result<Vec<ContatoWa>, String> {
        let v = self.nav()?.js(JS_CONTATOS_MEMORIA)?;
        if let Some(lista) = v["contatos"].as_array() {
            let c = montar_contatos(lista);
            if c.iter().any(|c| c.salvo) {
                return Ok(c);
            }
        }
        // Plano B: a tabela salva no navegador.
        let v = self.nav()?.js(JS_CONTATOS)?;
        if let Some(erro) = v["erro"].as_str() {
            return Err(format!("Não consegui ler os contatos ({erro}). Tabelas: {}", v["tabelas"]));
        }
        let brutos = v["contatos"].as_array().ok_or("resposta inesperada do WhatsApp")?;
        Ok(montar_contatos(brutos))
    }

    fn enviar_lote(&mut self, lote: Lote) {
        let total = lote.destinos.len();
        let mut sorteio = Sorteio::novo();
        let mut enviados = 0;
        self.log(format!("Iniciando envio para {total} contato(s)..."));

        let com_imagem = lote.imagem.is_some();
        if let Some(img) = &lote.imagem {
            match self.carregar_imagem(img) {
                Ok(()) => self.log(format!(
                    "Imagem \"{}\" ({:.1} MB) pronta para enviar.",
                    img.nome,
                    img.bytes.len() as f64 / 1_048_576.0
                )),
                Err(e) => {
                    self.log(format!("ERRO: não consegui carregar a imagem no WhatsApp ({e}). Envio não iniciado."));
                    if e.contains("janela fechada") {
                        self.nav = None;
                    }
                    self.emitir(Evento::FimEnvio);
                    return;
                }
            }
        }

        for (i, d) in lote.destinos.iter().enumerate() {
            if self.parar.load(Ordering::Relaxed) {
                self.log("Envio interrompido.");
                break;
            }
            let rotulo = if d.nome.is_empty() { format!("+{}", d.numero) } else { d.nome.clone() };
            let texto = personalizar(&lote.mensagem, &d.nome);
            let mut r = self.enviar_um(d, &texto, com_imagem);
            // A página recarregou no meio do envio e perdeu a imagem: carrega de novo e tenta outra vez.
            if let (Err(Falha::SemImagem), Some(img)) = (&r, &lote.imagem) {
                r = match self.carregar_imagem(img) {
                    Ok(()) => self.enviar_um(d, &texto, com_imagem),
                    Err(e) => Err(Falha::Contato(format!("não consegui recarregar a imagem ({e})"))),
                };
            }
            if let Err(Falha::SemImagem) = r {
                r = Err(Falha::Contato("a imagem sumiu da página do WhatsApp".into()));
            }
            match r {
                Ok(()) => {
                    enviados += 1;
                    self.log(format!("[{}/{total}] Enviado: {rotulo}", i + 1));
                    self.emitir(Evento::Enviado { numero: d.numero.clone() });
                }
                Err(Falha::Contato(motivo)) => {
                    self.log(format!("[{}/{total}] NÃO enviado: {rotulo} — {motivo}", i + 1));
                    self.emitir(Evento::Falhou { numero: d.numero.clone(), motivo });
                }
                Err(Falha::SemImagem) => unreachable!("tratado acima"),
                Err(Falha::Geral(motivo)) => {
                    self.log(format!("Envio interrompido: {motivo}"));
                    self.emitir(Evento::Falhou { numero: d.numero.clone(), motivo: motivo.clone() });
                    if motivo.contains("janela fechada") {
                        self.nav = None;
                    }
                    break;
                }
            }
            self.emitir(Evento::Progresso { feitos: i + 1, total });

            if i + 1 < total {
                let pausa = sorteio.entre(lote.intervalo_min, lote.intervalo_max);
                self.log(format!("Aguardando {pausa:.0}s..."));
                if !esperar(pausa, &self.parar) {
                    self.log("Envio interrompido.");
                    break;
                }
            }
        }
        self.log(format!("Concluído: {enviados} de {total} mensagem(ns) enviada(s)."));
        self.emitir(Evento::FimEnvio);
    }

    /// Passa a imagem para a página do WhatsApp, em pedaços, e confere o tamanho no fim.
    fn carregar_imagem(&mut self, img: &Imagem) -> Result<(), String> {
        let nav = self.nav()?;
        nav.js(JS_IMAGEM_INICIO)?;
        for pedaco in img.bytes.chunks(PEDACO_IMAGEM) {
            let arg = serde_json::to_string(&base64(pedaco)).map_err(|e| e.to_string())?;
            let n = nav.js(&format!("{JS_IMAGEM_PARTE}({arg})"))?;
            if n.as_u64() != Some(pedaco.len() as u64) {
                return Err(format!("pedaço chegou com {n} bytes em vez de {}", pedaco.len()));
            }
        }
        let args = serde_json::to_string(&(&img.mime, &img.nome)).map_err(|e| e.to_string())?;
        let total = nav.js(&format!("{JS_IMAGEM_FIM}({})", &args[1..args.len() - 1]))?;
        if total.as_u64() != Some(img.bytes.len() as u64) {
            return Err(format!("chegaram {total} bytes de {}", img.bytes.len()));
        }
        Ok(())
    }

    /// Roda um script; erro de conexão interrompe, erro do script (página
    /// no meio de um recarregamento) vira `null` para a próxima tentativa.
    fn js_tolerante(&mut self, codigo: &str) -> Result<Value, Falha> {
        match self.nav().and_then(|n| n.js(codigo)) {
            Ok(v) => Ok(v),
            Err(e) if e.contains("janela fechada") => Err(Falha::Geral(e)),
            Err(_) => Ok(Value::Null),
        }
    }

    fn enviar_um(&mut self, d: &Destino, texto: &str, com_imagem: bool) -> Result<(), Falha> {
        let args = serde_json::to_string(&(&d.numero, &d.wid, texto, com_imagem)).unwrap_or_default();
        let args = &args[1..args.len() - 1]; // [a,b,c,d] -> a,b,c,d
        let r = self
            .nav()
            .and_then(|n| n.js(&format!("{JS_ENVIAR}({args})")))
            .map_err(|e| if e.contains("janela fechada") { Falha::Geral(e) } else { Falha::Contato(e) })?;
        if r["ok"].as_bool() == Some(true) {
            return Ok(());
        }
        if r["semImagem"].as_bool() == Some(true) {
            return Err(Falha::SemImagem);
        }
        if r.get("indisponivel").is_some() {
            if com_imagem {
                return Err(Falha::Geral(
                    "o WhatsApp Web mudou e o envio de imagem parou de funcionar; envie só texto por enquanto".into(),
                ));
            }
            // O WhatsApp Web mudou por dentro: usa o método antigo (abre a conversa pela tela).
            return self.enviar_um_pela_tela(&d.numero, texto);
        }
        Err(Falha::Contato(r["motivo"].as_str().unwrap_or("erro desconhecido").to_string()))
    }

    /// Método reserva: recarrega a página na conversa e aperta Enter.
    fn enviar_um_pela_tela(&mut self, numero: &str, texto: &str) -> Result<(), Falha> {
        let geral = Falha::Geral;
        let url = format!("{URL_WHATSAPP}send?phone={numero}&text={}", codificar_url(texto));
        self.nav().map_err(geral)?.navegar(&url).map_err(geral)?;
        sleep(Duration::from_millis(1500));

        // Espera a conversa abrir com o texto já escrito.
        let limite = Instant::now() + Duration::from_secs(45);
        loop {
            if self.parar.load(Ordering::Relaxed) {
                return Err(Falha::Geral("interrompido pelo usuário".into()));
            }
            let st = self.js_tolerante(JS_CAIXA)?;
            match st.as_str().unwrap_or("") {
                "pronto" => break,
                "invalido" => return Err(Falha::Contato("número sem WhatsApp ou inválido".into())),
                "qr" => return Err(Falha::Geral("o WhatsApp foi desconectado (precisa escanear o QR code)".into())),
                _ => {}
            }
            if Instant::now() > limite {
                return Err(Falha::Contato("a conversa não abriu a tempo (internet lenta?)".into()));
            }
            sleep(Duration::from_millis(500));
        }

        self.js_tolerante(JS_FOCAR)?;
        sleep(Duration::from_millis(400));
        self.nav().map_err(geral)?.enter().map_err(geral)?;

        // Confirma que a mensagem saiu (caixa de texto esvaziou).
        let limite = Instant::now() + Duration::from_secs(12);
        let mut clicou = false;
        let inicio = Instant::now();
        loop {
            sleep(Duration::from_millis(500));
            let n = self.js_tolerante(JS_TEXTO_NA_CAIXA)?;
            if n.as_i64() == Some(0) {
                // Pequena pausa para o WhatsApp registrar a mensagem antes de sair da página.
                sleep(Duration::from_millis(1500));
                return Ok(());
            }
            if !clicou && inicio.elapsed() > Duration::from_secs(3) {
                clicou = true;
                self.js_tolerante(JS_CLICAR_ENVIAR)?;
            }
            if Instant::now() > limite {
                return Err(Falha::Contato("a mensagem ficou escrita mas não foi enviada".into()));
            }
        }
    }
}

/// Transforma a tabela bruta do WhatsApp em contatos com número, sem repetidos.
fn montar_contatos(brutos: &[Value]) -> Vec<ContatoWa> {
    let txt = |v: &Value, k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let mut por_numero: HashMap<String, ContatoWa> = HashMap::new();
    for c in brutos {
        let Some(numero) = numero_do_id(&txt(c, "id")).or_else(|| numero_do_id(&txt(c, "tel"))) else {
            continue;
        };
        let nome_agenda = txt(c, "nome");
        let salvo = !nome_agenda.is_empty() || c["agenda"].as_bool() == Some(true);
        let nome = [nome_agenda, txt(c, "curto"), txt(c, "verificado"), txt(c, "push")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let id = txt(c, "id");
        let wid = if id.ends_with("@c.us") || id.ends_with("@lid") { id } else { String::new() };
        let novo = ContatoWa { nome, numero: numero.clone(), salvo, wid };
        match por_numero.get(&numero) {
            Some(atual) if atual.salvo && !novo.salvo => {}
            Some(atual) if atual.salvo == novo.salvo && !atual.nome.is_empty() => {}
            _ => {
                por_numero.insert(numero, novo);
            }
        }
    }
    por_numero.into_values().collect()
}

/// Dorme em pedaços pequenos para o "Parar" responder rápido. `false` se interrompido.
fn esperar(segundos: f32, parar: &AtomicBool) -> bool {
    let fim = Instant::now() + Duration::from_secs_f32(segundos.max(0.0));
    while Instant::now() < fim {
        if parar.load(Ordering::Relaxed) {
            return false;
        }
        sleep(Duration::from_millis(100));
    }
    !parar.load(Ordering::Relaxed)
}

/// Pseudoaleatório simples (xorshift) para variar o intervalo entre envios.
struct Sorteio(u64);
impl Sorteio {
    fn novo() -> Self {
        let s = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        Sorteio(s | 1)
    }
    fn entre(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        min + (max - min).max(0.0) * ((self.0 % 10_000) as f32 / 10_000.0)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn codifica_base64() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn monta_contatos_sem_grupos_e_sem_repetidos() {
        let brutos = vec![
            json!({"id": "5511999998888@c.us", "nome": "Maria Cliente", "push": "Mari"}),
            json!({"id": "5511999998888@c.us", "nome": "", "push": "Mari"}),
            json!({"id": "5521977776666@c.us", "nome": "", "push": "Zé da Padaria"}),
            json!({"id": "123456789@lid", "tel": "5531966665555@c.us", "nome": "João"}),
            json!({"id": "120363000@g.us", "nome": "Grupo"}),
            json!({"id": "status@broadcast"}),
        ];
        let mut c = montar_contatos(&brutos);
        c.sort_by(|a, b| a.numero.cmp(&b.numero));
        assert_eq!(
            c,
            vec![
                ContatoWa {
                    nome: "Maria Cliente".into(),
                    numero: "5511999998888".into(),
                    salvo: true,
                    wid: "5511999998888@c.us".into()
                },
                ContatoWa {
                    nome: "Zé da Padaria".into(),
                    numero: "5521977776666".into(),
                    salvo: false,
                    wid: "5521977776666@c.us".into()
                },
                ContatoWa { nome: "João".into(), numero: "5531966665555".into(), salvo: true, wid: "123456789@lid".into() },
            ]
        );
    }
}
