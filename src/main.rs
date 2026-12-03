// Sem janela de console na versão release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod contatos;
mod dados;
mod navegador;
mod whatsapp;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use contatos::{chave_busca, formatar_numero, normalizar_numero, personalizar};
use dados::{Campanha, Dados, Falhou, Lista, Modelo, agora, data_br, data_curta};
use whatsapp::{Comando, ContatoWa, Destino, Estado, Evento, Imagem, Lote};

const TITULO: &str = "Mensageiro em Lote";
/// O WhatsApp aceita imagens de até 16 MB.
const LIMITE_IMAGEM: u64 = 16 * 1024 * 1024;

/// Tipo (MIME) da imagem pela extensão; `None` se não for aceita.
fn tipo_imagem(p: &Path) -> Option<&'static str> {
    match p.extension()?.to_str()?.to_lowercase().as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}
const VERDE: Color32 = Color32::from_rgb(37, 180, 100);
const LARANJA: Color32 = Color32::from_rgb(230, 150, 30);
const VERMELHO: Color32 = Color32::from_rgb(220, 70, 70);

fn main() -> eframe::Result<()> {
    let opcoes = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITULO)
            .with_inner_size([1150.0, 760.0])
            .with_min_inner_size([850.0, 560.0])
            .with_maximized(true),
        ..Default::default()
    };
    eframe::run_native(TITULO, opcoes, Box::new(|cc| Ok(Box::new(App::novo(&cc.egui_ctx)))))
}

#[derive(Clone, PartialEq)]
enum Filtro {
    Salvos,
    Todos,
    Marcados,
    Lista(String),
}

#[derive(PartialEq)]
enum Aba {
    Enviar,
    Historico,
}

struct App {
    dados: Dados,
    sujo: bool,
    ultimo_salvamento: Instant,
    aviso: Option<String>,

    tx: Sender<Comando>,
    rx: Receiver<Evento>,
    parar: Arc<AtomicBool>,
    estado: Estado,

    contatos_wa: Vec<ContatoWa>,
    /// Contatos do WhatsApp + números avulsos, já ordenados.
    todos: Vec<ContatoWa>,
    carregando_contatos: bool,
    erro_contatos: Option<String>,
    selecionados: HashSet<String>,

    busca: String,
    filtro: Filtro,
    novo_avulso: String,
    nome_avulso: String,
    erro_avulso: String,
    nome_nova_lista: Option<String>,
    modelo_atual: Option<usize>,
    nome_novo_modelo: Option<String>,

    aba: Aba,
    mostrar_ajuda: bool,
    /// Quadros desde que a ajuda abriu (para começar a rolagem no topo).
    ajuda_quadros: u8,
    confirmando: bool,
    enviando: bool,
    campanha: Option<Campanha>,
    progresso: (usize, usize),
    log: Vec<String>,
}

impl App {
    fn novo(ctx: &egui::Context) -> Self {
        egui_extras::install_image_loaders(ctx);
        let (dados, aviso) = Dados::carregar();
        let parar = Arc::new(AtomicBool::new(false));
        let c = ctx.clone();
        let (tx, rx) = whatsapp::iniciar(dados::pasta().join("navegador"), parar.clone(), move || c.request_repaint());
        let mostrar_ajuda = !dados.ocultar_ajuda;
        let mut app = App {
            mostrar_ajuda,
            ajuda_quadros: 0,
            dados,
            sujo: false,
            ultimo_salvamento: Instant::now(),
            aviso,
            tx,
            rx,
            parar,
            estado: Estado::Abrindo,
            contatos_wa: Vec::new(),
            todos: Vec::new(),
            carregando_contatos: true,
            erro_contatos: None,
            selecionados: HashSet::new(),
            busca: String::new(),
            filtro: Filtro::Salvos,
            novo_avulso: String::new(),
            nome_avulso: String::new(),
            erro_avulso: String::new(),
            nome_nova_lista: None,
            modelo_atual: None,
            nome_novo_modelo: None,
            aba: Aba::Enviar,
            confirmando: false,
            enviando: false,
            campanha: None,
            progresso: (0, 0),
            log: Vec::new(),
        };
        app.reconstruir_lista();
        app
    }

    fn reconstruir_lista(&mut self) {
        let mut todos = self.contatos_wa.clone();
        let existentes: HashSet<String> = todos.iter().map(|c| c.numero.clone()).collect();
        for (numero, nome) in &self.dados.avulsos {
            if !existentes.contains(numero) {
                todos.push(ContatoWa { nome: nome.clone(), numero: numero.clone(), salvo: true, wid: String::new() });
            }
        }
        // Salvos com nome primeiro, em ordem alfabética; depois os sem nome.
        todos.sort_by_cached_key(|c| (!c.salvo, c.nome.is_empty(), chave_busca(&c.nome), c.numero.clone()));
        self.todos = todos;
    }

    fn nome_de(&self, numero: &str) -> String {
        self.todos.iter().find(|c| c.numero == numero).map(|c| c.nome.clone()).unwrap_or_default()
    }

    fn visiveis(&self) -> Vec<usize> {
        let busca = chave_busca(self.busca.trim());
        let busca_digitos: String = busca.chars().filter(|c| c.is_ascii_digit()).collect();
        let lista: Option<HashSet<&str>> = match &self.filtro {
            Filtro::Lista(n) => self
                .dados
                .listas
                .iter()
                .find(|l| &l.nome == n)
                .map(|l| l.numeros.iter().map(String::as_str).collect()),
            _ => None,
        };
        self.todos
            .iter()
            .enumerate()
            .filter(|(_, c)| match &self.filtro {
                Filtro::Salvos => c.salvo,
                Filtro::Todos => true,
                Filtro::Marcados => self.selecionados.contains(&c.numero),
                Filtro::Lista(_) => lista.as_ref().is_some_and(|l| l.contains(c.numero.as_str())),
            })
            .filter(|(_, c)| {
                busca.is_empty()
                    || chave_busca(&c.nome).contains(&busca)
                    || (busca_digitos.len() >= 3 && c.numero.contains(&busca_digitos))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn receber_eventos(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Evento::Estado(e) => {
                    if e == Estado::Abrindo {
                        self.carregando_contatos = true;
                    }
                    self.estado = e;
                }
                Evento::Contatos(r) => {
                    self.carregando_contatos = false;
                    match r {
                        Ok(c) => {
                            self.erro_contatos = None;
                            self.contatos_wa = c;
                            self.reconstruir_lista();
                        }
                        Err(e) => self.erro_contatos = Some(e),
                    }
                }
                Evento::Log(m) => self.log.push(m),
                Evento::Enviado { numero } => {
                    self.dados.ultimo_envio.insert(numero.clone(), agora());
                    self.selecionados.remove(&numero);
                    if let Some(c) = self.campanha.as_mut() {
                        c.enviados += 1;
                    }
                    self.sujo = true;
                }
                Evento::Falhou { numero, motivo } => {
                    let nome = self.nome_de(&numero);
                    if let Some(c) = self.campanha.as_mut() {
                        c.falhas.push(Falhou { numero, nome, motivo });
                    }
                }
                Evento::Progresso { feitos, total } => self.progresso = (feitos, total),
                Evento::FimEnvio => {
                    self.enviando = false;
                    if let Some(c) = self.campanha.take() {
                        if c.enviados > 0 || !c.falhas.is_empty() {
                            self.dados.campanhas.insert(0, c);
                            self.sujo = true;
                        }
                    }
                    if !self.selecionados.is_empty() {
                        self.log.push(format!(
                            "{} contato(s) que não receberam continuam marcados, para tentar de novo.",
                            self.selecionados.len()
                        ));
                    }
                }
            }
        }
    }

    /// Caminho da imagem anexada, se existir e for de um tipo aceito.
    fn imagem_atual(&self) -> Option<PathBuf> {
        let p = PathBuf::from(self.dados.imagem.as_ref()?);
        (p.is_file() && tipo_imagem(&p).is_some()).then_some(p)
    }

    fn escolher_imagem(&mut self) {
        let Some(p) = rfd::FileDialog::new()
            .set_title("Escolha a imagem para enviar")
            .add_filter("Imagens (JPG, PNG, WEBP)", &["jpg", "jpeg", "png", "webp"])
            .pick_file()
        else {
            return;
        };
        let tamanho = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        if tamanho > LIMITE_IMAGEM {
            self.aviso = Some(format!(
                "A imagem tem {:.1} MB. O limite é {} MB; diminua a imagem e tente de novo.",
                tamanho as f64 / 1_048_576.0,
                LIMITE_IMAGEM / 1_048_576
            ));
            return;
        }
        if tipo_imagem(&p).is_none() {
            self.aviso = Some("Tipo de arquivo não aceito. Use JPG, PNG ou WEBP.".into());
            return;
        }
        self.dados.imagem = Some(p.display().to_string());
        self.sujo = true;
    }

    fn iniciar_envio(&mut self) {
        let imagem = match self.imagem_atual() {
            Some(p) => match std::fs::read(&p) {
                Ok(bytes) => Some(Imagem {
                    bytes,
                    mime: tipo_imagem(&p).unwrap_or("image/jpeg").to_string(),
                    nome: p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or("imagem.jpg".into()),
                }),
                Err(e) => {
                    self.aviso = Some(format!("Não consegui ler a imagem: {e}"));
                    return;
                }
            },
            None => None,
        };
        let destinos: Vec<Destino> = self
            .todos
            .iter()
            .filter(|c| self.selecionados.contains(&c.numero))
            .map(|c| Destino {
                numero: c.numero.clone(),
                nome: if c.salvo { c.nome.clone() } else { String::new() },
                wid: c.wid.clone(),
            })
            .collect();
        self.campanha = Some(Campanha {
            data: agora(),
            mensagem: self.dados.mensagem.clone(),
            imagem: imagem.as_ref().map(|i| i.nome.clone()).unwrap_or_default(),
            total: destinos.len(),
            enviados: 0,
            falhas: Vec::new(),
        });
        self.progresso = (0, destinos.len());
        self.log.clear();
        self.parar.store(false, Ordering::Relaxed);
        self.enviando = true;
        let lote = Lote {
            destinos,
            mensagem: self.dados.mensagem.clone(),
            imagem,
            intervalo_min: self.dados.intervalo_min.min(self.dados.intervalo_max),
            intervalo_max: self.dados.intervalo_max.max(self.dados.intervalo_min),
        };
        let _ = self.tx.send(Comando::Enviar(lote));
    }

    fn salvar_se_preciso(&mut self) {
        if self.sujo && self.ultimo_salvamento.elapsed() > Duration::from_secs(1) {
            match self.dados.salvar() {
                Ok(()) => self.sujo = false,
                Err(e) => self.aviso = Some(format!("Não consegui salvar os dados: {e}")),
            }
            self.ultimo_salvamento = Instant::now();
        }
    }

    // ------------------------------------------------------------------ topo

    fn barra_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(TITULO);
            ui.separator();
            let (cor, texto) = match &self.estado {
                Estado::Abrindo => (LARANJA, "Abrindo o WhatsApp Web...".to_string()),
                Estado::Qr => (
                    LARANJA,
                    "Conecte seu WhatsApp: escaneie o QR code na janela que abriu (no celular: WhatsApp > Aparelhos conectados > Conectar um aparelho).".to_string(),
                ),
                Estado::Carregando => (LARANJA, "Carregando suas conversas...".to_string()),
                Estado::Conectado if self.carregando_contatos => (LARANJA, "Conectado. Lendo seus contatos...".to_string()),
                Estado::Conectado => (VERDE, format!("WhatsApp conectado — {} contatos", self.todos.len())),
                Estado::Fechado(m) => (VERMELHO, m.clone()),
            };
            let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, cor);
            ui.add(egui::Label::new(texto).wrap());
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.aba, Aba::Enviar, RichText::new("Enviar mensagens").size(15.0));
            ui.selectable_value(&mut self.aba, Aba::Historico, RichText::new("Histórico de envios").size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(RichText::new("Como usar").strong()).clicked() {
                    self.mostrar_ajuda = true;
                }
                match self.estado {
                    Estado::Fechado(_) => {
                        if ui.button("Abrir WhatsApp").clicked() {
                            let _ = self.tx.send(Comando::MostrarJanela);
                        }
                    }
                    _ => {
                        if ui.button("Mostrar janela do WhatsApp").clicked() {
                            let _ = self.tx.send(Comando::MostrarJanela);
                        }
                    }
                }
                let pode = self.estado == Estado::Conectado && !self.enviando && !self.carregando_contatos;
                if ui.add_enabled(pode, egui::Button::new("Atualizar contatos")).clicked() {
                    self.carregando_contatos = true;
                    let _ = self.tx.send(Comando::CarregarContatos);
                }
            });
        });
        if let Some(a) = self.aviso.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(VERMELHO, a);
                if ui.small_button("ok").clicked() {
                    self.aviso = None;
                }
            });
        }
        ui.add_space(2.0);
    }

    // ------------------------------------------------------------- contatos

    fn painel_contatos(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading("1. Escolha os contatos");
        ui.add(
            egui::TextEdit::singleline(&mut self.busca)
                .hint_text("Buscar por nome ou número...")
                .desired_width(f32::INFINITY),
        );

        ui.horizontal(|ui| {
            ui.label("Mostrar:");
            let texto_filtro = match &self.filtro {
                Filtro::Salvos => "Contatos salvos".to_string(),
                Filtro::Todos => "Todos (inclui não salvos)".to_string(),
                Filtro::Marcados => format!("Só os marcados ({})", self.selecionados.len()),
                Filtro::Lista(n) => format!("Lista: {n}"),
            };
            egui::ComboBox::from_id_salt("filtro").selected_text(texto_filtro).width(230.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.filtro, Filtro::Salvos, "Contatos salvos");
                ui.selectable_value(&mut self.filtro, Filtro::Todos, "Todos (inclui não salvos)");
                ui.selectable_value(&mut self.filtro, Filtro::Marcados, format!("Só os marcados ({})", self.selecionados.len()));
                if !self.dados.listas.is_empty() {
                    ui.separator();
                    for l in &self.dados.listas {
                        ui.selectable_value(
                            &mut self.filtro,
                            Filtro::Lista(l.nome.clone()),
                            format!("Lista: {} ({})", l.nome, l.numeros.len()),
                        );
                    }
                }
            });
        });

        let visiveis = self.visiveis();
        ui.horizontal(|ui| {
            if ui.button(format!("Marcar todos ({})", visiveis.len())).clicked() {
                for &i in &visiveis {
                    self.selecionados.insert(self.todos[i].numero.clone());
                }
            }
            if ui.button("Desmarcar todos").clicked() {
                self.selecionados.clear();
            }
            ui.label(RichText::new(format!("{} marcado(s)", self.selecionados.len())).strong());
        });

        self.barra_listas(ui);
        ui.separator();

        // Rodapé fixo: adicionar número avulso.
        egui::Panel::bottom("avulso").show(ui, |ui| {
            ui.add_space(4.0);
            ui.label("Adicionar número que não está nos contatos:");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.nome_avulso).hint_text("Nome").desired_width(130.0));
                ui.add(egui::TextEdit::singleline(&mut self.novo_avulso).hint_text("(11) 99999-8888").desired_width(130.0));
                if ui.button("Adicionar").clicked() {
                    match normalizar_numero(&self.novo_avulso) {
                        Some(n) => {
                            self.dados.avulsos.insert(n.clone(), self.nome_avulso.trim().to_string());
                            self.selecionados.insert(n);
                            self.novo_avulso.clear();
                            self.nome_avulso.clear();
                            self.erro_avulso.clear();
                            self.sujo = true;
                            self.reconstruir_lista();
                        }
                        None => self.erro_avulso = "Número inválido.".into(),
                    }
                }
            });
            if !self.erro_avulso.is_empty() {
                ui.colored_label(VERMELHO, &self.erro_avulso);
            }
        });

        if let Some(e) = &self.erro_contatos {
            ui.colored_label(VERMELHO, e);
        }
        if self.todos.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(match self.estado {
                    Estado::Conectado if self.carregando_contatos => "Lendo seus contatos do WhatsApp...",
                    Estado::Conectado => "Nenhum contato encontrado.",
                    _ => "Seus contatos aparecem aqui assim que o WhatsApp conectar.",
                });
            });
            return;
        }
        if visiveis.is_empty() {
            ui.label("Nenhum contato com esse filtro.");
        }

        let altura = ui.spacing().interact_size.y.max(20.0) + 2.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, altura, visiveis.len(), |ui, faixa| {
            for &i in &visiveis[faixa] {
                let c = &self.todos[i];
                let mut marcado = self.selecionados.contains(&c.numero);
                let nome = if c.nome.is_empty() { formatar_numero(&c.numero) } else { c.nome.clone() };
                let nome = if c.salvo { RichText::new(nome) } else { RichText::new(format!("~ {nome}")).italics() };
                let mut detalhe = if c.nome.is_empty() { String::new() } else { formatar_numero(&c.numero) };
                if let Some(d) = self.dados.ultimo_envio.get(&c.numero) {
                    detalhe.push_str(&format!("   enviado {}", data_curta(d)));
                }
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut marcado, nome).changed() {
                        if marcado {
                            self.selecionados.insert(c.numero.clone());
                        } else {
                            self.selecionados.remove(&c.numero);
                        }
                    }
                    ui.label(RichText::new(detalhe).weak().small());
                });
            }
        });
    }

    fn barra_listas(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if let Some(nome) = self.nome_nova_lista.as_mut() {
                ui.label("Nome da lista:");
                let r = ui.add(egui::TextEdit::singleline(nome).hint_text("ex.: Rota Norte").desired_width(140.0));
                let ok = ui.button("Salvar").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if ok && !nome.trim().is_empty() {
                    let nome = nome.trim().to_string();
                    let mut numeros: Vec<String> = self.selecionados.iter().cloned().collect();
                    numeros.sort();
                    self.dados.listas.retain(|l| l.nome != nome);
                    self.dados.listas.push(Lista { nome: nome.clone(), numeros });
                    self.dados.listas.sort_by_key(|l| chave_busca(&l.nome));
                    self.filtro = Filtro::Lista(nome);
                    self.nome_nova_lista = None;
                    self.sujo = true;
                } else if ui.button("Cancelar").clicked() {
                    self.nome_nova_lista = None;
                }
                return;
            }
            if ui
                .add_enabled(!self.selecionados.is_empty(), egui::Button::new("Salvar marcados como lista"))
                .on_hover_text("Guarda este grupo de clientes para marcar todos de uma vez da próxima vez.")
                .clicked()
            {
                self.nome_nova_lista = Some(String::new());
            }
            if let Filtro::Lista(nome) = self.filtro.clone() {
                if ui.button("Excluir esta lista").clicked() {
                    self.dados.listas.retain(|l| l.nome != nome);
                    self.filtro = Filtro::Salvos;
                    self.sujo = true;
                }
            }
        });
    }

    // ------------------------------------------------------------- mensagem

    fn painel_mensagem(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading("2. Escreva a mensagem");
        self.barra_modelos(ui);

        ui.horizontal(|ui| {
            ui.label("Inserir:");
            for (rotulo, var) in [("Nome do contato", "{nome}"), ("Primeiro nome", "{primeiro_nome}")] {
                if ui.button(rotulo).on_hover_text(format!("Adiciona {var} na mensagem")).clicked() {
                    if !self.dados.mensagem.is_empty() && !self.dados.mensagem.ends_with([' ', '\n']) {
                        self.dados.mensagem.push(' ');
                    }
                    self.dados.mensagem.push_str(var);
                    self.sujo = true;
                }
            }
        });
        egui::ScrollArea::vertical().id_salt("msg").max_height(190.0).show(ui, |ui| {
            let r = ui.add(
                egui::TextEdit::multiline(&mut self.dados.mensagem)
                    .hint_text("Escreva aqui. Ex.: Olá {primeiro_nome}, tudo bem?")
                    .desired_rows(8)
                    .desired_width(f32::INFINITY),
            );
            if r.changed() {
                self.sujo = true;
            }
        });

        // ---------- Imagem anexada ----------
        let imagem = self.imagem_atual();
        ui.horizontal_wrapped(|ui| {
            ui.label("Imagem:");
            let texto_botao = if imagem.is_some() { "Trocar imagem..." } else { "Anexar imagem..." };
            if ui
                .button(texto_botao)
                .on_hover_text("Foto, tabela de preços, promoção... O texto acima vai como legenda.")
                .clicked()
            {
                self.escolher_imagem();
            }
            match (&imagem, &self.dados.imagem) {
                (Some(p), _) => {
                    let nome = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let mb = std::fs::metadata(p).map(|m| m.len() as f64 / 1_048_576.0).unwrap_or(0.0);
                    ui.label(RichText::new(format!("{nome} ({mb:.1} MB)")).strong());
                    if ui.button("Remover").clicked() {
                        self.dados.imagem = None;
                        self.sujo = true;
                    }
                }
                (None, Some(caminho)) => {
                    ui.colored_label(VERMELHO, format!("Imagem não encontrada: {caminho}"));
                    if ui.button("Remover").clicked() {
                        self.dados.imagem = None;
                        self.sujo = true;
                    }
                }
                (None, None) => {
                    ui.label(RichText::new("nenhuma (opcional)").weak());
                }
            }
        });
        let imagem = self.imagem_atual();

        let exemplo = self
            .todos
            .iter()
            .find(|c| self.selecionados.contains(&c.numero))
            .map(|c| (if c.salvo { c.nome.clone() } else { String::new() }, formatar_numero(&c.numero)));
        if let Some((nome, num)) = exemplo {
            if !self.dados.mensagem.trim().is_empty() || imagem.is_some() {
                ui.add_space(4.0);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let quem = if nome.is_empty() { num } else { nome.clone() };
                    ui.label(RichText::new(format!("Prévia para {quem}:")).weak());
                    if let Some(p) = &imagem {
                        ui.add(
                            egui::Image::new(format!("file://{}", p.display()))
                                .max_height(150.0)
                                .max_width(260.0)
                                .corner_radius(6.0),
                        );
                    }
                    let texto = personalizar(&self.dados.mensagem, &nome);
                    if !texto.trim().is_empty() {
                        ui.label(texto);
                    }
                });
            }
        }

        ui.add_space(6.0);
        egui::CollapsingHeader::new("Intervalo entre mensagens").id_salt("intervalo").show(ui, |ui| {
            let a = ui.add(egui::Slider::new(&mut self.dados.intervalo_min, 1.0..=60.0).text("segundos (mínimo)"));
            let b = ui.add(egui::Slider::new(&mut self.dados.intervalo_max, 1.0..=120.0).text("segundos (máximo)"));
            if a.changed() || b.changed() {
                self.sujo = true;
            }
            ui.label(
                RichText::new(
                    "Quanto menor a pausa, mais rápido — e maior o risco de o WhatsApp bloquear o número. \
                     Abaixo de 3 s só para poucos contatos que já conversam com você.",
                )
                .weak(),
            );
        });

        ui.add_space(8.0);
        ui.heading("3. Envie");
        ui.horizontal(|ui| {
            let n = self.selecionados.len();
            let tem_conteudo = !self.dados.mensagem.trim().is_empty() || self.imagem_atual().is_some();
            let pode = self.estado == Estado::Conectado && !self.enviando && n > 0 && tem_conteudo;
            let botao = egui::Button::new(RichText::new(format!("Enviar para {n} contato(s)")).size(16.0).strong())
                .min_size(egui::vec2(220.0, 34.0));
            let r = ui.add_enabled(pode, botao);
            if r.clicked() {
                self.confirmando = true;
            }
            if !pode && !self.enviando {
                let motivo = if self.estado != Estado::Conectado {
                    "Conecte o WhatsApp primeiro."
                } else if n == 0 {
                    "Marque pelo menos um contato."
                } else {
                    "Escreva a mensagem ou anexe uma imagem."
                };
                ui.label(RichText::new(motivo).weak());
            }
            if self.enviando && ui.add(egui::Button::new("Parar").min_size(egui::vec2(80.0, 34.0))).clicked() {
                self.parar.store(true, Ordering::Relaxed);
            }
        });
        let (feitos, total) = self.progresso;
        if self.enviando || total > 0 {
            let enviados = self.campanha.as_ref().map(|c| c.enviados);
            let texto = match enviados {
                Some(e) => format!("{feitos} de {total} — {e} enviada(s)"),
                None => format!("{feitos} de {total}"),
            };
            ui.add(egui::ProgressBar::new(if total > 0 { feitos as f32 / total as f32 } else { 0.0 }).text(texto));
        }
        if self.enviando {
            ui.label(
                RichText::new(
                    "Pode usar o WhatsApp normalmente enquanto envia (nesta janela, no celular ou no app). \
                     Só não feche a janela do WhatsApp que o app abriu.",
                )
                .color(LARANJA),
            );
        }

        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("log").stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
            for linha in &self.log {
                let cor = if linha.contains("NÃO enviado") || linha.contains("interrompido") {
                    Some(VERMELHO)
                } else {
                    None
                };
                match cor {
                    Some(c) => ui.colored_label(c, linha),
                    None => ui.label(linha),
                };
            }
        });
    }

    fn barra_modelos(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Modelo:");
            let atual = self.modelo_atual.and_then(|i| self.dados.modelos.get(i)).map(|m| m.nome.clone());
            egui::ComboBox::from_id_salt("modelo")
                .selected_text(atual.unwrap_or_else(|| "escolher...".into()))
                .width(200.0)
                .show_ui(ui, |ui| {
                    for (i, m) in self.dados.modelos.iter().enumerate() {
                        if ui.selectable_label(self.modelo_atual == Some(i), &m.nome).clicked() {
                            self.modelo_atual = Some(i);
                            self.dados.mensagem = m.texto.clone();
                            self.sujo = true;
                        }
                    }
                });

            if let Some(nome) = self.nome_novo_modelo.as_mut() {
                let r = ui.add(egui::TextEdit::singleline(nome).hint_text("Nome do modelo").desired_width(140.0));
                let ok = ui.button("Salvar").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if ok && !nome.trim().is_empty() {
                    let nome = nome.trim().to_string();
                    self.dados.modelos.retain(|m| m.nome != nome);
                    self.dados.modelos.push(Modelo { nome, texto: self.dados.mensagem.clone() });
                    self.modelo_atual = Some(self.dados.modelos.len() - 1);
                    self.nome_novo_modelo = None;
                    self.sujo = true;
                } else if ui.button("Cancelar").clicked() {
                    self.nome_novo_modelo = None;
                }
                return;
            }
            if ui
                .add_enabled(!self.dados.mensagem.trim().is_empty(), egui::Button::new("Salvar como modelo"))
                .clicked()
            {
                self.nome_novo_modelo = Some(String::new());
            }
            if let Some(i) = self.modelo_atual {
                if i < self.dados.modelos.len() {
                    if self.dados.modelos[i].texto != self.dados.mensagem && ui.button("Atualizar modelo").clicked() {
                        self.dados.modelos[i].texto = self.dados.mensagem.clone();
                        self.sujo = true;
                    }
                    if ui.button("Excluir modelo").clicked() {
                        self.dados.modelos.remove(i);
                        self.modelo_atual = None;
                        self.sujo = true;
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------ histórico

    fn painel_historico(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.heading("Histórico de envios");
        if self.dados.campanhas.is_empty() {
            ui.label("Nenhum envio ainda.");
            return;
        }
        let mut remarcar: Option<Vec<String>> = None;
        let mut reutilizar: Option<String> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (i, c) in self.dados.campanhas.iter().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(data_br(&c.data)).strong());
                        let cor = if c.falhas.is_empty() { VERDE } else { LARANJA };
                        ui.colored_label(cor, format!("{} de {} enviada(s)", c.enviados, c.total));
                    });
                    let resumo: String = c.mensagem.chars().take(120).collect();
                    if !c.imagem.is_empty() {
                        ui.label(format!("Com imagem: {}", c.imagem));
                    }
                    ui.label(RichText::new(if c.mensagem.chars().count() > 120 { format!("{resumo}...") } else { resumo }).weak());
                    ui.horizontal(|ui| {
                        if ui.button("Usar esta mensagem").clicked() {
                            reutilizar = Some(c.mensagem.clone());
                        }
                        if !c.falhas.is_empty()
                            && ui.button(format!("Marcar os {} que não receberam", c.falhas.len())).clicked()
                        {
                            remarcar = Some(c.falhas.iter().map(|f| f.numero.clone()).collect());
                        }
                    });
                    if !c.falhas.is_empty() {
                        egui::CollapsingHeader::new("Quem não recebeu").id_salt(("falhas", i)).show(ui, |ui| {
                            for f in &c.falhas {
                                let quem = if f.nome.is_empty() { formatar_numero(&f.numero) } else { f.nome.clone() };
                                ui.label(format!("{quem} — {}", f.motivo));
                            }
                        });
                    }
                });
                ui.add_space(4.0);
            }
        });
        if let Some(nums) = remarcar {
            self.selecionados = nums.into_iter().collect();
            self.filtro = Filtro::Marcados;
            self.aba = Aba::Enviar;
        }
        if let Some(m) = reutilizar {
            self.dados.mensagem = m;
            self.modelo_atual = None;
            self.sujo = true;
            self.aba = Aba::Enviar;
        }
    }

    fn janela_ajuda(&mut self, ctx: &egui::Context) {
        let titulo = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(8.0);
            ui.label(RichText::new(t).size(16.0).strong());
        };
        let item = |ui: &mut egui::Ui, t: &str| {
            ui.horizontal_wrapped(|ui| {
                ui.label("•");
                ui.label(t);
            });
        };
        let mut fechar = false;
        let tela = ctx.content_rect();
        let altura_texto = (tela.height() - 290.0).clamp(180.0, 440.0);
        // Modal: escurece o app atrás e só fecha pelo botão "Li e entendi".
        egui::Modal::new(egui::Id::unique("ajuda"))
            .backdrop_color(Color32::from_black_alpha(180))
            .show(ctx, |ui| {
                ui.set_width(640.0_f32.min(tela.width() - 60.0));
                ui.vertical_centered(|ui| ui.heading("Como usar o Mensageiro em Lote"));
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(VERMELHO.gamma_multiply(0.18))
                    .stroke(egui::Stroke::new(1.5, VERMELHO))
                    .corner_radius(6.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("IMPORTANTE: LEIA ANTES DE USAR").size(20.0).strong().color(VERMELHO));
                            ui.label("Estas instruções evitam erros e o bloqueio do seu número no WhatsApp.");
                        });
                    });

                let mut rolagem = egui::ScrollArea::vertical()
                    .id_salt("texto_ajuda")
                    .min_scrolled_height(altura_texto)
                    .max_height(altura_texto)
                    .auto_shrink([false, true]);
                // Ao abrir, começa sempre do topo.
                if self.ajuda_quadros < 3 {
                    self.ajuda_quadros += 1;
                    rolagem = rolagem.vertical_scroll_offset(0.0);
                    ctx.request_repaint();
                }
                rolagem.show(ui, |ui| {
                    titulo(ui, "1. Conectar o WhatsApp");
                    item(ui, "Ao abrir, o app abre sozinho uma janela do WhatsApp Web (no Chrome).");
                    item(ui, "Na primeira vez, escaneie o QR code com o celular: WhatsApp > Aparelhos conectados > Conectar um aparelho. Depois ele conecta sozinho.");
                    item(ui, "Quando aparecer \"WhatsApp conectado\" no topo, seus contatos aparecem na lista da esquerda.");

                    titulo(ui, "2. Escolher os clientes");
                    item(ui, "Marque os contatos que vão receber. Use a busca por nome ou número.");
                    item(ui, "\"Marcar todos\" marca tudo o que está aparecendo na lista (respeita a busca e o filtro).");
                    item(ui, "Salve grupos de clientes com \"Salvar marcados como lista\" (ex.: Rota Norte) e escolha a lista em \"Mostrar\" da próxima vez.");

                    titulo(ui, "3. Escrever a mensagem");
                    item(ui, "Escreva o texto ou escolha um modelo pronto. Dá para salvar seus próprios modelos.");
                    item(ui, "{nome} e {primeiro_nome} são trocados pelo nome de cada cliente. Confira a prévia antes de enviar.");
                    item(ui, "Para mandar uma foto (promoção, tabela de preços, catálogo), clique em \"Anexar imagem\". O texto vai como legenda da imagem.");

                    titulo(ui, "4. Enviar");
                    item(ui, "Clique em \"Enviar\" e confirme. Dá para usar o WhatsApp normalmente durante o envio.");
                    item(ui, "Quem recebeu é desmarcado. Quem não recebeu continua marcado para tentar de novo.");
                    item(ui, "A aba \"Histórico de envios\" mostra o que foi enviado e quem não recebeu.");

                    titulo(ui, "Cuidados importantes");
                    for t in [
                        "NÃO feche a janela do WhatsApp que o app abriu. Pode minimizar.",
                        "Antes do primeiro envio de verdade, faça um teste mandando para o seu próprio número.",
                        "Envie só para clientes que conhecem você. Se muitas pessoas bloquearem ou denunciarem, o WhatsApp pode BANIR o número.",
                        "Não diminua demais o intervalo entre mensagens (padrão 4 a 8 segundos). Quanto mais rápido, maior o risco de bloqueio.",
                        "Evite mandar para centenas de contatos de uma vez; prefira dividir em listas menores ao longo do dia.",
                        "Confira a mensagem com atenção: depois de enviada, ela chega na hora para todos.",
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("!").strong().color(VERMELHO));
                            ui.label(RichText::new(t).strong());
                        });
                    }
                });

                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut self.dados.ocultar_ajuda, "Não mostrar ao abrir o app (o botão \"Como usar\" reabre)")
                        .changed()
                    {
                        self.sujo = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let b = egui::Button::new(RichText::new("Li e entendi").size(15.0).strong())
                            .min_size(egui::vec2(130.0, 30.0));
                        if ui.add(b).clicked() {
                            fechar = true;
                        }
                    });
                });
            });
        if fechar {
            self.mostrar_ajuda = false;
            self.ajuda_quadros = 0;
        }
    }

    fn janela_confirmacao(&mut self, ctx: &egui::Context) {
        let n = self.selecionados.len();
        let envio = if self.imagem_atual().is_some() { 4.0 } else { 1.0 };
        let media = (self.dados.intervalo_min + self.dados.intervalo_max) / 2.0 + envio;
        let segundos = n as f32 * media;
        let tempo = if segundos < 90.0 {
            format!("cerca de {segundos:.0} segundos")
        } else {
            format!("cerca de {:.0} minutos", (segundos / 60.0).ceil())
        };
        egui::Window::new("Confirmar envio")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let o_que = if self.imagem_atual().is_some() { "a imagem e a mensagem" } else { "a mensagem" };
                ui.label(RichText::new(format!("Enviar {o_que} para {n} contato(s)?")).strong());
                ui.label(format!("Tempo estimado: {tempo}."));
                ui.label("Você pode usar o WhatsApp enquanto isso; só não feche a janela do WhatsApp do app.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Sim, enviar").strong()).clicked() {
                        self.confirmando = false;
                        self.iniciar_envio();
                    }
                    if ui.button("Cancelar").clicked() {
                        self.confirmando = false;
                    }
                });
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, raiz: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = raiz.ctx().clone();
        self.receber_eventos();

        egui::Panel::top("topo").show(raiz, |ui| self.barra_status(ui));

        match self.aba {
            Aba::Enviar => {
                egui::Panel::left("contatos")
                    .resizable(true)
                    .default_size(460.0)
                    .min_size(330.0)
                    .show(raiz, |ui| {
                        ui.add_enabled_ui(!self.enviando, |ui| self.painel_contatos(ui));
                    });
                egui::CentralPanel::default().show(raiz, |ui| self.painel_mensagem(ui));
            }
            Aba::Historico => {
                egui::CentralPanel::default().show(raiz, |ui| self.painel_historico(ui));
            }
        }

        if self.mostrar_ajuda {
            self.janela_ajuda(&ctx);
        } else if self.confirmando {
            self.janela_confirmacao(&ctx);
        }
        self.salvar_se_preciso();
        if self.sujo {
            ctx.request_repaint_after(Duration::from_millis(1100));
        }
    }
}
