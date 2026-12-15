//! Samoaktualizacja wersji AppImage.
//!
//! Gdy AsOne działa jako AppImage (zmienna `APPIMAGE` od środowiska AppImage), sprawdza najnowsze
//! wydanie na GitHubie, pobiera nowy plik AppImage dla tej samej architektury, weryfikuje sumę
//! SHA-256 z `SHA256SUMS.txt` z wydania i zapisuje go w tym samym katalogu. Gdy nazwa pliku ma numer
//! wersji (`AsOne-0.1.29-x86_64.AppImage`), nowy plik dostaje nazwę nowego wydania, stary znika,
//! a wpis w menu (`io.github.lucasterg.AsOne.desktop`) i skróty na pulpicie od razu wskazują nowy
//! plik; pamięć menu KDE jest odświeżana (`kbuildsycoca6`). Nazwy bez numeru (np. z AM) zostają.
//! Działająca kopia czyta ze starego pliku do zamknięcia – „Uruchom ponownie” startuje nową.
//! AppImage ma też wbudowaną informację o aktualizacji (zsync) dla AppImageUpdate / GearLever.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Najnowsze wydanie (bez wersji roboczych).
const LATEST: &str = "https://api.github.com/repos/LucasTerg/AsOne/releases/latest";
/// Strona wydań – dla wersji innych niż AppImage.
pub const RELEASES_PAGE: &str = "https://github.com/LucasTerg/AsOne/releases/latest";

/// Nowsza wersja do pobrania.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub appimage_name: String,
    pub appimage_url: String,
    pub size: u64,
    pub sums_url: Option<String>,
}

/// Ścieżka działającego pliku AppImage (`None` – inna wersja: Flatpak, tar.gz, Windows…).
pub fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file())
}

/// `latest` nowsza niż `current` (wersje `a.b.c`, ewentualne „v” na początku pomijane).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.trim().trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parse(latest) > parse(current)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(600))).build().into()
}

/// Najnowsze wydanie, jeśli jest nowsze od tej wersji i ma AppImage dla tej architektury.
pub fn check() -> Result<Option<Release>, String> {
    let json = latest_json()?;
    let tag = json.get("tag_name").and_then(Value::as_str).ok_or(t!("Sprawdzanie aktualizacji: brak wersji w odpowiedzi"))?;
    if !is_newer(tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    release_from(&json).map(Some)
}

fn latest_json() -> Result<Value, String> {
    let mut resp = agent()
        .get(LATEST)
        .header("User-Agent", "AsOne-updater")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| t!("Sprawdzanie aktualizacji: {e}", e = e))?;
    let text = resp.body_mut().read_to_string().map_err(|e| t!("Sprawdzanie aktualizacji: {e}", e = e))?;
    serde_json::from_str(&text).map_err(|e| t!("Sprawdzanie aktualizacji: {e}", e = e))
}

/// Plik AppImage tej architektury i sumy kontrolne z opisu wydania (JSON API GitHuba).
fn release_from(json: &Value) -> Result<Release, String> {
    let tag = json.get("tag_name").and_then(Value::as_str).ok_or(t!("Sprawdzanie aktualizacji: brak wersji w odpowiedzi"))?;
    let version = tag.trim_start_matches('v').to_string();
    let assets = json.get("assets").and_then(Value::as_array).cloned().unwrap_or_default();
    let find = |name: &str| assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(name));
    let appimage_name = format!("AsOne-{version}-{}.AppImage", std::env::consts::ARCH);
    let asset = find(&appimage_name)
        .ok_or_else(|| t!("Wydanie {version} nie ma pliku {appimage_name}", version = version, appimage_name = appimage_name))?;
    let url = |a: &Value| a.get("browser_download_url").and_then(Value::as_str).map(String::from);
    Ok(Release {
        version,
        appimage_url: url(asset).ok_or(t!("Sprawdzanie aktualizacji: brak adresu pliku"))?,
        size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
        sums_url: find("SHA256SUMS.txt").and_then(url),
        appimage_name,
    })
}

/// Plik tymczasowy pobierania: ukryty, obok AppImage (ten sam system plików – podmiana jest atomowa).
/// Plik po aktualizacji: nazwa z numerem wersji (`AsOne-0.1.19-x86_64.appimage`) → nazwa nowego
/// wydania; inne nazwy (bez numeru, np. instalacja przez AM) zostają bez zmian.
fn updated_path(current: &Path, new_name: &str) -> PathBuf {
    let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut parts = name.splitn(3, '-');
    let versioned = match (parts.next(), parts.next(), parts.next()) {
        (Some(app), Some(ver), Some(_)) => {
            app.eq_ignore_ascii_case("asone") && ver.contains('.') && ver.chars().all(|c| c.is_ascii_digit() || c == '.')
        }
        _ => false,
    };
    if versioned { current.with_file_name(new_name) } else { current.to_path_buf() }
}

const DESK_ID: &str = "io.github.lucasterg.AsOne";

/// Treść pliku .desktop z `Exec=` przestawionym ze starej ścieżki AppImage na nową (argumenty po ścieżce
/// zostają, bez argumentów – `%F`); `None`, gdy wpis wskazuje gdzie indziej (albo nowej ścieżki nie da się
/// bezpiecznie zapisać w `Exec=`).
fn rewrite_exec(desktop: &str, old: &Path, new: &Path) -> Option<String> {
    let (old, new) = (old.to_str()?, new.to_str()?);
    if new.contains(['"', '`', '$', '\\', '%', '\n']) {
        return None;
    }
    let mut changed = false;
    let mut out = String::with_capacity(desktop.len() + 16);
    for line in desktop.lines() {
        let args = line
            .strip_prefix("Exec=")
            .map(|cmd| cmd.trim_start().trim_start_matches('"'))
            .and_then(|cmd| cmd.strip_prefix(old))
            .filter(|rest| rest.is_empty() || rest.starts_with(['"', ' ']))
            .map(|rest| rest.strip_prefix('"').unwrap_or(rest).trim());
        if let Some(args) = args {
            changed = true;
            out.push_str(&format!("Exec=\"{new}\" {}", if args.is_empty() { "%F" } else { args }));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    changed.then_some(out)
}

/// Wpis w menu i skróty na pulpicie wskazujące stary plik → nowy; potem odświeżenie menu (KDE i inne).
fn update_desktop_entries(old: &Path, new: &Path) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    let apps = data.join("applications");
    let mut files = vec![apps.join(format!("{DESK_ID}.desktop"))];
    for dir in [home.join("Desktop"), home.join("Pulpit")] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            files.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")));
        }
    }
    let mut menu_changed = false;
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let Some(updated) = rewrite_exec(&text, old, new) else { continue };
        let tmp = file.with_extension("desktop.tmp");
        if std::fs::write(&tmp, updated).is_ok() && std::fs::rename(&tmp, &file).is_ok() {
            menu_changed |= file.starts_with(&apps);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    if menu_changed {
        let quiet = |cmd: &str, args: &[&std::ffi::OsStr]| {
            let _ =
                std::process::Command::new(cmd).args(args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        };
        quiet("update-desktop-database", &[apps.as_os_str()]);
        // KDE trzyma menu w pamięci podręcznej (ksycoca) – bez tego potrafi uruchamiać starą ścieżkę.
        quiet("kbuildsycoca6", &[]);
        quiet("kbuildsycoca5", &[]);
    }
}

fn part_path(current: &Path) -> PathBuf {
    let name = current.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "AsOne.AppImage".into());
    current.with_file_name(format!(".{name}.part"))
}

/// Pobiera nowy AppImage, sprawdza SHA-256 i podmienia plik pod tą samą ścieżką (zwraca ją).
/// `progress` – 0–1000.
pub fn install(release: &Release, current: &Path, progress: &AtomicU32) -> Result<PathBuf, String> {
    let target = updated_path(current, &release.appimage_name);
    let part = part_path(current);
    let result = (|| -> Result<(), String> {
        let mut resp =
            agent().get(&release.appimage_url).header("User-Agent", "AsOne-updater").call().map_err(|e| t!("Pobieranie: {e}", e = e))?;
        let total = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(release.size)
            .max(1);
        let mut reader = resp.body_mut().with_config().limit(1 << 31).reader();
        let mut file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| t!("Pobieranie: {e}", e = e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(|e| t!("Zapis: {e}", e = e))?;
            done += n as u64;
            progress.store(((done * 1000) / total).min(999) as u32, Ordering::Relaxed);
        }
        file.flush().map_err(|e| t!("Zapis: {e}", e = e))?;
        drop(file);
        if let Some(sums) = &release.sums_url {
            let mut resp = agent().get(sums).header("User-Agent", "AsOne-updater").call().map_err(|e| t!("Sumy kontrolne: {e}", e = e))?;
            let text = resp.body_mut().read_to_string().map_err(|e| t!("Sumy kontrolne: {e}", e = e))?;
            let expected = expected_sum(&text, &release.appimage_name).ok_or(t!("Sumy kontrolne: brak pliku w SHA256SUMS.txt"))?;
            let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if !got.eq_ignore_ascii_case(&expected) {
                return Err(t!("Pobrany plik ma złą sumę kontrolną – aktualizacja przerwana").into());
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| t!("Uprawnienia: {e}", e = e))?;
        }
        std::fs::rename(&part, &target).map_err(|e| t!("Zapis: {e}", e = e))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if target != current {
        // Nowa nazwa: menu i skróty od razu na nowy plik, stary znika (działająca kopia czyta go do zamknięcia).
        update_desktop_entries(current, &target);
        // Mostek na stałe: autostart na nowy plik (działający mostek sam przejdzie na nową wersję). Gdy wpisu nie
        // da się przestawić, stary plik zostaje – wpis dalej działa.
        #[cfg(not(target_os = "android"))]
        let keep_old = match crate::bridge::retarget(current, &target) {
            Ok(()) => false,
            Err(e) => {
                eprintln!("asone: {}", t!("Mostek na stałe: {e}", e = e));
                true
            }
        };
        #[cfg(target_os = "android")]
        let keep_old = false;
        if !keep_old {
            let _ = std::fs::remove_file(current);
        }
    }
    progress.store(1000, Ordering::Relaxed);
    Ok(target)
}

/// Suma z pliku `SHA256SUMS.txt` (`<hex>  <nazwa>`, opcjonalnie `*<nazwa>`).
fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| hash.trim().to_string())
    })
}

#[cfg(test)]
mod tests {
    /// Na żywo: plik z numerem wersji → nowa nazwa, stary znika, wpis w menu przestawiony.
    /// `cargo test -p asone zmiana_nazwy_na_zywo -- --ignored --test-threads=1` (zmienia HOME procesu testów)
    #[test]
    #[ignore = "pobiera najnowsze wydanie z GitHuba i zmienia HOME"]
    fn zmiana_nazwy_na_zywo() {
        let release = release_from(&latest_json().unwrap()).unwrap();
        let home = std::env::temp_dir().join(format!("asone-rename-{}", std::process::id()));
        let apps = home.join(".local/share/applications");
        std::fs::create_dir_all(&apps).unwrap();
        let current = home.join("AsOne-0.1.19-x86_64.appimage");
        std::fs::write(&current, b"stara wersja").unwrap();
        let desk = apps.join("io.github.lucasterg.AsOne.desktop");
        std::fs::write(&desk, format!("[Desktop Entry]\nName=AsOne\nExec=\"{}\" %F\n", current.display())).unwrap();
        // SAFETY: test uruchamiany pojedynczo (--test-threads=1), nic równolegle nie czyta środowiska.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::remove_var("XDG_DATA_HOME");
        }
        let path = install(&release, &current, &AtomicU32::new(0)).unwrap();
        assert_eq!(path, home.join(&release.appimage_name));
        assert!(path.is_file() && !current.exists(), "nowy plik jest, starego nie ma");
        let text = std::fs::read_to_string(&desk).unwrap();
        assert!(text.contains(&format!("Exec=\"{}\" %F", path.display())), "{text}");
        eprintln!("{} → {}\n{text}", current.display(), path.display());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn nazwa_po_aktualizacji() {
        let new = "AsOne-0.1.30-x86_64.AppImage";
        assert_eq!(updated_path(Path::new("/d/AsOne-0.1.19-x86_64.appimage"), new), Path::new("/d/AsOne-0.1.30-x86_64.AppImage"));
        assert_eq!(updated_path(Path::new("/d/asone-0.1.29-x86_64.AppImage"), new), Path::new("/d/AsOne-0.1.30-x86_64.AppImage"));
        for keep in ["/opt/asone/asone", "/d/AsOne.AppImage", "/d/AsOne-test-x86_64.appimage", "/d/Moje-AsOne-0.1.2.AppImage"] {
            assert_eq!(updated_path(Path::new(keep), new), Path::new(keep), "{keep}");
        }
    }

    #[test]
    fn wpis_w_menu_na_nowy_plik() {
        let (old, new) = (Path::new("/d/AsOne-0.1.19-x86_64.appimage"), Path::new("/d/AsOne-0.1.30-x86_64.AppImage"));
        let desk = "[Desktop Entry]\nName=AsOne\nExec=\"/d/AsOne-0.1.19-x86_64.appimage\" %F\nIcon=io.github.lucasterg.AsOne\n";
        let out = rewrite_exec(desk, old, new).unwrap();
        assert!(out.contains("Exec=\"/d/AsOne-0.1.30-x86_64.AppImage\" %F\n"), "{out}");
        assert!(out.contains("Icon=io.github.lucasterg.AsOne\n"));
        assert!(rewrite_exec("Exec=/d/AsOne-0.1.19-x86_64.appimage %F\n", old, new).is_some(), "bez cudzysłowu");
        assert!(rewrite_exec("Exec=\"/inny/AsOne.AppImage\" %F\n", old, new).is_none(), "inny plik");
        assert!(rewrite_exec("Exec=\"/d/AsOne-0.1.19-x86_64.appimage.bak\" %F\n", old, new).is_none(), "tylko pełna ścieżka");
        assert!(rewrite_exec(desk, old, Path::new("/d/z$/AsOne.AppImage")).is_none(), "niebezpieczna ścieżka");
        assert_eq!(
            rewrite_exec("Exec=/d/AsOne-0.1.19-x86_64.appimage\n", old, new).unwrap(),
            "Exec=\"/d/AsOne-0.1.30-x86_64.AppImage\" %F\n"
        );
        // Skrót z argumentami (np. stała nazwa produktu) – argumenty zostają.
        let named = "Exec=\"/d/AsOne-0.1.19-x86_64.appimage\" --name \"Kubek\" %F\n";
        assert_eq!(rewrite_exec(named, old, new).unwrap(), "Exec=\"/d/AsOne-0.1.30-x86_64.AppImage\" --name \"Kubek\" %F\n");
    }

    use super::*;

    #[test]
    fn porownanie_wersji() {
        assert!(is_newer("0.1.16", "0.1.15"));
        assert!(is_newer("v0.2.0", "0.1.99"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.15", "0.1.15"));
        assert!(!is_newer("0.1.14", "0.1.15"));
    }

    #[test]
    fn suma_z_pliku() {
        let sums = "aa11  AsOne-0.1.16-x86_64.AppImage\nbb22 *AsOne-0.1.16-aarch64.AppImage\n";
        assert_eq!(expected_sum(sums, "AsOne-0.1.16-x86_64.AppImage").as_deref(), Some("aa11"));
        assert_eq!(expected_sum(sums, "AsOne-0.1.16-aarch64.AppImage").as_deref(), Some("bb22"));
        assert_eq!(expected_sum(sums, "inny"), None);
    }

    /// Prawdziwe pobranie najnowszego AppImage (ok. 26 MB) w miejsce pliku testowego.
    /// `cargo test -p asone aktualizacja_na_zywo -- --ignored --nocapture`
    #[test]
    #[ignore = "pobiera najnowsze wydanie z GitHuba"]
    fn aktualizacja_na_zywo() {
        let release = release_from(&latest_json().unwrap()).unwrap();
        let dir = std::env::temp_dir().join(format!("asone-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let current = dir.join("AsOne-test-x86_64.appimage");
        std::fs::write(&current, b"stara wersja").unwrap();
        let progress = AtomicU32::new(0);
        let path = install(&release, &current, &progress).unwrap();
        assert_eq!(path, current, "ta sama ścieżka");
        let bytes = std::fs::read(&path).unwrap();
        eprintln!("{}: {} B, postęp {}", release.appimage_name, bytes.len(), progress.load(Ordering::Relaxed));
        assert_eq!(bytes.len() as u64, release.size);
        assert_eq!(&bytes[..4], b"\x7fELF");
        assert!(!part_path(&current).exists(), "bez pliku tymczasowego");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o111, 0o111);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plik_tymczasowy_obok() {
        assert_eq!(part_path(Path::new("/apps/AsOne-0.1.18-x86_64.appimage")), PathBuf::from("/apps/.AsOne-0.1.18-x86_64.appimage.part"));
    }
}
