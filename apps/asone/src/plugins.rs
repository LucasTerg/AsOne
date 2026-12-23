//! Zewnętrzne dodatki w Preferencjach (zgłoszenie #20, etap 1) – tylko desktop.
//!
//! Stan leży w katalogu danych AsOne, w podkatalogu `plugins`, wspólnym dla wszystkich okien:
//! - `<id>.asone` – kopie załadowanych paczek. Podpis jest sprawdzany przy każdym odczycie, więc podmieniony
//!   plik przestaje działać;
//! - `plugins.json` – tryb dewelopera i foldery załadowane w tym trybie (czytane na bieżąco z miejsca autora).
//!
//! Bez trybu dewelopera działają tylko paczki podpisane zaufanym kluczem
//! ([`asone_core::plugin::TRUSTED_KEYS`]); pozostałe zostają na liście z wyjaśnieniem i nie działają.
//! Format paczki i opisu: [`asone_core::plugin`].

use std::path::{Path, PathBuf};

use asone_core::plugin::{self, Manifest, Signer, TrustedKey};
use serde::{Deserialize, Serialize};

use crate::addons::{create_private_dir, write_private};

const DIR: &str = "plugins";
const STATE: &str = "plugins.json";
/// Blokada zmian `plugins.json` między oknami AsOne.
const LOCK: &str = "plugins.lock";

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    developer: bool,
    #[serde(default)]
    folders: Vec<PathBuf>,
}

/// Skąd jest dodatek.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Kopia paczki w katalogu danych AsOne.
    Package(PathBuf),
    /// Folder autora (tryb dewelopera).
    Folder(PathBuf),
}

/// Dodatek na liście w Preferencjach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub source: Source,
    /// Opis i podpis albo błąd odczytu.
    pub loaded: Result<(Manifest, Signer), String>,
    /// Działa: wczytany i dozwolony – podpisany zaufanym kluczem albo w trybie dewelopera.
    pub active: bool,
}

/// Lista w Preferencjach i błąd odczytu stanu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginList {
    pub developer: bool,
    pub items: Vec<Item>,
    pub error: Option<String>,
}

/// Dostęp do zewnętrznych dodatków w katalogu danych.
pub struct Plugins {
    root: Option<PathBuf>,
    /// Zaufane klucze – w programie [`plugin::TRUSTED_KEYS`].
    trusted: &'static [TrustedKey],
}

impl Default for Plugins {
    fn default() -> Self {
        Self { root: eframe::storage_dir("asone").map(|dir| dir.join(DIR)), trusted: plugin::TRUSTED_KEYS }
    }
}

impl Plugins {
    #[cfg(test)]
    fn with(root: PathBuf) -> Self {
        Self { root: Some(root), trusted: plugin::TRUSTED_KEYS }
    }

    fn root(&self) -> Result<&Path, String> {
        self.root.as_deref().ok_or_else(|| t!("Brak katalogu danych AsOne").to_string())
    }

    fn state(&self) -> Result<State, String> {
        let path = self.root()?.join(STATE);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Blokada do końca życia uchwytu: odczyt, zmiana i zapis stanu razem, więc dwa okna nie nadpiszą sobie zmian.
    fn lock(&self) -> Result<std::fs::File, String> {
        let root = self.root()?;
        create_private_dir(root)?;
        let path = root.join(LOCK);
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path);
        let file = file.map_err(|e| format!("{}: {e}", path.display()))?;
        file.lock().map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(file)
    }

    fn save(&self, state: &State) -> Result<(), String> {
        let root = self.root()?;
        create_private_dir(root)?;
        let text = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
        write_private(&root.join(STATE), &text)
    }

    /// Załadowane dodatki: paczki (z kontrolą podpisu) i foldery, po nazwie.
    pub fn list(&self) -> PluginList {
        let (state, error) = match self.state() {
            Ok(state) => (state, None),
            Err(e) => (State::default(), Some(e)),
        };
        let mut items = Vec::new();
        for path in self.packages() {
            let loaded = read_package(&path, self.trusted);
            let active = loaded.as_ref().is_ok_and(|(_, signer)| signer.trusted() || state.developer);
            items.push(Item { source: Source::Package(path), loaded, active });
        }
        for dir in &state.folders {
            let loaded = plugin::read_folder(dir).map(|p| (p.manifest, p.signer));
            let active = loaded.is_ok() && state.developer;
            items.push(Item { source: Source::Folder(dir.clone()), loaded, active });
        }
        // Ten sam identyfikator z dwóch miejsc (folder po zmianie opisu): działa pierwszy – paczka przed folderem.
        let mut ids = std::collections::HashSet::new();
        for item in &mut items {
            if let Ok((m, _)) = &item.loaded
                && !ids.insert(m.id.clone())
            {
                item.loaded = Err(t!("Dodatek „{id}” jest już załadowany z innego miejsca", id = m.id));
                item.active = false;
            }
        }
        items.sort_by_cached_key(|item| match &item.loaded {
            Ok((m, _)) => (0, m.name.to_lowercase()),
            Err(_) => (1, String::new()),
        });
        PluginList { developer: state.developer, items, error }
    }

    fn packages(&self) -> Vec<PathBuf> {
        let Ok(root) = self.root() else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
        let mut paths: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|ext| ext == plugin::EXTENSION)).collect();
        paths.sort();
        paths
    }

    /// „Załaduj…”: paczka `.asone` albo – w trybie dewelopera – folder dodatku. Paczka trafia do katalogu danych
    /// (ta sama nazwa `id` – aktualizacja), folder zostaje na miejscu. Wynik: nazwa dodatku.
    pub fn load(&self, path: &Path) -> Result<String, String> {
        let _lock = self.lock()?;
        let mut state = self.state()?;
        let existing = self.list().items;
        let taken = |id: &str, source: &Source| {
            existing.iter().any(|item| {
                let same_kind = matches!((&item.source, source), (Source::Package(_), Source::Package(_)));
                !same_kind && item.source != *source && item.loaded.as_ref().is_ok_and(|(m, _)| m.id == id)
            })
        };
        if path.is_dir() {
            if !state.developer {
                return Err(t!("Folder bez podpisu da się załadować tylko w trybie dewelopera.").to_string());
            }
            let dir = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
            let manifest = plugin::read_folder(&dir)?.manifest;
            if taken(&manifest.id, &Source::Folder(dir.clone())) {
                return Err(t!("Dodatek „{id}” jest już załadowany – najpierw go wyrzuć.", id = manifest.id));
            }
            if !state.folders.contains(&dir) {
                state.folders.push(dir);
                self.save(&state)?;
            }
            return Ok(manifest.name);
        }
        let bytes = read_limited(path)?;
        let package = plugin::open_package(&bytes, self.trusted)?;
        if !state.developer {
            match &package.signer {
                Signer::Trusted(_) => {}
                Signer::Unknown(_) => {
                    return Err(t!("Paczka podpisana nieznanym kluczem – załadujesz ją tylko w trybie dewelopera.").to_string());
                }
                Signer::Unsigned => return Err(t!("Paczka bez podpisu – załadujesz ją tylko w trybie dewelopera.").to_string()),
            }
        }
        let manifest = package.manifest;
        let target = self.root()?.join(format!("{}.{}", manifest.id, plugin::EXTENSION));
        if taken(&manifest.id, &Source::Package(target.clone())) {
            return Err(t!("Dodatek „{id}” jest już załadowany – najpierw go wyrzuć.", id = manifest.id));
        }
        // Zaufanej kopii nie zastępuje paczka bez zaufanego podpisu (np. wersja testowa w trybie dewelopera) – inaczej
        // po wyłączeniu trybu nie zostaje żadna działająca wersja. Najpierw „Wyrzuć”, świadomie.
        let replaces_trusted = existing
            .iter()
            .any(|item| matches!(&item.source, Source::Package(p) if *p == target) && item.loaded.as_ref().is_ok_and(|(_, s)| s.trusted()));
        if replaces_trusted && !package.signer.trusted() {
            return Err(t!(
                "Dodatek „{id}” jest załadowany z zaufanym podpisem – paczka bez niego go nie zastąpi. Najpierw go wyrzuć.",
                id = manifest.id
            ));
        }
        create_private_dir(self.root()?)?;
        write_private(&target, &bytes)?;
        Ok(manifest.name)
    }

    /// „Wyrzuć”: usuwa kopię paczki albo folder z listy (samego folderu nie rusza).
    pub fn remove(&self, source: &Source) -> Result<(), String> {
        match source {
            Source::Package(path) => {
                // Tylko pliki z naszego katalogu.
                if path.parent() != Some(self.root()?) {
                    return Err(t!("{path}: poza katalogiem dodatków", path = path.display()));
                }
                match std::fs::remove_file(path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
                    _ => Ok(()),
                }
            }
            Source::Folder(dir) => {
                let _lock = self.lock()?;
                let mut state = self.state()?;
                state.folders.retain(|d| d != dir);
                self.save(&state)
            }
        }
    }

    pub fn set_developer(&self, on: bool) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut state = self.state()?;
        state.developer = on;
        self.save(&state)
    }

    /// Działający dodatek współpracujący z dodatkiem przeglądarki o tym adresie (`chrome-extension://…`). Gdy jest ich
    /// kilka (np. folder w trybie dewelopera obok paczki) – najpierw podpisany zaufanym kluczem.
    pub fn for_origin(&self, origin: &str) -> Option<(Manifest, Signer)> {
        let id = origin.strip_prefix("chrome-extension://")?.trim_end_matches('/');
        self.list()
            .items
            .into_iter()
            .filter(|item| item.active)
            .filter_map(|item| item.loaded.ok())
            .filter(|(m, _)| m.chrome_id.as_deref() == Some(id))
            .min_by_key(|(_, signer)| !signer.trusted())
    }
}

fn read_package(path: &Path, trusted: &[TrustedKey]) -> Result<(Manifest, Signer), String> {
    let package = plugin::open_package(&read_limited(path)?, trusted)?;
    // Plik w katalogu dodatków nazywa się jak dodatek – inna nazwa to plik podrzucony obok.
    if path.file_stem().and_then(|s| s.to_str()) != Some(package.manifest.id.as_str()) {
        return Err(t!("Nazwa pliku nie pasuje do identyfikatora dodatku").to_string());
    }
    Ok((package.manifest, package.signer))
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() || meta.len() > plugin::MAX_PACKAGE {
        return Err(t!("To nie jest paczka dodatku AsOne (plik .asone do {mb} MB)", mb = plugin::MAX_PACKAGE >> 20));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(plugin::MAX_PACKAGE + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes)
}

/// Opis podpisu na liście i w oknie zgody.
pub fn signer_label(signer: &Signer) -> String {
    match signer {
        Signer::Trusted(owner) => t!("podpisany: {owner}", owner = owner),
        Signer::Unknown(key) => t!("nieznany klucz {key}…", key = key),
        Signer::Unsigned => t!("bez podpisu").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asone_core::plugin::{Plugin, SigningKey};
    use std::collections::BTreeMap;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asone-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(id: &str) -> String {
        format!(
            r#"{{"format": 1, "id": "{id}", "name": "Dodatek {id}", "version": "0.1.0", "browser": {{"chrome_id": "abcdefghijklmnopabcdefghijklmnop"}}}}"#
        )
    }

    /// Paczka niepodpisana albo podpisana kluczem spoza listy zaufanych (w testach lista jest pusta).
    fn package(dir: &Path, id: &str, signed: bool) -> PathBuf {
        let key = signed.then(|| SigningKey::from_pem(&SigningKey::generate().unwrap()).unwrap());
        package_with(dir, id, key.as_ref())
    }

    fn package_with(dir: &Path, id: &str, key: Option<&SigningKey>) -> PathBuf {
        let text = manifest(id);
        let p = Plugin {
            manifest: plugin::parse_manifest(text.as_bytes()).unwrap(),
            signer: Signer::Unsigned,
            files: BTreeMap::from([(plugin::MANIFEST.to_string(), text.into_bytes())]),
        };
        let path = dir.join(format!("{id}-pobrany.asone"));
        std::fs::write(&path, plugin::pack(&p, key).unwrap()).unwrap();
        path
    }

    #[test]
    fn bez_trybu_dewelopera_tylko_zaufane() {
        let tmp = temp("zaufane");
        let plugins = Plugins::with(tmp.join("plugins"));
        let unsigned = package(&tmp, "a", false);
        let unknown = package(&tmp, "b", true);
        assert!(plugins.load(&unsigned).unwrap_err().contains("bez podpisu"));
        assert!(plugins.load(&unknown).unwrap_err().contains("nieznanym kluczem"));
        let folder = tmp.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(plugin::MANIFEST), manifest("c")).unwrap();
        assert!(plugins.load(&folder).unwrap_err().contains("trybie dewelopera"));
        assert!(plugins.list().items.is_empty());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn tryb_dewelopera() {
        let tmp = temp("deweloper");
        let plugins = Plugins::with(tmp.join("plugins"));
        plugins.set_developer(true).unwrap();
        assert_eq!(plugins.load(&package(&tmp, "a", false)).unwrap(), "Dodatek a");
        let folder = tmp.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(plugin::MANIFEST), manifest("c")).unwrap();
        assert_eq!(plugins.load(&folder).unwrap(), "Dodatek c");
        // Ten sam identyfikator z innego źródła – odmowa; ta sama paczka jeszcze raz – aktualizacja.
        std::fs::write(folder.join(plugin::MANIFEST), manifest("a")).unwrap();
        // Folder zmieniony na identyfikator paczki: działa paczka, folder zostaje na liście z błędem.
        let list = plugins.list();
        assert_eq!(list.items.iter().filter(|item| item.active).count(), 1);
        assert!(list.items.iter().any(|item| matches!(&item.source, Source::Package(_)) && item.active));
        assert!(
            list.items.iter().any(
                |item| matches!(&item.source, Source::Folder(_)) && item.loaded.as_ref().is_err_and(|e| e.contains("z innego miejsca"))
            )
        );
        let other = tmp.join("inny");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(plugin::MANIFEST), manifest("a")).unwrap();
        assert!(plugins.load(&other).unwrap_err().contains("już załadowany"));
        std::fs::write(folder.join(plugin::MANIFEST), manifest("c")).unwrap();
        plugins.load(&package(&tmp, "a", false)).unwrap();
        let list = plugins.list();
        assert!(list.developer);
        assert_eq!(list.items.len(), 2);
        assert!(list.items.iter().all(|item| item.active));
        assert!(matches!(&list.items[0].source, Source::Package(p) if p.file_name().unwrap() == "a.asone"));
        // Rozpoznanie dodatku przeglądarki.
        assert!(plugins.for_origin("chrome-extension://abcdefghijklmnopabcdefghijklmnop/").is_some());
        assert!(plugins.for_origin("chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").is_none());
        // Bez trybu dewelopera zostają na liście, ale nie działają.
        plugins.set_developer(false).unwrap();
        let list = plugins.list();
        assert_eq!(list.items.len(), 2);
        assert!(list.items.iter().all(|item| !item.active));
        assert!(plugins.for_origin("chrome-extension://abcdefghijklmnopabcdefghijklmnop").is_none());
        // „Wyrzuć”: paczka znika z katalogu danych, folder tylko z listy.
        for item in &list.items {
            plugins.remove(&item.source).unwrap();
        }
        assert!(plugins.list().items.is_empty());
        assert!(folder.join(plugin::MANIFEST).exists());
        assert!(plugins.remove(&Source::Package(tmp.join("a-pobrany.asone"))).is_err(), "tylko pliki z katalogu dodatków");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn zaufana_kopia_nie_znika() {
        let tmp = temp("zaufana");
        let key = SigningKey::from_pem(&SigningKey::generate().unwrap()).unwrap();
        let public: &'static str = Box::leak(key.public_hex().into_boxed_str());
        let trusted: &'static [TrustedKey] = Box::leak(Box::new([TrustedKey { owner: "test", public }]));
        let plugins = Plugins { root: Some(tmp.join("plugins")), trusted };
        plugins.load(&package_with(&tmp, "a", Some(&key))).unwrap();
        plugins.set_developer(true).unwrap();
        // Ten sam dodatek przeglądarki w folderze, wyżej na liście: okno zgody pokazuje zaufaną paczkę.
        let folder = tmp.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(plugin::MANIFEST), manifest("0")).unwrap();
        plugins.load(&folder).unwrap();
        assert!(matches!(&plugins.list().items[0].source, Source::Folder(_)));
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
        assert!(matches!(plugins.for_origin(origin), Some((_, Signer::Trusted("test")))));
        plugins.remove(&Source::Folder(folder.canonicalize().unwrap())).unwrap();
        // W trybie dewelopera paczka bez zaufanego podpisu nie nadpisuje zaufanej kopii.
        assert!(plugins.load(&package(&tmp, "a", false)).unwrap_err().contains("zaufanym podpisem"));
        assert!(plugins.load(&package(&tmp, "a", true)).unwrap_err().contains("zaufanym podpisem"));
        let list = plugins.list();
        assert!(matches!(&list.items[0].loaded, Ok((_, Signer::Trusted("test")))));
        // Zaufana aktualizacja – tak; po „Wyrzuć” – także wersja testowa.
        plugins.load(&package_with(&tmp, "a", Some(&key))).unwrap();
        plugins.remove(&list.items[0].source).unwrap();
        plugins.load(&package(&tmp, "a", false)).unwrap();
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn podmieniony_plik_paczki() {
        let tmp = temp("podmiana");
        let plugins = Plugins::with(tmp.join("plugins"));
        plugins.set_developer(true).unwrap();
        plugins.load(&package(&tmp, "a", false)).unwrap();
        // Plik o innej nazwie niż identyfikator dodatku.
        std::fs::copy(tmp.join("plugins/a.asone"), tmp.join("plugins/b.asone")).unwrap();
        std::fs::write(tmp.join("plugins/c.asone"), b"zepsuty").unwrap();
        let list = plugins.list();
        assert_eq!(list.items.iter().filter(|item| item.active).count(), 1);
        assert_eq!(list.items.iter().filter(|item| item.loaded.is_err()).count(), 2);
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
