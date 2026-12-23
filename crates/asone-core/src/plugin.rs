//! Zewnętrzne dodatki AsOne (zgłoszenie #20): opis `asone-addon.json`, paczka `.asone` i jej podpis.
//!
//! * **Folder dodatku:** `asone-addon.json` i – nieobowiązkowo – plik kodu WebAssembly wskazany w polu `code`.
//!   Inne pliki folderu (źródła, `*.local.json`) nie trafiają do paczki.
//! * **Paczka `.asone`:** ZIP bez kompresji z plikami dodatku i plikiem podpisu `asone-addon.sig`. Podpis
//!   Ed25519 obejmuje listę plików ze skrótami SHA-256, więc zmiana, dodanie albo usunięcie pliku psuje podpis.
//! * **Zaufanie:** zwykłe wydania AsOne ładują tylko paczki podpisane kluczem z [`TRUSTED_KEYS`]; paczkę bez
//!   podpisu, z nieznanym kluczem albo sam folder – tylko w trybie dewelopera. O tym decyduje program, ten moduł
//!   mówi tylko, kto podpisał ([`Signer`]). Uszkodzony podpis to zawsze błąd.
//!
//! Paczki buduje i podpisuje `asone-cli plugin pack`, klucze tworzy `asone-cli plugin keygen`.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::format::OutputFormat;

/// Opis dodatku w jego folderze i w paczce.
pub const MANIFEST: &str = "asone-addon.json";
/// Plik podpisu w paczce.
pub const SIGNATURE: &str = "asone-addon.sig";
/// Rozszerzenie paczki (bez kropki).
pub const EXTENSION: &str = "asone";
/// Wersja pliku `asone-addon.json` i pliku podpisu, którą zna ten AsOne.
pub const FORMAT: u64 = 1;
/// Wersja interfejsu kodu dodatku (`api`), którą zna ten AsOne.
pub const API: u64 = 1;
/// Największa paczka (i suma plików folderu dodatku).
pub const MAX_PACKAGE: u64 = 64 << 20;
const MAX_MANIFEST: u64 = 64 << 10;
const MAX_ENTRIES: usize = 16;
/// Początek podpisywanej treści – podpis z innego miejsca nie pasuje tutaj.
const SIGNED_HEADER: &str = "asone-addon-signature 1\n";

/// Klucz publiczny, któremu ufają zwykłe wydania AsOne.
pub struct TrustedKey {
    /// Kto podpisuje tym kluczem – pokazywane w Preferencjach.
    pub owner: &'static str,
    /// Klucz publiczny Ed25519 (64 znaki szesnastkowe).
    pub public: &'static str,
}

/// Klucze opiekuna AsOne i współautora dodatków. Nowy klucz: `asone-cli plugin keygen` – tutaj tylko część
/// publiczna; prywatna nigdy nie trafia do repozytorium.
pub static TRUSTED_KEYS: &[TrustedKey] = &[
    TrustedKey { owner: "LucasTerg", public: "a7af64b7be45927fbd0ad44c70306c21d4bb47789a22f4d41c864a4e4db713c3" },
    TrustedKey { owner: "lukasz-sklad", public: "a0676bd3b6a452d73d8ea95c0519c7e8b95be220d792ae6f70337b51234a13e7" },
];

/// Kto podpisał paczkę.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signer {
    /// Klucz z listy zaufanych – nazwa właściciela.
    Trusted(&'static str),
    /// Poprawny podpis, ale klucza nie ma na liście – początek klucza (16 znaków).
    Unknown(String),
    /// Brak podpisu (sam folder albo paczka bez `asone-addon.sig`).
    Unsigned,
}

impl Signer {
    pub fn trusted(&self) -> bool {
        matches!(self, Signer::Trusted(_))
    }
}

/// Profil eksportu z pliku dodatku (etap 2 – na razie tylko sprawdzany).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportProfile {
    pub format: Option<OutputFormat>,
    pub max_bytes: Option<u64>,
    pub min_size: Option<[u32; 2]>,
    pub max_size: Option<[u32; 2]>,
    pub file_name: Option<String>,
}

/// Sprawdzony `asone-addon.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// Stały identyfikator: małe litery a–z, cyfry i myślniki.
    pub id: String,
    pub name: String,
    pub version: String,
    /// Ścieżka pliku WebAssembly w folderze dodatku.
    pub code: Option<String>,
    /// Wersja interfejsu kodu – jest zawsze razem z `code`.
    pub api: Option<u64>,
    /// Identyfikator dodatku przeglądarki (Chrome), z którym ten dodatek współpracuje.
    pub chrome_id: Option<String>,
    pub export: Option<ExportProfile>,
    /// Adresy `https://host[:port]`, z którymi dodatek chce się łączyć (etap 5).
    pub network: Vec<String>,
}

impl Manifest {
    /// Pliki dodatku: opis i kod.
    pub fn files(&self) -> Vec<&str> {
        std::iter::once(MANIFEST).chain(self.code.as_deref()).collect()
    }
}

/// Dodatek z paczki albo z folderu: opis, pliki i podpis.
#[derive(Debug)]
pub struct Plugin {
    pub manifest: Manifest,
    pub signer: Signer,
    pub files: BTreeMap<String, Vec<u8>>,
}

fn field_error(field: &str, what: &str) -> String {
    format!("asone-addon.json: pole „{field}” – {what}")
}

/// Sprawdza `asone-addon.json`: znane pola, typy i zakresy. Błąd opisuje pierwsze złe pole.
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(format!("asone-addon.json: plik za duży (limit {} KB)", MAX_MANIFEST >> 10));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("asone-addon.json: nieprawidłowy JSON: {e}"))?;
    let Value::Object(map) = value else {
        return Err("asone-addon.json: oczekiwano obiektu JSON".into());
    };
    let format = map.get("format").ok_or_else(|| field_error("format", "wymagane"))?;
    let format = format.as_u64().ok_or_else(|| field_error("format", "oczekiwano liczby"))?;
    if format > FORMAT {
        return Err(field_error("format", "ten dodatek wymaga nowszego AsOne"));
    }
    if format != FORMAT {
        return Err(field_error("format", "poza zakresem"));
    }
    only_known(&map, &["format", "id", "name", "version", "code", "api", "browser", "export", "network"], "")?;
    let id = required_text(&map, "id")?;
    if !valid_id(&id) {
        return Err(field_error("id", "tylko małe litery a–z, cyfry i myślniki (do 64 znaków)"));
    }
    let name = required_text(&map, "name")?;
    let name_chars = name.trim().chars().count();
    if name.trim() != name || name_chars == 0 || name_chars > 60 || name.chars().any(char::is_control) {
        return Err(field_error("name", "od 1 do 60 znaków, bez znaków sterujących"));
    }
    let version = required_text(&map, "version")?;
    if !valid_version(&version) {
        return Err(field_error("version", "np. 1.0.2 (same cyfry i kropki)"));
    }
    let code = optional_text(&map, "code")?;
    if let Some(code) = &code
        && (!valid_path(code) || !code.ends_with(".wasm"))
    {
        return Err(field_error("code", "ścieżka do pliku .wasm w folderze dodatku"));
    }
    let api = match map.get("api") {
        None => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| field_error("api", "oczekiwano liczby"))?),
    };
    match (&code, api) {
        (Some(_), None) => return Err(field_error("api", "potrzebne razem z „code”")),
        (None, Some(_)) => return Err(field_error("code", "potrzebne razem z „api”")),
        (_, Some(api)) if api > API => return Err(field_error("api", "ten dodatek wymaga nowszego AsOne")),
        (_, Some(api)) if api != API => return Err(field_error("api", "poza zakresem")),
        _ => {}
    }
    let chrome_id = match map.get("browser") {
        None => None,
        Some(Value::Object(browser)) => {
            only_known(browser, &["chrome_id"], "browser.")?;
            match browser.get("chrome_id") {
                None => None,
                Some(Value::String(id)) if id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)) => Some(id.clone()),
                Some(_) => return Err(field_error("browser.chrome_id", "32 litery a–p")),
            }
        }
        Some(_) => return Err(field_error("browser", "oczekiwano obiektu")),
    };
    let export = match map.get("export") {
        None => None,
        Some(Value::Object(export)) => Some(parse_export(export)?),
        Some(_) => return Err(field_error("export", "oczekiwano obiektu")),
    };
    let network = match map.get("network") {
        None => Vec::new(),
        Some(Value::Array(list)) if list.len() <= 20 => list
            .iter()
            .map(|v| v.as_str().filter(|s| valid_origin(s)).map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| field_error("network", "adresy https://host[:port], najwyżej 20"))?,
        Some(_) => return Err(field_error("network", "adresy https://host[:port], najwyżej 20")),
    };
    Ok(Manifest { id, name, version, code, api, chrome_id, export, network })
}

fn only_known(map: &Map<String, Value>, known: &[&str], prefix: &str) -> Result<(), String> {
    match map.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => {
            let field = format!("{prefix}{key}");
            Err(format!("asone-addon.json: nieznane pole „{field}”"))
        }
        None => Ok(()),
    }
}

fn required_text(map: &Map<String, Value>, field: &str) -> Result<String, String> {
    optional_text(map, field)?.ok_or_else(|| field_error(field, "wymagane"))
}

fn optional_text(map: &Map<String, Value>, field: &str) -> Result<Option<String>, String> {
    match map.get(field) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(field_error(field, "oczekiwano tekstu")),
    }
}

fn parse_export(map: &Map<String, Value>) -> Result<ExportProfile, String> {
    only_known(map, &["format", "max_bytes", "min_size", "max_size", "file_name"], "export.")?;
    let format = match map.get("format") {
        None => None,
        Some(v) => Some(match v.as_str() {
            Some("jpeg" | "jpg") => OutputFormat::Jpeg,
            Some("png") => OutputFormat::Png,
            Some("webp") => OutputFormat::WebP,
            _ => return Err(field_error("export.format", "jpeg, png albo webp")),
        }),
    };
    let max_bytes = match map.get("max_bytes") {
        None => None,
        Some(v) => {
            Some(v.as_u64().filter(|n| (1024..=100 << 20).contains(n)).ok_or_else(|| field_error("export.max_bytes", "poza zakresem"))?)
        }
    };
    let size = |field: &str| -> Result<Option<[u32; 2]>, String> {
        let Some(v) = map.get(field) else { return Ok(None) };
        let pair = v.as_array().filter(|a| a.len() == 2).and_then(|a| {
            let n = |i: usize| a[i].as_u64().filter(|n| (1..=30_000).contains(n)).map(|n| n as u32);
            Some([n(0)?, n(1)?])
        });
        pair.map(Some).ok_or_else(|| field_error(&format!("export.{field}"), "poza zakresem"))
    };
    let min_size = size("min_size")?;
    let max_size = size("max_size")?;
    if let (Some(min), Some(max)) = (min_size, max_size)
        && (min[0] > max[0] || min[1] > max[1])
    {
        return Err(field_error("export.min_size", "najmniejszy wymiar większy od największego"));
    }
    let file_name = match map.get("file_name") {
        None => None,
        Some(Value::String(name))
            if name.contains("{n}") && name.chars().count() <= 100 && !name.chars().any(|c| c.is_control() || "/\\:".contains(c)) =>
        {
            Some(name.clone())
        }
        Some(_) => return Err(field_error("export.file_name", "nazwa z numerem zdjęcia, bez ścieżek, do 100 znaków")),
    };
    Ok(ExportProfile { format, max_bytes, min_size, max_size, file_name })
}

/// Identyfikator dodatku: `kontrola-jakosci`, `asone2` – małe litery a–z, cyfry, pojedyncze myślniki w środku.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (1..=4).contains(&parts.len()) && parts.iter().all(|p| (1..=9).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Ścieżka pliku w folderze dodatku: względna, z `/`, bez `.`, `..`, `\`, `:` i znaków sterujących.
fn valid_path(path: &str) -> bool {
    (1..=200).contains(&path.len())
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// `https://host[:port]` bez ścieżki: host z liter a–z, cyfr, kropek i myślników.
fn valid_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("https://") else { return false };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let host_ok = (1..=253).contains(&host.len())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    let port_ok = port
        .is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0));
    host_ok && port_ok
}

/// Dodatek z folderu (tryb dewelopera, `asone-cli plugin pack`): `asone-addon.json` i plik kodu, bez podpisu.
pub fn read_folder(dir: &Path) -> Result<Plugin, String> {
    let manifest_bytes = read_regular(&dir.join(MANIFEST), MAX_MANIFEST)?;
    let manifest = parse_manifest(&manifest_bytes)?;
    let mut files = BTreeMap::from([(MANIFEST.to_string(), manifest_bytes)]);
    if let Some(code) = &manifest.code {
        let path = dir.join(code);
        // Bez wychodzenia z folderu przez dowiązania symboliczne.
        let inside = match (dir.canonicalize(), path.canonicalize()) {
            (Ok(root), Ok(file)) => file.starts_with(root),
            (_, Err(e)) => return Err(format!("Brak pliku kodu {code}: {e}")),
            (Err(e), _) => return Err(format!("{}: {e}", dir.display())),
        };
        if !inside {
            return Err(format!("Plik kodu {code} jest poza folderem dodatku"));
        }
        files.insert(code.clone(), read_regular(&path, MAX_PACKAGE)?);
    }
    Ok(Plugin { manifest, signer: Signer::Unsigned, files })
}

/// Zwykły plik (nie dowiązanie, nie urządzenie) do `max` bajtów.
fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: to nie jest zwykły plik", path.display()));
    }
    if meta.len() > max {
        return Err(format!("{}: plik za duży (limit {} MB)", path.display(), max >> 20));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(max + 1).read_to_end(&mut bytes)).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!("{}: plik za duży (limit {} MB)", path.display(), max >> 20));
    }
    Ok(bytes)
}

/// Otwiera paczkę `.asone`: sprawdza budowę, opis, komplet plików i – jeśli jest – podpis.
/// `trusted` to lista zaufanych kluczy (w programie [`TRUSTED_KEYS`]).
pub fn open_package(bytes: &[u8], trusted: &[TrustedKey]) -> Result<Plugin, String> {
    if bytes.len() as u64 > MAX_PACKAGE {
        return Err(format!("Paczka za duża (limit {} MB)", MAX_PACKAGE >> 20));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("To nie jest paczka dodatku AsOne: {e}"))?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!("Za dużo plików w paczce (limit {MAX_ENTRIES})"));
    }
    let mut files = BTreeMap::new();
    // Pliki bez kompresji zajmują razem najwyżej tyle, co paczka – więcej znaczy, że wpisy wskazują te same dane
    // (bez tej granicy 16 takich wpisów zajęłoby w pamięci 16 razy więcej niż paczka).
    let mut left = bytes.len() as u64;
    for i in 0..archive.len() {
        // Surowe dane: paczka jest bez kompresji, a skróty i podpis sprawdzają treść.
        let mut entry = archive.by_index_raw(i).map_err(|e| format!("Uszkodzona paczka: {e}"))?;
        let name = entry.name().map_err(|e| format!("Uszkodzona paczka: {e}"))?.into_owned();
        if entry.is_dir() {
            continue;
        }
        if !valid_path(&name) || entry.is_symlink() {
            return Err(format!("Niedozwolona nazwa w paczce: {name}"));
        }
        if entry.encrypted() || entry.compression() != zip::CompressionMethod::Stored {
            return Err("Paczka musi być bez kompresji i szyfrowania – zbuduj ją poleceniem asone-cli plugin pack".into());
        }
        let mut data = Vec::new();
        entry.by_ref().take(left + 1).read_to_end(&mut data).map_err(|e| format!("Uszkodzona paczka: {e}"))?;
        left =
            left.checked_sub(data.len() as u64).ok_or_else(|| "Uszkodzona paczka: pliki zajmują więcej miejsca niż paczka".to_string())?;
        if files.insert(name.clone(), data).is_some() {
            return Err(format!("Plik {name} występuje w paczce dwa razy"));
        }
    }
    let signature = files.remove(SIGNATURE);
    let manifest = parse_manifest(files.get(MANIFEST).ok_or_else(|| format!("W paczce brak pliku {MANIFEST}"))?)?;
    let expected = manifest.files();
    if let Some(extra) = files.keys().find(|name| !expected.contains(&name.as_str())) {
        return Err(format!("Nieoczekiwany plik w paczce: {extra}"));
    }
    if let Some(missing) = expected.iter().find(|name| !files.contains_key(**name)) {
        return Err(format!("W paczce brak pliku {missing}"));
    }
    let signer = match signature {
        None => Signer::Unsigned,
        Some(signature) => verify(&signature, &files, trusted)?,
    };
    Ok(Plugin { manifest, signer, files })
}

/// Treść podpisu: nagłówek i wiersze `skrót  ścieżka` w kolejności ścieżek (jak `sha256sum`).
fn signed_message(hashes: &BTreeMap<String, String>) -> Vec<u8> {
    let mut message = SIGNED_HEADER.to_string();
    for (path, hash) in hashes {
        message.push_str(&format!("{hash}  {path}\n"));
    }
    message.into_bytes()
}

fn hashes(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    files.iter().map(|(path, data)| (path.clone(), hex(&Sha256::digest(data)))).collect()
}

fn verify(signature: &[u8], files: &BTreeMap<String, Vec<u8>>, trusted: &[TrustedKey]) -> Result<Signer, String> {
    let broken = |why: &str| format!("Podpis paczki jest nieprawidłowy: {why}");
    let value: Value = serde_json::from_slice(signature).map_err(|_| broken("zły plik podpisu"))?;
    let Value::Object(map) = value else { return Err(broken("zły plik podpisu")) };
    if map.get("format").and_then(Value::as_u64) != Some(FORMAT) || map.len() != 4 {
        return Err(broken("zły plik podpisu"));
    }
    let key = map.get("key").and_then(Value::as_str).and_then(unhex).filter(|k| k.len() == 32).ok_or_else(|| broken("zły klucz"))?;
    let sig =
        map.get("signature").and_then(Value::as_str).and_then(|s| BASE64.decode(s).ok()).ok_or_else(|| broken("zły zapis podpisu"))?;
    let listed: BTreeMap<String, String> = map
        .get("files")
        .and_then(Value::as_object)
        .and_then(|m| m.iter().map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect::<Option<_>>())
        .ok_or_else(|| broken("zła lista plików"))?;
    if listed != hashes(files) {
        return Err(broken("pliki paczki różnią się od podpisanych"));
    }
    UnparsedPublicKey::new(&ED25519, &key).verify(&signed_message(&listed), &sig).map_err(|_| broken("podpis nie pasuje do klucza"))?;
    let key = hex(&key);
    Ok(match trusted.iter().find(|t| t.public.eq_ignore_ascii_case(&key)) {
        Some(t) => Signer::Trusted(t.owner),
        None => Signer::Unknown(key[..16].to_string()),
    })
}

/// Klucz do podpisywania paczek (Ed25519, PKCS#8 w PEM – ten sam zapis co `openssl genpkey -algorithm ed25519`).
pub struct SigningKey(Ed25519KeyPair);

impl SigningKey {
    /// Nowy klucz; wynik to PEM do zapisania w pliku tylko dla właściciela.
    pub fn generate() -> Result<String, String> {
        let pkcs8 =
            Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).map_err(|_| "Nie udało się utworzyć klucza".to_string())?;
        let body = BASE64.encode(pkcs8.as_ref());
        let lines: Vec<&str> = body.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
        Ok(format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", lines.join("\n")))
    }

    pub fn from_pem(pem: &str) -> Result<Self, String> {
        let body: String = pem.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("-----")).collect();
        let der = BASE64.decode(body).map_err(|_| "Zły plik klucza (oczekiwano PEM)".to_string())?;
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der).map(Self).map_err(|_| "Zły plik klucza (oczekiwano klucza Ed25519)".to_string())
    }

    /// Klucz publiczny (64 znaki szesnastkowe) – do listy [`TRUSTED_KEYS`].
    pub fn public_hex(&self) -> String {
        hex(self.0.public_key().as_ref())
    }
}

/// Buduje paczkę `.asone` z dodatku; z kluczem – podpisaną. Pliki w stałej kolejności i bez dat, więc ta sama
/// treść daje ten sam plik.
pub fn pack(plugin: &Plugin, key: Option<&SigningKey>) -> Result<Vec<u8>, String> {
    let mut entries: Vec<(String, Vec<u8>)> = plugin.files.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some(key) = key {
        let listed = hashes(&plugin.files);
        let sig = key.0.sign(&signed_message(&listed));
        let doc = json!({ "format": FORMAT, "key": key.public_hex(), "signature": BASE64.encode(sig.as_ref()), "files": listed });
        let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n";
        entries.push((SIGNATURE.to_string(), text.into_bytes()));
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).unix_permissions(0o644);
    for (name, data) in entries {
        zip.start_file(name, options).map_err(|e| e.to_string())?;
        zip.write_all(&data).map_err(|e| e.to_string())?;
    }
    let bytes = zip.finish().map_err(|e| e.to_string())?.into_inner();
    if bytes.len() as u64 > MAX_PACKAGE {
        return Err(format!("Paczka za duża (limit {} MB)", MAX_PACKAGE >> 20));
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WASM: &[u8] = b"\0asm\x01\0\0\0";

    fn manifest(extra: &str) -> String {
        format!(r#"{{"format": 1, "id": "kontrola-jakosci", "name": "Kontrola jakości", "version": "0.1.0"{extra}}}"#)
    }

    fn plugin(extra: &str, code: Option<&[u8]>) -> Plugin {
        let text = manifest(extra);
        let mut files = BTreeMap::from([(MANIFEST.to_string(), text.clone().into_bytes())]);
        if let Some(code) = code {
            files.insert("dodatek.wasm".into(), code.to_vec());
        }
        Plugin { manifest: parse_manifest(text.as_bytes()).unwrap(), signer: Signer::Unsigned, files }
    }

    fn test_key() -> SigningKey {
        SigningKey::from_pem(&SigningKey::generate().unwrap()).unwrap()
    }

    #[test]
    fn opis_dodatku() {
        let full = manifest(
            r#", "code": "bin/dodatek.wasm", "api": 1, "browser": {"chrome_id": "abcdefghijklmnopabcdefghijklmnop"},
            "export": {"format": "jpeg", "max_bytes": 3145728, "min_size": [800, 800], "max_size": [2000, 2000], "file_name": "{n}.jpg"},
            "network": ["https://dav.example.org", "https://localhost:8443"]"#,
        );
        let m = parse_manifest(full.as_bytes()).unwrap();
        assert_eq!(m.id, "kontrola-jakosci");
        assert_eq!(m.code.as_deref(), Some("bin/dodatek.wasm"));
        assert_eq!(m.chrome_id.as_deref(), Some("abcdefghijklmnopabcdefghijklmnop"));
        assert_eq!(m.export.as_ref().and_then(|e| e.format), Some(OutputFormat::Jpeg));
        assert_eq!(m.network.len(), 2);
        assert_eq!(m.files(), vec![MANIFEST, "bin/dodatek.wasm"]);
        let minimal = parse_manifest(manifest("").as_bytes()).unwrap();
        assert_eq!((minimal.code, minimal.api, minimal.chrome_id, minimal.export), (None, None, None, None));
    }

    #[test]
    fn zle_opisy() {
        let bad = |extra: &str, part: &str| {
            let err = parse_manifest(manifest(extra).as_bytes()).unwrap_err();
            assert!(err.contains(part), "{extra}: {err}");
        };
        bad(r#", "nowe": 1"#, "nieznane pole „nowe”");
        bad(r#", "code": "../x.wasm", "api": 1"#, "„code”");
        bad(r#", "code": "x.js", "api": 1"#, "„code”");
        bad(r#", "code": "x.wasm""#, "„api”");
        bad(r#", "api": 1"#, "„code”");
        bad(r#", "code": "x.wasm", "api": 2"#, "wymaga nowszego AsOne");
        bad(r#", "browser": {"chrome_id": "ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP"}"#, "browser.chrome_id");
        bad(r#", "browser": {"firefox_id": "x"}"#, "nieznane pole „browser.firefox_id”");
        bad(r#", "export": {"format": "gif"}"#, "export.format");
        bad(r#", "export": {"min_size": [900, 900], "max_size": [800, 800]}"#, "export.min_size");
        bad(r#", "export": {"file_name": "zdjecie.jpg"}"#, "export.file_name");
        bad(r#", "export": {"file_name": "../{n}.jpg"}"#, "export.file_name");
        bad(r#", "network": ["http://dav.example.org"]"#, "network");
        bad(r#", "network": ["https://dav.example.org/sciezka"]"#, "network");
        for (text, part) in [
            (r#"{"format": 2}"#, "wymaga nowszego AsOne"),
            (r#"{"id": "x"}"#, "„format” – wymagane"),
            (r#"{"format": 1, "id": "Duze-Litery", "name": "a", "version": "1"}"#, "„id”"),
            (r#"{"format": 1, "id": "a--b", "name": "a", "version": "1"}"#, "„id”"),
            (r#"{"format": 1, "id": "a", "name": " a", "version": "1"}"#, "„name”"),
            (r#"{"format": 1, "id": "a", "name": "a", "version": "1.0-beta"}"#, "„version”"),
            ("[]", "oczekiwano obiektu"),
            ("{", "nieprawidłowy JSON"),
        ] {
            let err = parse_manifest(text.as_bytes()).unwrap_err();
            assert!(err.contains(part), "{text}: {err}");
        }
    }

    #[test]
    fn podpisana_paczka() {
        let key = test_key();
        let trusted = [TrustedKey { owner: "test", public: Box::leak(key.public_hex().into_boxed_str()) }];
        let p = plugin(r#", "code": "dodatek.wasm", "api": 1"#, Some(WASM));
        let bytes = pack(&p, Some(&key)).unwrap();
        assert_eq!(bytes, pack(&p, Some(&key)).unwrap(), "ta sama treść – ten sam plik");
        let opened = open_package(&bytes, &trusted).unwrap();
        assert_eq!(opened.signer, Signer::Trusted("test"));
        assert_eq!(opened.manifest, p.manifest);
        assert_eq!(opened.files, p.files);
        // Ten sam podpis, ale klucz spoza listy.
        assert!(matches!(open_package(&bytes, &[]).unwrap().signer, Signer::Unknown(k) if k.len() == 16));
        // Bez podpisu.
        assert_eq!(open_package(&pack(&p, None).unwrap(), &trusted).unwrap().signer, Signer::Unsigned);
    }

    /// Paczka z podanymi plikami – tak, jak mógłby ją złożyć ktoś inny.
    fn raw_zip(entries: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(method);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn entries(bytes: &[u8]) -> Entries {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..archive.len())
            .map(|i| {
                let mut f = archive.by_index(i).unwrap();
                let mut data = Vec::new();
                f.read_to_end(&mut data).unwrap();
                (f.name().unwrap().into_owned(), data)
            })
            .collect()
    }

    type Entries = Vec<(String, Vec<u8>)>;

    #[test]
    fn zmieniona_paczka() {
        let key = test_key();
        let p = plugin(r#", "code": "dodatek.wasm", "api": 1"#, Some(WASM));
        let good = entries(&pack(&p, Some(&key)).unwrap());
        let rebuild = |change: &dyn Fn(&mut Entries)| {
            let mut e = good.clone();
            change(&mut e);
            let refs: Vec<(&str, &[u8])> = e.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
            open_package(&raw_zip(&refs, zip::CompressionMethod::Stored), &[])
        };
        let err = |r: Result<Plugin, String>| r.unwrap_err();
        // Zmieniony kod.
        assert!(err(rebuild(&|e| e[1].1.push(0))).contains("różnią się od podpisanych"));
        // Dodatkowy plik.
        assert!(err(rebuild(&|e| e.push(("inny.txt".into(), b"x".to_vec())))).contains("Nieoczekiwany plik"));
        // Brak kodu.
        assert!(
            err(rebuild(&|e| {
                e.remove(1);
            }))
            .contains("brak pliku dodatek.wasm")
        );
        // Podpis z innego klucza: lista plików się zgadza, ale nie pasuje do klucza.
        let other = entries(&pack(&p, Some(&test_key())).unwrap());
        assert!(
            err(rebuild(&|e| {
                let mut sig: Value = serde_json::from_slice(&other[2].1).unwrap();
                sig["key"] = Value::String(key.public_hex());
                e[2].1 = serde_json::to_vec(&sig).unwrap();
            }))
            .contains("nie pasuje do klucza")
        );
        // Ścieżka wychodząca z folderu.
        assert!(err(rebuild(&|e| e[1].0 = "../dodatek.wasm".into())).contains("Niedozwolona nazwa"));
        // Nie-ZIP.
        assert!(open_package(b"to nie zip", &[]).unwrap_err().contains("To nie jest paczka"));
    }

    #[test]
    fn wpisy_ze_wspolnymi_danymi() {
        // Kilka wpisów wskazujących ten sam plik w paczce: odmowa, zanim pamięć urośnie ponad rozmiar paczki.
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("dodatek.wasm", options).unwrap();
        zip.write_all(&vec![0; 64 << 10]).unwrap();
        for i in 0..4 {
            zip.shallow_copy_file("dodatek.wasm", &format!("kopia{i}.wasm")).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        assert!(bytes.len() < 2 * (64 << 10));
        assert!(open_package(&bytes, &[]).unwrap_err().contains("więcej miejsca niż paczka"));
    }

    #[test]
    fn klucz_w_pem() {
        let pem = SigningKey::generate().unwrap();
        assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----\n"));
        let key = SigningKey::from_pem(&pem).unwrap();
        assert_eq!(key.public_hex().len(), 64);
        assert_eq!(SigningKey::from_pem(&pem).unwrap().public_hex(), key.public_hex());
        assert!(SigningKey::from_pem("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n").is_err());
        assert_eq!(unhex("0aff"), Some(vec![0x0a, 0xff]));
        assert_eq!(unhex("0g"), None);
    }

    #[test]
    fn zaufane_klucze() {
        for key in TRUSTED_KEYS {
            assert!(unhex(key.public).is_some_and(|k| k.len() == 32), "{}", key.owner);
        }
    }

    #[test]
    fn folder_dodatku() {
        let dir = std::env::temp_dir().join(format!("asone-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(MANIFEST), manifest(r#", "code": "dodatek.wasm", "api": 1"#)).unwrap();
        std::fs::write(dir.join("dodatek.wasm"), WASM).unwrap();
        std::fs::write(dir.join("ustawienia.local.json"), b"{}").unwrap();
        std::fs::write(dir.join("src/lib.rs"), b"").unwrap();
        let p = read_folder(&dir).unwrap();
        assert_eq!(p.files.keys().collect::<Vec<_>>(), vec![MANIFEST, "dodatek.wasm"], "tylko opis i kod");
        assert_eq!(p.signer, Signer::Unsigned);
        std::fs::remove_file(dir.join("dodatek.wasm")).unwrap();
        assert!(read_folder(&dir).unwrap_err().contains("Brak pliku kodu"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
