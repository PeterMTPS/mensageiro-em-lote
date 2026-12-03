//! Controle de uma janela do Chrome/Edge pelo Chrome DevTools Protocol (CDP).
//!
//! O app abre o navegador com um perfil próprio (para o login do WhatsApp Web
//! ficar salvo) e com a porta de depuração ligada só em 127.0.0.1.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

pub const URL_WHATSAPP: &str = "https://web.whatsapp.com/";

pub fn achar_navegador() -> Option<PathBuf> {
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    [
        format!(r"{}\Google\Chrome\Application\chrome.exe", var("ProgramFiles")),
        format!(r"{}\Google\Chrome\Application\chrome.exe", var("ProgramFiles(x86)")),
        format!(r"{}\Google\Chrome\Application\chrome.exe", var("LOCALAPPDATA")),
        format!(r"{}\Microsoft\Edge\Application\msedge.exe", var("ProgramFiles(x86)")),
        format!(r"{}\Microsoft\Edge\Application\msedge.exe", var("ProgramFiles")),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// GET simples em http://127.0.0.1:porta/caminho (só para a API JSON do DevTools).
fn http_get(porta: u16, caminho: &str) -> Result<String, String> {
    let mut s = TcpStream::connect(("127.0.0.1", porta)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    write!(s, "GET {caminho} HTTP/1.1\r\nHost: 127.0.0.1:{porta}\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    // O Chrome não fecha a conexão: lê o cabeçalho e depois exatamente Content-Length bytes.
    let mut resp: Vec<u8> = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let fim_cab = loop {
        let n = s.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("conexão encerrada".into());
        }
        resp.extend_from_slice(&buf[..n]);
        if let Some(p) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let cab = String::from_utf8_lossy(&resp[..fim_cab]).to_lowercase();
    let tamanho: Option<usize> = cab
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse().ok());
    while tamanho.is_some_and(|t| resp.len() - fim_cab < t) {
        let n = s.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        resp.extend_from_slice(&buf[..n]);
    }
    Ok(String::from_utf8_lossy(&resp[fim_cab..]).to_string())
}

fn ler_porta(perfil: &Path) -> Option<u16> {
    std::fs::read_to_string(perfil.join("DevToolsActivePort"))
        .ok()?
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

pub struct Navegador {
    ws: WebSocket<TcpStream>,
    proximo_id: u64,
}

impl Navegador {
    /// Conecta numa janela já aberta deste perfil ou abre uma nova.
    pub fn abrir(perfil: &Path) -> Result<Navegador, String> {
        if let Some(porta) = ler_porta(perfil) {
            if let Ok(n) = Self::conectar(porta) {
                return Ok(n);
            }
        }
        let exe = achar_navegador()
            .ok_or("Não encontrei o Google Chrome nem o Microsoft Edge neste computador.")?;
        std::fs::create_dir_all(perfil).map_err(|e| format!("Não consegui criar {}: {e}", perfil.display()))?;
        let _ = std::fs::remove_file(perfil.join("DevToolsActivePort"));
        Command::new(&exe)
            .arg(format!("--user-data-dir={}", perfil.display()))
            .arg("--remote-debugging-port=0")
            .arg("--no-first-run")
            // Continua funcionando mesmo com a janela minimizada ou atrás de outras.
            .arg("--disable-background-timer-throttling")
            .arg("--disable-backgrounding-occluded-windows")
            .arg("--disable-renderer-backgrounding")
            .arg("--no-default-browser-check")
            .arg("--window-size=1100,800")
            .arg(format!("--app={URL_WHATSAPP}"))
            .spawn()
            .map_err(|e| format!("Não consegui abrir {}: {e}", exe.display()))?;

        let limite = Instant::now() + Duration::from_secs(30);
        let mut ultimo_erro = String::from("o navegador não respondeu");
        while Instant::now() < limite {
            sleep(Duration::from_millis(500));
            if let Some(porta) = ler_porta(perfil) {
                match Self::conectar(porta) {
                    Ok(n) => return Ok(n),
                    Err(e) => ultimo_erro = e,
                }
            }
        }
        Err(format!("Não consegui me conectar à janela do WhatsApp: {ultimo_erro}"))
    }

    fn conectar(porta: u16) -> Result<Navegador, String> {
        let lista: Value = serde_json::from_str(&http_get(porta, "/json/list")?).map_err(|e| e.to_string())?;
        let paginas: Vec<&Value> = lista
            .as_array()
            .map(|a| a.iter().filter(|t| t["type"] == "page").collect())
            .unwrap_or_default();
        let alvo = paginas
            .iter()
            .find(|t| t["url"].as_str().unwrap_or("").contains("web.whatsapp.com"))
            .or(paginas.first())
            .ok_or("nenhuma aba aberta")?;
        let url_ws = alvo["webSocketDebuggerUrl"].as_str().ok_or("aba sem endereço de depuração")?;

        let stream = TcpStream::connect(("127.0.0.1", porta)).map_err(|e| e.to_string())?;
        // Envio de imagem pode levar mais de um minuto (upload); o script tem seus próprios prazos.
        stream.set_read_timeout(Some(Duration::from_secs(240))).ok();
        let (ws, _) = tungstenite::client(url_ws, stream).map_err(|e| e.to_string())?;
        let mut n = Navegador { ws, proximo_id: 1 };
        if !alvo["url"].as_str().unwrap_or("").contains("web.whatsapp.com") {
            n.navegar(URL_WHATSAPP)?;
        }
        Ok(n)
    }

    /// Chama um método CDP e devolve o campo `result`.
    pub fn chamar(&mut self, metodo: &str, params: Value) -> Result<Value, String> {
        let id = self.proximo_id;
        self.proximo_id += 1;
        let msg = json!({ "id": id, "method": metodo, "params": params }).to_string();
        self.ws.send(Message::text(msg)).map_err(|e| format!("janela fechada ({e})"))?;
        loop {
            let m = self.ws.read().map_err(|e| format!("janela fechada ({e})"))?;
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(t.as_str()).map_err(|e| e.to_string())?;
            if v["id"].as_u64() != Some(id) {
                continue; // evento ou resposta antiga
            }
            if let Some(e) = v.get("error") {
                return Err(format!("{metodo}: {}", e["message"].as_str().unwrap_or("erro")));
            }
            return Ok(v["result"].clone());
        }
    }

    /// Executa JavaScript na página (espera Promises) e devolve o valor.
    pub fn js(&mut self, codigo: &str) -> Result<Value, String> {
        let r = self.chamar(
            "Runtime.evaluate",
            json!({ "expression": codigo, "returnByValue": true, "awaitPromise": true }),
        )?;
        if let Some(ex) = r.get("exceptionDetails") {
            let txt = ex["exception"]["description"].as_str().or(ex["text"].as_str()).unwrap_or("erro");
            return Err(format!("erro no script: {txt}"));
        }
        Ok(r["result"]["value"].clone())
    }

    pub fn navegar(&mut self, url: &str) -> Result<(), String> {
        self.chamar("Page.navigate", json!({ "url": url })).map(|_| ())
    }

    /// Aperta Enter dentro da página (não depende de a janela estar na frente).
    pub fn enter(&mut self) -> Result<(), String> {
        for tipo in ["keyDown", "keyUp"] {
            let mut p = json!({
                "type": tipo, "key": "Enter", "code": "Enter",
                "windowsVirtualKeyCode": 13, "nativeVirtualKeyCode": 13,
            });
            if tipo == "keyDown" {
                p["text"] = json!("\r");
            }
            self.chamar("Input.dispatchKeyEvent", p)?;
        }
        Ok(())
    }

    /// Traz a janela para a frente (ex.: para escanear o QR code).
    pub fn mostrar(&mut self) {
        let _ = self.chamar("Page.bringToFront", json!({}));
    }
}
