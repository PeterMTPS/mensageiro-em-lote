//! O que o app guarda entre usos: modelos de mensagem, listas de clientes,
//! histórico de envios e preferências. Fica em %LOCALAPPDATA%\MensageiroEmLote.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Modelo {
    pub nome: String,
    pub texto: String,
}

/// Grupo de contatos salvo pelo usuário (ex.: "Rota Norte", "Supermercados").
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lista {
    pub nome: String,
    pub numeros: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Falhou {
    pub numero: String,
    pub nome: String,
    pub motivo: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Campanha {
    pub data: String,
    pub mensagem: String,
    /// Nome do arquivo de imagem enviado junto (vazio se só texto).
    pub imagem: String,
    pub total: usize,
    pub enviados: usize,
    pub falhas: Vec<Falhou>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Dados {
    pub modelos: Vec<Modelo>,
    pub listas: Vec<Lista>,
    pub campanhas: Vec<Campanha>,
    /// número -> data/hora do último envio ("2026-12-02 14:30")
    pub ultimo_envio: BTreeMap<String, String>,
    /// Números adicionados à mão (que não estão nos contatos do WhatsApp).
    pub avulsos: BTreeMap<String, String>,
    pub mensagem: String,
    /// Caminho da imagem anexada à mensagem atual, se houver.
    pub imagem: Option<String>,
    pub intervalo_min: f32,
    pub intervalo_max: f32,
    /// Usuário marcou "não mostrar as instruções ao abrir".
    pub ocultar_ajuda: bool,
}

impl Default for Dados {
    fn default() -> Self {
        let m = |nome: &str, texto: &str| Modelo { nome: nome.into(), texto: texto.into() };
        Dados {
            modelos: vec![
                m(
                    "Novidades",
                    "Olá {primeiro_nome}, tudo bem? Chegaram novidades no catálogo e lembrei de você. Posso te mandar os detalhes?",
                ),
                m(
                    "Fechamento de pedidos",
                    "Bom dia {primeiro_nome}! Estou fechando os pedidos desta semana. Precisa repor alguma coisa?",
                ),
                m(
                    "Promoção",
                    "Oi {primeiro_nome}! Esta semana tenho condições especiais para clientes. Quer que eu te passe a tabela?",
                ),
            ],
            listas: Vec::new(),
            campanhas: Vec::new(),
            ultimo_envio: BTreeMap::new(),
            avulsos: BTreeMap::new(),
            mensagem: String::new(),
            imagem: None,
            intervalo_min: 4.0,
            intervalo_max: 8.0,
            ocultar_ajuda: false,
        }
    }
}

/// Pasta do app (pode ser trocada pela variável de ambiente MENSAGEIRO_DADOS).
pub fn pasta() -> PathBuf {
    if let Ok(p) = std::env::var("MENSAGEIRO_DADOS") {
        return PathBuf::from(p);
    }
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("MensageiroEmLote")
}

fn arquivo() -> PathBuf {
    pasta().join("dados.json")
}

impl Dados {
    /// Carrega os dados. Se o arquivo estiver corrompido, guarda uma cópia e começa do zero.
    pub fn carregar() -> (Dados, Option<String>) {
        let arq = arquivo();
        let Ok(texto) = std::fs::read_to_string(&arq) else {
            return (Dados::default(), None);
        };
        match serde_json::from_str::<Dados>(&texto) {
            Ok(mut d) => {
                // Versão anterior usava 15–30 s, que ficou lento demais.
                if d.intervalo_min == 15.0 && d.intervalo_max == 30.0 {
                    (d.intervalo_min, d.intervalo_max) = (4.0, 8.0);
                }
                (d, None)
            }
            Err(e) => {
                let copia = arq.with_extension(format!("corrompido-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
                let _ = std::fs::rename(&arq, &copia);
                let aviso = format!(
                    "Os dados salvos estavam com defeito ({e}). Uma cópia foi guardada em {} e o app começou do zero.",
                    copia.display()
                );
                (Dados::default(), Some(aviso))
            }
        }
    }

    pub fn salvar(&self) -> Result<(), String> {
        let arq = arquivo();
        std::fs::create_dir_all(pasta()).map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Grava num temporário e renomeia, para nunca deixar o arquivo pela metade.
        let tmp = arq.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &arq).map_err(|e| e.to_string())
    }
}

pub fn agora() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

/// "2026-12-02 14:30" -> "02/12/2026 14:30"
pub fn data_br(iso: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%d %H:%M")
        .map(|d| d.format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_else(|_| iso.to_string())
}

/// "2026-12-02 14:30" -> "02/12"
pub fn data_curta(iso: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(iso, "%Y-%m-%d %H:%M")
        .map(|d| d.format("%d/%m").to_string())
        .unwrap_or_else(|_| iso.to_string())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn json_antigo_ou_incompleto_carrega_com_padroes() {
        let d: Dados = serde_json::from_str(r#"{"mensagem": "oi"}"#).unwrap();
        assert_eq!(d.mensagem, "oi");
        assert_eq!(d.intervalo_min, 4.0);
        assert_eq!(d.modelos.len(), 3);
    }

    #[test]
    fn formata_datas() {
        assert_eq!(data_br("2026-12-02 14:30"), "02/12/2026 14:30");
        assert_eq!(data_curta("2026-12-02 14:30"), "02/12");
    }
}
