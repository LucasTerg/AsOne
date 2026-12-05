//! Zapasowy serwer modeli AI. Gdy oryginał (Hugging Face, unlimited.waifu2x.net) nie odda pliku, program po
//! cichu sięga po kopię – i przyjmuje ją tylko z sumą SHA-256 przypiętą niżej (taką jak oryginał), więc
//! podmieniony plik nie przejdzie. Gdy kopia też zawiedzie albo nie ma na niej pliku, użytkownik widzi zwykły
//! błąd oryginału. RMBG-2.0 z kopii pobiera się także bez tokenu Hugging Face (licencja BRIA obowiązuje
//! tak samo; program o niej informuje).
//!
//! Adres kopii jest podawany przy budowaniu w zmiennej `ASONE_MODEL_MIRROR` (w wydaniach z GitHub Actions –
//! sekret repozytorium). Bez niej (kompilacje lokalne, forki, testy w PR) program pobiera tylko z oryginału.
//!
//! Tu też pliki tymczasowe pobierania: osobny dla każdego pobierania, porzucone sprzątane ([`part_path`]).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

/// Pliki na kopii (ścieżka względem adresu bazowego) i ich SHA-256 – takie same jak oryginały
/// (RMBG-1.4 i LaMa zgodne z sumami podawanymi przez Hugging Face); waifu2x – wszystkie warianty do wyboru.
const FILES: &[(&str, &str)] = &[
    ("rmbg-1.4.onnx", "8cafcf770b06757c4eaced21b1a88e57fd2b66de01b8045f35f01535ba742e0f"),
    ("rmbg-2.0.onnx", "5b486f08200f513f460da46dd701db5fbb47d79b4be4b708a19444bcd4e79958"),
    ("lama-fp32.onnx", "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6"),
    ("waifu2x/waifu2x-swin_unet-art-noise0_scale2x.onnx", "186ac669573c326f07b74fe33c904e0f7e002f0f8bbc5b7d04971f1312536f56"),
    ("waifu2x/waifu2x-swin_unet-art-noise0_scale4x.onnx", "939d6c4cb5cf59debc52189748d9a4e59af6d39fec6d5eb9f83b55350feedd47"),
    ("waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx", "ac5d366c5ca73c58c40a0ecd7199298521867c9d374a27d57a4bd67a241c4885"),
    ("waifu2x/waifu2x-swin_unet-art-noise1_scale4x.onnx", "df680faf2fdf0d46927bd5ae6b89e774869fc4969569adc7874af19e11125c55"),
    ("waifu2x/waifu2x-swin_unet-art-noise2_scale2x.onnx", "42b43952b196eeb6962cdfa7d6c585f20c21b87bfa007c8ed657a8cff3f6cd23"),
    ("waifu2x/waifu2x-swin_unet-art-noise2_scale4x.onnx", "380ea6c7f907f3ddc54489e6b20effd4c8cbf2eff4ea5951e9028362372f04ad"),
    ("waifu2x/waifu2x-swin_unet-art-noise3_scale2x.onnx", "e52d51c0361402d4b9fd5e01ad9f14650983f5996b2670485c5beed7985c22fd"),
    ("waifu2x/waifu2x-swin_unet-art-noise3_scale4x.onnx", "ec057c6afeaf71c210732448e388911ccd098e8d74ab317254bf93ab48357350"),
    ("waifu2x/waifu2x-swin_unet-art-scale2x.onnx", "f5de9edfbc4ef273c962502ccd949e6d4e3b2a93db2c2f9cba5c795d19554342"),
    ("waifu2x/waifu2x-swin_unet-art-scale4x.onnx", "897e13e46c2637353abfdbddc52d77a29f26e3fe6d280edb380fc058a0f78f4f"),
    ("waifu2x/waifu2x-swin_unet-photo-noise0_scale2x.onnx", "5612ca55805d28023fd527c1c5c5d96c1c837e9694ef12a2aa359e73039ca689"),
    ("waifu2x/waifu2x-swin_unet-photo-noise0_scale4x.onnx", "a0b42f87f14831351dbd16cc187b14cd6f9a6448a9df7f4fb34eba656b1cc6b8"),
    ("waifu2x/waifu2x-swin_unet-photo-noise1_scale2x.onnx", "f8c818809730d47b5ffd41211071342f0f8985792c617188890cb46900644f95"),
    ("waifu2x/waifu2x-swin_unet-photo-noise1_scale4x.onnx", "5d1149a2c7928f0dd7cac9b00a42e0740c5a083da55335156242a26a9231e6db"),
    ("waifu2x/waifu2x-swin_unet-photo-noise2_scale2x.onnx", "c5e7b9933956d6095af5f7955fa3f239fb9d4878f73a66be1645da50661eefba"),
    ("waifu2x/waifu2x-swin_unet-photo-noise2_scale4x.onnx", "40d09d32385ca3c8ed486b0e74bab5b2d7c3eaf7e1772404695731140d6d2672"),
    ("waifu2x/waifu2x-swin_unet-photo-noise3_scale2x.onnx", "4e2d891c63ad22d654aca5030b05cb4e2429398f096ab527833c3a6e5adb32e4"),
    ("waifu2x/waifu2x-swin_unet-photo-noise3_scale4x.onnx", "7163317aaee06d281e9af4d0b234cf16c05a53915d77113b887a42c23cf9d7df"),
    ("waifu2x/waifu2x-swin_unet-photo-scale2x.onnx", "22a4880e452c22abde0ffbce1c125b0ddb7bdc4565f9745729a9037b273812ff"),
    ("waifu2x/waifu2x-swin_unet-photo-scale4x.onnx", "1fba74fffd33c014e3bbace651c400d8af73c619c16ddc81d1965919f1b916a7"),
];

/// Adres bazowy kopii z czasu budowania (w testach także ze zmiennej środowiskowej – testy na żywo).
fn base() -> Option<String> {
    #[cfg(test)]
    if let Ok(b) = std::env::var("ASONE_MODEL_MIRROR") {
        return Some(b);
    }
    option_env!("ASONE_MODEL_MIRROR").map(String::from)
}

/// Adres kopii pliku `rel` (np. `rmbg-1.4.onnx`, `waifu2x/…`) i oczekiwana suma SHA-256 – `None`, gdy kopii
/// nie ma albo nie ma na niej tego pliku.
pub fn source(rel: &str) -> Option<(String, &'static str)> {
    source_in(base().as_deref(), rel)
}

fn source_in(base: Option<&str>, rel: &str) -> Option<(String, &'static str)> {
    let base = base.map(|b| b.trim().trim_end_matches('/')).filter(|b| !b.is_empty())?;
    let &(name, sum) = FILES.iter().find(|(name, _)| *name == rel)?;
    Some((format!("{base}/{name}"), sum))
}

/// Plik tymczasowy jednego pobierania `dest`: obok niego (`rename` bez kopiowania), z numerem procesu i próby –
/// jak przy eksporcie. Dwa okna AsOne (albo dwa zadania naraz) pobierające ten sam model nie piszą do jednego pliku.
pub fn part_path(dest: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dest.with_file_name(format!(".{}.asone-{}-{n}.part", file_name(dest), std::process::id()))
}

/// Tworzy plik tymczasowy pobierania i blokuje go na czas zapisu (blokada znika z zamknięciem pliku albo końcem
/// procesu): [`remove_stale_parts`] nie ruszy pliku, który ktoś jeszcze pisze – choćby pobieranie stało.
pub fn create_part(part: &Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::File::create(part)?;
    // Dysk bez blokad (np. część udziałów sieciowych) – zostaje sam wiek pliku.
    let _ = file.try_lock();
    Ok(file)
}

/// Czy plik tymczasowy blokuje trwające pobieranie (także w innym oknie AsOne).
fn in_use(path: &Path) -> bool {
    match std::fs::File::open(path) {
        Ok(file) => matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        // Nie da się sprawdzić – lepiej zostawić.
        Err(_) => true,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Czy `file` to plik tymczasowy pobierania pliku `name`: z [`part_path`] albo wspólny `<name>.part` starszych wersji.
fn is_part_of(file: &str, name: &str) -> bool {
    file.strip_suffix(".part") == Some(name)
        || file
            .strip_prefix('.')
            .and_then(|r| r.strip_prefix(name))
            .and_then(|r| r.strip_prefix(".asone-"))
            .and_then(|r| r.strip_suffix(".part"))
            .and_then(|r| r.split_once('-'))
            .is_some_and(|(pid, n)| [pid, n].iter().all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
}

/// Po tylu minutach bez zmian plik tymczasowy uchodzi za porzucony – trwające pobieranie dopisuje co chwilę.
const STALE: Duration = Duration::from_secs(10 * 60);

/// Usuwa porzucone pliki tymczasowe pobierania `dest` (np. po zamknięciu programu w trakcie): tylko te, których
/// nikt nie zmieniał od 10 min i których nie blokuje trwające pobieranie ([`create_part`]) – także w innym oknie.
pub fn remove_stale_parts(dest: &Path) {
    let (Some(dir), name) = (dest.parent(), file_name(dest)) else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        if !is_part_of(&entry.file_name().to_string_lossy(), &name) {
            continue;
        }
        let stale = entry
            .metadata()
            .is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age >= STALE)));
        if stale && !in_use(&entry.path()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Suma SHA-256 szesnastkowo (małe litery), jak w [`FILES`].
pub fn hex_digest(hasher: Sha256) -> String {
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 bufora w pamięci.
pub fn sha256_hex(data: &[u8]) -> String {
    hex_digest(Sha256::new_with_prefix(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adres_kopii() {
        assert_eq!(source_in(None, "rmbg-1.4.onnx"), None);
        assert_eq!(source_in(Some(""), "rmbg-1.4.onnx"), None, "pusty sekret (fork, PR) = bez kopii");
        assert_eq!(source_in(Some("https://kopia.example/m"), "nieznany.onnx"), None);
        let (url, sum) = source_in(Some(" https://kopia.example/m/ "), "waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx").unwrap();
        assert_eq!(url, "https://kopia.example/m/waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx");
        assert!(sum.starts_with("ac5d366c"));
    }

    #[test]
    fn sumy_i_nazwy_plikow() {
        for (i, (name, sum)) in FILES.iter().enumerate() {
            assert!(sum.len() == 64 && sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{name}");
            assert!(FILES[i + 1..].iter().all(|(other, _)| other != name), "powtórzony {name}");
        }
        // Nazwy takie, jakich szukają pobierające moduły.
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::AiModel::Rmbg14.file_name()));
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::AiModel::Rmbg20.file_name()));
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::LAMA_FILE));
        // Każdy wariant waifu2x do wyboru w Preferencjach (rodzaj × odszumianie × skala).
        use crate::waifu2x::{NOISE_LEVELS, Style, Variant};
        for style in Style::ALL {
            for noise in NOISE_LEVELS {
                for scale in [2, 4] {
                    let name = format!("waifu2x/{}", Variant { style, noise, scale }.file_name());
                    assert!(FILES.iter().any(|(n, _)| *n == name), "brak {name}");
                }
            }
        }
        assert_eq!(FILES.len(), 3 + 20);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn pliki_tymczasowe_pobierania() {
        let dir = std::env::temp_dir().join(format!("asone-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = "rmbg-1.4.onnx";
        let dest = dir.join(name);
        // Każde pobieranie – własny plik, obok docelowego.
        let (a, b) = (part_path(&dest), part_path(&dest));
        assert_ne!(a, b);
        for p in [&a, &b] {
            assert_eq!(p.parent(), Some(dir.as_path()));
            assert!(is_part_of(&p.file_name().unwrap().to_string_lossy(), name), "{}", p.display());
        }
        assert!(is_part_of("rmbg-1.4.onnx.part", name)); // starsze wersje
        for f in [name, "lama-fp32.onnx.part", "rmbg-1.4.onnx.part.bak", ".rmbg-1.4.onnx.asone-1-x.part", ".rmbg-1.4.onnx.asone--1.part"] {
            assert!(!is_part_of(f, name), "{f}");
        }
        // Sprzątanie: tylko porzucone pliki tymczasowe tego modelu.
        let old = SystemTime::now() - Duration::from_secs(3600);
        let file = |n: &str, modified: Option<SystemTime>| {
            let p = dir.join(n);
            let f = std::fs::File::create(&p).unwrap();
            if let Some(t) = modified {
                f.set_modified(t).unwrap();
            }
            p
        };
        let stale = file(".rmbg-1.4.onnx.asone-1-0.part", Some(old));
        let legacy = file("rmbg-1.4.onnx.part", Some(old));
        let fresh = file(".rmbg-1.4.onnx.asone-2-0.part", None);
        let other = file("film.mkv.part", Some(old));
        let model = file(name, Some(old));
        // Pobieranie, które stoi ponad 10 min (np. wstrzymane okno), ale wciąż trzyma swój plik.
        let busy_path = dir.join(".rmbg-1.4.onnx.asone-3-0.part");
        let busy = create_part(&busy_path).unwrap();
        busy.set_modified(old).unwrap();
        // Dysk bez blokad: `create_part` zostawia wtedy sam wiek pliku – część o blokadzie pomijana.
        let locks = in_use(&busy_path);
        remove_stale_parts(&dest);
        assert!(!stale.exists() && !legacy.exists());
        assert!(fresh.exists() && other.exists() && model.exists());
        if locks {
            assert!(busy_path.exists());
            // Po zamknięciu (albo końcu procesu) blokada znika i plik jest sprzątany.
            drop(busy);
            remove_stale_parts(&dest);
        }
        assert!(!busy_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
