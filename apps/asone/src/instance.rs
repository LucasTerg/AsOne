//! Jedno okno programu (desktop, Preferencje › Interfejs).
//!
//! Okno z włączoną opcją nasłuchuje na lokalnym porcie TCP (tylko 127.0.0.1) i zapisuje port oraz
//! losowy token w pliku `instance` w katalogu danych AsOne (prawa tylko dla właściciela). Kolejne
//! uruchomienie (np. „Otwórz” w Dolphinie) najpierw próbuje przekazać pliki temu oknu: gdy dostanie
//! potwierdzenie, kończy się bez otwierania nowego okna. O tym, czy pliki zostaną przejęte, decyduje
//! więc działające okno – z wyłączoną opcją nie nasłuchuje i każde uruchomienie otwiera nowe okno.
//!
//! Token nie jest wysyłany: uruchomienie wysyła losowe wyzwanie, okno odpowiada skrótem SHA-256
//! (token + wyzwanie) i dopiero gdy się zgadza – czyli po drugiej stronie jest AsOne z tym samym
//! plikiem – idą ścieżki z własnym skrótem. Obcy program na porcie po starym pliku nie dostanie więc
//! ani ścieżek, ani tokenu. Potwierdzenie przychodzi dopiero po dodaniu plików do kolejki okna.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use sha2::{Digest, Sha256};

const INFO_FILE: &str = "instance";
const ACK: &[u8] = b"asone-ok";
/// Znacznik wersji handshake potwierdzający obsługę rekordu nazwy (`--name`).
const PROTO_V2: &str = "v2";
/// Prefiks rekordu z nazwą produktu w payloadzie IPC (zwykłe ścieżki absolutne nie zaczynają się od SOH).
const NAME_TAG: u8 = 0x01;
/// Górna granica wiadomości (lista ścieżek i nazwa) – chroni przed zalaniem pamięci.
const MAX_MESSAGE: u64 = 16 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
/// Jak często okno zastępcze sprawdza, czy starsze okno nadal nasłuchuje.
const OWNER_PROBE_INTERVAL: Duration = Duration::from_secs(3);

/// Gdy działające starsze okno odrzuciło handshake `v2`, nowe okno zastępcze nie nadpisuje jego pliku
/// `instance` – dopóki tamto nasłuchuje. Potem przejmuje rolę (zob. [`InstanceState::sync`]).
static FALLBACK_WINDOW: AtomicBool = AtomicBool::new(false);

/// Okno zastępcze czeka, aż starsze okno (bez obsługi nazwy) przestanie odbierać pliki – Preferencje
/// pokazują wtedy, dlaczego otwierane pliki trafiają jeszcze tam.
pub fn waiting_for_older_window() -> bool {
    FALLBACK_WINDOW.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ForwardOutcome {
    Forwarded,
    NotForwarded,
    IncompatibleInstance,
}

fn info_path() -> Option<PathBuf> {
    eframe::storage_dir("asone").map(|dir| dir.join(INFO_FILE))
}

/// Wołane w `main` przed otwarciem okna: `true` – działające okno przejęło pliki/nazwę (lista może
/// być pusta – wtedy okno tylko wychodzi na wierzch), więc nowe okno nie jest potrzebne.
pub fn forward(launch: &crate::LaunchArgs) -> bool {
    if std::env::var_os(crate::platform::NEW_WINDOW_ENV).is_some() {
        return false;
    }
    let Some(info) = info_path() else { return false };
    let abs = crate::LaunchArgs {
        paths: launch.paths.iter().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone())).collect(),
        name: launch.name.clone(),
    };
    match forward_via(&info, &abs) {
        ForwardOutcome::Forwarded => true,
        ForwardOutcome::IncompatibleInstance => {
            FALLBACK_WINDOW.store(true, Ordering::Relaxed);
            false
        }
        ForwardOutcome::NotForwarded => false,
    }
}

fn forward_via(info: &Path, launch: &crate::LaunchArgs) -> ForwardOutcome {
    let Ok(text) = std::fs::read_to_string(info) else { return ForwardOutcome::NotForwarded };
    let Some((port, token)) = parse_info(&text) else { return ForwardOutcome::NotForwarded };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return ForwardOutcome::NotForwarded;
    };
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let want_v2 = launch
        .name
        .as_deref()
        .is_some_and(|n| !crate::app::normalize_clipboard_name(n).replace('\0', "").is_empty());
    let challenge = new_token();
    let mut reader = BufReader::new(&stream);
    let mut writer = &stream;
    let client_hello = if want_v2 {
        format!("{challenge} {PROTO_V2}\n")
    } else {
        format!("{challenge}\n")
    };
    if writer.write_all(client_hello.as_bytes()).is_err() {
        return ForwardOutcome::NotForwarded;
    }
    // Druga strona musi znać token – a przy `--name` dodatkowo potwierdzić obsługę `v2`.
    let v1_proof = proof("okno", token, &challenge);
    let Some(line) = read_line(&mut reader) else {
        return ForwardOutcome::NotForwarded;
    };
    if want_v2 {
        let expected_v2 = format!("{v1_proof} {PROTO_V2}");
        let legacy_v1 = proof("okno", token, &format!("{challenge} {PROTO_V2}"));
        if line == legacy_v1.as_bytes() {
            return ForwardOutcome::IncompatibleInstance;
        }
        if line != expected_v2.as_bytes() {
            return ForwardOutcome::NotForwarded;
        }
    } else if line != v1_proof.as_bytes() {
        return ForwardOutcome::NotForwarded;
    }
    let mut msg = format!("{}\n", proof("start", token, &challenge)).into_bytes();
    msg.extend_from_slice(&encode_launch(launch));
    if writer.write_all(&msg).is_err() || stream.shutdown(Shutdown::Write).is_err() {
        return ForwardOutcome::NotForwarded;
    }
    let mut ack = Vec::new();
    let _ = reader.take(ACK.len() as u64).read_to_end(&mut ack);
    if ack == ACK {
        ForwardOutcome::Forwarded
    } else {
        ForwardOutcome::NotForwarded
    }
}

/// Skrót SHA-256 (hex) roli, tokenu i wyzwania – dowód znajomości tokenu bez jego ujawniania.
fn proof(role: &str, token: &str, challenge: &str) -> String {
    let digest = Sha256::new().chain_update(role).chain_update([0]).chain_update(token).chain_update([0]).chain_update(challenge).finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Jedna linia (bez `\n`), najwyżej 256 bajtów.
fn read_line(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    reader.take(256).read_until(b'\n', &mut line).ok()?;
    (line.pop() == Some(b'\n')).then_some(line)
}

/// Czy plik `instance` wskazuje na działający nasłuch. Połączenie bez wyzwania jest od razu zamykane,
/// więc odbiorca czyta koniec strumienia i wraca do `accept` – nie opóźnia to przekazywania plików.
/// Plik, którego nie da się odczytać z innego powodu niż brak, traktujemy jak zajęty.
fn registered_window_alive(info: &Path) -> bool {
    let text = match std::fs::read_to_string(info) {
        Ok(text) => text,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    let Some((port, _)) = parse_info(&text) else { return false };
    TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(200))
        .map(|stream| {
            let _ = stream.shutdown(Shutdown::Both);
        })
        .is_ok()
}

fn parse_info(text: &str) -> Option<(u16, &str)> {
    let (port, token) = text.trim().split_once(' ')?;
    let token = token.trim();
    (!token.is_empty()).then_some((port.parse().ok()?, token))
}

/// Rekordy rozdzielone bajtem 0; opcjonalna nazwa ma prefiks `NAME_TAG`, pozostałe rekordy to ścieżki.
fn encode_launch(launch: &crate::LaunchArgs) -> Vec<u8> {
    let mut msg = Vec::new();
    if let Some(name) = &launch.name {
        let clean = crate::app::normalize_clipboard_name(name).replace('\0', "");
        if !clean.is_empty() {
            msg.push(NAME_TAG);
            msg.extend_from_slice(clean.as_bytes());
            msg.push(0);
        }
    }
    for p in &launch.paths {
        msg.extend_from_slice(&path_bytes(p));
        msg.push(0);
    }
    msg
}

fn decode_launch(msg: &[u8]) -> crate::LaunchArgs {
    let mut out = crate::LaunchArgs::default();
    for rec in msg.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        if let Some(name_bytes) = rec.strip_prefix(&[NAME_TAG]) {
            let clean = crate::app::normalize_clipboard_name(&String::from_utf8_lossy(name_bytes));
            if !clean.is_empty() {
                out.name = Some(clean);
            }
        } else {
            out.paths.push(path_from_bytes(rec));
        }
    }
    out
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
    rx: Receiver<crate::LaunchArgs>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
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
        let thread = std::thread::Builder::new().name("asone-instance".into()).spawn(move || {
            for stream in listener.incoming() {
                if stop2.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(TIMEOUT));
                let _ = stream.set_write_timeout(Some(TIMEOUT));
                let mut reader = BufReader::new(&stream);
                let mut writer = &stream;
                let Some(raw_challenge) = read_line(&mut reader).and_then(|c| String::from_utf8(c).ok()) else { continue };
                let (challenge, is_v2) = match raw_challenge.rsplit_once(' ') {
                    Some((c, PROTO_V2)) if !c.is_empty() => (c, true),
                    _ => (raw_challenge.as_str(), false),
                };
                let reply = if is_v2 {
                    format!("{} {PROTO_V2}\n", proof("okno", &token2, challenge))
                } else {
                    format!("{}\n", proof("okno", &token2, challenge))
                };
                if writer.write_all(reply.as_bytes()).is_err() {
                    continue;
                }
                if read_line(&mut reader).as_deref() != Some(proof("start", &token2, challenge).as_bytes()) {
                    continue;
                }
                let mut msg = Vec::new();
                if (&mut reader).take(MAX_MESSAGE).read_to_end(&mut msg).is_err() {
                    continue;
                }
                // Potwierdzenie dopiero, gdy pliki są w kolejce okna (inaczej uruchomienie otworzy własne).
                if tx.send(decode_launch(&msg)).is_ok() {
                    ctx.request_repaint();
                    let _ = writer.write_all(ACK);
                }
            }
        });
        let thread = Some(thread.map_err(|e| e.to_string())?);
        Ok(Self { rx, stop, thread, port, token, info })
    }
}

impl Server {
    /// Zatrzymuje przyjmowanie zgłoszeń i czeka na wątek (najwyżej czas obsługi jednego zgłoszenia),
    /// a potem oddaje to, co już przyjęto – potwierdzone pliki nie przepadają.
    fn shutdown(mut self) -> Vec<crate::LaunchArgs> {
        self.stop_accepting();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.rx.try_iter().collect()
    }

    fn stop_accepting(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Budzi `accept`, żeby wątek zauważył zatrzymanie.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(200));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop_accepting();
        }
        // Plik usuwamy tylko, gdy wskazuje jeszcze na to okno (inne mogło go już przejąć).
        if std::fs::read_to_string(&self.info).is_ok_and(|t| parse_info(&t).is_some_and(|(_, tok)| tok == self.token)) {
            let _ = std::fs::remove_file(&self.info);
        }
    }
}

/// Stan opcji „Jedno okno programu” w działającym oknie.
pub struct InstanceState {
    server: Option<Server>,
    /// Pliki przyjęte tuż przed zatrzymaniem nasłuchu – jeszcze do otwarcia.
    leftover: Vec<crate::LaunchArgs>,
    /// Nie udało się uruchomić nasłuchu – bez ponawiania w każdej klatce (do zmiany opcji).
    failed: bool,
    /// Okno zastępcze po odmowie `v2` ze starszej instancji – nie rejestruje pliku `instance`,
    /// dopóki starsze okno nasłuchuje.
    standalone: bool,
    /// Ostatnie sprawdzenie, czy starsze okno nadal nasłuchuje (okno zastępcze).
    last_probe: Option<Instant>,
}

impl Default for InstanceState {
    fn default() -> Self {
        Self {
            server: None,
            leftover: Vec::new(),
            failed: false,
            standalone: FALLBACK_WINDOW.load(Ordering::Relaxed),
            last_probe: None,
        }
    }
}

impl InstanceState {
    /// Uruchamia albo zatrzymuje nasłuch według opcji. Zwraca błąd (raz), gdy nasłuch nie wystartował.
    pub fn sync(&mut self, enabled: bool, ctx: &egui::Context) -> Option<String> {
        self.sync_at(info_path, enabled, ctx)
    }

    /// [`Self::sync`] z plikiem `instance` podanym z zewnątrz (testy – bez katalogu danych AsOne).
    /// Ścieżka jest liczona tylko wtedy, gdy jest potrzebna (nie w każdej klatce).
    fn sync_at(&mut self, info: impl FnOnce() -> Option<PathBuf>, enabled: bool, ctx: &egui::Context) -> Option<String> {
        if self.standalone {
            // Okno zastępcze: plik `instance` należy do starszego okna. Gdy ono przestanie nasłuchiwać
            // (zamknięte – plik usunięty – albo port nie odpowiada), to okno przejmuje rolę bez
            // ponownego uruchamiania AsOne. Przy wyłączonej opcji nie ma czego przejmować.
            if !enabled || !self.probe_due(ctx) {
                return None;
            }
            let path = info()?;
            if registered_window_alive(&path) {
                return None;
            }
            self.standalone = false;
            FALLBACK_WINDOW.store(false, Ordering::Relaxed);
            return self.start_server(Some(path), ctx);
        }
        if !enabled {
            if let Some(server) = self.server.take() {
                self.leftover.extend(server.shutdown());
            }
            self.failed = false;
            return None;
        }
        if self.server.is_some() || self.failed {
            return None;
        }
        self.start_server(info(), ctx)
    }

    fn start_server(&mut self, info: Option<PathBuf>, ctx: &egui::Context) -> Option<String> {
        let started = info.ok_or_else(|| t!("brak katalogu danych").to_string()).and_then(|info| Server::start(info, ctx.clone()));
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

    /// Okno zastępcze: czy minęło [`OWNER_PROBE_INTERVAL`] od ostatniego sprawdzenia starszego okna.
    /// Prosi też o odświeżenie na czas następnego sprawdzenia – bezczynne okno (bez klatek) i tak
    /// przejmie rolę, zanim użytkownik otworzy kolejny plik.
    fn probe_due(&mut self, ctx: &egui::Context) -> bool {
        let wait = self.last_probe.map_or(Duration::ZERO, |t| OWNER_PROBE_INTERVAL.saturating_sub(t.elapsed()));
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return false;
        }
        self.last_probe = Some(Instant::now());
        ctx.request_repaint_after(OWNER_PROBE_INTERVAL);
        true
    }

    /// Pliki i nazwa z kolejnego uruchomienia (po jednej paczce).
    pub fn try_recv(&mut self) -> Option<crate::LaunchArgs> {
        if !self.leftover.is_empty() {
            return Some(self.leftover.remove(0));
        }
        self.server.as_ref()?.rx.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sciezki_i_plik_okna() {
        let paths = vec![PathBuf::from("/zdjęcia/Kubek ASONE.jpg"), PathBuf::from("/a/b.png")];
        let full = crate::LaunchArgs { paths: paths.clone(), name: Some("Kubek ASONE".into()) };
        assert_eq!(decode_launch(&encode_launch(&full)), full);

        let only_name = crate::LaunchArgs { paths: Vec::new(), name: Some("Same zdjęcia".into()) };
        assert_eq!(decode_launch(&encode_launch(&only_name)), only_name);

        // Wsteczna zgodność ze starym formatem samych ścieżek rozdzielonych bajtem 0.
        let legacy = b"/zdj\xc4\x99cia/Kubek ASONE.jpg\0/a/b.png\0";
        assert_eq!(decode_launch(legacy), crate::LaunchArgs { paths: paths.clone(), name: None });
        assert_eq!(decode_launch(b""), crate::LaunchArgs::default());

        assert_eq!(parse_info("4567 tok\n"), Some((4567, "tok")));
        assert_eq!(parse_info("bez-portu"), None);
        assert_eq!(parse_info("12 "), None);
        // Dowód zależy od roli, tokenu i wyzwania.
        assert_ne!(proof("okno", "t", "c"), proof("start", "t", "c"));
        assert_ne!(proof("okno", "t", "c"), proof("okno", "u", "c"));
        assert_eq!(proof("okno", "t", "c").len(), 64);
    }

    /// Obcy program na porcie z pliku `instance`: nie zna tokenu, więc nie dostaje ani ścieżek, ani nazwy.
    #[test]
    fn obcy_program_nie_dostaje_sciezek() {
        let dir = std::env::temp_dir().join(format!("asone-instance-obcy-{}", std::process::id()));
        let info = dir.join(INFO_FILE);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        write_info(&info, listener.local_addr().unwrap().port(), "sekret").unwrap();
        let spy = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(&stream);
            let _challenge = read_line(&mut reader);
            (&stream).write_all(b"zgaduje\n").unwrap();
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
            rest
        });
        let launch = crate::LaunchArgs {
            paths: vec![PathBuf::from("/tajne/zdjecie.jpg")],
            name: Some("Tajna nazwa".into()),
        };
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::NotForwarded);
        let rest = spy.join().unwrap();
        assert!(rest.is_empty(), "obcy dostał: {:?}", String::from_utf8_lossy(&rest));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pliki_trafiaja_do_dzialajacego_okna() {
        let dir = std::env::temp_dir().join(format!("asone-instance-{}", std::process::id()));
        let info = dir.join(INFO_FILE);
        let launch = crate::LaunchArgs {
            paths: vec![PathBuf::from("/x.jpg"), PathBuf::from("/folder")],
            name: Some("Pralka Samsung".into()),
        };
        // Bez działającego okna – nikt nie przejmuje plików ani nazwy.
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::NotForwarded);

        let server = Server::start(info.clone(), egui::Context::default()).unwrap();
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::Forwarded);
        assert_eq!(server.rx.recv_timeout(Duration::from_secs(3)).unwrap(), launch);

        // Zły token (np. plik po innym oknie) – bez potwierdzenia.
        std::fs::write(&info, format!("{} inny-token\n", server.port)).unwrap();
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::NotForwarded);
        write_info(&info, server.port, &server.token).unwrap();

        // Zatrzymanie nasłuchu oddaje paczki przyjęte, a jeszcze nieodebrane.
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::Forwarded);
        let mut state = InstanceState { server: Some(server), ..Default::default() };
        assert_eq!(state.sync(false, &egui::Context::default()), None);
        assert_eq!(state.try_recv(), Some(launch.clone()));
        assert_eq!(state.try_recv(), None);

        // Po zamknięciu okna plik znika, a kolejne uruchomienie otwiera nowe okno.
        assert!(!info.exists());
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::NotForwarded);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Starszy odbiorca (v0.1.36 bez `v2`) dalej przyjmuje ścieżki, ale przy `--name` nowy proces
    /// otworzy własne okno zamiast wysyłać rekord `0x01` jako rzekomą ścieżkę i nie przejmuje pliku `instance`.
    #[test]
    fn starsze_okno_bez_v2_przyjmuje_sciezki_ale_odrzuca_nazwe() {
        let dir = std::env::temp_dir().join(format!("asone-instance-legacy-{}", std::process::id()));
        let info = dir.join(INFO_FILE);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "stary-token".to_string();
        write_info(&info, port, &token).unwrap();

        let legacy_server = std::thread::spawn(move || {
            let mut received = Vec::new();
            // Trzy połączenia: odrzucona nazwa, sprawdzenie z okna zastępczego (bez wyzwania), same ścieżki.
            for _ in 0..3 {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut writer = &stream;
                let Some(raw) = read_line(&mut reader).and_then(|c| String::from_utf8(c).ok()) else {
                    continue;
                };
                let _ = writer.write_all(format!("{}\n", proof("okno", &token, &raw)).as_bytes());
                if read_line(&mut reader).as_deref() == Some(proof("start", &token, &raw).as_bytes()) {
                    let mut msg = Vec::new();
                    let _ = reader.read_to_end(&mut msg);
                    let _ = writer.write_all(ACK);
                    received.push(msg);
                } else {
                    received.push(Vec::new());
                }
            }
            received
        });

        let with_name = crate::LaunchArgs { paths: vec![PathBuf::from("/a.jpg")], name: Some("Produkt".into()) };
        assert_eq!(forward_via(&info, &with_name), ForwardOutcome::IncompatibleInstance);

        // Okno zastępcze nie przejmuje pliku, dopóki starsze okno nasłuchuje.
        let mut fallback = InstanceState { standalone: true, ..Default::default() };
        assert_eq!(fallback.sync_at(|| Some(info.clone()), true, &egui::Context::default()), None);
        assert!(fallback.server.is_none());
        assert!(fallback.standalone);
        assert_eq!(std::fs::read_to_string(&info).unwrap(), format!("{port} stary-token\n"));

        let paths_only = crate::LaunchArgs { paths: vec![PathBuf::from("/a.jpg")], name: None };
        assert_eq!(forward_via(&info, &paths_only), ForwardOutcome::Forwarded);

        let received = legacy_server.join().unwrap();
        assert_eq!(received, vec![Vec::new(), b"/a.jpg\0".to_vec()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Po zamknięciu starszego okna okno zastępcze przejmuje rolę bez ponownego uruchamiania AsOne:
    /// rejestruje własny plik `instance`, a kolejne uruchomienia z nazwą trafiają już do niego.
    #[test]
    fn okno_zastepcze_przejmuje_role_po_zamknieciu_starszego() {
        let dir = std::env::temp_dir().join(format!("asone-instance-takeover-{}", std::process::id()));
        let info = dir.join(INFO_FILE);
        let ctx = egui::Context::default();
        assert!(!registered_window_alive(&info), "brak pliku – nikt nie nasłuchuje");

        let old_window = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let old_port = old_window.local_addr().unwrap().port();
        write_info(&info, old_port, "stary-token").unwrap();

        let mut fallback = InstanceState { standalone: true, ..Default::default() };
        // Wyłączona opcja – nic do przejmowania.
        assert_eq!(fallback.sync_at(|| Some(info.clone()), false, &ctx), None);
        assert!(fallback.standalone);
        // Starsze okno nasłuchuje – plik zostaje jego.
        assert_eq!(fallback.sync_at(|| Some(info.clone()), true, &ctx), None);
        assert!(fallback.standalone && fallback.server.is_none());
        // Kolejne sprawdzenie dopiero po OWNER_PROBE_INTERVAL.
        drop(old_window);
        assert_eq!(fallback.sync_at(|| Some(info.clone()), true, &ctx), None);
        assert!(fallback.standalone);

        // Starsze okno zniknęło bez sprzątania (port nie odpowiada) – okno zastępcze przejmuje rolę.
        fallback.last_probe = None;
        assert_eq!(fallback.sync_at(|| Some(info.clone()), true, &ctx), None);
        assert!(!fallback.standalone);
        let server = fallback.server.as_ref().expect("nasłuch po przejęciu");
        assert_eq!(parse_info(&std::fs::read_to_string(&info).unwrap()), Some((server.port, server.token.as_str())));

        let launch = crate::LaunchArgs { paths: vec![PathBuf::from("/b.jpg")], name: Some("Produkt".into()) };
        assert_eq!(forward_via(&info, &launch), ForwardOutcome::Forwarded);
        assert_eq!(server.rx.recv_timeout(Duration::from_secs(3)).unwrap(), launch);

        drop(fallback);
        assert!(!info.exists(), "zamknięte okno sprząta swój plik");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
