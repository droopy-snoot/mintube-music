mod audio;
mod auth;
mod bar;
mod browser_login;
mod http;
mod i18n;
mod img;
mod innertube;
mod likes;
#[cfg(test)] // Only used on Android for now.
mod recent;
mod sixel;
mod tui;

use std::thread;
use std::time::{Duration, Instant};

use innertube::{
    ensure_visitor_data, load_cache, load_cookie_header, make_agent, probe_client, resolve_track,
    save_cache, search_songs, CLIENTS,
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("tui") | Some("--no-bar") => {
            if let Err(e) = tui::run() {
                eprintln!("mintube-core: {e}");
                std::process::exit(1);
            }
        }
        Some("bench") => {
            let query = args.get(1).map(String::as_str).unwrap_or("daft punk");
            let agent = make_agent();
            let mut cache = load_cache();
            let cookie = load_cookie_header();
            println!("cookies_loaded={}", cookie.is_some());
            ensure_visitor_data(&agent, &mut cache, cookie.as_deref());

            let st = Instant::now();
            let rows = search_songs(&agent, query, cache.visitor_data.as_deref(), cookie.as_deref(), 8)
                .unwrap_or_default();
            let tracks: Vec<innertube::Track> = rows
                .into_iter()
                .filter_map(|r| match r {
                    innertube::ListRow::Track(t) => Some(t),
                    _ => None,
                })
                .collect();
            println!("search({query:?}) found={} ms={}", tracks.len(), st.elapsed().as_millis());
            let mut ok_count = 0usize;
            let mut totals = Vec::new();
            for t in &tracks {
                let mut hit = false;
                for profile in CLIENTS {
                    let res = probe_client(&agent, *profile, &t.id, cache.visitor_data.as_deref(), cookie.as_deref(), true, true);
                    println!(
                        "  {} | {:<11} | status={:<14} | api={:>4}ms | itag={:<3} | url={} http={} bytes={} range={:>4}ms | {} — {}",
                        t.id,
                        res.client,
                        res.status,
                        res.api_ms,
                        res.itag,
                        res.has_url,
                        res.http_code,
                        res.probe_bytes,
                        res.range_ms,
                        t.title.chars().take(24).collect::<String>(),
                        t.artist.chars().take(18).collect::<String>()
                    );
                    if let Some(entry) = res.cached {
                        cache.urls.insert(t.id.clone(), entry);
                        totals.push(res.api_ms + res.range_ms);
                        ok_count += 1;
                        hit = true;
                        break;
                    }
                }
                if !hit {
                    println!("  {} | FAILED all clients", t.id);
                }
            }
            save_cache(&cache);
            if !totals.is_empty() {
                totals.sort();
                println!(
                    "SUMMARY: ok={ok_count}/{} median_total_ms={} min_ms={} max_ms={}",
                    tracks.len(),
                    totals[totals.len() / 2],
                    totals[0],
                    totals[totals.len() - 1]
                );
            }
        }
        Some("resolve") => {
            let Some(vid) = args.get(1) else {
                eprintln!("usage: mintube-core resolve <video_id>");
                std::process::exit(1);
            };
            let agent = make_agent();
            let mut cache = load_cache();
            let cookie = load_cookie_header();
            match resolve_track(&agent, &mut cache, vid, cookie.as_deref()) {
                Ok(r) => println!(
                    "OK cached={} client={} itag={} api_ms={} url={}",
                    r.from_cache, r.entry.client, r.entry.itag, r.api_ms, r.entry.url
                ),
                Err(e) => {
                    eprintln!("FAILED: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("play") => {
            let Some(vid) = args.get(1) else {
                eprintln!("usage: mintube-core play <video_id>");
                std::process::exit(1);
            };
            let agent = make_agent();
            let mut cache = load_cache();
            let cookie = load_cookie_header();
            let res = match resolve_track(&agent, &mut cache, vid, cookie.as_deref()) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAILED: {e}");
                    std::process::exit(1);
                }
            };
            let mut engine = audio::AudioEngine::new(80);
            let mut printed = false;
            engine.play(res.entry, res.api_ms);
            while !engine.snapshot().finished {
                let s = engine.snapshot();
                if !printed && s.first_audio_ms.is_some() {
                    printed = true;
                    println!(
                        "PLAYING first_audio_ms={:?} cached={} dur={}s",
                        s.first_audio_ms, res.from_cache, s.duration_secs
                    );
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                }
                thread::sleep(Duration::from_millis(20));
            }
            let snap = engine.snapshot();
            println!(
                "done first_audio_ms={:?} pos={}s dur={}s err={:?}",
                snap.first_audio_ms, snap.position_secs, snap.duration_secs, snap.error
            );
        }
        Some("login") => {
            if !args.iter().any(|a| a == "--manual") {
                match browser_login::open_incognito_music() {
                    Ok(label) => eprintln!("Opened {label} at https://music.youtube.com"),
                    Err(e) => eprintln!("Note: {e}"),
                }
            }
            eprintln!("MinTube Core — Sign In (zero WebView)");
            eprintln!("1. Sign in to https://music.youtube.com in the private window.");
            eprintln!("2. DevTools (F12) -> Network -> reload -> click a request -> copy the raw 'Cookie:' value.");
            eprintln!("3. Close the private window WITHOUT signing out.");
            eprintln!("Paste the Cookie header below and press Enter (must contain SAPISID=):");
            let mut line = String::new();
            if let Err(e) = std::io::stdin().read_line(&mut line) {
                eprintln!("mintube-core: failed to read input: {e}");
                std::process::exit(1);
            }
            let saved = auth::save_cookie(&line);
            let mut bytes = line.into_bytes();
            bytes.fill(0);
            let path = match saved {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("mintube-core: {e}");
                    std::process::exit(1);
                }
            };
            println!("Saved cookies to {path}");
            let agent = make_agent();
            let mut cache = load_cache();
            let cookie = load_cookie_header();
            ensure_visitor_data(&agent, &mut cache, cookie.as_deref());
            let (status, _) = auth::check_auth_status(
                &agent,
                cookie.as_deref(),
                cache.visitor_data.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            print_auth_status(&status);
        }
        Some("logout") => match auth::delete_cookie() {
            Ok((true, p)) => println!("Signed out (removed {p})."),
            Ok((false, _)) => println!("Already signed out."),
            Err(e) => {
                eprintln!("mintube-core: {e}");
                std::process::exit(1);
            }
        },
        Some("refresh") => {
            let Some(cookie) = load_cookie_header() else {
                println!("Guest (no cookies.txt found). Run: mintube-core login");
                return;
            };
            let agent = make_agent();
            let mut active = cookie.clone();
            match auth::rotate_cookies(&agent, &cookie, CLIENTS[3].user_agent, true) {
                auth::RotateResult::Updated { cookie: fresh, changed } => {
                    println!("Rotated credentials (updated: {}).", changed.join(", "));
                    active = fresh;
                }
                auth::RotateResult::Unchanged => {
                    println!("Credentials already fresh (no cookie changes returned).");
                }
                auth::RotateResult::Throttled => {
                    println!("Rotation skipped (throttled).");
                }
                auth::RotateResult::Skipped(reason) => {
                    println!("Cookie rotation skipped: {reason}");
                }
                auth::RotateResult::Failed(reason) => {
                    eprintln!("Rotation note: {reason}");
                }
            }
            let mut cache = load_cache();
            ensure_visitor_data(&agent, &mut cache, Some(&active));
            let (status, menu_rotated) = auth::check_auth_status(
                &agent,
                Some(&active),
                cache.visitor_data.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            if let Some((_, changed)) = menu_rotated {
                println!("Refreshed cookie keys via account_menu: {}", changed.join(", "));
            }
            print_auth_status(&status);
            if matches!(status, auth::AuthStatus::Expired { .. } | auth::AuthStatus::Unknown { .. }) {
                std::process::exit(1);
            }
        }
        Some("auth-status") => {
            let agent = make_agent();
            let mut cache = load_cache();
            let cookie = load_cookie_header();
            if cookie.is_some() {
                ensure_visitor_data(&agent, &mut cache, cookie.as_deref());
            }
            let (status, rotated) = auth::check_auth_status(
                &agent,
                cookie.as_deref(),
                cache.visitor_data.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            if let Some((_, changed)) = rotated {
                println!("Refreshed cookie keys: {}", changed.join(", "));
            }
            print_auth_status(&status);
        }
        Some("accounts") => {
            let Some(cookie) = load_cookie_header() else {
                println!("Guest (no cookies.txt found). Run: mintube-core login");
                return;
            };
            let agent = make_agent();
            let mut cache = load_cache();
            ensure_visitor_data(&agent, &mut cache, Some(&cookie));
            match auth::fetch_account_profiles(
                &agent,
                &cookie,
                cache.visitor_data.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            ) {
                Ok(profiles) if profiles.is_empty() => {
                    println!("No profiles returned by YouTube Music.");
                }
                Ok(profiles) => {
                    for (i, p) in profiles.iter().enumerate() {
                        let mark = if p.is_selected { "*" } else { " " };
                        let handle = if p.handle.is_empty() { "" } else { &p.handle };
                        let pid = p.page_id.as_deref().unwrap_or("default");
                        println!("{mark} {}. {} {} [page_id={pid}]", i + 1, p.name, handle);
                    }
                }
                Err(e) => {
                    eprintln!("mintube-core: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("switch-account") => {
            let Some(target) = args.get(1) else {
                eprintln!("usage: mintube-core switch-account <index|page_id|default>");
                std::process::exit(1);
            };
            let Some(cookie) = load_cookie_header() else {
                eprintln!("Not signed in. Run: mintube-core login");
                std::process::exit(1);
            };
            let agent = make_agent();
            let mut cache = load_cache();
            ensure_visitor_data(&agent, &mut cache, Some(&cookie));
            let selected = if target.eq_ignore_ascii_case("default") {
                auth::SelectedProfile::default()
            } else if let Ok(idx) = target.parse::<usize>() {
                if idx == 0 {
                    eprintln!("Profile index starts at 1 (run: mintube-core accounts).");
                    std::process::exit(1);
                }
                let profiles = match auth::fetch_account_profiles(
                    &agent,
                    &cookie,
                    cache.visitor_data.as_deref(),
                    CLIENTS[3].user_agent,
                    CLIENTS[3].client_id,
                    CLIENTS[3].version,
                ) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("mintube-core: {e}");
                        std::process::exit(1);
                    }
                };
                let Some(prof) = profiles.get(idx - 1) else {
                    eprintln!("Profile #{idx} not found (only {} available).", profiles.len());
                    std::process::exit(1);
                };
                auth::SelectedProfile {
                    page_id: prof.page_id.clone(),
                    authuser: prof.authuser.clone(),
                    name: Some(prof.name.clone()),
                }
            } else {
                auth::SelectedProfile {
                    page_id: Some(target.clone()),
                    authuser: "0".to_owned(),
                    name: None,
                }
            };
            if let Err(e) = auth::save_selected_profile(&selected) {
                eprintln!("mintube-core: {e}");
                std::process::exit(1);
            }
            let (status, _) = auth::check_auth_status(
                &agent,
                Some(&cookie),
                cache.visitor_data.as_deref(),
                CLIENTS[3].user_agent,
                CLIENTS[3].client_id,
                CLIENTS[3].version,
            );
            print_auth_status(&status);
        }
        Some("doctor") => {
            let json_out = args.iter().any(|a| a == "--json");
            let track_id = args
                .windows(2)
                .find(|w| w[0] == "--track")
                .map(|w| w[1].as_str())
                .unwrap_or("qe8Q7mjxjig");
            let agent = make_agent();
            let cookie = load_cookie_header();
            let report = innertube::run_doctor(&agent, cookie.as_deref(), track_id);
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
                );
            } else {
                println!("track_id={} healthy={}", report.track_id, report.healthy);
                println!(
                    "visitor_data={} web_remix_pinned={} web_remix_live={} drifted={}",
                    report.live_visitor_data,
                    report.pinned_web_remix_version,
                    report.live_web_remix_version.as_deref().unwrap_or("none"),
                    report.version_drifted
                );
                println!(
                    "search_ok={} suggestions_ok={} radio_ok={}",
                    report.search_ok, report.suggestions_ok, report.radio_ok
                );
                for c in &report.clients {
                    println!(
                        "  {:12} ver={:16} status={:14} api={:4}ms itag={:3} hls={} last_seg_http={} direct_1.5MB_http={} full_ok={}",
                        c.key,
                        c.version,
                        c.status,
                        c.api_ms,
                        c.itag,
                        c.hls_available,
                        c.hls_last_seg_http,
                        c.direct_over_1_5mb_http,
                        c.playable_full
                    );
                }
            }
            if !report.healthy {
                std::process::exit(1);
            }
        }
        Some("heal") | Some("update-profiles") => {
            let agent = make_agent();
            let cookie = load_cookie_header();
            let mut cache = load_cache();
            let meta_ok = innertube::refresh_session_metadata(&agent, &mut cache, cookie.as_deref(), false);
            println!(
                "metadata_refreshed={} web_remix_live={}",
                meta_ok,
                cache.web_remix_version.as_deref().unwrap_or("none")
            );
            match innertube::profiles::fetch_and_save_remote_clients(&agent) {
                Ok((count, path)) => {
                    println!("Updated {count} client profiles -> {}", path.display());
                }
                Err(e) => {
                    eprintln!("mintube-core: {e}");
                    std::process::exit(1);
                }
            }
        }
        _ => {
            eprintln!("usage: mintube-core [tui | bench [query] | resolve <id> | play <id> | doctor [--json] [--track <id>] | heal | login [--manual] | logout | refresh | auth-status | accounts | switch-account <index|page_id|default>]");
            std::process::exit(1);
        }
    }
}

fn print_auth_status(status: &auth::AuthStatus) {
    match status {
        auth::AuthStatus::Guest => println!("Status: Guest (no cookies.txt)"),
        auth::AuthStatus::SignedIn {
            account_name,
            is_premium,
        } => {
            let who = account_name.as_deref().unwrap_or("Account");
            let tier = if *is_premium { "Premium" } else { "Free" };
            println!("Status: Signed in ({who} · {tier})");
        }
        auth::AuthStatus::Expired { reason } => {
            println!("Status: Expired ({reason}) — run: mintube-core login");
        }
        auth::AuthStatus::Unknown { reason } => {
            println!("Status: Unknown, YouTube could not be asked ({reason})");
        }
    }
}
