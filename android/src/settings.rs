//! Choices the user makes in the app. Kept in one tiny file each and read once.

use std::path::PathBuf;
use std::sync::Mutex;

use crate::fetch::lock;
use crate::jni::{Env, Global, Obj};
use crate::{context, fetch};

/// Languages with a translation, as (tag, own name).
pub const LANGUAGES: [(&str, &str); 2] = [("en", "English"), ("pt", "Português")];

struct Language {
    /// `None` until chosen here for the first time, and empty for the phone's language.
    tag: Option<String>,
    /// Gives texts in the chosen language, whatever happens to the phone's configuration.
    texts: Option<Global>,
}
static LANGUAGE: Mutex<Language> = Mutex::new(Language { tag: None, texts: None });

fn path() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("language")
}

pub fn load(env: Env) {
    if let Ok(tag) = std::fs::read_to_string(path()) {
        apply(env, tag);
    }
}

/// The chosen tag, empty for the phone's language.
pub fn language() -> String {
    lock(&LANGUAGE).tag.clone().unwrap_or_default()
}

pub fn set_language(env: Env, tag: &str) {
    if let Err(e) = std::fs::write(path(), tag) {
        crate::jni::log(&format!("language: {e}"));
    }
    apply(env, tag.to_owned());
}

fn apply(env: Env, tag: String) {
    let texts = known(&tag).then(|| {
        let config = new!(env, "android/content/res/Configuration()V");
        localize(env, config, &tag);
        let c = call!(
            env,
            context(),
            "android/content/Context.createConfigurationContext(Landroid/content/res/Configuration;)Landroid/content/Context;",
            config
        );
        env.global(c.obj())
    });
    *lock(&LANGUAGE) = Language { tag: Some(tag), texts };
}

fn known(tag: &str) -> bool {
    LANGUAGES.iter().any(|l| l.0 == tag)
}

fn localize(env: Env, config: Obj, tag: &str) {
    if known(tag) {
        let locale =
            call_static!(env, "java/util/Locale.forLanguageTag(Ljava/lang/String;)Ljava/util/Locale;", env.str(tag));
        call!(env, config, "android/content/res/Configuration.setLocale(Ljava/util/Locale;)V", locale.obj());
    } else {
        let phone = call_static!(env, "android/content/res/Resources.getSystem()Landroid/content/res/Resources;").obj();
        let phone =
            call!(env, phone, "android/content/res/Resources.getConfiguration()Landroid/content/res/Configuration;");
        let list = call!(env, phone.obj(), "android/content/res/Configuration.getLocales()Landroid/os/LocaleList;");
        call!(env, config, "android/content/res/Configuration.setLocales(Landroid/os/LocaleList;)V", list.obj());
    }
}

/// Give a new activity the chosen language, before its layout is read.
pub fn dress(env: Env, act: Obj) {
    let Some(tag) = lock(&LANGUAGE).tag.clone() else { return };
    let res = call!(env, act, "android/content/Context.getResources()Landroid/content/res/Resources;").obj();
    let now = call!(env, res, "android/content/res/Resources.getConfiguration()Landroid/content/res/Configuration;");
    let config = new!(env, "android/content/res/Configuration(Landroid/content/res/Configuration;)V", now.obj());
    localize(env, config, &tag);
    let metrics = call!(env, res, "android/content/res/Resources.getDisplayMetrics()Landroid/util/DisplayMetrics;");
    call!(
        env,
        res,
        "android/content/res/Resources.updateConfiguration(Landroid/content/res/Configuration;Landroid/util/DisplayMetrics;)V",
        config,
        metrics.obj()
    );
}

pub fn text(env: Env, id: i32) -> String {
    let language = lock(&LANGUAGE);
    let from = language.texts.as_ref().unwrap_or(context());
    env.string(call!(env, from, "android/content/Context.getString(I)Ljava/lang/String;", id).obj())
}

/// Songs kept from earlier plays, in bytes, leaving out the ones in `keep`.
pub fn cached(keep: &[String]) -> u64 {
    songs(keep).iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum()
}

pub fn clear_cached(keep: &[String]) {
    songs(keep).iter().for_each(|p| drop(std::fs::remove_file(p)));
}

fn songs(keep: &[String]) -> Vec<PathBuf> {
    let files = std::fs::read_dir(fetch::cache_dir("audio")).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter(|p| {
            let name = p.file_stem().unwrap_or_default().to_string_lossy();
            p.extension().is_some_and(|x| x == "m4a") && !keep.iter().any(|k| *k == name)
        })
        .collect()
}
