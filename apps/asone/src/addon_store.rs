//! Skąd wziąć dodatki AsOne (Preferencje › Dodatki przeglądarki › Pobierz dodatek).
//!
//! Dodatek do Thunderbirda AsOne pobiera sam: Thunderbird instaluje go z pliku `.xpi`, bez podpisu. Przyjmuje
//! tylko plik z sumą SHA-256 przypiętą niżej, więc podmieniony w wydaniu nie przejdzie. Firefox i Chrome instalują
//! na stałe tylko dodatki ze swoich katalogów – dla nich będzie tu adres strony w katalogu, nie plik.
//!
//! Przy nazwach programów są własne, neutralne ikony (koperta, globus), nie logo: zgodność z programem opisujemy
//! słowami (zasady znaków Mozilli i Google).

use std::path::PathBuf;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub use fetch::download;

/// Dodatek na liście do pobrania.
pub struct Addon {
    /// Programy, do których pasuje – nazwy własne, bez tłumaczenia.
    pub programs: &'static str,
    pub icon: Icon,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Mail,
    Browser,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// Plik do pobrania przez AsOne.
    File { url: &'static str, sha256: &'static str },
    /// Strona dodatku w katalogu przeglądarki, otwierana w przeglądarce.
    Page(&'static str),
    /// Dodatku nie ma jeszcze w katalogu.
    Soon,
}

pub const ADDONS: [Addon; 3] = [
    Addon {
        programs: "Thunderbird",
        icon: Icon::Mail,
        source: Source::File {
            url: "https://github.com/lukasz-sklad/asone-addons/releases/download/v0.1.1/asone-thunderbird-0.1.1.xpi",
            sha256: "0da97a83fe888f5aaba4b1a398630a5a6a20ce58373f3eb80f1e4ba1a596383e",
        },
    },
    Addon { programs: "Firefox", icon: Icon::Browser, source: Source::Page("https://addons.mozilla.org/firefox/addon/asone/") },
    Addon { programs: "Chrome, Brave, Edge", icon: Icon::Browser, source: Source::Soon },
];

/// Stan pobierania pliku dodatku.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Download {
    #[default]
    Idle,
    Running,
    Done(PathBuf),
    Failed(String),
}

/// Pobieranie – tylko desktop, jak cały odbiornik dodatków.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
mod fetch {
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Plik dodatku ma kilkadziesiąt kB – większa odpowiedź to na pewno nie on.
    const MAX_BYTES: u64 = 8 * 1024 * 1024;

    /// Pobiera plik dodatku do folderu `dir` i zwraca jego ścieżkę.
    pub fn download(url: &str, sha256: &str, dir: &Path) -> Result<PathBuf, String> {
        let name = url.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("asone-addon.xpi");
        // Ten sam plik pobrany wcześniej wystarczy – także zapisany pod kolejną nazwą. Tylko zwykły plik (odczyt
        // kolejki FIFO czekałby bez końca) i nie większy niż dodatek.
        let same = |path: &PathBuf| {
            path.metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
                && std::fs::read(path).is_ok_and(|bytes| crate::mirror::sha256_hex(&bytes) == sha256)
        };
        if let Some(path) = names(dir, name).find(same) {
            return Ok(path);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into();
        let mut resp = agent.get(url).header("User-Agent", "AsOne-addons").call().map_err(|e| t!("Pobieranie: {e}", e = e))?;
        let mut bytes = Vec::new();
        resp.body_mut().with_config().limit(MAX_BYTES).reader().read_to_end(&mut bytes).map_err(|e| t!("Pobieranie: {e}", e = e))?;
        if crate::mirror::sha256_hex(&bytes) != sha256 {
            return Err(t!("Pobrany plik ma złą sumę kontrolną – nie został zapisany.").into());
        }
        save_new(dir, name, &bytes).map_err(|e| t!("Zapis: {e}", e = e))
    }

    /// Kolejne nazwy pliku: `a.xpi`, `a (2).xpi`…
    fn names(dir: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "xpi"));
        (1..100).map(move |n| dir.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}).{ext}") }))
    }

    /// Zapisuje plik pod pierwszą wolną nazwą – cudzego pliku nie nadpisuje.
    fn save_new(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        for path in names(dir, name) {
            let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            if let Err(e) = file.write_all(bytes).and_then(|()| file.flush()) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            return Ok(path);
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    }
}

#[cfg(all(test, not(any(target_arch = "wasm32", target_os = "android"))))]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    /// Serwer na tym komputerze, który na każde z `requests` zapytań odpowiada tą samą treścią.
    fn serve(body: &'static [u8], requests: usize) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        format!("http://{addr}/dodatek-1.0.xpi")
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asone-dodatki-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn pobiera_i_sprawdza_sume() {
        let dir = temp_dir("ok");
        let sum = crate::mirror::sha256_hex(b"plik dodatku");
        // Serwer odpowiada raz: drugie wywołanie bierze plik zapisany za pierwszym.
        let url = serve(b"plik dodatku", 1);
        let path = download(&url, &sum, &dir).unwrap();
        assert_eq!(path, dir.join("dodatek-1.0.xpi"));
        assert_eq!(std::fs::read(&path).unwrap(), b"plik dodatku");
        assert_eq!(download(&url, &sum, &dir).unwrap(), path);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn inny_plik_nie_jest_zapisywany() {
        let dir = temp_dir("suma");
        let sum = crate::mirror::sha256_hex(b"plik dodatku");
        assert!(download(&serve(b"podmieniony plik", 1), &sum, &dir).is_err());
        assert!(!dir.exists(), "po złej sumie nic nie zostaje na dysku");
    }

    #[test]
    fn cudzy_plik_o_tej_nazwie_zostaje() {
        let dir = temp_dir("nazwa");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dodatek-1.0.xpi"), b"cudzy").unwrap();
        let sum = crate::mirror::sha256_hex(b"plik dodatku");
        let url = serve(b"plik dodatku", 1);
        let path = download(&url, &sum, &dir).unwrap();
        assert_eq!(path, dir.join("dodatek-1.0 (2).xpi"));
        assert_eq!(download(&url, &sum, &dir).unwrap(), path, "drugi raz bez kolejnej kopii");
        assert_eq!(std::fs::read(dir.join("dodatek-1.0.xpi")).unwrap(), b"cudzy");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Kolejka FIFO pod nazwą pliku: odczyt czekałby bez końca, więc program ją pomija i zapisuje obok.
    #[cfg(unix)]
    #[test]
    fn kolejka_fifo_nie_wstrzymuje_pobierania() {
        let dir = temp_dir("fifo");
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("dodatek-1.0.xpi");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel();
        let (url, target) = (serve(b"plik dodatku", 1), dir.clone());
        std::thread::spawn(move || tx.send(download(&url, &crate::mirror::sha256_hex(b"plik dodatku"), &target)));
        let path = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("pobieranie czeka na kolejkę FIFO").unwrap();
        assert_eq!(path, dir.join("dodatek-1.0 (2).xpi"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lista_dodatkow() {
        for addon in &ADDONS {
            match addon.source {
                Source::File { url, sha256 } => {
                    assert!(url.starts_with("https://") && url.is_ascii() && url.ends_with(".xpi"), "{url}");
                    assert!(sha256.len() == 64 && sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{sha256}");
                }
                Source::Page(url) => assert!(url.starts_with("https://") && url.is_ascii(), "{url}"),
                Source::Soon => {}
            }
        }
    }
}
