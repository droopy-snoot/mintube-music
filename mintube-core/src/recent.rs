//! Recent searches, newest first, in one small file that never leaves the device.

use std::fs;
use std::io::Write;
use std::path::Path;

const KEEP: usize = 20;
const LONGEST: usize = 100;

pub fn list(path: &Path) -> Vec<String> {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Puts a search first, without repeating it.
pub fn add(path: &Path, search: &str) {
    let search = search.trim();
    if search.is_empty() || search.chars().count() > LONGEST {
        return;
    }
    let mut all = list(path);
    if all.first().is_some_and(|s| s == search) {
        return;
    }
    all.retain(|s| s.to_lowercase() != search.to_lowercase());
    all.insert(0, search.to_owned());
    all.truncate(KEEP);
    save(path, &all);
}

pub fn remove(path: &Path, search: &str) {
    let mut all = list(path);
    all.retain(|s| s != search);
    save(path, &all);
}

pub fn clear(path: &Path) {
    let _ = fs::remove_file(path);
}

fn save(path: &Path, all: &[String]) {
    if all.is_empty() {
        return clear(path);
    }
    let Ok(json) = serde_json::to_vec(all) else { return };
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut new = fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    let _ = new.open(&tmp).and_then(|mut f| f.write_all(&json)).and_then(|()| fs::rename(&tmp, path));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_searches_once() {
        let dir = std::env::temp_dir().join(format!("mintube-recent-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("searches.json");
        assert!(list(&path).is_empty());

        for s in ["one", "two", "  ", "ONE", "três"] {
            add(&path, s);
        }
        assert_eq!(list(&path), ["três", "ONE", "two"]);
        remove(&path, "ONE");
        assert_eq!(list(&path), ["três", "two"]);

        add(&path, &"x".repeat(LONGEST + 1));
        (0..KEEP + 5).for_each(|n| add(&path, &format!("s{n}")));
        assert_eq!(list(&path).len(), KEEP);
        assert_eq!(list(&path)[0], format!("s{}", KEEP + 4));

        fs::write(&path, "broken").unwrap();
        assert!(list(&path).is_empty());
        add(&path, "again");
        assert_eq!(list(&path), ["again"]);
        remove(&path, "again");
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
