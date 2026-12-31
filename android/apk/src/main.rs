//! `cargo run --release --manifest-path android/apk/Cargo.toml -- [--abi x86_64]... [--sign-debug]`
//!
//! Builds `android/target/mintube-music.apk` with nothing but Cargo, the NDK linker and `aapt2`.

#[path = "../../src/classes.rs"]
mod classes;
mod dex;
mod zip;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MIN_SDK: &str = "26";
/// Used when installed, so that every machine produces the same bytes; otherwise the newest.
const BUILD_TOOLS: &str = "35.0.0";
const PLATFORM: &str = "android-35";
const ABIS: &[(&str, &str, &str)] = &[
    ("arm64-v8a", "aarch64-linux-android", "aarch64-linux-android"),
    ("armeabi-v7a", "armv7-linux-androideabi", "armv7a-linux-androideabi"),
    ("x86_64", "x86_64-linux-android", "x86_64-linux-android"),
];

type Res<T> = Result<T, String>;

fn run(cmd: &mut Command) -> Res<()> {
    let status = cmd.status().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    status.success().then_some(()).ok_or_else(|| format!("{:?} failed: {status}", cmd.get_program()))
}

fn env_dir(names: &[&str]) -> Option<PathBuf> {
    names.iter().filter_map(env::var_os).map(PathBuf::from).find(|p| p.is_dir())
}

/// Highest-versioned child directory, compared numerically.
fn newest(dir: PathBuf) -> Res<PathBuf> {
    let key = |p: &PathBuf| -> Vec<u32> {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        name.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse().ok()).collect()
    };
    let entries = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .max_by_key(key)
        .ok_or_else(|| format!("nothing installed in {}", dir.display()))
}

fn pinned(dir: PathBuf, version: &str) -> Res<PathBuf> {
    let p = dir.join(version);
    if p.is_dir() { Ok(p) } else { newest(dir) }
}

/// Turn aapt2's `pkg:type/name = 0x7f…` listing into Rust modules, so resource ids are checked at
/// compile time just like `R.java`.
fn resource_ids(listing: &str) -> String {
    let mut ids: Vec<(&str, &str, &str)> = listing
        .lines()
        .filter_map(|l| {
            let (name, id) = l.split_once(" = ")?;
            let (kind, name) = name.split_once(':')?.1.split_once('/')?;
            // `$name` entries are aapt2's own split-out inline resources.
            (!name.starts_with('$')).then_some((kind, name, id))
        })
        .collect();
    ids.sort();
    let mut out = String::new();
    for group in ids.chunk_by(|a, b| a.0 == b.0) {
        out += &format!("pub mod {} {{\n", group[0].0);
        for (_, name, id) in group {
            out += &format!("    pub const {}: i32 = {id};\n", name.replace('.', "_").to_uppercase());
        }
        out += "}\n";
    }
    out
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Res<()> {
    for e in fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(root, &p, out)?;
        } else {
            let name = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            out.push((name, fs::read(&p).map_err(|e| e.to_string())?));
        }
    }
    Ok(())
}

fn build() -> Res<()> {
    let mut abis: Vec<String> = Vec::new();
    let mut sign_debug = false;
    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--abi" => abis.push(args.next().ok_or("--abi needs a value")?),
            "--sign-debug" => sign_debug = true,
            _ => return Err(format!("unknown argument {a} (use --abi <abi>, --sign-debug)")),
        }
    }
    if let Some(bad) = abis.iter().find(|a| !ABIS.iter().any(|x| x.0 == **a)) {
        return Err(format!("unknown ABI {bad}"));
    }

    let android = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let target = android.join("target");
    let work = target.join("apk");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;

    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let sdk = env_dir(&["ANDROID_HOME", "ANDROID_SDK_ROOT"]).unwrap_or_else(|| home.join("Android/Sdk"));
    let ndk = match env_dir(&["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT"]) {
        Some(p) => p,
        None => newest(sdk.join("ndk"))?,
    };
    let tools = pinned(sdk.join("build-tools"), BUILD_TOOLS)?;
    let platform = pinned(sdk.join("platforms"), PLATFORM)?.join("android.jar");

    // 1. Resources and manifest.
    let (compiled, linked, ids) = (work.join("res.zip"), work.join("linked"), work.join("ids.txt"));
    fs::create_dir_all(&linked).map_err(|e| e.to_string())?;
    run(Command::new(tools.join("aapt2")).arg("compile").arg("--dir").arg(android.join("res")).arg("-o").arg(&compiled))?;
    run(Command::new(tools.join("aapt2"))
        .args(["link", "--auto-add-overlay", "--output-to-dir", "--no-version-vectors", "-o"])
        .arg(&linked)
        .arg("-I")
        .arg(&platform)
        .arg("--manifest")
        .arg(android.join("AndroidManifest.xml"))
        .arg("--emit-ids")
        .arg(&ids)
        .arg(&compiled))?;
    let r = work.join("r.rs");
    let listing = fs::read_to_string(&ids).map_err(|e| e.to_string())?;
    fs::write(&r, resource_ids(&listing)).map_err(|e| e.to_string())?;

    // 2. Everything the app actually does.
    let mut entries = Vec::new();
    collect(&linked, &linked, &mut entries)?;
    let bin = ndk.join("toolchains/llvm/prebuilt/linux-x86_64/bin");
    let repo = android.parent().unwrap();
    let cargo_home = env::var_os("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cargo"));
    for (abi, triple, clang) in ABIS {
        if !abis.is_empty() && !abis.iter().any(|a| a == abi) {
            continue;
        }
        let var = triple.to_uppercase().replace('-', "_");
        // Remapped paths and no build id keep the output reproducible on any machine.
        let flags = [
            format!("--remap-path-prefix={}=/src", repo.display()),
            format!("--remap-path-prefix={}=/cargo", cargo_home.display()),
            "-Clink-arg=-Wl,-z,max-page-size=16384".into(),
            "-Clink-arg=-Wl,--build-id=none".into(),
            "-Clink-arg=-Wl,--gc-sections,--icf=all".into(),
        ];
        run(Command::new(env::var_os("CARGO").unwrap_or("cargo".into()))
            .args(["build", "--release", "--locked", "--lib", "--target", triple, "--manifest-path"])
            .arg(android.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .env("MINTUBE_R", &r)
            .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
            .env(format!("CARGO_TARGET_{var}_LINKER"), bin.join(format!("{clang}{MIN_SDK}-clang"))))?;
        let so = target.join(triple).join("release/libmintube.so");
        entries.push((format!("lib/{abi}/libmintube.so"), fs::read(so).map_err(|e| e.to_string())?));
    }

    // 3. The class stubs Android needs to find us.
    entries.push(("classes.dex".into(), dex::write(classes::PACKAGE, classes::CLASSES, "mintube")));

    entries.sort();
    let apk = target.join("mintube-music.apk");
    fs::write(&apk, zip::write(&entries)).map_err(|e| e.to_string())?;

    if sign_debug {
        let ks = target.join("debug.keystore");
        let java = env::var_os("JAVA_HOME").map(|j| PathBuf::from(j).join("bin/keytool")).unwrap_or("keytool".into());
        if !ks.exists() {
            run(Command::new(java)
                .args(["-genkeypair", "-alias", "debug", "-storepass", "android", "-keypass", "android"])
                .args(["-keyalg", "RSA", "-validity", "10000", "-dname", "CN=Debug", "-keystore"])
                .arg(&ks))?;
        }
        run(Command::new(tools.join("apksigner"))
            .args(["sign", "--min-sdk-version", MIN_SDK, "--ks-pass", "pass:android", "--ks"])
            .arg(&ks)
            .arg(&apk))?;
        let _ = fs::remove_file(target.join("mintube-music.apk.idsig"));
    }
    let size = fs::metadata(&apk).map_err(|e| e.to_string())?.len();
    println!("{} ({} KB)", apk.display(), size / 1024);
    Ok(())
}

fn main() {
    if let Err(e) = build() {
        eprintln!("mintube-apk: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn generates_resource_modules() {
        let r = super::resource_ids("a.b:string/app_name = 0x7f020000\na.b:id/list = 0x7f010000\n");
        assert_eq!(
            r,
            "pub mod id {\n    pub const LIST: i32 = 0x7f010000;\n}\npub mod string {\n    pub const APP_NAME: i32 = 0x7f020000;\n}\n"
        );
    }
}
