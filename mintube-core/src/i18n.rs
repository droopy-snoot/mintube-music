use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Pt,
}

static LANG: OnceLock<Lang> = OnceLock::new();

pub fn parse_lang_tag(raw: &str) -> Option<Lang> {
    let tag = raw.trim().to_ascii_lowercase();
    if tag.is_empty() || tag == "c" || tag == "posix" {
        return None;
    }
    if tag == "pt" || tag.starts_with("pt_") || tag.starts_with("pt-") || tag.starts_with("pt.") {
        return Some(Lang::Pt);
    }
    if tag == "en" || tag.starts_with("en_") || tag.starts_with("en-") || tag.starts_with("en.") {
        return Some(Lang::En);
    }
    None
}

pub fn lang() -> Lang {
    *LANG.get_or_init(|| {
        for var in ["MINTUBE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                if let Some(parsed) = parse_lang_tag(&val) {
                    return parsed;
                }
            }
        }
        Lang::En
    })
}

pub fn t_for(lang: Lang, key: &'static str) -> &'static str {
    if lang != Lang::Pt {
        return key;
    }
    match key {
        // Sources / sidebar
        "Home" => "Início",
        "Playlists" => "Playlists",
        "Fav" => "Curtidas",
        "Albums" => "Álbuns",
        "Artists" => "Artistas",
        "Search" => "Buscar",
        "Filter" => "Filtrar",
        "Help" => "Ajuda",
        "Expired" => "Expirada",
        "Queue" => "Fila",
        "Downloads" => "Offline",
        "Lyrics" => "Letra",
        "Up Next" => "Fila",
        "Guest" => "Convidado",
        // Status & playback
        "Loading…" => "Carregando…",
        "Searching…" => "Buscando…",
        "Could not load more" => "Não deu para carregar mais",
        "Resolving…" => "Preparando…",
        "Healing stream…" => "Recuperando áudio…",
        "Press S to search" => "Pressione S para buscar",
        "Recent searches" => "Buscas recentes",
        "[x] remove  [C] clear" => "[x] remover  [C] limpar",
        "Playing offline" => "Tocando offline",
        "Cached · disk" => "Cache · disco",
        "Nothing playing" => "Nada tocando",
        "Shuffle on" => "Aleatório ligado",
        "Shuffle off" => "Aleatório desligado",
        "Play all" => "Tocar tudo",
        "Shuffle all" => "Aleatório",
        "Queue cleared" => "Fila limpa",
        "Can't remove playing track" => "Música tocando agora",
        "No lyrics available" => "Sem letra para esta música",
        "Signed in" => "Você entrou",
        "Signed out" => "Você saiu",
        "Click ⚷ (or press K) to sign in" => "Clique em ⚷ (ou K) para entrar",
        "Could not change the like" => "Não foi possível mudar a curtida",
        "Session expired · click ⚷ to sign in" => "Sessão expirada · clique em ⚷",
        // Right panel header
        "Lyrics · SYNC" => "Letra · SYNC",
        "[u] next  [y] hide" => "[u] fila  [y] ocult.",
        "[u] lyrics  [y] hide" => "[u] letra  [y] ocult.",
        // Help modal
        " Keyboard Shortcuts " => " Atalhos de Teclado ",
        "Switch source" => "Trocar seção",
        "Play / Pause" => "Tocar / Pausar",
        "Next source" => "Próxima seção",
        "Next / Prev track" => "Próx. / Anterior",
        "Move down / up" => "Descer / Subir",
        "Seek +5s / -5s" => "Avançar / Voltar",
        "Top / Bottom" => "Topo / Fim",
        "Volume up / down" => "Aumentar / Baixar",
        "Play / Open" => "Tocar / Abrir",
        "Mute toggle" => "Mudo",
        "Back" => "Voltar",
        "Shuffle / Repeat" => "Aleatório / Repetir",
        "Search / Filter" => "Buscar / Filtrar",
        "Queue ops" => "Fila (add/rem)",
        "Lyrics / Up Next" => "Letra / Fila",
        "Save offline" => "Salvar offline",
        "Scroll lyrics" => "Rolar letra",
        "Refresh view" => "Atualizar",
        "Sign in / Account" => "Entrar / Conta",
        "Like / Unlike" => "Curtir / Descurtir",
        "Play / Shuffle all" => "Tocar / Aleatório",
        "Forget searches" => "Apagar buscas",
        "Quit" => "Sair",
        "  Press any key to close" => "  Pressione qualquer tecla para fechar",
        // Login modal
        "● Guest mode — sign in for Home, Playlists & Premium" => {
            "● Modo convidado — entre para ver Início, Playlists e Premium"
        }
        " [1] ↗ Browser " => " [1] ↗ Navegador ",
        " [2] Paste & Sign In " => " [2] Colar e Entrar ",
        " [2] Paste Cookie " => " [2] Colar Cookie ",
        " [r] Refresh " => " [r] Atualizar ",
        " [x] Out " => " [x] Sair ",
        " [Esc] Close " => " [Esc] Fechar ",
        other => other,
    }
}

pub fn t(key: &'static str) -> &'static str {
    t_for(lang(), key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_locale_tags_and_translates_core_labels() {
        assert_eq!(parse_lang_tag("pt_BR.UTF-8"), Some(Lang::Pt));
        assert_eq!(parse_lang_tag("pt-PT"), Some(Lang::Pt));
        assert_eq!(parse_lang_tag("pt"), Some(Lang::Pt));
        assert_eq!(parse_lang_tag("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(parse_lang_tag("C"), None);
        assert_eq!(parse_lang_tag(""), None);

        assert_eq!(t_for(Lang::Pt, "Home"), "Início");
        assert_eq!(t_for(Lang::Pt, "Lyrics"), "Letra");
        assert_eq!(t_for(Lang::Pt, "No lyrics available"), "Sem letra para esta música");
        assert_eq!(t_for(Lang::En, "Home"), "Home");
        assert_eq!(t_for(Lang::Pt, "unmapped"), "unmapped");
    }
}
