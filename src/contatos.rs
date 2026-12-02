//! Telefones, personalização da mensagem e codificação de URL.

/// Normaliza um telefone digitado para o formato internacional só com dígitos.
///
/// - `+55 (11) 99999-8888` -> `5511999998888`
/// - `(11) 99999-8888` -> `5511999998888` (sem DDI, assume Brasil)
/// - `011 99999-8888` -> `5511999998888`
pub fn normalizar_numero(bruto: &str) -> Option<String> {
    let bruto = bruto.trim();
    let internacional = bruto.starts_with('+') || bruto.starts_with("00");
    let digitos: String = bruto.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut num = digitos.trim_start_matches('0').to_string();
    // Até 11 dígitos (DDD + telefone) ainda não tem o código do país.
    if !internacional && num.len() <= 11 {
        num = format!("55{num}");
    }
    (10..=15).contains(&num.len()).then_some(num)
}

/// Extrai o telefone de um id do WhatsApp ("5511999998888@c.us").
pub fn numero_do_id(id: &str) -> Option<String> {
    let (user, dominio) = id.split_once('@')?;
    if dominio != "c.us" && dominio != "s.whatsapp.net" {
        return None; // grupos (@g.us), listas, ids anônimos (@lid)...
    }
    let user = user.split(':').next()?; // "5511...:12@c.us" (aparelho)
    (user.len() >= 8 && user.len() <= 15 && user.chars().all(|c| c.is_ascii_digit()))
        .then(|| user.to_string())
}

/// "5511999998888" -> "+55 (11) 99999-8888"; outros países só com "+".
pub fn formatar_numero(n: &str) -> String {
    if let Some(r) = n.strip_prefix("55") {
        if r.len() == 11 {
            return format!("+55 ({}) {}-{}", &r[..2], &r[2..7], &r[7..]);
        }
        if r.len() == 10 {
            return format!("+55 ({}) {}-{}", &r[..2], &r[2..6], &r[6..]);
        }
    }
    format!("+{n}")
}

/// Troca `{nome}` e `{primeiro_nome}` pelo nome do contato.
pub fn personalizar(modelo: &str, nome: &str) -> String {
    let primeiro = nome.split_whitespace().next().unwrap_or("");
    let texto = modelo.replace("{primeiro_nome}", primeiro).replace("{nome}", nome.trim());
    // Se o contato não tem nome, evita "Olá !" / "Olá , tudo bem?"
    texto.replace(" !", "!").replace(" ,", ",").replace("  ", " ")
}

/// Codifica texto para uso em URL (percent-encoding, UTF-8).
pub fn codificar_url(texto: &str) -> String {
    let mut out = String::with_capacity(texto.len() * 3);
    for b in texto.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Chave para ordenar/buscar sem diferenciar acentos e maiúsculas.
pub fn chave_busca(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn normaliza_formatos_comuns() {
        assert_eq!(normalizar_numero("(11) 99999-8888").as_deref(), Some("5511999998888"));
        assert_eq!(normalizar_numero("+55 11 99999-8888").as_deref(), Some("5511999998888"));
        assert_eq!(normalizar_numero("011 99999-8888").as_deref(), Some("5511999998888"));
        assert_eq!(normalizar_numero("55 99999-8888").as_deref(), Some("5555999998888"));
        assert_eq!(normalizar_numero("+1 415 555 0100").as_deref(), Some("14155550100"));
        assert_eq!(normalizar_numero("123"), None);
    }

    #[test]
    fn le_ids_do_whatsapp() {
        assert_eq!(numero_do_id("5511999998888@c.us").as_deref(), Some("5511999998888"));
        assert_eq!(numero_do_id("5511999998888:3@s.whatsapp.net").as_deref(), Some("5511999998888"));
        assert_eq!(numero_do_id("120363000000@g.us"), None);
        assert_eq!(numero_do_id("98765432101234@lid"), None);
        assert_eq!(numero_do_id("status@broadcast"), None);
    }

    #[test]
    fn formata_e_personaliza() {
        assert_eq!(formatar_numero("5511999998888"), "+55 (11) 99999-8888");
        assert_eq!(formatar_numero("551133334444"), "+55 (11) 3333-4444");
        assert_eq!(formatar_numero("14155550100"), "+14155550100");
        assert_eq!(personalizar("Oi {primeiro_nome}! ({nome})", "João Souza"), "Oi João! (João Souza)");
        assert_eq!(personalizar("Olá {primeiro_nome}, tudo bem?", ""), "Olá, tudo bem?");
        assert_eq!(codificar_url("Olá & tchau\n"), "Ol%C3%A1%20%26%20tchau%0A");
        assert_eq!(chave_busca("JOÃO Conceição"), "joao conceicao");
    }
}
