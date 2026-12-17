//! `asone-cli plugin …` – klucze, budowanie i sprawdzanie paczek zewnętrznych dodatków (`.asone`).

use std::io::Write;
use std::path::{Path, PathBuf};

use asone_core::plugin::{self, Plugin, Signer, SigningKey};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum PluginCommand {
    /// Nowy klucz do podpisywania paczek. Plik jest tylko dla właściciela – trzymaj go poza repozytoriami.
    Keygen {
        /// Plik klucza prywatnego (PEM); nie nadpisuje istniejącego.
        out: PathBuf,
    },
    /// Paczka `.asone` z folderu dodatku: asone-addon.json i plik kodu. Bez --key – niepodpisana (tryb dewelopera).
    Pack {
        /// Folder dodatku z plikiem asone-addon.json.
        dir: PathBuf,
        /// Klucz prywatny (PEM) do podpisu.
        #[arg(short, long, value_name = "PEM")]
        key: Option<PathBuf>,
        /// Plik wynikowy (domyślnie <id>-<wersja>.asone w bieżącym folderze).
        #[arg(short, long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Sprawdza paczkę `.asone` albo folder dodatku: opis, pliki i podpis.
    Check {
        /// Paczka albo folder dodatku.
        path: PathBuf,
    },
}

pub fn run(command: PluginCommand) -> Result<(), String> {
    match command {
        PluginCommand::Keygen { out } => keygen(&out),
        PluginCommand::Pack { dir, key, out } => pack(&dir, key.as_deref(), out),
        PluginCommand::Check { path } => check(&path),
    }
}

fn keygen(out: &Path) -> Result<(), String> {
    let pem = SigningKey::generate()?;
    let public = SigningKey::from_pem(&pem)?.public_hex();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(out).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{}: plik już istnieje – klucza nie nadpisuję", out.display()),
        _ => format!("{}: {e}", out.display()),
    })?;
    file.write_all(pem.as_bytes()).and_then(|()| file.sync_all()).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("Klucz prywatny: {} (tylko dla właściciela – zrób kopię zapasową, nie wysyłaj nikomu)", out.display());
    // Prawa 600 ustawiamy tylko na uniksach; w Windows plik dziedziczy uprawnienia folderu.
    #[cfg(not(unix))]
    eprintln!(
        "Uwaga: plik ma uprawnienia folderu, w którym leży – trzymaj go w folderze dostępnym tylko dla Ciebie (np. w swoim profilu)."
    );
    println!("Klucz publiczny: {public}");
    Ok(())
}

fn pack(dir: &Path, key: Option<&Path>, out: Option<PathBuf>) -> Result<(), String> {
    let plugin = plugin::read_folder(dir)?;
    let key = match key {
        Some(path) => Some(SigningKey::from_pem(&std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?)?),
        None => None,
    };
    let bytes = plugin::pack(&plugin, key.as_ref())?;
    let m = &plugin.manifest;
    let out = out.unwrap_or_else(|| PathBuf::from(format!("{}-{}.{}", m.id, m.version, plugin::EXTENSION)));
    std::fs::write(&out, &bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    let signed = match &key {
        Some(key) => format!("podpisana kluczem {}…", &key.public_hex()[..16]),
        None => "bez podpisu – tylko tryb dewelopera".into(),
    };
    println!("{} ({} {}, {} KB, {signed})", out.display(), m.name, m.version, bytes.len().div_ceil(1024));
    Ok(())
}

/// Paczka do limitu [`plugin::MAX_PACKAGE`] – większego pliku nie wczytujemy w całości.
fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(plugin::MAX_PACKAGE + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > plugin::MAX_PACKAGE {
        return Err(format!("{}: paczka za duża (limit {} MB)", path.display(), plugin::MAX_PACKAGE >> 20));
    }
    Ok(bytes)
}

fn check(path: &Path) -> Result<(), String> {
    let plugin: Plugin =
        if path.is_dir() { plugin::read_folder(path)? } else { plugin::open_package(&read_limited(path)?, plugin::TRUSTED_KEYS)? };
    let m = &plugin.manifest;
    println!("{} {} ({})", m.name, m.version, m.id);
    for (name, data) in &plugin.files {
        println!("  {name} ({} B)", data.len());
    }
    if let Some(id) = &m.chrome_id {
        println!("Dodatek przeglądarki: chrome-extension://{id}");
    }
    if !m.network.is_empty() {
        println!("Sieć: {}", m.network.join(", "));
    }
    println!(
        "Podpis: {}",
        match &plugin.signer {
            Signer::Trusted(owner) => format!("{owner} (zaufany)"),
            Signer::Unknown(key) => format!("nieznany klucz {key}… – tylko tryb dewelopera"),
            Signer::Unsigned => "brak – tylko tryb dewelopera".into(),
        }
    );
    Ok(())
}
