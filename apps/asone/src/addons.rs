//! Odbiornik dodatku przeglądarki (desktop, Preferencje › Dodatki przeglądarki).
//!
//! Z włączoną opcją okno AsOne nasłuchuje na `127.0.0.1:47321` – pod tym samym adresem i z tym samym API
//! co mostek `asone-bridge` z repozytorium dodatków (`GET /health`, `POST /open`), więc dodatek działa
//! bez zmian: wystarczy wkleić mu token z Preferencji. Zdjęcia zapisują się w folderze z Preferencji
//! (podfolder z nazwy produktu) i od razu otwierają w tym oknie.
//!
//! Zabezpieczenia jak w mostku, a do tego nagłówek `Host`:
//! - nasłuch tylko na 127.0.0.1 i tylko z włączoną opcją (domyślnie wyłączona); po wyłączeniu nic już nie
//!   trafia do okna, a zgłoszenie jeszcze w toku usuwa zapisane pliki;
//! - token `X-AsOne-Token` porównywany w stałym czasie; plik `addons-token` w katalogu danych AsOne,
//!   z prawami tylko dla właściciela, to jedyne źródło tokenu – nasłuch czyta go przy każdym zgłoszeniu
//!   (i jeszcze raz przed zapisem), więc „Nowy token” z dowolnego okna działa od razu;
//! - `Host` tylko `127.0.0.1:47321` albo `localhost:47321` – strona WWW nie dotrze tu przez własną domenę
//!   (DNS rebinding);
//! - `Origin`: POST i OPTIONS tylko z `chrome-extension://…`; GET także bez nagłówka (worker dodatku go
//!   nie wysyła), ale nigdy ze strony WWW;
//! - limity: nagłówki do 16 KiB w 30 s łącznie, treść do 128 MiB z wymaganym `Content-Length` (czytana
//!   dopiero po sprawdzeniu tokenu) w 30 s łącznie, do 100 zdjęć, najwyżej 4 połączenia naraz;
//! - zdjęcie musi mieć format, który AsOne otwiera (rozpoznany po zawartości); nazwy pliku i folderu bez
//!   ścieżek, zapis tylko do nowych plików (bez nadpisywania) wewnątrz wybranego folderu. Przy otwieraniu
//!   obowiązują te same limity dekodera co przy otwieraniu pliku z dysku.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use crossbeam_channel::{Receiver, Sender};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::LaunchArgs;
use crate::prefs::ReceiverStatus;

/// Port mostka `asone-bridge` – ten sam, więc dodatek nie wymaga zmiany adresu.
pub const PORT: u16 = 47321;
const TOKEN_FILE: &str = "addons-token";
const MAX_HEAD: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY: usize = 128 * 1024 * 1024;
const MAX_IMAGES: usize = 100;
const MAX_CONNECTIONS: usize = 4;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Odpowiedź przed odczytem treści (np. zły token): tyle czasu i bajtów odbiornik jeszcze czyta, żeby
/// przeglądarka dostała odpowiedź, a nie zerwane połączenie.
const DRAIN_TIME: Duration = Duration::from_secs(2);
const DRAIN_BYTES: u64 = 16 * 1024 * 1024;
/// Jak często próbować zająć port, gdy jest zajęty (np. przez mostek albo drugie okno AsOne).
const RETRY_BIND: Duration = Duration::from_secs(5);

/// Plik tokenu i folder zapisu – zmiana w Preferencjach działa bez ponownego uruchamiania nasłuchu.
struct Config {
    token_file: PathBuf,
    folder: PathBuf,
    /// Nasłuch zatrzymany (opcja wyłączona albo okno się zamyka). Zgłoszenie sprawdza to pod blokadą
    /// konfiguracji w chwili przekazania do okna – po wyłączeniu nic już do okna nie trafi.
    stopped: bool,
}

type Shared = Arc<Mutex<Config>>;

fn lock(config: &Shared) -> std::sync::MutexGuard<'_, Config> {
    config.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stan odbiornika w oknie: nasłuch według Preferencji i kolejka zdjęć do otwarcia.
pub struct ReceiverState {
    server: Option<Server>,
    tx: Sender<LaunchArgs>,
    rx: Receiver<LaunchArgs>,
    status: ReceiverStatus,
    port: u16,
    token_file: Option<PathBuf>,
    /// Ustawienie folderu i wyliczona ścieżka (folder domyślny czyta ustawienia pulpitu z dysku).
    folder: Option<(String, PathBuf)>,
    default_folder: Option<PathBuf>,
    last_attempt: Option<Instant>,
}

impl Default for ReceiverState {
    fn default() -> Self {
        Self::with(PORT, eframe::storage_dir("asone").map(|dir| dir.join(TOKEN_FILE)))
    }
}

impl ReceiverState {
    /// Odbiornik na podanym porcie z plikiem tokenu (testy: port 0 i katalog tymczasowy).
    fn with(port: u16, token_file: Option<PathBuf>) -> Self {
        // Kolejka zostaje po zatrzymaniu nasłuchu – zgłoszenie przyjęte tuż przed wyłączeniem
        // opcji i tak trafi do okna.
        let (tx, rx) = crossbeam_channel::unbounded();
        Self { server: None, tx, rx, status: ReceiverStatus::Off, port, token_file, folder: None, default_folder: None, last_attempt: None }
    }

    /// Uruchamia albo zatrzymuje nasłuch według Preferencji. Zajęty port – kolejna próba co [`RETRY_BIND`].
    pub fn sync(&mut self, enabled: bool, folder: &str, ctx: &egui::Context) {
        if !enabled {
            self.server = None;
            self.status = ReceiverStatus::Off;
            self.last_attempt = None;
            return;
        }
        let folder = self.folder_path(folder);
        if let Some(server) = &self.server {
            let mut config = lock(&server.config);
            if config.folder != folder {
                config.folder = folder;
            }
            return;
        }
        if let Some(last) = self.last_attempt {
            let wait = RETRY_BIND.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
                return;
            }
        }
        self.last_attempt = Some(Instant::now());
        // Token musi istnieć, zanim nasłuch ruszy (nasłuch czyta go z pliku przy każdym zgłoszeniu).
        let started = self.token().and_then(|_| {
            let token_file = self.token_path()?;
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, self.port))
                .map_err(|e| if e.kind() == std::io::ErrorKind::AddrInUse { None } else { Some(e.to_string()) });
            let listener = match listener {
                Ok(listener) => listener,
                Err(None) => return Ok(None),
                Err(Some(e)) => return Err(e),
            };
            let config = Arc::new(Mutex::new(Config { token_file, folder, stopped: false }));
            Server::start(listener, config, self.tx.clone(), ctx.clone()).map(Some)
        });
        match started {
            Ok(Some(server)) => {
                self.status = ReceiverStatus::Listening(server.port);
                self.server = Some(server);
            }
            Ok(None) => {
                self.status = ReceiverStatus::PortBusy(self.port);
                ctx.request_repaint_after(RETRY_BIND);
            }
            Err(e) => {
                self.status = ReceiverStatus::Error(e);
                ctx.request_repaint_after(RETRY_BIND);
            }
        }
    }

    pub fn status(&self) -> &ReceiverStatus {
        &self.status
    }

    /// Zdjęcia i nazwa z dodatku (po jednym zgłoszeniu).
    pub fn try_recv(&mut self) -> Option<LaunchArgs> {
        self.rx.try_recv().ok()
    }

    /// Token dodatku z pliku – bez kopii w pamięci, więc „Nowy token” z innego okna widać od razu. Brak
    /// pliku: nowy token, zapisany z prawami tylko dla właściciela.
    pub fn token(&self) -> Result<String, String> {
        let path = self.token_path()?;
        if let Some(token) = read_token(&path) {
            return Ok(token);
        }
        let token = generate_token()?;
        write_token(&path, &token)?;
        // Drugie okno mogło w tej samej chwili zapisać swój – obowiązuje ten z pliku.
        Ok(read_token(&path).unwrap_or(token))
    }

    /// „Nowy token”: stary przestaje działać od razu – w nasłuchu tego i każdego innego okna.
    pub fn regenerate_token(&self) -> Result<(), String> {
        write_token(&self.token_path()?, &generate_token()?)
    }

    fn token_path(&self) -> Result<PathBuf, String> {
        self.token_file.clone().ok_or_else(|| t!("brak katalogu danych").to_string())
    }

    /// Folder, gdy w Preferencjach pole jest puste: `Pobrane/AsOne`.
    pub fn default_folder(&mut self) -> &Path {
        self.default_folder.get_or_insert_with(|| downloads_dir().join("AsOne"))
    }

    fn folder_path(&mut self, setting: &str) -> PathBuf {
        if let Some((cached, path)) = &self.folder
            && cached == setting
        {
            return path.clone();
        }
        let trimmed = setting.trim();
        let path = if trimmed.is_empty() {
            self.default_folder().to_path_buf()
        } else if let Some(rest) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\"))
            && let Some(home) = home_dir()
        {
            home.join(rest)
        } else {
            PathBuf::from(trimmed)
        };
        self.folder = Some((setting.to_string(), path.clone()));
        path
    }
}

/// Nasłuch; zatrzymuje się przy `Drop` (zgłoszenia w toku kończą się bez zapisu).
struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    port: u16,
    config: Shared,
}

/// Zwalnia miejsce w limicie połączeń także wtedy, gdy wątek połączenia się nie uruchomił.
struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Server {
    fn start(listener: TcpListener, config: Shared, tx: Sender<LaunchArgs>, ctx: egui::Context) -> Result<Self, String> {
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, config2) = (stop.clone(), config.clone());
        let active = Arc::new(AtomicUsize::new(0));
        let thread = std::thread::Builder::new()
            .name("asone-addons".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stop2.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                        active.fetch_sub(1, Ordering::AcqRel);
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let busy = Reply::error(503, None, "AsOne obsługuje już inne zgłoszenia – spróbuj za chwilę");
                        let _ = write_reply(&stream, &busy);
                        continue;
                    }
                    let guard = ActiveGuard(active.clone());
                    let (config, tx, ctx) = (config2.clone(), tx.clone(), ctx.clone());
                    let _ = std::thread::Builder::new().name("asone-addons-request".into()).spawn(move || {
                        let _guard = guard;
                        handle(stream, port, &config, &tx, &ctx);
                    });
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stop, thread: Some(thread), port, config })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Krótka blokada, bez czekania na dysk: zgłoszenia w trakcie zapisu same usuną swoje pliki.
        lock(&self.config).stopped = true;
        self.stop.store(true, Ordering::Relaxed);
        // Budzi `accept`, żeby wątek zauważył zatrzymanie i zwolnił port.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(200));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// --- HTTP ---------------------------------------------------------------------------------------

struct Head {
    method: String,
    path: String,
    /// Nazwy małymi literami.
    headers: Vec<(String, String)>,
}

impl Head {
    /// Wartość nagłówka; `Err`, gdy podano go więcej niż raz (niejednoznaczne zgłoszenie).
    fn single(&self, name: &str) -> Result<Option<&str>, ()> {
        let mut found = self.headers.iter().filter(|(n, _)| n == name).map(|(_, v)| v.as_str());
        let first = found.next();
        if found.next().is_some() { Err(()) } else { Ok(first) }
    }
}

struct Reply {
    status: u16,
    /// `Access-Control-Allow-Origin` – tylko dla adresu dodatku.
    allow_origin: Option<String>,
    body: Value,
    preflight: bool,
}

impl Reply {
    fn json(status: u16, origin: Option<&str>, body: Value) -> Self {
        Self { status, allow_origin: origin.filter(|o| is_extension_origin(o)).map(str::to_string), body, preflight: false }
    }

    fn error(status: u16, origin: Option<&str>, error: impl Into<String>) -> Self {
        Self::json(status, origin, json!({ "ok": false, "error": error.into() }))
    }
}

fn is_extension_origin(origin: &str) -> bool {
    origin.starts_with("chrome-extension://")
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Service Unavailable",
    }
}

fn write_reply(mut out: impl Write, reply: &Reply) -> std::io::Result<()> {
    let body = if reply.preflight { Vec::new() } else { serde_json::to_vec(&reply.body).unwrap_or_default() };
    let mut head = format!("HTTP/1.1 {} {}\r\nConnection: close\r\n", reply.status, reason(reply.status));
    if let Some(origin) = &reply.allow_origin {
        head.push_str(&format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"));
    }
    if reply.preflight {
        head.push_str(
            "Access-Control-Allow-Headers: Content-Type, X-AsOne-Token\r\n\
             Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
             Access-Control-Max-Age: 600\r\n",
        );
    } else {
        head.push_str("Content-Type: application/json; charset=utf-8\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    out.write_all(head.as_bytes())?;
    out.write_all(&body)?;
    out.flush()
}

fn handle(stream: TcpStream, port: u16, config: &Shared, tx: &Sender<LaunchArgs>, ctx: &egui::Context) {
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let mut reader = BufReader::new(&stream);
    // POST, którego treści nie odczytano (odmowa przed odczytem) – do opróżnienia po odpowiedzi.
    let mut body_read = true;
    let reply = match read_head(&mut reader, &stream) {
        Ok(head) => route(&head, &mut reader, &stream, port, config, tx, ctx, &mut body_read),
        Err(reply) => reply,
    };
    let _ = write_reply(&stream, &reply);
    let _ = stream.shutdown(Shutdown::Write);
    if !body_read {
        // Nieodczytana treść przy zamknięciu zrywa połączenie (RST) – przeglądarka zgubiłaby odpowiedź.
        let _ = stream.set_read_timeout(Some(DRAIN_TIME));
        let deadline = Instant::now() + DRAIN_TIME;
        let mut sink = [0u8; 64 * 1024];
        let mut left = DRAIN_BYTES;
        while left > 0 && Instant::now() < deadline {
            match reader.read(&mut sink) {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n as u64),
            }
        }
    }
}

/// Wiersz zgłoszenia i nagłówki: najwyżej [`MAX_HEAD`] bajtów w [`IO_TIMEOUT`] łącznie (powolne
/// wysyłanie po bajcie nie zajmie miejsca w limicie połączeń na dłużej).
fn read_head(reader: &mut BufReader<&TcpStream>, stream: &TcpStream) -> Result<Head, Reply> {
    let deadline = Instant::now() + IO_TIMEOUT;
    let mut raw: Vec<u8> = Vec::new();
    let end = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Reply::error(408, None, "Przekroczono czas oczekiwania na zgłoszenie"));
        }
        let _ = stream.set_read_timeout(Some(left));
        let chunk = match reader.fill_buf() {
            Ok([]) => return Err(Reply::error(400, None, "Niepełne zgłoszenie")),
            Ok(chunk) => chunk,
            Err(_) => return Err(Reply::error(408, None, "Przekroczono czas oczekiwania na zgłoszenie")),
        };
        let before = raw.len();
        raw.extend_from_slice(chunk);
        let from = before.saturating_sub(3);
        if let Some(pos) = raw[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = from + pos + 4;
            reader.consume(end - before);
            break end;
        }
        let taken = chunk.len();
        reader.consume(taken);
        if raw.len() > MAX_HEAD {
            return Err(Reply::error(431, None, "Za duże nagłówki zgłoszenia"));
        }
    };
    raw.truncate(end);
    if raw.len() > MAX_HEAD {
        return Err(Reply::error(431, None, "Za duże nagłówki zgłoszenia"));
    }
    parse_head(&raw).ok_or_else(|| Reply::error(400, None, "Nieprawidłowe zgłoszenie HTTP"))
}

fn parse_head(raw: &[u8]) -> Option<Head> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut lines = text.strip_suffix("\r\n\r\n")?.split("\r\n");
    let mut request = lines.next()?.split(' ');
    let (method, path, version) = (request.next()?, request.next()?, request.next()?);
    if request.next().is_some() || method.is_empty() || !path.starts_with('/') || !version.starts_with("HTTP/1.") {
        return None;
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':')?;
        let value = value.trim_matches([' ', '\t']);
        let token_char = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
        if name.is_empty() || !name.chars().all(token_char) || value.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        headers.push((name.to_ascii_lowercase(), value.to_string()));
        if headers.len() > MAX_HEADERS {
            return None;
        }
    }
    Some(Head { method: method.to_string(), path: path.to_string(), headers })
}

/// `Host` musi wskazywać ten nasłuch: strona WWW z domeną zamienioną na 127.0.0.1 wysyła własną nazwę.
fn host_allowed(host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// Porównanie w stałym czasie (długość tokenu nie jest tajna).
fn same_token(given: &str, expected: &str) -> bool {
    let (a, b) = (given.as_bytes(), expected.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Token z nagłówka wobec aktualnego tokenu z pliku (brak pliku – odmowa).
fn token_valid(given: Option<&str>, config: &Shared) -> bool {
    let Some(given) = given else { return false };
    let path = lock(config).token_file.clone();
    read_token(&path).is_some_and(|expected| same_token(given, &expected))
}

#[allow(clippy::too_many_arguments)]
fn route(
    head: &Head,
    reader: &mut BufReader<&TcpStream>,
    stream: &TcpStream,
    port: u16,
    config: &Shared,
    tx: &Sender<LaunchArgs>,
    ctx: &egui::Context,
    body_read: &mut bool,
) -> Reply {
    *body_read = head.method != "POST";
    let (Ok(Some(host)), Ok(origin), Ok(token)) = (head.single("host"), head.single("origin"), head.single("x-asone-token")) else {
        return Reply::error(400, None, "Brak albo powtórzony nagłówek Host, Origin lub X-AsOne-Token");
    };
    if !host_allowed(host, port) {
        return Reply::error(403, None, "Niedozwolony nagłówek Host");
    }
    let from_extension = origin.is_some_and(is_extension_origin);
    let token_ok = token_valid(token, config);
    match head.method.as_str() {
        "OPTIONS" if from_extension => Reply { status: 204, allow_origin: origin.map(str::to_string), body: Value::Null, preflight: true },
        // Worker dodatku nie dodaje `Origin` do GET (test połączenia w Opcjach) – brak nagłówka jest więc
        // dozwolony, a dostęp i tak wymaga tokenu. Strona WWW (Origin http(s)://…) dostaje 403.
        "GET" if origin.is_none() || from_extension => {
            if !token_ok {
                return Reply::error(403, origin, "Brak lub nieprawidłowy token X-AsOne-Token");
            }
            if head.path != "/health" {
                return Reply::error(404, origin, "Nieznany endpoint");
            }
            let version = env!("CARGO_PKG_VERSION");
            Reply::json(
                200,
                origin,
                json!({ "ok": true, "asone_found": true, "asone_bin": format!("odbiornik w AsOne {version}"), "receiver": "asone", "version": version }),
            )
        }
        "POST" if from_extension => {
            if !token_ok {
                return Reply::error(403, origin, "Brak lub nieprawidłowy token X-AsOne-Token");
            }
            if head.path != "/open" {
                return Reply::error(404, origin, "Nieznany endpoint");
            }
            match read_body(head, reader, stream, origin) {
                Ok(body) => {
                    *body_read = true;
                    open(&body, token.unwrap_or_default(), origin, config, tx, ctx)
                }
                Err(reply) => reply,
            }
        }
        "OPTIONS" | "GET" | "POST" => Reply::error(403, None, "Niedozwolony nagłówek Origin"),
        _ => Reply::error(405, origin, "Nieobsługiwana metoda"),
    }
}

fn read_body(head: &Head, reader: &mut BufReader<&TcpStream>, stream: &TcpStream, origin: Option<&str>) -> Result<Vec<u8>, Reply> {
    let length = match (head.single("content-length"), head.single("transfer-encoding")) {
        (Ok(Some(length)), Ok(None)) => length,
        (Ok(_), _) => return Err(Reply::error(411, origin, "Wymagany nagłówek Content-Length")),
        (Err(()), _) => return Err(Reply::error(400, origin, "Nieprawidłowy Content-Length")),
    };
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Reply::error(400, origin, "Nieprawidłowy Content-Length"));
    }
    let length = length.parse::<usize>().unwrap_or(usize::MAX);
    if length > MAX_BODY {
        return Err(Reply::error(413, origin, "Przekroczono limit rozmiaru żądania (128 MiB)"));
    }
    read_exact_until(reader, stream, length, Instant::now() + IO_TIMEOUT).ok_or_else(|| Reply::error(400, origin, "Niepełna treść żądania"))
}

/// Dokładnie `length` bajtów do `deadline`: każdy odczyt czeka najwyżej do końca tego czasu, więc
/// wysyłanie po bajcie nie zajmie miejsca w limicie połączeń na dłużej (jak w [`read_head`]).
fn read_exact_until(reader: &mut BufReader<&TcpStream>, stream: &TcpStream, length: usize, deadline: Instant) -> Option<Vec<u8>> {
    // Bufor rośnie razem z odebranymi danymi – sam nagłówek nie rezerwuje 128 MiB.
    let mut body = Vec::with_capacity(length.min(1 << 20));
    let mut chunk = [0u8; 64 * 1024];
    while body.len() < length {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let _ = stream.set_read_timeout(Some(left));
        let want = (length - body.len()).min(chunk.len());
        match reader.read(&mut chunk[..want]) {
            Ok(0) => return None,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(body)
}

// --- POST /open -----------------------------------------------------------------------------------

#[derive(Deserialize)]
struct OpenRequest<'a> {
    #[serde(default)]
    name: Option<Value>,
    #[serde(default, borrow)]
    images: Option<Vec<ImageIn<'a>>>,
}

#[derive(Deserialize)]
struct ImageIn<'a> {
    #[serde(default)]
    filename: Option<Value>,
    /// Base64 nie ma znaków ucieczki JSON – napis jest pożyczany z treści zgłoszenia (bez kopii).
    #[serde(default, borrow)]
    data_base64: Option<&'a str>,
}

fn open(body: &[u8], token: &str, origin: Option<&str>, config: &Shared, tx: &Sender<LaunchArgs>, ctx: &egui::Context) -> Reply {
    let request: OpenRequest = match serde_json::from_slice(body) {
        Ok(request) => request,
        Err(e) => return Reply::error(400, origin, format!("Nieprawidłowy JSON: {e}")),
    };
    let name = match &request.name {
        None => String::new(),
        Some(Value::String(name)) => normalize_name(name),
        Some(_) => return Reply::error(400, origin, "Pole 'name' musi być napisem"),
    };
    let images = request.images.unwrap_or_default();
    if images.len() > MAX_IMAGES {
        return Reply::error(400, origin, format!("Zbyt wiele obrazów naraz (maks. {MAX_IMAGES})"));
    }
    if name.is_empty() && images.is_empty() {
        return Reply::error(400, origin, "Podaj nazwę produktu lub co najmniej jeden obraz");
    }
    let mut decoded = Vec::with_capacity(images.len());
    for (i, image) in images.iter().enumerate() {
        let n = i + 1;
        let filename = match &image.filename {
            None => None,
            Some(Value::String(filename)) => Some(filename.as_str()),
            Some(_) => return Reply::error(400, origin, format!("Obraz #{n}: nieprawidłowa nazwa pliku")),
        };
        let Some(data) = image.data_base64.map(str::trim).filter(|d| !d.is_empty()) else {
            return Reply::error(400, origin, format!("Obraz #{n}: brak pola data_base64"));
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(strip_data_url(data)) else {
            return Reply::error(400, origin, format!("Obraz #{n}: nieprawidłowe kodowanie base64"));
        };
        let Some(ext) = detect_format(&bytes) else {
            return Reply::error(400, origin, format!("Obraz #{n}: nieobsługiwany lub uszkodzony format obrazu"));
        };
        decoded.push((safe_filename(filename, ext), bytes));
    }
    drop(images);

    // Odbiór wyłączony albo „Nowy token” w trakcie odbioru treści – zgłoszenie nie zapisuje już niczego.
    const STOPPED: &str = "Odbiór zdjęć w AsOne został wyłączony";
    let (folder, stopped) = {
        let config = lock(config);
        (config.folder.clone(), config.stopped)
    };
    if stopped {
        return Reply::error(503, origin, STOPPED);
    }
    if !token_valid(Some(token), config) {
        return Reply::error(403, origin, "Token zmieniono w trakcie zgłoszenia – wyślij ponownie z nowym tokenem");
    }
    let saved = if decoded.is_empty() {
        Vec::new()
    } else {
        match save_images(&folder, &name, &decoded) {
            Ok(saved) => saved,
            Err(SaveError::OutsideFolder) => return Reply::error(400, origin, "Nieprawidłowy katalog docelowy"),
            Err(SaveError::Io(e)) => return Reply::error(500, origin, format!("Nie udało się zapisać obrazów: {e}")),
        }
    };
    #[cfg(test)]
    tests::after_save();
    // Przekazanie do okna pod blokadą, pod którą wyłączenie ustawia `stopped`: po wyłączeniu żadne zgłoszenie
    // nie trafi już do okna, a pliki zapisane w międzyczasie są usuwane. Zapis idzie bez blokady, więc
    // wyłączenie (w wątku okna) nie czeka na dysk; wysłanie do kolejki jest natychmiastowe.
    let launch = LaunchArgs { paths: saved.clone(), name: (!name.is_empty()).then(|| name.clone()) };
    let sent = {
        let config = lock(config);
        if config.stopped { Err(STOPPED) } else { tx.send(launch).map_err(|_| "AsOne się zamyka – spróbuj ponownie") }
    };
    if let Err(error) = sent {
        remove_quietly(&saved);
        return Reply::error(503, origin, error);
    }
    ctx.request_repaint();
    let saved_text: Vec<String> = saved.iter().map(|p| p.display().to_string()).collect();
    Reply::json(200, origin, json!({ "ok": true, "name": (!name.is_empty()).then_some(name), "saved": saved_text, "count": saved.len() }))
}

fn normalize_name(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Przedrostek `data:image/…;base64,` (adres data URL) – dodatek może wysłać zdjęcie w tej postaci.
fn strip_data_url(data: &str) -> &str {
    let lower = data.get(..64.min(data.len())).unwrap_or("").to_ascii_lowercase();
    if lower.starts_with("data:image/")
        && let Some(pos) = data.find(";base64,")
    {
        let subtype = &data["data:image/".len()..pos];
        if !subtype.is_empty() && subtype.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b)) {
            return &data[pos + ";base64,".len()..];
        }
    }
    data
}

/// Format po zawartości – tylko te, które AsOne otwiera (rozszerzenie zapisywanego pliku).
fn detect_format(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if asone_core::imageio::is_avif(bytes) {
        Some("avif")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some("tiff")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

/// Znaki niedozwolone w nazwach plików (Windows, Linux, macOS).
fn forbidden(c: char) -> bool {
    c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Ciągi znaków spełniających `sep` zastąpione jednym `-`.
fn collapse(text: &str, sep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if sep(c) {
            if !in_run {
                out.push('-');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

fn trim_name(text: &str) -> &str {
    text.trim_matches([' ', '.', '-'])
}

/// Najwyżej `max` bajtów UTF-8, bez przecinania znaku.
fn truncate_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    trim_name(&text[..end])
}

/// Windows nie pozwala na nazwy urządzeń (CON, NUL, COM1…) – także z rozszerzeniem.
fn avoid_device_name(stem: String) -> String {
    let upper = stem.to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT")) && upper.len() == 4 && upper.as_bytes()[3].is_ascii_digit());
    if device { format!("{stem}_") } else { stem }
}

/// Podfolder z nazwy produktu (jak w mostku): bez znaków niedozwolonych, odstępy jako `-`, do 120 bajtów.
fn folder_slug(name: &str) -> String {
    let cleaned = collapse(&normalize_name(name), |c| forbidden(c) || c.is_whitespace() || c == '-');
    let cleaned = truncate_utf8(trim_name(&cleaned), 120);
    if cleaned.is_empty() { "inbox".to_string() } else { avoid_device_name(cleaned.to_string()) }
}

/// Nazwa pliku z dodatku bez ścieżki; rozszerzenie zgodne z zawartością (`ext`).
fn safe_filename(raw: Option<&str>, ext: &str) -> String {
    let leaf = raw.unwrap_or("").trim().rsplit(['/', '\\']).find(|p| !p.is_empty() && *p != "." && *p != "..").unwrap_or("");
    let leaf = collapse(leaf, forbidden);
    let leaf = trim_name(&leaf);
    let (stem, given_ext) = match leaf.rsplit_once('.') {
        Some((stem, given)) if !stem.is_empty() => (stem, given.to_ascii_lowercase()),
        _ => (leaf, String::new()),
    };
    let stem = collapse(stem, char::is_whitespace);
    let stem = truncate_utf8(trim_name(&stem), 180);
    let stem = if stem.is_empty() { "image".to_string() } else { avoid_device_name(stem.to_string()) };
    let same_format = given_ext == ext || matches!((given_ext.as_str(), ext), ("jpeg", "jpg") | ("tif", "tiff"));
    let ext = if same_format { given_ext.as_str() } else { ext };
    format!("{stem}.{ext}")
}

enum SaveError {
    OutsideFolder,
    Io(std::io::Error),
}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Zapis do `folder/<nazwa produktu>/`; przy błędzie usuwa już zapisane pliki tego zgłoszenia.
fn save_images(folder: &Path, name: &str, images: &[(String, Vec<u8>)]) -> Result<Vec<PathBuf>, SaveError> {
    std::fs::create_dir_all(folder)?;
    let base = folder.canonicalize()?;
    let target = base.join(folder_slug(name));
    std::fs::create_dir_all(&target)?;
    // Podfolder może być dowiązaniem prowadzącym gdzie indziej – wtedy odmowa.
    let target = target.canonicalize()?;
    if !target.starts_with(&base) {
        return Err(SaveError::OutsideFolder);
    }
    let mut saved = Vec::with_capacity(images.len());
    for (filename, bytes) in images {
        match write_new(&target, filename, bytes) {
            Ok(path) => saved.push(path),
            Err(e) => {
                remove_quietly(&saved);
                return Err(e.into());
            }
        }
    }
    Ok(saved)
}

/// Nowy plik (`nazwa.jpg`, `nazwa-2.jpg`…) – nigdy nie nadpisuje istniejącego ani nie idzie za dowiązaniem.
fn write_new(dir: &Path, filename: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let (stem, ext) = filename.rsplit_once('.').unwrap_or((filename, ""));
    for n in 1..=1000 {
        let candidate = if n == 1 { filename.to_string() } else { format!("{stem}-{n}.{ext}") };
        let path = dir.join(candidate);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "zbyt wiele plików o tej nazwie"))
}

fn remove_quietly(paths: &[PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

// --- Token i folder domyślny -----------------------------------------------------------------------

fn read_token(path: &Path) -> Option<String> {
    let token = std::fs::read_to_string(path).ok()?.trim().to_string();
    (token.len() >= 32 && token.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(token)
}

/// `count` bajtów z generatora systemu, zapisanych szesnastkowo.
fn random_hex(count: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; count];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Token: 192 bity.
fn generate_token() -> Result<String, String> {
    random_hex(24)
}

/// Zapis przez plik tymczasowy i zamianę nazwy – przerwany zapis nie zostawia uciętego tokenu. Plik
/// tymczasowy ma losową nazwę, więc dwa okna zapisujące naraz nie usuwają sobie nawzajem plików.
fn write_token(path: &Path, token: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("{}.tmp", random_hex(8)?));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Nieudane utworzenie – plik nie jest nasz, więc nie ma czego usuwać.
    let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
    let written = file.write_all(format!("{token}\n").as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Folder pobranych: na Linuksie z ustawień pulpitu (`user-dirs.dirs`, np. `~/Pobrane`), inaczej `~/Downloads`.
fn downloads_dir() -> PathBuf {
    let home = home_dir();
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(home) = &home {
        let config =
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        if let Some(dir) = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| parse_user_dirs(&text, home)) {
            return dir;
        }
    }
    home.map(|home| home.join("Downloads")).or_else(|| eframe::storage_dir("asone")).unwrap_or_else(|| PathBuf::from("."))
}

/// `XDG_DOWNLOAD_DIR="$HOME/Pobrane"` z pliku `user-dirs.dirs`. Sam `$HOME` znaczy „wyłączone”.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn parse_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    if let Some(rest) = value.strip_prefix("$HOME") {
        let rest = rest.strip_prefix('/')?.trim_end_matches('/');
        (!rest.is_empty()).then(|| home.join(rest))
    } else {
        value.starts_with('/').then(|| PathBuf::from(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1×1 PNG (nagłówek wystarcza do rozpoznania formatu).
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0";

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asone-addons-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Odbiornik na wolnym porcie z tokenem i folderem w katalogu tymczasowym.
    fn receiver(dir: &Path) -> (ReceiverState, u16, String) {
        let mut state = ReceiverState::with(0, Some(dir.join(TOKEN_FILE)));
        state.sync(true, &dir.join("zdjecia").display().to_string(), &egui::Context::default());
        let ReceiverStatus::Listening(port) = state.status().clone() else { panic!("brak nasłuchu: {:?}", state.status()) };
        let token = state.token().unwrap();
        (state, port, token)
    }

    fn send(port: u16, raw: &[u8]) -> (u16, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        stream.write_all(raw).unwrap();
        // Koniec wysyłania – odbiornik nie czeka na resztę niepełnej treści.
        stream.shutdown(Shutdown::Write).unwrap();
        let mut out = Vec::new();
        let _ = stream.read_to_end(&mut out);
        let text = String::from_utf8_lossy(&out).into_owned();
        let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        (status, text)
    }

    fn body_json(response: &str) -> Value {
        serde_json::from_str(response.split_once("\r\n\r\n").map_or("", |(_, b)| b)).unwrap_or(Value::Null)
    }

    fn post(port: u16, token: &str, origin: Option<&str>, body: &str) -> (u16, String) {
        let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        let raw = format!(
            "POST /open HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{origin}X-AsOne-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        send(port, raw.as_bytes())
    }

    fn get(port: u16, host: &str, token: &str, origin: Option<&str>) -> (u16, String) {
        let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        send(port, format!("GET /health HTTP/1.1\r\nHost: {host}\r\n{origin}X-AsOne-Token: {token}\r\n\r\n").as_bytes())
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    const EXT: &str = "chrome-extension://abcdef";

    #[test]
    fn nazwy_folderow_i_plikow_jak_w_mostku() {
        assert_eq!(folder_slug("Nazwa  MARKA Model"), "Nazwa-MARKA-Model");
        assert_eq!(folder_slug("  a / b : c?  "), "a-b-c");
        assert_eq!(folder_slug(" .. "), "inbox");
        assert_eq!(folder_slug(""), "inbox");
        assert_eq!(folder_slug("aux"), "aux_");
        assert_eq!(folder_slug(&"ą".repeat(100)).len(), 120);

        assert_eq!(safe_filename(Some("../../etc/passwd.png"), "png"), "passwd.png");
        assert_eq!(safe_filename(Some("C:\\x\\Zdjęcie 1.JPEG"), "jpg"), "Zdjęcie-1.jpeg");
        assert_eq!(safe_filename(Some("foto.png"), "jpg"), "foto.jpg");
        assert_eq!(safe_filename(Some(".."), "png"), "image.png");
        assert_eq!(safe_filename(None, "webp"), "image.webp");
        assert_eq!(safe_filename(Some("nul.png"), "png"), "nul_.png");
        assert_eq!(safe_filename(Some("a<b>c|d.tif"), "tiff"), "a-b-c-d.tif");
    }

    #[test]
    fn formaty_po_zawartosci() {
        assert_eq!(detect_format(PNG), Some("png"));
        assert_eq!(detect_format(JPEG), Some("jpg"));
        assert_eq!(detect_format(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(detect_format(b"GIF89a\x01\0\x01\0"), None, "GIF – AsOne go nie otwiera");
        assert_eq!(detect_format(b"<svg"), None);
        // Każdy rozpoznawany format AsOne otwiera (lista rozszerzeń wczytywania).
        for ext in ["jpg", "png", "webp", "avif", "tiff", "bmp"] {
            assert!(asone_core::imageio::SUPPORTED_EXTENSIONS.contains(&ext), "{ext}");
        }
        assert_eq!(strip_data_url("data:image/png;base64,QUJD"), "QUJD");
        assert_eq!(strip_data_url("DATA:IMAGE/SVG+XML;base64,QUJD"), "QUJD");
        assert_eq!(strip_data_url("data:text/html;base64,QUJD"), "data:text/html;base64,QUJD");
    }

    #[test]
    fn folder_pobranych_z_ustawien_pulpitu() {
        let home = Path::new("/home/ola");
        let text = "# komentarz\nXDG_DESKTOP_DIR=\"$HOME/Pulpit\"\nXDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n";
        assert_eq!(parse_user_dirs(text, home), Some(PathBuf::from("/home/ola/Pobrane")));
        assert_eq!(parse_user_dirs("XDG_DOWNLOAD_DIR=\"/dane/pobrane/\"", home), Some(PathBuf::from("/dane/pobrane/")));
        assert_eq!(parse_user_dirs("XDG_DOWNLOAD_DIR=\"$HOME/\"", home), None);
        assert_eq!(parse_user_dirs("XDG_DOWNLOAD_DIR=\"pobrane\"", home), None);
        assert_eq!(parse_user_dirs("", home), None);
    }

    #[test]
    fn odbiera_zdjecia_i_nazwe() {
        let dir = temp_dir("odbior");
        let (mut state, port, token) = receiver(&dir);
        assert!(token.len() >= 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(TOKEN_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "token tylko dla właściciela");
        }

        let (status, text) = get(port, &format!("127.0.0.1:{port}"), &token, None);
        assert_eq!(status, 200, "{text}");
        assert_eq!(body_json(&text)["asone_found"], true);
        let (status, _) = get(port, &format!("localhost:{port}"), &token, Some(EXT));
        assert_eq!(status, 200);

        let body = json!({
            "name": "  Kubek   ASONE Classic ",
            "images": [
                { "filename": "../kubek.png", "data_base64": b64(PNG) },
                { "filename": "kubek.png", "data_base64": format!("data:image/png;base64,{}", b64(PNG)) },
                { "data_base64": b64(JPEG) },
            ]
        });
        let (status, text) = post(port, &token, Some(EXT), &body.to_string());
        assert_eq!(status, 200, "{text}");
        assert!(text.contains(&format!("Access-Control-Allow-Origin: {EXT}")));
        let reply = body_json(&text);
        assert_eq!(reply["count"], 3);
        assert_eq!(reply["name"], "Kubek ASONE Classic");

        let launch = state.try_recv().expect("zgłoszenie w kolejce okna");
        assert_eq!(launch.name.as_deref(), Some("Kubek ASONE Classic"));
        let folder = dir.join("zdjecia").canonicalize().unwrap().join("Kubek-ASONE-Classic");
        assert_eq!(launch.paths, vec![folder.join("kubek.png"), folder.join("kubek-2.png"), folder.join("image.jpg")]);
        assert_eq!(std::fs::read(&launch.paths[0]).unwrap(), PNG);

        // Sama nazwa – bez plików.
        let (status, text) = post(port, &token, Some(EXT), r#"{"name":"Druga nazwa"}"#);
        assert_eq!(status, 200, "{text}");
        assert_eq!(state.try_recv(), Some(LaunchArgs { paths: Vec::new(), name: Some("Druga nazwa".into()) }));

        // Nowy token: stary przestaje działać od razu.
        state.regenerate_token().unwrap();
        let (status, _) = get(port, &format!("127.0.0.1:{port}"), &token, None);
        assert_eq!(status, 403);
        let fresh = state.token().unwrap();
        assert_ne!(fresh, token);
        assert_eq!(read_token(&dir.join(TOKEN_FILE)).as_deref(), Some(fresh.as_str()));
        let (status, _) = get(port, &format!("127.0.0.1:{port}"), &fresh, None);
        assert_eq!(status, 200);

        // Wyłączenie zwalnia port.
        state.sync(false, "", &egui::Context::default());
        assert_eq!(state.status(), &ReceiverStatus::Off);
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn odrzuca_obcych_i_bledne_zgloszenia() {
        let dir = temp_dir("odmowy");
        let (mut state, port, token) = receiver(&dir);
        let host = format!("127.0.0.1:{port}");
        let one = |name: &str, data: &str| json!({ "name": name, "images": [{ "filename": "a.png", "data_base64": data }] }).to_string();

        // Strona WWW: inny Host (DNS rebinding) albo Origin strony.
        assert_eq!(get(port, &format!("sklep.test:{port}"), &token, None).0, 403);
        assert_eq!(get(port, "127.0.0.1", &token, None).0, 403);
        assert_eq!(get(port, &host, &token, Some("https://sklep.test")).0, 403);
        assert_eq!(post(port, &token, Some("https://sklep.test"), &one("x", &b64(PNG))).0, 403);
        assert_eq!(post(port, &token, None, &one("x", &b64(PNG))).0, 403);
        // Zły albo brakujący token – także z adresu dodatku; odpowiedź dociera mimo nieodczytanej treści.
        assert_eq!(get(port, &host, "zly", Some(EXT)).0, 403);
        let (status, text) = post(port, "zly", Some(EXT), &one("x", &b64(PNG)));
        assert_eq!(status, 403);
        assert!(body_json(&text)["error"].as_str().unwrap().contains("token"));
        // Preflight tylko dla dodatku.
        let options = |origin: &str| send(port, format!("OPTIONS /open HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n").as_bytes());
        let (status, text) = options(EXT);
        assert_eq!(status, 204);
        assert!(text.contains("Access-Control-Allow-Headers: Content-Type, X-AsOne-Token"));
        assert_eq!(options("https://sklep.test").0, 403);
        // Powtórzony nagłówek, nieznana ścieżka, metoda.
        let twice = format!("GET /health HTTP/1.1\r\nHost: {host}\r\nX-AsOne-Token: {token}\r\nX-AsOne-Token: {token}\r\n\r\n");
        assert_eq!(send(port, twice.as_bytes()).0, 400);
        let other = format!("GET /inne HTTP/1.1\r\nHost: {host}\r\nX-AsOne-Token: {token}\r\n\r\n");
        assert_eq!(send(port, other.as_bytes()).0, 404);
        let delete = format!("DELETE /open HTTP/1.1\r\nHost: {host}\r\nOrigin: {EXT}\r\nX-AsOne-Token: {token}\r\n\r\n");
        assert_eq!(send(port, delete.as_bytes()).0, 405);
        // Treść: bez długości, za duża, zły JSON i pola.
        let head = format!("POST /open HTTP/1.1\r\nHost: {host}\r\nOrigin: {EXT}\r\nX-AsOne-Token: {token}\r\n");
        assert_eq!(send(port, format!("{head}\r\n{{}}").as_bytes()).0, 411);
        assert_eq!(send(port, format!("{head}Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n").as_bytes()).0, 411);
        assert_eq!(send(port, format!("{head}Content-Length: {}\r\n\r\n", MAX_BODY + 1).as_bytes()).0, 413);
        assert_eq!(send(port, format!("{head}Content-Length: 10\r\n\r\n{{}}").as_bytes()).0, 400, "niepełna treść");
        for (body, expected) in [
            ("nie json".to_string(), "Nieprawidłowy JSON"),
            (r#"{"name":5}"#.to_string(), "musi być napisem"),
            ("{}".to_string(), "Podaj nazwę"),
            (one("x", "!!!"), "base64"),
            (one("x", &b64(b"GIF89a\x01\0\x01\0")), "format obrazu"),
            (json!({ "images": [{ "filename": 7, "data_base64": b64(PNG) }] }).to_string(), "nazwa pliku"),
            (json!({ "images": [{ "filename": "a.png" }] }).to_string(), "data_base64"),
            (json!({ "name": "x", "images": vec![json!({ "data_base64": b64(PNG) }); MAX_IMAGES + 1] }).to_string(), "Zbyt wiele"),
        ] {
            let (status, text) = post(port, &token, Some(EXT), &body);
            assert_eq!(status, 400, "{body:.80}: {text}");
            assert!(body_json(&text)["error"].as_str().unwrap().contains(expected), "{text}");
        }
        // Żadne odrzucone zgłoszenie nie trafiło do okna ani na dysk.
        assert_eq!(state.try_recv(), None);
        assert!(!dir.join("zdjecia").join("x").exists());
        // Śmieci zamiast HTTP.
        assert_eq!(send(port, b"\x16\x03\x01 nie http\r\n\r\n").0, 400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Port zajęty (np. mostek albo drugie okno AsOne) – stan w Preferencjach i ponowna próba po zwolnieniu.
    #[test]
    fn zajety_port_i_ponowna_proba() {
        let dir = temp_dir("port");
        let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = busy.local_addr().unwrap().port();
        let mut state = ReceiverState::with(port, Some(dir.join(TOKEN_FILE)));
        let ctx = egui::Context::default();
        state.sync(true, "", &ctx);
        assert_eq!(state.status(), &ReceiverStatus::PortBusy(port));
        drop(busy);
        // Kolejna próba dopiero po RETRY_BIND.
        state.sync(true, "", &ctx);
        assert_eq!(state.status(), &ReceiverStatus::PortBusy(port));
        state.last_attempt = None;
        state.sync(true, "", &ctx);
        assert_eq!(state.status(), &ReceiverStatus::Listening(port));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn porownanie_tokenu() {
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abd", "abc"));
        assert!(!same_token("ab", "abc"));
        assert!(!same_token("", "abc"));
    }

    /// „Nowy token” w oknie bez nasłuchu (port ma inne okno) działa od razu w oknie, które nasłuchuje.
    #[test]
    fn nowy_token_z_innego_okna() {
        let dir = temp_dir("dwa-okna");
        let (mut state, port, old) = receiver(&dir);
        let other = ReceiverState::with(port, Some(dir.join(TOKEN_FILE)));
        other.regenerate_token().unwrap();
        let new = other.token().unwrap();
        assert_ne!(new, old);
        assert_eq!(state.token().unwrap(), new, "okno z nasłuchem pokazuje nowy token");
        let host = format!("127.0.0.1:{port}");
        assert_eq!(get(port, &host, &old, None).0, 403);
        assert_eq!(get(port, &host, &new, None).0, 200);

        // Zgłoszenie przyjęte ze starym tokenem, który zmieniono w trakcie odbioru treści: bez zapisu.
        let config = state.server.as_ref().unwrap().config.clone();
        let body = json!({ "name": "x", "images": [{ "data_base64": b64(PNG) }] }).to_string();
        let reply = open(body.as_bytes(), &old, Some(EXT), &config, &state.tx, &egui::Context::default());
        assert_eq!(reply.status, 403);
        assert!(reply.body["error"].as_str().unwrap().contains("w trakcie"), "{}", reply.body);
        assert_eq!(state.try_recv(), None);
        assert!(!dir.join("zdjecia").join("x").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    thread_local! {
        /// Wstrzymanie zgłoszenia między zapisem plików a przekazaniem do okna (tylko w wątku danego testu).
        static AFTER_SAVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn after_save() {
        if let Some(pause) = AFTER_SAVE.with(|hook| hook.borrow_mut().take()) {
            pause();
        }
    }

    /// Prawdziwe zgłoszenie wstrzymane po zapisie plików: wyłączenie odbioru nie czeka na nie, a zgłoszenie
    /// kończy się 503, nie trafia do okna i usuwa swoje pliki. Kolejne zgłoszenie nic już nie zapisuje.
    #[test]
    fn wylaczenie_w_trakcie_zapisu() {
        let dir = temp_dir("wylaczenie");
        let (state, _port, token) = receiver(&dir);
        let config = state.server.as_ref().unwrap().config.clone();
        let (saved_tx, saved_rx) = crossbeam_channel::bounded::<()>(0);
        let (go_tx, go_rx) = crossbeam_channel::bounded::<()>(0);
        let request = {
            let (config, token, tx) = (config.clone(), token.clone(), state.tx.clone());
            std::thread::spawn(move || {
                AFTER_SAVE.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        saved_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    }));
                });
                let body = json!({ "name": "W toku", "images": [{ "data_base64": b64(PNG) }] }).to_string();
                open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default())
            })
        };
        saved_rx.recv_timeout(Duration::from_secs(5)).expect("zgłoszenie zapisało plik");
        let file = dir.join("zdjecia").join("W-toku").join("image.png");
        assert!(file.exists());

        // Wyłączenie w wątku okna kończy się od razu, choć zgłoszenie jeszcze trwa.
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let stopper = std::thread::spawn(move || {
            let mut state = state;
            state.sync(false, "", &egui::Context::default());
            done_tx.send(()).unwrap();
            state
        });
        done_rx.recv_timeout(Duration::from_secs(2)).expect("wyłączenie nie czeka na zapis");
        let mut state = stopper.join().unwrap();
        assert_eq!(state.status(), &ReceiverStatus::Off);

        go_tx.send(()).unwrap();
        let reply = request.join().unwrap();
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(state.try_recv(), None, "po wyłączeniu nic nie trafia do okna");
        assert!(!file.exists(), "pliki zgłoszenia usunięte");

        let body = json!({ "name": "Po wyłączeniu", "images": [{ "data_base64": b64(PNG) }] }).to_string();
        let reply = open(body.as_bytes(), &token, Some(EXT), &config, &state.tx, &egui::Context::default());
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(state.try_recv(), None);
        assert!(!dir.join("zdjecia").join("Po-wyłączeniu").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Dwa okna zapisują token naraz: każdy zapis się udaje, w pliku jest cały token, bez plików tymczasowych.
    #[test]
    fn zapis_tokenu_z_dwoch_okien_naraz() {
        let dir = temp_dir("zapis");
        let path = dir.join(TOKEN_FILE);
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || (0..50).try_for_each(|_| write_token(&path, &generate_token()?)))
            })
            .collect();
        for writer in writers {
            writer.join().unwrap().unwrap();
        }
        assert!(read_token(&path).is_some());
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [TOKEN_FILE]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Treść wysyłana po bajcie nie przedłuża zgłoszenia – liczy się łączny czas odbioru.
    #[test]
    fn tresc_w_lacznym_limicie_czasu() {
        let pair = || {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            (client, listener.accept().unwrap().0)
        };
        let (mut client, server) = pair();
        let writer = std::thread::spawn(move || {
            for _ in 0..20 {
                if client.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let start = Instant::now();
        let read = read_exact_until(&mut BufReader::new(&server), &server, 100, start + Duration::from_millis(300));
        let elapsed = start.elapsed();
        assert_eq!(read, None);
        assert!(elapsed < Duration::from_millis(800), "odbiór trwał {elapsed:?}");
        writer.join().unwrap();

        let (mut client, server) = pair();
        client.write_all(b"12345").unwrap();
        let read = read_exact_until(&mut BufReader::new(&server), &server, 5, Instant::now() + Duration::from_secs(5));
        assert_eq!(read.as_deref(), Some(&b"12345"[..]));
    }
}
