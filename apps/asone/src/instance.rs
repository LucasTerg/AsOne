//! Jedno okno programu (desktop, Preferencje › Interfejs).
//!
//! Okno z włączoną opcją nasłuchuje na lokalnym porcie TCP (tylko 127.0.0.1) i zapisuje port oraz
//! losowy token w pliku `instance` w katalogu danych AsOne (prawa tylko dla właściciela). Kolejne
//! uruchomienie (np. „Otwórz” w Dolphinie) najpierw próbuje przekazać pliki temu oknu: gdy dostanie
//! potwierdzenie, kończy się bez otwierania nowego okna. O tym, czy pliki zostaną przejęte, decyduje
//! więc działające okno – z wyłączoną opcją nie nasłuchuje i każde uruchomienie otwiera nowe okno.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossbeam_channel::Receiver;

const INFO_FILE: &str = "instance";
/// Ustawiona (np. przy uruchomieniu nowej wersji po aktualizacji) – zawsze nowe okno, bez przekazywania.
pub const NEW_WINDOW_ENV: &str = "ASONE_NEW_WINDOW";
const ACK: &[u8] = b"asone-ok";
/// Górna granica wiadomości (lista ścieżek) – chroni przed zalaniem pamięci.
const MAX_MESSAGE: u64 = 16 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);

fn info_path() -> Option<PathBuf> {
    eframe::storage_dir("asone").map(|dir| dir.join(INFO_FILE))
}

/// Wołane w `main` przed otwarciem okna: `true` – działające okno przejęło pliki (lista może być
/// pusta – wtedy tylko wychodzi na wierzch), więc nowe okno nie jest potrzebne.
pub fn forward(paths: &[PathBuf]) -> bool {
    if std::env::var_os(NEW_WINDOW_ENV).is_some() {
        return false;
    }
    let Some(info) = info_path() else { return false };
    let paths: Vec<PathBuf> = paths.iter().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone())).collect();
    forward_via(&info, &paths)
}

fn forward_via(info: &Path, paths: &[PathBuf]) -> bool {
    let Ok(text) = std::fs::read_to_string(info) else { return false };
    let Some((port, token)) = parse_info(&text) else { return false };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    if stream.write_all(&encode_message(token, paths)).is_err() || stream.shutdown(Shutdown::Write).is_err() {
        return false;
    }
    let mut ack = Vec::new();
    let _ = stream.take(ACK.len() as u64).read_to_end(&mut ack);
    ack == ACK
}

fn parse_info(text: &str) -> Option<(u16, &str)> {
    let (port, token) = text.trim().split_once(' ')?;
    let token = token.trim();
    (!token.is_empty()).then_some((port.parse().ok()?, token))
}

/// `token\n` + ścieżki zakończone bajtem 0.
fn encode_message(token: &str, paths: &[PathBuf]) -> Vec<u8> {
    let mut msg = format!("{token}\n").into_bytes();
    for p in paths {
        msg.extend_from_slice(&path_bytes(p));
        msg.push(0);
    }
    msg
}

fn decode_message(msg: &[u8], token: &str) -> Option<Vec<PathBuf>> {
    let nl = msg.iter().position(|&b| b == b'\n')?;
    if &msg[..nl] != token.as_bytes() {
        return None;
    }
    Some(msg[nl + 1..].split(|&b| b == 0).filter(|p| !p.is_empty()).map(path_from_bytes).collect())
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_bytes(b: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(b))
}

#[cfg(not(unix))]
fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_string_lossy().into_owned().into_bytes()
}

#[cfg(not(unix))]
fn path_from_bytes(b: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(b).into_owned())
}

/// Losowy token (bez dodatkowych zależności: `RandomState` ma losowe klucze z systemu).
fn new_token() -> String {
    use std::hash::{BuildHasher, RandomState};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let a = RandomState::new().hash_one((nanos, std::process::id()));
    let b = RandomState::new().hash_one((std::process::id(), nanos, a));
    format!("{a:016x}{b:016x}")
}

fn write_info(info: &Path, port: u16, token: &str) -> Result<(), String> {
    if let Some(dir) = info.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(info).map_err(|e| e.to_string())?;
    file.write_all(format!("{port} {token}\n").as_bytes()).map_err(|e| e.to_string())
}

/// Nasłuch działającego okna; zatrzymuje się i sprząta plik `instance` przy `Drop`.
struct Server {
    rx: Receiver<Vec<PathBuf>>,
    stop: Arc<AtomicBool>,
    port: u16,
    token: String,
    info: PathBuf,
}

impl Server {
    fn start(info: PathBuf, ctx: egui::Context) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = new_token();
        write_info(&info, port, &token)?;
        let (tx, rx) = crossbeam_channel::unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, token2) = (stop.clone(), token.clone());
        crate::platform::spawn_detached("instance", move || {
            for stream in listener.incoming() {
                if stop2.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(TIMEOUT));
                let _ = stream.set_write_timeout(Some(TIMEOUT));
                let mut msg = Vec::new();
                if (&mut stream).take(MAX_MESSAGE).read_to_end(&mut msg).is_err() {
                    continue;
                }
                if let Some(paths) = decode_message(&msg, &token2) {
                    let _ = stream.write_all(ACK);
                    let _ = tx.send(paths);
                    ctx.request_repaint();
                }
            }
        });
        Ok(Self { rx, stop, port, token, info })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Budzi `accept`, żeby wątek zauważył zatrzymanie.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(200));
        // Plik usuwamy tylko, gdy wskazuje jeszcze na to okno (inne mogło go już przejąć).
        if std::fs::read_to_string(&self.info).is_ok_and(|t| parse_info(&t).is_some_and(|(_, tok)| tok == self.token)) {
            let _ = std::fs::remove_file(&self.info);
        }
    }
}

/// Stan opcji „Jedno okno programu” w działającym oknie.
#[derive(Default)]
pub struct InstanceState {
    server: Option<Server>,
    /// Nie udało się uruchomić nasłuchu – bez ponawiania w każdej klatce (do zmiany opcji).
    failed: bool,
}

impl InstanceState {
    /// Uruchamia albo zatrzymuje nasłuch według opcji. Zwraca błąd (raz), gdy nasłuch nie wystartował.
    pub fn sync(&mut self, enabled: bool, ctx: &egui::Context) -> Option<String> {
        if !enabled {
            self.server = None;
            self.failed = false;
            return None;
        }
        if self.server.is_some() || self.failed {
            return None;
        }
        let started = info_path().ok_or_else(|| t!("brak katalogu danych").to_string()).and_then(|info| Server::start(info, ctx.clone()));
        match started {
            Ok(server) => {
                self.server = Some(server);
                None
            }
            Err(e) => {
                self.failed = true;
                Some(e)
            }
        }
    }

    /// Pliki z kolejnego uruchomienia (po jednej paczce).
    pub fn try_recv(&self) -> Option<Vec<PathBuf>> {
        self.server.as_ref()?.rx.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiadomosc_w_obie_strony() {
        let paths = vec![PathBuf::from("/zdjęcia/Kubek ASONE.jpg"), PathBuf::from("/a/b.png")];
        let msg = encode_message("abc", &paths);
        assert_eq!(decode_message(&msg, "abc"), Some(paths));
        assert_eq!(decode_message(&msg, "zly"), None);
        assert_eq!(decode_message(b"abc\n", "abc"), Some(Vec::new()));
        assert_eq!(parse_info("4567 tok\n"), Some((4567, "tok")));
        assert_eq!(parse_info("bez-portu"), None);
        assert_eq!(parse_info("12 "), None);
    }

    #[test]
    fn pliki_trafiaja_do_dzialajacego_okna() {
        let dir = std::env::temp_dir().join(format!("asone-instance-{}", std::process::id()));
        let info = dir.join(INFO_FILE);
        // Bez działającego okna – nikt nie przejmuje plików.
        assert!(!forward_via(&info, &[PathBuf::from("/x.jpg")]));

        let server = Server::start(info.clone(), egui::Context::default()).unwrap();
        let paths = vec![PathBuf::from("/x.jpg"), PathBuf::from("/folder")];
        assert!(forward_via(&info, &paths));
        assert_eq!(server.rx.recv_timeout(Duration::from_secs(3)).unwrap(), paths);

        // Zły token (np. plik po innym oknie) – bez potwierdzenia.
        std::fs::write(&info, format!("{} inny-token\n", server.port)).unwrap();
        assert!(!forward_via(&info, &paths));
        write_info(&info, server.port, &server.token).unwrap();

        // Po zamknięciu okna plik znika, a kolejne uruchomienie otwiera nowe okno.
        drop(server);
        assert!(!info.exists());
        assert!(!forward_via(&info, &paths));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
