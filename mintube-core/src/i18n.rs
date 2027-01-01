use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Pt,
}

// 0 until first read, then 1 + the `Lang`.
static LANG: AtomicU8 = AtomicU8::new(0);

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
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Pt,
        _ => apply(choice()),
    }
}

fn choice_path() -> PathBuf {
    crate::innertube::cache_path().with_file_name("language")
}

/// The language picked in the settings; `None` follows the system.
pub fn choice() -> Option<Lang> {
    fs::read_to_string(choice_path()).ok().and_then(|s| parse_lang_tag(&s))
}

pub fn set_choice(choice: Option<Lang>) {
    let path = choice_path();
    match choice {
        Some(lang) => {
            if let Some(dir) = path.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(path, if lang == Lang::Pt { "pt" } else { "en" });
        }
        None => {
            let _ = fs::remove_file(path);
        }
    }
    apply(choice);
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Whether MINTUBE_LANG is set, which wins over the saved choice.
pub fn forced() -> bool {
    env_var("MINTUBE_LANG").is_some_and(|v| parse_lang_tag(&v).is_some())
}

fn apply(choice: Option<Lang>) -> Lang {
    let lang = resolve(env_var, choice);
    LANG.store(1 + lang as u8, Ordering::Relaxed);
    lang
}

fn resolve(var: impl Fn(&str) -> Option<String>, choice: Option<Lang>) -> Lang {
    let read = |name: &str| var(name).and_then(|v| parse_lang_tag(&v));
    read("MINTUBE_LANG")
        .or(choice)
        .or_else(|| ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(read))
        .unwrap_or(Lang::En)
}

pub fn t_for(lang: Lang, key: &'static str) -> &'static str {
    if lang != Lang::Pt {
        return key;
    }
    match key {
        // Sources / sidebar
        "Home" => "Início",
        "Playlists" => "Playlists",
        "Liked" => "Curtidas",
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
        // Lists
        "TITLE" => "TÍTULO",
        "ARTIST" => "ARTISTA",
        "TIME" => "TEMPO",
        "Album" => "Álbum",
        "Artist" => "Artista",
        "song" => "música",
        "songs" => "músicas",
        "item" => "item",
        "items" => "itens",
        "of" => "de",
        " Search YouTube Music " => " Buscar no YouTube Music ",
        " Filter list " => " Filtrar lista ",
        " Enter search · Esc close " => " Enter busca · Esc fecha ",
        " Enter keep · Esc clear " => " Enter mantém · Esc limpa ",
        // Empty lists
        "[Esc] clear filter" => "[Esc] limpar filtro",
        "No match for" => "Nada combina com",
        "Sign in to see your library" => "Entre para ver sua biblioteca",
        "[K] sign in" => "[K] entrar",
        "[L] try again" => "[L] tentar de novo",
        "[L] refresh" => "[L] atualizar",
        "[Esc] back" => "[Esc] voltar",
        "Nothing here yet" => "Nada aqui ainda",
        "Type a song, artist or album" => "Digite uma música, artista ou álbum",
        "Nothing found for" => "Nada encontrado para",
        "[S] search again" => "[S] buscar de novo",
        "[S] search" => "[S] buscar",
        "Find songs, artists and albums" => "Encontre músicas, artistas e álbuns",
        "No songs saved yet" => "Nenhuma música salva ainda",
        "[d] on a song saves it for offline" => "[d] em uma música salva para ouvir offline",
        "The queue is empty" => "A fila está vazia",
        "[a] on a song adds it" => "[a] em uma música adiciona",
        "Fetching lyrics…" => "Buscando letra…",
        // Status & playback
        "Up next:" => "A seguir:",
        "Queued:" => "Na fila:",
        "Removed:" => "Removida:",
        "Saving" => "Salvando",
        "Saved" => "Salva:",
        "Profile:" => "Perfil:",
        "songs in the queue" => "músicas na fila",
        "Loading…" => "Carregando…",
        "Searching…" => "Buscando…",
        "Could not load more" => "Não deu para carregar mais",
        "Resolving…" => "Preparando…",
        "Healing stream…" => "Recuperando áudio…",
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
        "Sleep timer" => "Timer para dormir",
        "Sleep timer off" => "Timer para dormir desligado",
        "Settings" => "Configurações",
        " Settings " => " Configurações ",
        "Language" => "Idioma",
        "Same as the system" => "Igual ao sistema",
        "Clear cached songs" => "Limpar músicas em cache",
        "Cached songs cleared" => "Cache de músicas limpo",
        "MINTUBE_LANG is set and wins" => "MINTUBE_LANG está definida e vale mais",
        "Music stops in" => "A música para em",
        "Music stops after this song" => "A música para depois desta",
        "end" => "fim",
        "Can't remove playing track" => "Música tocando agora",
        "No lyrics available" => "Sem letra para esta música",
        "Signed in" => "Você entrou",
        "Signed out" => "Você saiu",
        "Click ⚷ (or press K) to sign in" => "Clique em ⚷ (ou K) para entrar",
        "Could not change the like" => "Não foi possível mudar a curtida",
        "Session expired · click ⚷ to sign in" => "Sessão expirada · clique em ⚷",
        // Right panel header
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
        "Page up / down" => "Página acima / abaixo",
        " ⚷ Sign in to YouTube Music " => " ⚷ Entrar no YouTube Music ",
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

    #[test]
    fn the_saved_language_beats_the_system_but_not_mintube_lang() {
        let with = |vars: &'static [(&str, &str)], saved: &str| {
            let var = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| v.1.to_owned());
            resolve(var, parse_lang_tag(saved))
        };
        let system: &[_] = &[("LANG", "pt_BR.UTF-8")];
        assert_eq!(with(system, "en\n"), Lang::En);
        assert_eq!(with(system, ""), Lang::Pt);
        assert_eq!(with(system, "klingon"), Lang::Pt);
        assert_eq!(with(&[("LC_ALL", "en_US"), ("LANG", "pt_BR")], ""), Lang::En);
        assert_eq!(with(&[("LANG", "en_US")], "pt"), Lang::Pt);
        assert_eq!(with(&[("MINTUBE_LANG", "en"), ("LANG", "pt_BR")], "pt"), Lang::En);
        assert_eq!(with(&[("MINTUBE_LANG", "?")], "pt"), Lang::Pt);
        assert_eq!(with(&[], ""), Lang::En);
    }
}
