//! Odbiornik dodatku przeglądarki (desktop, Preferencje › Dodatki przeglądarki).
//!
//! Z włączoną opcją okno AsOne nasłuchuje na `127.0.0.1:47321` – pod tym samym adresem i z tym samym API
//! co mostek `asone-bridge` z repozytorium dodatków (`GET /health`, `POST /open`). Dodatek łączy się
//! z AsOne przez `POST /pair` („Połącz z AsOne” w Opcjach dodatku): okno pyta „Zezwolić?”, a po zgodzie
//! dodatek dostaje własny token. Zdjęcia zapisują się w folderze z Preferencji (podfolder z nazwy
//! produktu) i od razu otwierają w tym oknie.
//!
//! Zabezpieczenia jak w mostku, a do tego nagłówek `Host` i osobny token każdego dodatku:
//! - nasłuch tylko na 127.0.0.1 i tylko z włączoną opcją (domyślnie wyłączona); po wyłączeniu nic już nie
//!   trafia do okna, a zgłoszenie jeszcze w toku usuwa zapisane pliki;
//! - token `X-AsOne-Token` porównywany w stałym czasie, ważny tylko z `Origin` dodatku, który go dostał.
//!   Połączone dodatki to pliki w katalogu `addons` w katalogu danych AsOne (prawa tylko dla właściciela,
//!   tylko skrót SHA-256 tokenu). Nasłuch czyta je przy każdym zgłoszeniu (i jeszcze raz przed zapisem),
//!   więc „Usuń” z dowolnego okna odcina dodatek od razu. Token wklejony ręcznie w wersji 0.1.37 (plik
//!   `addons-token`) działa dalej i jest na liście jako osobna pozycja;
//! - parowanie to jedyne wejście bez tokenu: tylko z `Origin` dodatku, najwyżej jedno pytanie naraz, po
//!   „Odrzuć” przerwa [`PAIR_COOLDOWN`], bez odpowiedzi w [`PAIR_TIMEOUT`] – odmowa; zamknięcie Opcji
//!   dodatku (zerwane połączenie) zamyka pytanie w oknie;
//! - `Host` tylko `127.0.0.1:47321` albo `localhost:47321` – strona WWW nie dotrze tu przez własną domenę
//!   (DNS rebinding);
//! - `Origin`: POST i OPTIONS tylko z `chrome-extension://…` albo (Firefox) `moz-extension://<uuid>`; GET także bez
//!   nagłówka (worker dodatku go nie wysyła), ale nigdy ze strony WWW;
//! - limity: nagłówki do 16 KiB w 30 s łącznie, treść do 128 MiB z wymaganym `Content-Length` (czytana
//!   dopiero po sprawdzeniu tokenu) w 30 s łącznie, do 100 zdjęć, najwyżej 4 połączenia naraz;
//! - zdjęcie musi mieć format, który AsOne otwiera (rozpoznany po zawartości); nazwy pliku i folderu bez
//!   ścieżek, zapis tylko do nowych plików (bez nadpisywania) wewnątrz wybranego folderu. Przy otwieraniu
//!   obowiązują te same limity dekodera co przy otwieraniu pliku z dysku.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LaunchArgs;
use crate::prefs::{PairRequest, PairedAddon, PairedList, ReceiverStatus};

/// Port mostka `asone-bridge` – ten sam, więc dodatek nie wymaga zmiany adresu.
pub const PORT: u16 = 47321;
/// Token wklejony ręcznie (wersja 0.1.37) – działa dalej, dopóki nie zostanie usunięty z listy.
const LEGACY_TOKEN_FILE: &str = "addons-token";
const LEGACY_ID: &str = "reczny";
/// Katalog połączonych dodatków: `<id>.json` (wpis) i `<id>.used` (ostatnie zgłoszenie).
const PAIRED_DIR: &str = "addons";
const MAX_HEAD: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY: usize = 128 * 1024 * 1024;
const MAX_PAIR_BODY: usize = 4 * 1024;
const MAX_IMAGES: usize = 100;
const MAX_CONNECTIONS: usize = 4;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Tyle czasu okno czeka na „Zezwól” albo „Odrzuć”.
const PAIR_TIMEOUT: Duration = Duration::from_secs(120);
/// Przerwa po „Odrzuć” – strona z innym dodatkiem nie zasypie użytkownika pytaniami.
const PAIR_COOLDOWN: Duration = Duration::from_secs(30);
/// Odpowiedź przed odczytem treści (np. zły token): tyle czasu i bajtów odbiornik jeszcze czyta, żeby
/// przeglądarka dostała odpowiedź, a nie zerwane połączenie.
const DRAIN_TIME: Duration = Duration::from_secs(2);
const DRAIN_BYTES: u64 = 16 * 1024 * 1024;
/// Jak często próbować zająć port, gdy jest zajęty (np. przez mostek albo drugie okno AsOne).
const RETRY_BIND: Duration = Duration::from_secs(5);

/// Pytanie o połączenie czekające na decyzję w oknie.
struct Pending {
    request: PairRequest,
    answer: Sender<bool>,
}

/// Połączone dodatki, folder zapisu i pytanie o połączenie – zmiana w Preferencjach działa bez ponownego
/// uruchamiania nasłuchu.
struct Config {
    store: Store,
    folder: PathBuf,
    /// Nasłuch zatrzymany (opcja wyłączona albo okno się zamyka). Zgłoszenie sprawdza to pod blokadą
    /// konfiguracji w chwili przekazania do okna – po wyłączeniu nic już do okna nie trafi.
    stopped: bool,
    pairing: Option<Pending>,
    /// Po „Odrzuć”: do tej chwili kolejne pytania są odrzucane bez pokazywania.
    cooldown_until: Option<Instant>,
    pair_timeout: Duration,
}

type Shared = Arc<Mutex<Config>>;

/// Kogo budzi zgłoszenie: okno (odświeżenie egui) albo nikogo – mostek bez okna (`crate::bridge`) sam co chwilę
/// sprawdza kolejkę i pytanie o połączenie.
pub trait Wake: Send + Sync {
    fn request_repaint(&self);
    fn request_repaint_after(&self, delay: Duration);
}

impl Wake for egui::Context {
    fn request_repaint(&self) {
        egui::Context::request_repaint(self);
    }

    fn request_repaint_after(&self, delay: Duration) {
        egui::Context::request_repaint_after(self, delay);
    }
}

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
    store: Option<Store>,
    /// Ustawienie folderu i wyliczona ścieżka (folder domyślny czyta ustawienia pulpitu z dysku).
    folder: Option<(String, PathBuf)>,
    default_folder: Option<PathBuf>,
    last_attempt: Option<Instant>,
    pair_timeout: Duration,
    /// Okno: pytania o połączenie od mostka na stałe (`crate::bridge`). W mostku i w testach – brak.
    bridge_questions: Option<crate::bridge::WindowSide>,
}

impl Default for ReceiverState {
    fn default() -> Self {
        let mut state = Self::with(PORT, eframe::storage_dir("asone").map(Store::new));
        state.bridge_questions = crate::bridge::WindowSide::new();
        state
    }
}

impl ReceiverState {
    /// Odbiornik na podanym porcie z katalogiem danych (testy: port 0 i katalog tymczasowy).
    fn with(port: u16, store: Option<Store>) -> Self {
        // Kolejka zostaje po zatrzymaniu nasłuchu – zgłoszenie przyjęte tuż przed wyłączeniem
        // opcji i tak trafi do okna.
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            server: None,
            tx,
            rx,
            status: ReceiverStatus::Off,
            port,
            store,
            folder: None,
            default_folder: None,
            last_attempt: None,
            pair_timeout: PAIR_TIMEOUT,
            bridge_questions: None,
        }
    }

    /// Odbiornik mostka na stałe: ten sam port i katalog danych co okno, pytania o połączenie tylko własne.
    pub fn for_bridge() -> Self {
        Self::with(PORT, eframe::storage_dir("asone").map(Store::new))
    }

    /// Testy mostka: wolny port i katalog danych w katalogu tymczasowym.
    #[cfg(test)]
    pub(crate) fn for_test(data: &Path) -> Self {
        Self::with(0, Some(Store::new(data.to_path_buf())))
    }

    #[cfg(test)]
    pub(crate) fn port_for_test(&self) -> Option<u16> {
        self.server.as_ref().map(|server| server.port)
    }

    /// Uruchamia albo zatrzymuje nasłuch według Preferencji. Zajęty port – kolejna próba co [`RETRY_BIND`].
    pub fn sync<W: Wake + Clone + 'static>(&mut self, enabled: bool, folder: &str, ctx: &W) {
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
        let started = self.store().and_then(|store| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, self.port))
                .map_err(|e| if e.kind() == std::io::ErrorKind::AddrInUse { None } else { Some(e.to_string()) });
            let listener = match listener {
                Ok(listener) => listener,
                Err(None) => return Ok(None),
                Err(Some(e)) => return Err(e),
            };
            let config = Config { store, folder, stopped: false, pairing: None, cooldown_until: None, pair_timeout: self.pair_timeout };
            Server::start(listener, Arc::new(Mutex::new(config)), self.tx.clone(), Arc::new(ctx.clone())).map(Some)
        });
        match started {
            Ok(Some(server)) => {
                self.status = ReceiverStatus::Listening(server.port);
                self.server = Some(server);
            }
            Ok(None) => {
                // Port trzyma mostek na stałe – zdjęcia i tak dotrą (mostek przekazuje je oknu).
                let bridge = self.bridge_questions.is_some() && crate::bridge::running();
                self.status = if bridge { ReceiverStatus::Bridge(self.port) } else { ReceiverStatus::PortBusy(self.port) };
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

    /// Dodatek, który czeka na „Zezwól” albo „Odrzuć” w tym odbiorniku.
    pub fn pending_pair(&self) -> Option<PairRequest> {
        let server = self.server.as_ref()?;
        lock(&server.config).pairing.as_ref().map(|p| p.request.clone())
    }

    /// Okno: pytanie z tego odbiornika albo od mostka na stałe (`crate::bridge`).
    pub fn pending_question(&mut self) -> Option<PairRequest> {
        self.pending_pair().or_else(|| self.bridge_questions.as_mut()?.question())
    }

    /// Okno: decyzja na pytanie z [`Self::pending_question`].
    pub fn answer_question(&mut self, id: u64, allow: bool) {
        if !self.bridge_questions.as_mut().is_some_and(|questions| questions.answer(id, allow)) {
            self.answer_pair(id, allow);
        }
    }

    /// Okno z zainstalowanym mostkiem sprawdza co chwilę, czy mostek nie pyta o połączenie.
    pub fn bridge_poll_interval(&self) -> Option<Duration> {
        self.bridge_questions.as_ref()?.poll_interval()
    }

    /// Decyzja z okna. Pytanie mogło już wygasnąć (czas, zamknięte Opcje dodatku) – wtedy nic się nie dzieje.
    pub fn answer_pair(&self, id: u64, allow: bool) {
        let Some(server) = &self.server else { return };
        let mut config = lock(&server.config);
        if config.pairing.as_ref().is_some_and(|p| p.request.id == id) {
            let pending = config.pairing.take().expect("sprawdzone wyżej");
            if !allow {
                config.cooldown_until = Some(Instant::now() + PAIR_COOLDOWN);
            }
            // Wysłane pod blokadą: zgłoszenie, które nie znajdzie już pytania, odczyta decyzję z kanału.
            let _ = pending.answer.send(allow);
        }
    }

    /// Połączone dodatki – z dysku przy każdym wywołaniu (kilka małych plików), więc zmiany z innego okna
    /// też widać.
    pub fn paired(&self) -> PairedList {
        match self.store() {
            Ok(store) => store.list(),
            Err(error) => PairedList { addons: Vec::new(), error: Some(error) },
        }
    }

    /// „Usuń”: token tego dodatku przestaje działać od razu – w nasłuchu tego i każdego innego okna.
    pub fn remove_paired(&self, id: &str) -> Result<(), String> {
        self.store()?.remove(id)
    }

    fn store(&self) -> Result<Store, String> {
        self.store.clone().ok_or_else(|| t!("brak katalogu danych").to_string())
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
    fn start(listener: TcpListener, config: Shared, tx: Sender<LaunchArgs>, ctx: Arc<dyn Wake>) -> Result<Self, String> {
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
                        handle(stream, port, &config, &tx, &*ctx);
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
        // Pytanie o połączenie znika z okna, a czekające zgłoszenie dostaje odmowę.
        {
            let mut config = lock(&self.config);
            config.stopped = true;
            config.pairing = None;
        }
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

    /// Błąd z kodem dla dodatku (parowanie: `rejected`, `busy`, `cooldown`, `timeout`, `stopped`).
    fn coded(status: u16, origin: Option<&str>, code: &str, error: impl Into<String>) -> Self {
        Self::json(status, origin, json!({ "ok": false, "code": code, "error": error.into() }))
    }

    /// Odmowa w czasie przerwy po „Odrzuć”: `retry_after` – sekundy do jej końca, które dodatek odlicza w Opcjach.
    fn cooldown(status: u16, origin: Option<&str>, code: &str, until: Instant, error: impl FnOnce(u64) -> String) -> Self {
        let seconds = seconds_left(until, Instant::now());
        let mut reply = Self::coded(status, origin, code, error(seconds));
        reply.body["retry_after"] = json!(seconds);
        reply
    }
}

/// Pełne sekundy od `now` do `until`, w górę i co najmniej 1: dodatek odblokowuje „Połącz z AsOne” dopiero po
/// przerwie.
fn seconds_left(until: Instant, now: Instant) -> u64 {
    let left = until.saturating_duration_since(now).as_nanos().div_ceil(1_000_000_000);
    u64::try_from(left).unwrap_or(u64::MAX).max(1)
}

/// `chrome-extension://<identyfikator>`, identyfikator z samych liter i cyfr (w Chrome 32 litery a–p), albo
/// `moz-extension://<uuid>` – Firefox losuje UUID przy instalacji dodatku. Klient spoza przeglądarki może wysłać
/// dowolny nagłówek, a identyfikator trafia do okna zgody i na listę w Preferencjach.
fn is_extension_origin(origin: &str) -> bool {
    if let Some(id) = origin.strip_prefix("chrome-extension://") {
        return (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
    }
    origin.strip_prefix("moz-extension://").is_some_and(is_uuid)
}

/// UUID tak, jak zapisuje go adres: 8-4-4-4-12 cyfr szesnastkowych, małymi literami.
fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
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
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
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

fn handle(stream: TcpStream, port: u16, config: &Shared, tx: &Sender<LaunchArgs>, ctx: &dyn Wake) {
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

/// Id połączonego dodatku z tym tokenem – z listy na dysku w chwili zgłoszenia.
fn authorize(token: Option<&str>, origin: Option<&str>, config: &Shared) -> Option<String> {
    let store = lock(config).store.clone();
    store.authorize(token?, origin)
}

const TOKEN_ERROR: &str = "Brak lub nieprawidłowy token X-AsOne-Token – połącz dodatek z AsOne w jego Opcjach";

#[allow(clippy::too_many_arguments)]
fn route(
    head: &Head,
    reader: &mut BufReader<&TcpStream>,
    stream: &TcpStream,
    port: u16,
    config: &Shared,
    tx: &Sender<LaunchArgs>,
    ctx: &dyn Wake,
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
    match head.method.as_str() {
        "OPTIONS" if from_extension => Reply { status: 204, allow_origin: origin.map(str::to_string), body: Value::Null, preflight: true },
        // Worker dodatku nie dodaje `Origin` do GET (test połączenia w Opcjach) – brak nagłówka jest więc
        // dozwolony, a dostęp i tak wymaga tokenu. Strona WWW (Origin http(s)://…) dostaje 403.
        "GET" if origin.is_none() || from_extension => {
            if authorize(token, origin, config).is_none() {
                return Reply::error(403, origin, TOKEN_ERROR);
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
        // Parowanie – jedyne zgłoszenie bez tokenu; i tak tylko z adresu dodatku.
        "POST" if from_extension && head.path == "/pair" => match read_body(head, reader, stream, origin, MAX_PAIR_BODY) {
            Ok(body) => {
                *body_read = true;
                pair(&body, origin.unwrap_or_default(), stream, config, ctx)
            }
            Err(reply) => reply,
        },
        "POST" if from_extension => {
            if authorize(token, origin, config).is_none() {
                return Reply::error(403, origin, TOKEN_ERROR);
            }
            if head.path != "/open" {
                return Reply::error(404, origin, "Nieznany endpoint");
            }
            match read_body(head, reader, stream, origin, MAX_BODY) {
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

fn read_body(
    head: &Head,
    reader: &mut BufReader<&TcpStream>,
    stream: &TcpStream,
    origin: Option<&str>,
    max: usize,
) -> Result<Vec<u8>, Reply> {
    let length = match (head.single("content-length"), head.single("transfer-encoding")) {
        (Ok(Some(length)), Ok(None)) => length,
        (Ok(_), _) => return Err(Reply::error(411, origin, "Wymagany nagłówek Content-Length")),
        (Err(()), _) => return Err(Reply::error(400, origin, "Nieprawidłowy Content-Length")),
    };
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Reply::error(400, origin, "Nieprawidłowy Content-Length"));
    }
    let length = length.parse::<usize>().unwrap_or(usize::MAX);
    if length > max {
        return Err(Reply::error(413, origin, format!("Przekroczono limit rozmiaru żądania ({} KiB)", max / 1024)));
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

fn open(body: &[u8], token: &str, origin: Option<&str>, config: &Shared, tx: &Sender<LaunchArgs>, ctx: &dyn Wake) -> Reply {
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

    // Zapis i przekazanie do okna po kolei, także między procesami AsOne (np. port przejęty przez inne okno, gdy to
    // jeszcze kończy zapis): inne zgłoszenie użyje pliku tego (to samo zdjęcie) dopiero, gdy plik trafił do okna
    // albo został usunięty po błędzie – nigdy pliku, który za chwilę zniknie. Sprawdzenia poniżej są już po
    // odczekaniu na poprzednie zgłoszenie.
    let saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
    let data = lock(config).store.dir.clone();
    let saving_file = lock_file(&data.join(SAVE_LOCK));

    // Odbiór wyłączony albo dodatek usunięty w trakcie odbioru treści – zgłoszenie nie zapisuje już niczego.
    let (folder, stopped) = {
        let config = lock(config);
        (config.folder.clone(), config.stopped)
    };
    if stopped {
        return Reply::error(503, origin, STOPPED);
    }
    let Some(id) = authorize(Some(token), origin, config) else {
        return Reply::error(403, origin, "Dodatek usunięto w AsOne w trakcie zgłoszenia – połącz go ponownie w jego Opcjach");
    };
    let saved = if decoded.is_empty() {
        Saved::default()
    } else {
        // Bez blokady między procesami (np. katalog danych tylko do odczytu) zdjęcia zapisują się jako nowe pliki,
        // jak dawniej – patrz `save_images`.
        match save_images(&folder, &name, &decoded, saving_file.is_some()) {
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
    let launch = LaunchArgs { paths: saved.paths.clone(), name: (!name.is_empty()).then(|| name.clone()) };
    let sent = {
        let config = lock(config);
        if config.stopped { Err(STOPPED) } else { tx.send(launch).map_err(|_| "AsOne się zamyka – spróbuj ponownie") }
    };
    if let Err(error) = sent {
        // Tylko nowe pliki – te, które już były w folderze, zostają. Bez blokady między procesami żadnych: inny
        // proces (z blokadą) mógł już użyć ich jako kopii.
        if saving_file.is_some() {
            remove_quietly(&saved.written);
        }
        return Reply::error(503, origin, error);
    }
    drop((saving_file, saving));
    ctx.request_repaint();
    // Zapis czasu wysyłki poza blokadą konfiguracji (`sync_all` na wolnym dysku nie zatrzymuje okna).
    let store = lock(config).store.clone();
    store.touch(&id);
    let saved_text: Vec<String> = saved.paths.iter().map(|p| p.display().to_string()).collect();
    // `count` – zdjęcia w zgłoszeniu, `duplicates` – ile z nich już było w folderze produktu (nie zapisane drugi raz).
    Reply::json(
        200,
        origin,
        json!({
            "ok": true,
            "name": (!name.is_empty()).then_some(name),
            "saved": saved_text,
            "count": decoded.len(),
            "duplicates": saved.duplicates,
        }),
    )
}

const STOPPED: &str = "Odbiór zdjęć w AsOne został wyłączony";

/// Zapis zdjęć zgłoszenia razem z przekazaniem do okna (albo usunięciem po błędzie) – patrz [`open`]. W procesie
/// blokada [`SAVING`], między procesami AsOne – blokada pliku [`SAVE_LOCK`] w katalogu danych.
static SAVING: Mutex<()> = Mutex::new(());
const SAVE_LOCK: &str = "zapis-zdjec.lock";

/// Blokada pliku do końca życia zwróconego uchwytu; `None` – nie da się jej założyć (zostaje blokada w procesie).
fn lock_file(path: &Path) -> Option<std::fs::File> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    file.lock().ok()?;
    Some(file)
}

// --- POST /pair -----------------------------------------------------------------------------------

#[derive(Deserialize)]
struct PairIn {
    #[serde(default)]
    browser: Option<Value>,
    #[serde(default)]
    addon: Option<Value>,
    #[serde(default)]
    version: Option<Value>,
}

/// „Połącz z AsOne”: pytanie w oknie i czekanie na decyzję. Zgoda – nowy token tylko dla tego dodatku.
fn pair(body: &[u8], origin: &str, stream: &TcpStream, config: &Shared, ctx: &dyn Wake) -> Reply {
    let reply_origin = Some(origin);
    let input: PairIn = match serde_json::from_slice(body) {
        Ok(input) => input,
        Err(e) => return Reply::error(400, reply_origin, format!("Nieprawidłowy JSON: {e}")),
    };
    let text = |value: &Option<Value>, max: usize| value.as_ref().and_then(Value::as_str).map(|s| clean_label(s, max)).unwrap_or_default();
    let store = lock(config).store.clone();
    let browser = text(&input.browser, 40);
    let mut request = PairRequest {
        id: 0,
        replaces: store.entries().0.iter().any(|(_, entry)| entry.same_addon(origin, &browser)),
        browser,
        addon: text(&input.addon, 60),
        version: text(&input.version, 20),
        origin: origin.to_string(),
    };
    let (answer_tx, answer_rx) = crossbeam_channel::bounded(1);
    let timeout = {
        let mut config = lock(config);
        if config.stopped {
            return Reply::coded(503, reply_origin, "stopped", STOPPED);
        }
        if let Some(until) = config.cooldown_until.filter(|until| Instant::now() < *until) {
            return Reply::cooldown(429, reply_origin, "cooldown", until, |s| {
                format!("Połączenie odrzucono przed chwilą w AsOne – spróbuj za {s} s")
            });
        }
        if config.pairing.is_some() {
            return Reply::coded(409, reply_origin, "busy", "AsOne pyta już o inne połączenie – odpowiedz najpierw w oknie AsOne");
        }
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        request.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        config.pairing = Some(Pending { request: request.clone(), answer: answer_tx });
        config.pair_timeout
    };
    ctx.request_repaint();
    let deadline = Instant::now() + timeout;
    let allowed = loop {
        match answer_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(allow) => break Some(allow),
            // Pytanie usunięte przy wyłączeniu odbioru.
            Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if client_gone(stream) || Instant::now() >= deadline {
            let mut guard = lock(config);
            if guard.pairing.as_ref().is_some_and(|p| p.request.id == request.id) {
                guard.pairing = None;
                drop(guard);
                ctx.request_repaint();
                break None;
            }
            drop(guard);
            // Okno zdążyło odpowiedzieć – decyzja jest już w kanale.
            break answer_rx.try_recv().ok();
        }
    };
    match allowed {
        Some(true) => match store.add(&request) {
            Ok(token) => {
                ctx.request_repaint();
                let version = env!("CARGO_PKG_VERSION");
                Reply::json(200, reply_origin, json!({ "ok": true, "token": token, "receiver": "asone", "version": version }))
            }
            Err(e) => Reply::error(500, reply_origin, format!("Nie udało się zapisać połączenia: {e}")),
        },
        Some(false) => match lock(config).cooldown_until {
            Some(until) => {
                Reply::cooldown(403, reply_origin, "rejected", until, |s| format!("Połączenie odrzucone w AsOne – kolejna próba za {s} s"))
            }
            None => Reply::coded(403, reply_origin, "rejected", "Połączenie odrzucone w AsOne"),
        },
        None if lock(config).stopped => Reply::coded(503, reply_origin, "stopped", STOPPED),
        None => Reply::coded(408, reply_origin, "timeout", "Brak odpowiedzi w AsOne – kliknij „Połącz z AsOne” jeszcze raz"),
    }
}

/// Klient zamknął połączenie (np. zamknięte Opcje dodatku) – sprawdzenie bez czekania.
fn client_gone(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut byte = [0u8; 1];
    let gone = match stream.peek(&mut byte) {
        Ok(n) => n == 0,
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted),
    };
    let _ = stream.set_nonblocking(false);
    gone
}

/// Tekst od dodatku do pokazania w oknie: bez znaków sterujących i zmiany kierunku pisma, do `max` znaków.
fn clean_label(raw: &str, max: usize) -> String {
    let hidden =
        |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    // Klamry jako nawiasy: tekst trafia do `t!`, który podstawia `{nazwa}` także we wstawionych już wartościach.
    let text: String = raw
        .chars()
        .map(|c| match c {
            '{' => '(',
            '}' => ')',
            c if hidden(c) => ' ',
            c => c,
        })
        .collect();
    normalize_name(&text).chars().take(max).collect()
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

#[derive(Debug)]
enum SaveError {
    OutsideFolder,
    Io(std::io::Error),
}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Wynik zapisu zdjęć jednego zgłoszenia.
#[derive(Debug, Default, PartialEq, Eq)]
struct Saved {
    /// Pliki ze zdjęciami w kolejności zgłoszenia, bez powtórzeń – nowe i te, które już były w folderze.
    paths: Vec<PathBuf>,
    /// Nowe pliki tego zgłoszenia (do usunięcia, gdy zgłoszenie nie dojdzie do okna).
    written: Vec<PathBuf>,
    /// Ile zdjęć już było w folderze produktu (ta sama treść) – nie zapisane drugi raz.
    duplicates: usize,
}

/// Zapis do `folder/<nazwa produktu>/`. `locked` – zapis pod blokadą między procesami ([`SAVE_LOCK`]): wtedy zdjęcie
/// o tej samej treści co plik, który już jest w folderze produktu (np. wysłane drugi raz), nie jest zapisywane –
/// zostaje istniejący plik – a przy błędzie zapisane już pliki zgłoszenia są usuwane. Bez blokady zawsze nowe pliki
/// i bez usuwania: inny proces (z blokadą) mógł już użyć ich jako kopii.
fn save_images(folder: &Path, name: &str, images: &[(String, Vec<u8>)], locked: bool) -> Result<Saved, SaveError> {
    std::fs::create_dir_all(folder)?;
    let base = folder.canonicalize()?;
    let target = base.join(folder_slug(name));
    std::fs::create_dir_all(&target)?;
    // Podfolder może być dowiązaniem prowadzącym gdzie indziej – wtedy odmowa.
    let target = target.canonicalize()?;
    if !target.starts_with(&base) {
        return Err(SaveError::OutsideFolder);
    }
    let mut saved = Saved::default();
    let mut same_files = locked.then(|| SameFiles::scan(&target));
    for (filename, bytes) in images {
        let path = match same_files.as_mut().and_then(|files| files.find(&target.join(filename), bytes)) {
            Some(existing) => {
                saved.duplicates += 1;
                existing
            }
            None => match write_new(&target, filename, bytes) {
                Ok(path) => {
                    if let Some(files) = same_files.as_mut() {
                        files.add(path.clone(), bytes);
                    }
                    saved.written.push(path.clone());
                    path
                }
                Err(e) => {
                    if locked {
                        remove_quietly(&saved.written);
                    }
                    return Err(e.into());
                }
            },
        };
        if !saved.paths.contains(&path) {
            saved.paths.push(path);
        }
    }
    Ok(saved)
}

/// Pliki zdjęć w folderze produktu do porównania ze zdjęciami jednego zgłoszenia. Katalog czytany raz na
/// zgłoszenie, skrót treści pliku liczony najwyżej raz (nowe pliki zgłoszenia – z pamięci), więc wiele zdjęć
/// o tym samym rozmiarze (np. BMP o tych samych wymiarach) nie oznacza wielokrotnego czytania folderu. Plik pasuje
/// tylko przy równych bajtach – skrót jedynie zawęża porównanie.
struct SameFiles {
    /// Zwykłe pliki (nie dowiązania) z rozszerzeniem zdjęcia, które okno otwiera: ścieżka i rozmiar.
    files: Vec<(PathBuf, u64)>,
    /// Skrót treści; `None` – pliku nie da się odczytać.
    hashes: HashMap<PathBuf, Option<u64>>,
}

impl SameFiles {
    /// Błąd odczytu katalogu – pusta lista (zdjęcia zapiszą się jako nowe pliki).
    fn scan(dir: &Path) -> Self {
        let mut files: Vec<(PathBuf, u64)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let meta = entry.metadata().ok()?;
                let path = entry.path();
                (meta.is_file() && asone_core::imageio::is_supported(&path)).then_some((path, meta.len()))
            })
            .collect();
        files.sort();
        Self { files, hashes: HashMap::new() }
    }

    /// Plik z dokładnie tą samą treścią: najpierw `named` (nazwa ze zgłoszenia), potem pozostałe po nazwie.
    /// Błąd odczytu pliku – jak brak kopii.
    fn find(&mut self, named: &Path, bytes: &[u8]) -> Option<PathBuf> {
        let (hash, len) = (content_hash(bytes), bytes.len() as u64);
        let mut candidates: Vec<&PathBuf> = self.files.iter().filter(|(_, size)| *size == len).map(|(path, _)| path).collect();
        candidates.sort_by_key(|path| *path != named);
        let hashes = &mut self.hashes;
        candidates
            .into_iter()
            .find(|path| {
                let known =
                    *hashes.entry((*path).clone()).or_insert_with(|| std::fs::read(path).ok().map(|content| content_hash(&content)));
                known == Some(hash) && std::fs::read(path).is_ok_and(|content| content == bytes)
            })
            .cloned()
    }

    /// Nowy plik zgłoszenia – skrót z pamięci, bez odczytu z dysku.
    fn add(&mut self, path: PathBuf, bytes: &[u8]) {
        self.hashes.insert(path.clone(), Some(content_hash(bytes)));
        self.files.push((path, bytes.len() as u64));
    }
}

fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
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

// --- Połączone dodatki i folder domyślny --------------------------------------------------------------

/// Połączone dodatki w katalogu danych AsOne – jedyne źródło tokenów (bez kopii w pamięci), więc zmiana
/// z innego okna działa od razu.
#[derive(Clone)]
struct Store {
    dir: PathBuf,
}

/// Wpis połączonego dodatku: `addons/<id>.json`. Sam token zna tylko dodatek – tu jest jego skrót.
#[derive(Serialize, Deserialize)]
struct Entry {
    token_sha256: String,
    origin: String,
    #[serde(default)]
    browser: String,
    #[serde(default)]
    addon: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    added: u64,
}

impl Entry {
    /// Ten sam dodatek w tej samej przeglądarce: ten sam `Origin` i nazwa przeglądarki. Dodatek ze sklepu Chrome
    /// (albo rozpakowany z jednego folderu) ma ten sam identyfikator w Chrome, Brave i innych przeglądarkach
    /// na Chromium – bez nazwy przeglądarki połączenie w Chrome odcięłoby Brave.
    fn same_addon(&self, origin: &str, browser: &str) -> bool {
        self.origin == origin && self.browser == browser
    }
}

impl Store {
    fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn paired_dir(&self) -> PathBuf {
        self.dir.join(PAIRED_DIR)
    }

    fn legacy_file(&self) -> PathBuf {
        self.dir.join(LEGACY_TOKEN_FILE)
    }

    fn used_file(&self, id: &str) -> PathBuf {
        self.paired_dir().join(format!("{id}.used"))
    }

    /// Wpisy od najstarszego i pierwszy błąd odczytu: katalogu (wtedy bez wpisów) albo wpisu, którego nie da się
    /// przeczytać (pozostałe są). Brak katalogu (nic jeszcze nie połączono) i wpis usunięty w międzyczasie to nie
    /// błąd; wpis, który się czyta, ale nie jest poprawnym JSON-em, jest pomijany – jego tokenu i tak nie da się użyć.
    fn entries(&self) -> (Vec<(String, Entry)>, Option<String>) {
        let dir = self.paired_dir();
        let items = match std::fs::read_dir(&dir) {
            Ok(items) => items,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
            Err(e) => return (Vec::new(), Some(format!("{}: {e}", dir.display()))),
        };
        let mut entries = Vec::new();
        let mut error = None;
        for item in items {
            let path = match item {
                Ok(item) => item.path(),
                Err(e) => {
                    error.get_or_insert_with(|| format!("{}: {e}", dir.display()));
                    continue;
                }
            };
            let Some(id) = path.file_name().and_then(|name| name.to_str()?.strip_suffix(".json")).filter(|id| valid_id(id)) else {
                continue;
            };
            match std::fs::read(&path) {
                Ok(bytes) => {
                    if let Ok(entry) = serde_json::from_slice(&bytes) {
                        entries.push((id.to_string(), entry));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    error.get_or_insert_with(|| format!("{}: {e}", path.display()));
                }
            }
        }
        entries.sort_by(|(a_id, a): &(String, Entry), (b_id, b)| a.added.cmp(&b.added).then_with(|| a_id.cmp(b_id)));
        (entries, error)
    }

    /// Id dodatku z tym tokenem. Token działa tylko z `Origin` dodatku, który go dostał (GET z workera
    /// dodatku nie ma nagłówka `Origin`). Token wklejony ręcznie (0.1.37) – bez sprawdzania `Origin`.
    fn authorize(&self, token: &str, origin: Option<&str>) -> Option<String> {
        let hash = crate::mirror::sha256_hex(token.as_bytes());
        let paired = self
            .entries()
            .0
            .into_iter()
            .find(|(_, entry)| same_token(&hash, &entry.token_sha256) && origin.is_none_or(|origin| origin == entry.origin))
            .map(|(id, _)| id);
        paired.or_else(|| read_token(&self.legacy_file()).filter(|legacy| same_token(token, legacy)).map(|_| LEGACY_ID.to_string()))
    }

    /// Błąd odczytu katalogu połączeń nie ukrywa tokenu wklejonego ręcznie (osobny plik, działa dalej).
    fn list(&self) -> PairedList {
        let (entries, error) = self.entries();
        let mut addons: Vec<PairedAddon> = entries
            .into_iter()
            .map(|(id, entry)| PairedAddon {
                last_used: self.last_used(&id),
                id,
                browser: entry.browser,
                addon: entry.addon,
                version: entry.version,
                origin: entry.origin,
                added: entry.added,
                legacy: false,
            })
            .collect();
        if read_token(&self.legacy_file()).is_some() {
            addons
                .insert(0, PairedAddon { id: LEGACY_ID.into(), last_used: self.last_used(LEGACY_ID), legacy: true, ..Default::default() });
        }
        PairedList { addons, error }
    }

    /// Nowy token dla dodatku z `request`; poprzednie połączenie tego samego dodatku w tej samej przeglądarce
    /// przestaje działać (dodatek trzyma jeden token, [`Entry::same_addon`]). Sukces tylko wtedy, gdy stary token na pewno już nie działa.
    fn add(&self, request: &PairRequest) -> Result<String, String> {
        // Jedno dodawanie naraz (dwie zgody dla jednego dodatku tuż po sobie): odczyt poprzednich wpisów, zapis
        // nowego i usunięcie poprzednich to jedna operacja – inaczej oba zapisy mogłyby usunąć się nawzajem.
        static ADDING: Mutex<()> = Mutex::new(());
        let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = self.paired_dir();
        create_private_dir(&dir)?;
        // Wpis, którego nie da się przeczytać, może być poprzednim połączeniem tego dodatku – bez niego nie wiadomo,
        // który token unieważnić.
        let (entries, error) = self.entries();
        if let Some(error) = error {
            return Err(error);
        }
        let previous: Vec<String> =
            entries.into_iter().filter(|(_, entry)| entry.same_addon(&request.origin, &request.browser)).map(|(id, _)| id).collect();
        let token = generate_token()?;
        let id = random_hex(8)?;
        let entry = Entry {
            token_sha256: crate::mirror::sha256_hex(token.as_bytes()),
            origin: request.origin.clone(),
            browser: request.browser.clone(),
            addon: request.addon.clone(),
            version: request.version.clone(),
            added: unix_now(),
        };
        let json = serde_json::to_vec_pretty(&entry).map_err(|e| e.to_string())?;
        write_private(&dir.join(format!("{id}.json")), &json)?;
        for other in previous {
            if let Err(e) = self.remove(&other) {
                // Stary token dalej działa – nowy nie trafi do dodatku, więc i jego wpis znika. Gdyby i to się nie
                // udało, wpis zostaje na liście (jego tokenu nikt nie zna) – błąd mówi o tym, „Usuń” go sprząta.
                return Err(match self.remove(&id) {
                    Ok(()) => e,
                    Err(undo) => format!("{e}; nie udało się też wycofać nowego wpisu: {undo}"),
                });
            }
        }
        Ok(token)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let path = if id == LEGACY_ID {
            self.legacy_file()
        } else if valid_id(id) {
            self.paired_dir().join(format!("{id}.json"))
        } else {
            return Err(format!("nieprawidłowy identyfikator dodatku: {id}"));
        };
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
        let _ = std::fs::remove_file(self.used_file(id));
        Ok(())
    }

    fn last_used(&self, id: &str) -> Option<u64> {
        std::fs::read_to_string(self.used_file(id)).ok()?.trim().parse().ok()
    }

    /// Czas ostatniej wysyłki – „ostatnio … temu” w Preferencjach.
    fn touch(&self, id: &str) {
        let dir = self.paired_dir();
        if create_private_dir(&dir).is_ok() {
            let _ = write_private(&self.used_file(id), unix_now().to_string().as_bytes());
        }
    }
}

/// Id wpisu: 16 małych cyfr szesnastkowych (nazwa pliku – bez ścieżek).
fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn read_token(path: &Path) -> Option<String> {
    let token = std::fs::read_to_string(path).ok()?.trim().to_string();
    (token.len() >= 32 && token.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(token)
}

/// `count` bajtów z generatora systemu, zapisanych szesnastkowo.
pub(crate) fn random_hex(count: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; count];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Token: 192 bity.
fn generate_token() -> Result<String, String> {
    random_hex(24)
}

/// Katalog tylko dla właściciela.
pub(crate) fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|e| e.to_string())
}

/// Zapis z prawami tylko dla właściciela, przez plik tymczasowy i zamianę nazwy – przerwany zapis nie
/// zostawia uciętego pliku. Plik tymczasowy ma losową nazwę, więc dwa okna zapisujące naraz nie usuwają
/// sobie nawzajem plików.
pub(crate) fn write_private(path: &Path, contents: &[u8]) -> Result<(), String> {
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
    let written = file.write_all(contents).and_then(|()| file.sync_all());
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
pub(crate) fn downloads_dir() -> PathBuf {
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

    /// Lista bez błędu odczytu.
    fn ok(list: PairedList) -> Vec<PairedAddon> {
        assert_eq!(list.error, None);
        list.addons
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asone-addons-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Odbiornik na wolnym porcie z folderem w katalogu tymczasowym i połączonym dodatkiem [`EXT`].
    fn receiver(dir: &Path) -> (ReceiverState, u16, String) {
        let mut state = ReceiverState::with(0, Some(Store::new(dir.to_path_buf())));
        state.sync(true, &dir.join("zdjecia").display().to_string(), &egui::Context::default());
        let ReceiverStatus::Listening(port) = state.status().clone() else { panic!("brak nasłuchu: {:?}", state.status()) };
        let token = Store::new(dir.to_path_buf())
            .add(&PairRequest { origin: EXT.into(), browser: "Testowa".into(), ..Default::default() })
            .unwrap();
        (state, port, token)
    }

    /// Zgłoszenie bez zamykania wysyłania – jak przeglądarka, która czeka na odpowiedź.
    fn send_waiting(port: u16, raw: String) -> std::thread::JoinHandle<(u16, String)> {
        std::thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            stream.write_all(raw.as_bytes()).unwrap();
            let mut out = Vec::new();
            let _ = stream.read_to_end(&mut out);
            let text = String::from_utf8_lossy(&out).into_owned();
            (text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0), text)
        })
    }

    fn pair_raw(port: u16, origin: &str, body: &str) -> String {
        format!(
            "POST /pair HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    /// Czeka, aż okno dostanie pytanie o połączenie (`id` różne od `after`).
    fn wait_pending(state: &ReceiverState, after: Option<u64>) -> PairRequest {
        let start = Instant::now();
        loop {
            if let Some(request) = state.pending_pair().filter(|r| Some(r.id) != after) {
                return request;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "brak pytania o połączenie");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_no_pending(state: &ReceiverState) {
        let start = Instant::now();
        while state.pending_pair().is_some() {
            assert!(start.elapsed() < Duration::from_secs(5), "pytanie nie zniknęło");
            std::thread::sleep(Duration::from_millis(10));
        }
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
        let list = ok(state.paired());
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].browser.as_str(), list[0].origin.as_str(), list[0].last_used), ("Testowa", EXT, None));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(dir.join(PAIRED_DIR)), 0o700, "katalog tylko dla właściciela");
            assert_eq!(mode(dir.join(PAIRED_DIR).join(format!("{}.json", list[0].id))), 0o600, "wpis tylko dla właściciela");
        }
        let stored = std::fs::read_to_string(dir.join(PAIRED_DIR).join(format!("{}.json", list[0].id))).unwrap();
        assert!(!stored.contains(&token), "na dysku tylko skrót tokenu");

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
        assert_eq!(reply["duplicates"], 1, "ten sam PNG dwa razy w jednym zgłoszeniu");
        assert_eq!(reply["name"], "Kubek ASONE Classic");

        let launch = state.try_recv().expect("zgłoszenie w kolejce okna");
        assert_eq!(launch.name.as_deref(), Some("Kubek ASONE Classic"));
        assert!(ok(state.paired())[0].last_used.is_some(), "ostatnia wysyłka na liście");
        let folder = dir.join("zdjecia").canonicalize().unwrap().join("Kubek-ASONE-Classic");
        assert_eq!(launch.paths, vec![folder.join("kubek.png"), folder.join("image.jpg")]);
        assert_eq!(std::fs::read(&launch.paths[0]).unwrap(), PNG);

        // To samo zdjęcie wysłane jeszcze raz: bez nowego pliku, okno dostaje istniejący.
        let again = json!({ "name": "Kubek ASONE Classic", "images": [{ "filename": "inna-nazwa.png", "data_base64": b64(PNG) }] });
        let (status, text) = post(port, &token, Some(EXT), &again.to_string());
        assert_eq!(status, 200, "{text}");
        let reply = body_json(&text);
        assert_eq!((reply["count"].as_u64(), reply["duplicates"].as_u64()), (Some(1), Some(1)));
        assert_eq!(state.try_recv().unwrap().paths, vec![folder.join("kubek.png")]);
        let mut files: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
        files.sort();
        assert_eq!(files, ["image.jpg", "kubek.png"]);

        // Sama nazwa – bez plików.
        let (status, text) = post(port, &token, Some(EXT), r#"{"name":"Druga nazwa"}"#);
        assert_eq!(status, 200, "{text}");
        assert_eq!(state.try_recv(), Some(LaunchArgs { paths: Vec::new(), name: Some("Druga nazwa".into()) }));

        // Token tylko z adresu dodatku, który go dostał.
        assert_eq!(post(port, &token, Some("chrome-extension://inny"), r#"{"name":"x"}"#).0, 403);
        assert_eq!(get(port, &format!("127.0.0.1:{port}"), &token, Some("chrome-extension://inny")).0, 403);
        assert_eq!(state.try_recv(), None);

        // „Usuń”: token przestaje działać od razu.
        let id = ok(state.paired())[0].id.clone();
        state.remove_paired(&id).unwrap();
        assert_eq!(get(port, &format!("127.0.0.1:{port}"), &token, None).0, 403);
        assert!(ok(state.paired()).is_empty());
        assert!(!dir.join(PAIRED_DIR).join(format!("{id}.used")).exists());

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
        let mut state = ReceiverState::with(port, Some(Store::new(dir.clone())));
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

    /// Katalog połączeń albo jeden wpis bez prawa odczytu: lista ma błąd, a nie „brak dodatków”; token wklejony
    /// ręcznie (osobny plik) dalej na niej jest i da się go usunąć; ponowne połączenie nie zapisuje drugiego tokenu
    /// obok starego.
    #[cfg(unix)]
    #[test]
    fn blad_odczytu_listy() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("bez-odczytu");
        let store = Store::new(dir.clone());
        let request = PairRequest { origin: EXT.into(), ..Default::default() };
        let old = store.add(&request).unwrap();
        let legacy = generate_token().unwrap();
        std::fs::write(store.legacy_file(), format!("{legacy}\n")).unwrap();
        let addons = store.paired_dir();
        std::fs::set_permissions(&addons, std::fs::Permissions::from_mode(0o300)).unwrap();
        // Administrator (np. w kontenerze) czyta mimo braku prawa – wtedy nie ma czego sprawdzać.
        if std::fs::read_dir(&addons).is_err() {
            let list = store.list();
            assert!(list.error.is_some(), "błąd odczytu to nie pusta lista");
            let ids: Vec<_> = list.addons.iter().map(|a| a.id.as_str()).collect();
            assert_eq!(ids, [LEGACY_ID], "token wklejony ręcznie dalej na liście");
            assert!(store.add(&request).is_err(), "bez listy nie wiadomo, który token unieważnić");
        }
        assert_eq!(store.authorize(&legacy, None).as_deref(), Some(LEGACY_ID));
        store.remove(LEGACY_ID).unwrap();
        assert_eq!(store.authorize(&legacy, None), None, "„Usuń” przy tokenie wklejonym ręcznie działa mimo błędu listy");
        std::fs::set_permissions(&addons, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(ok(store.list()).len(), 1, "nie przybył drugi wpis");
        assert!(store.authorize(&old, Some(EXT)).is_some(), "stary token działa dalej");

        // Nieczytelny pojedynczy wpis: może to być poprzednie połączenie tego dodatku.
        let other = store.add(&PairRequest { origin: "chrome-extension://inny".into(), ..Default::default() }).unwrap();
        let (id, _) = store.entries().0.into_iter().find(|(_, entry)| entry.origin == EXT).unwrap();
        let file = addons.join(format!("{id}.json"));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_err() {
            let list = store.list();
            assert!(list.error.is_some(), "błąd odczytu wpisu widać w Preferencjach");
            assert_eq!(list.addons.len(), 1, "pozostałe wpisy są na liście");
            assert!(store.authorize(&other, None).is_some(), "pozostałe tokeny działają");
            assert!(store.add(&request).is_err(), "bez tego wpisu nie wiadomo, który token unieważnić");
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(ok(store.list()).len(), 2, "nie przybył trzeci wpis");
        assert!(store.authorize(&old, Some(EXT)).is_some(), "stary token działa dalej");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// „Usuń” w oknie bez nasłuchu (port ma inne okno) działa od razu w oknie, które nasłuchuje.
    #[test]
    fn usuniecie_z_innego_okna() {
        let dir = temp_dir("dwa-okna");
        let (mut state, port, token) = receiver(&dir);
        let other = ReceiverState::with(port, Some(Store::new(dir.clone())));
        let id = ok(other.paired())[0].id.clone();
        let host = format!("127.0.0.1:{port}");
        assert_eq!(get(port, &host, &token, None).0, 200);
        other.remove_paired(&id).unwrap();
        assert_eq!(get(port, &host, &token, None).0, 403);
        assert!(ok(state.paired()).is_empty(), "okno z nasłuchem nie pokazuje usuniętego");

        // Zgłoszenie przyjęte przed usunięciem dodatku, które kończy odbiór treści już po nim: bez zapisu.
        let token = Store::new(dir.clone()).add(&PairRequest { origin: EXT.into(), ..Default::default() }).unwrap();
        let config = state.server.as_ref().unwrap().config.clone();
        let id = ok(other.paired())[0].id.clone();
        other.remove_paired(&id).unwrap();
        let body = json!({ "name": "x", "images": [{ "data_base64": b64(PNG) }] }).to_string();
        let reply = open(body.as_bytes(), &token, Some(EXT), &config, &state.tx, &egui::Context::default());
        assert_eq!(reply.status, 403);
        assert!(reply.body["error"].as_str().unwrap().contains("usunięto"), "{}", reply.body);
        assert_eq!(state.try_recv(), None);
        assert!(!dir.join("zdjecia").join("x").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Sekundy przerwy dla dodatku: w górę (nie odblokuje przycisku za wcześnie) i co najmniej 1.
    #[test]
    fn sekundy_do_konca_przerwy() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(seconds_left(now, now), 1, "przerwa minęła – ale przy odmowie dodatek czeka chociaż sekundę");
        assert_eq!(seconds_left(now, now + ms(100)), 1, "`until` już minął");
        assert_eq!(seconds_left(now + ms(1500), now), 2);
        assert_eq!(seconds_left(now + ms(2000), now), 2);
        assert_eq!(seconds_left(now + ms(2001), now), 3);
        assert_eq!(seconds_left(now + Duration::new(1, 1), now), 2, "nanosekunda ponad sekundę to już druga sekunda");
        assert_eq!(seconds_left(now + PAIR_COOLDOWN, now), PAIR_COOLDOWN.as_secs());
    }

    /// „Połącz z AsOne”: zgoda daje token tylko temu dodatkowi, drugie pytanie naraz czeka, odmowa daje
    /// przerwę, a ponowne połączenie tego samego dodatku zastępuje poprzednie.
    #[test]
    fn parowanie_zgoda_odmowa_i_przerwa() {
        let dir = temp_dir("parowanie");
        let (mut state, port, _) = receiver(&dir);
        let host = format!("127.0.0.1:{port}");
        const BRAVE: &str = "chrome-extension://brave";
        let body = r#"{"browser":"Brave\u202e","addon":"AsOne","version":"0.1.0"}"#;

        let first = send_waiting(port, pair_raw(port, BRAVE, body));
        let request = wait_pending(&state, None);
        assert_eq!((request.browser.as_str(), request.addon.as_str(), request.version.as_str()), ("Brave", "AsOne", "0.1.0"));
        assert_eq!((request.origin.as_str(), request.replaces), (BRAVE, false));
        // Drugie pytanie w tym samym czasie – od razu odmowa, bez drugiego okienka.
        let (status, text) = send_waiting(port, pair_raw(port, EXT, "{}")).join().unwrap();
        assert_eq!((status, body_json(&text)["code"].as_str()), (409, Some("busy")), "{text}");
        state.answer_pair(request.id, true);
        let (status, text) = first.join().unwrap();
        assert_eq!(status, 200, "{text}");
        assert!(text.contains(&format!("Access-Control-Allow-Origin: {BRAVE}")));
        let token = body_json(&text)["token"].as_str().unwrap().to_string();
        assert_eq!(state.pending_pair(), None);

        assert_eq!(get(port, &host, &token, None).0, 200);
        assert_eq!(get(port, &host, &token, Some(BRAVE)).0, 200);
        assert_eq!(get(port, &host, &token, Some(EXT)).0, 403, "token innego dodatku");
        assert_eq!(post(port, &token, Some(BRAVE), r#"{"name":"Z Brave"}"#).0, 200);
        assert_eq!(state.try_recv().and_then(|l| l.name).as_deref(), Some("Z Brave"));
        let list = ok(state.paired());
        let mut browsers: Vec<_> = list.iter().map(|a| a.browser.as_str()).collect();
        browsers.sort_unstable();
        assert_eq!(browsers, ["Brave", "Testowa"]);

        // Odmowa: dodatek dostaje kod `rejected`, a przez chwilę kolejne pytania nie docierają do okna.
        let again = send_waiting(port, pair_raw(port, BRAVE, body));
        let request = wait_pending(&state, Some(request.id));
        assert!(request.replaces, "ten dodatek jest już połączony");
        let answered = Instant::now();
        state.answer_pair(request.id, false);
        let (status, text) = again.join().unwrap();
        assert_eq!((status, body_json(&text)["code"].as_str()), (403, Some("rejected")), "{text}");
        // Cała przerwa, bez sekund, które minęły od „Odrzuć” do odpowiedzi (wolny komputer testów).
        let pause = PAIR_COOLDOWN.as_secs();
        let waited = u64::try_from(answered.elapsed().as_millis().div_ceil(1000)).unwrap();
        let rejected = body_json(&text)["retry_after"].as_u64().expect("retry_after");
        assert!((pause.saturating_sub(waited)..=pause).contains(&rejected), "cała przerwa: {text}");
        let (status, text) = send_waiting(port, pair_raw(port, BRAVE, body)).join().unwrap();
        assert_eq!((status, body_json(&text)["code"].as_str()), (429, Some("cooldown")), "{text}");
        // Sekundy do końca przerwy – dodatek je odlicza.
        let left = body_json(&text)["retry_after"].as_u64().expect("retry_after");
        assert!((1..=pause).contains(&left), "{text}");
        assert!(body_json(&text)["error"].as_str().unwrap().contains(&format!("{left} s")), "{text}");
        assert_eq!(state.pending_pair(), None);
        assert_eq!(get(port, &host, &token, None).0, 200, "odmowa nie odcina połączonego dodatku");

        // Po przerwie: zgoda zastępuje poprzednie połączenie tego dodatku.
        lock(&state.server.as_ref().unwrap().config).cooldown_until = None;
        let again = send_waiting(port, pair_raw(port, BRAVE, body));
        let request = wait_pending(&state, Some(request.id));
        state.answer_pair(request.id, true);
        let (status, text) = again.join().unwrap();
        assert_eq!(status, 200, "{text}");
        let fresh = body_json(&text)["token"].as_str().unwrap().to_string();
        assert_eq!(get(port, &host, &token, None).0, 403, "stary token tego dodatku nie działa");
        assert_eq!(get(port, &host, &fresh, None).0, 200);
        assert_eq!(ok(state.paired()).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Dodatek ze sklepu Chrome ma ten sam identyfikator w Chrome i w Brave: połączenie w jednej przeglądarce nie
    /// odcina drugiej, a ponowne połączenie zastępuje tylko połączenie tej samej przeglądarki.
    #[test]
    fn ten_sam_dodatek_w_dwoch_przegladarkach() {
        let dir = temp_dir("dwie-przegladarki");
        let (state, port, _) = receiver(&dir);
        let host = format!("127.0.0.1:{port}");
        const STORE: &str = "chrome-extension://jablndfnfkpfhoilhgnjjoblaiecjbmb";
        let mut last = None;
        let mut pair = |browser: &str| {
            let body = format!(r#"{{"browser":"{browser}","addon":"AsOne","version":"0.1.0"}}"#);
            let waiting = send_waiting(port, pair_raw(port, STORE, &body));
            let request = wait_pending(&state, last);
            last = Some(request.id);
            state.answer_pair(request.id, true);
            let (status, text) = waiting.join().unwrap();
            assert_eq!(status, 200, "{text}");
            (request.replaces, body_json(&text)["token"].as_str().unwrap().to_string())
        };

        let (replaces, brave) = pair("Brave");
        assert!(!replaces);
        let (replaces, chrome) = pair("Chrome");
        assert!(!replaces, "Brave to inna przeglądarka");
        assert_eq!(get(port, &host, &brave, Some(STORE)).0, 200, "Chrome nie odcina Brave");
        assert_eq!(get(port, &host, &chrome, Some(STORE)).0, 200);

        let (replaces, fresh) = pair("Chrome");
        assert!(replaces, "Chrome jest już połączony");
        assert_eq!(get(port, &host, &chrome, Some(STORE)).0, 403, "stary token Chrome nie działa");
        assert_eq!(get(port, &host, &fresh, Some(STORE)).0, 200);
        assert_eq!(get(port, &host, &brave, Some(STORE)).0, 200, "Brave dalej działa");
        let mut browsers: Vec<_> = ok(state.paired()).into_iter().map(|a| a.browser).collect();
        browsers.sort_unstable();
        assert_eq!(browsers, ["Brave", "Chrome", "Testowa"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Firefox: `Origin: moz-extension://<uuid>` przy preflighcie, parowaniu, teście połączenia i wysyłce. UUID jest
    /// losowany przy instalacji – po ponownej instalacji stary token nie działa.
    #[test]
    fn dodatek_z_firefoksa() {
        let dir = temp_dir("firefox");
        let (mut state, port, _) = receiver(&dir);
        let host = format!("127.0.0.1:{port}");
        const FIREFOX: &str = "moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d";

        let (status, text) = send(port, format!("OPTIONS /pair HTTP/1.1\r\nHost: {host}\r\nOrigin: {FIREFOX}\r\n\r\n").as_bytes());
        assert_eq!(status, 204, "{text}");
        assert!(text.contains(&format!("Access-Control-Allow-Origin: {FIREFOX}")), "{text}");
        let first = send_waiting(port, pair_raw(port, FIREFOX, r#"{"browser":"Firefox","addon":"AsOne","version":"0.2.0"}"#));
        let request = wait_pending(&state, None);
        assert_eq!((request.browser.as_str(), request.origin.as_str()), ("Firefox", FIREFOX));
        state.answer_pair(request.id, true);
        let (status, text) = first.join().unwrap();
        assert_eq!(status, 200, "{text}");
        let token = body_json(&text)["token"].as_str().unwrap().to_string();

        assert_eq!(get(port, &host, &token, Some(FIREFOX)).0, 200);
        assert_eq!(post(port, &token, Some(FIREFOX), r#"{"name":"Z Firefoksa"}"#).0, 200);
        assert_eq!(state.try_recv().and_then(|l| l.name).as_deref(), Some("Z Firefoksa"));
        let reinstalled = "moz-extension://00000000-0000-4000-8000-000000000000";
        assert_eq!(get(port, &host, &token, Some(reinstalled)).0, 403, "inny UUID to inny dodatek");
        let (status, text) =
            send(port, format!("OPTIONS /pair HTTP/1.1\r\nHost: {host}\r\nOrigin: moz-extension://zly\r\n\r\n").as_bytes());
        assert_eq!(status, 403, "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pytanie bez odpowiedzi wygasa, zamknięte Opcje dodatku je zamykają, a wyłączenie odbioru kończy je
    /// odmową. Strona WWW nie może zapytać.
    #[test]
    fn parowanie_wygasa_i_konczy_sie_z_polaczeniem() {
        let dir = temp_dir("parowanie-koniec");
        let mut state = ReceiverState::with(0, Some(Store::new(dir.clone())));
        state.pair_timeout = Duration::from_millis(300);
        let ctx = egui::Context::default();
        state.sync(true, &dir.join("zdjecia").display().to_string(), &ctx);
        let ReceiverStatus::Listening(port) = state.status().clone() else { panic!("brak nasłuchu") };

        let (status, text) = send_waiting(port, pair_raw(port, EXT, "{}")).join().unwrap();
        assert_eq!((status, body_json(&text)["code"].as_str()), (408, Some("timeout")), "{text}");
        assert_eq!(state.pending_pair(), None);

        // Zamknięte Opcje dodatku: połączenie zerwane – pytanie znika z okna.
        lock(&state.server.as_ref().unwrap().config).pair_timeout = Duration::from_secs(20);
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.write_all(pair_raw(port, EXT, "{}").as_bytes()).unwrap();
        wait_pending(&state, None);
        drop(stream);
        wait_no_pending(&state);

        // Strona WWW, zły Host, za duża treść.
        assert_eq!(send(port, pair_raw(port, "https://sklep.test", "{}").as_bytes()).0, 403);
        let raw = pair_raw(port, EXT, "{}").replace(&format!("127.0.0.1:{port}"), &format!("sklep.test:{port}"));
        assert_eq!(send(port, raw.as_bytes()).0, 403);
        let big = format!("{{\"browser\":\"{}\"}}", "x".repeat(MAX_PAIR_BODY));
        assert_eq!(send(port, pair_raw(port, EXT, &big).as_bytes()).0, 413);
        assert_eq!(send(port, pair_raw(port, EXT, "nie json").as_bytes()).0, 400);
        assert_eq!(state.pending_pair(), None);

        // Wyłączenie odbioru w trakcie pytania: odmowa `stopped`, pytanie znika.
        let waiting = send_waiting(port, pair_raw(port, EXT, "{}"));
        wait_pending(&state, None);
        state.sync(false, "", &ctx);
        let (status, text) = waiting.join().unwrap();
        assert_eq!((status, body_json(&text)["code"].as_str()), (503, Some("stopped")), "{text}");
        assert_eq!(state.pending_pair(), None);
        assert!(ok(Store::new(dir.clone()).list()).is_empty(), "bez zgody nic nie zapisano");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Token wklejony ręcznie w AsOne 0.1.37 działa dalej (bez sprawdzania `Origin`) i jest na liście.
    #[test]
    fn token_wklejony_recznie() {
        let dir = temp_dir("reczny");
        let legacy = generate_token().unwrap();
        std::fs::write(dir.join(LEGACY_TOKEN_FILE), format!("{legacy}\n")).unwrap();
        let (mut state, port, _) = receiver(&dir);
        let host = format!("127.0.0.1:{port}");
        assert_eq!(get(port, &host, &legacy, None).0, 200);
        assert_eq!(post(port, &legacy, Some("chrome-extension://dowolny"), r#"{"name":"Ręcznie"}"#).0, 200);
        assert_eq!(state.try_recv().and_then(|l| l.name).as_deref(), Some("Ręcznie"));
        let list = ok(state.paired());
        assert_eq!(list.iter().map(|a| (a.id.as_str(), a.legacy)).collect::<Vec<_>>()[0], (LEGACY_ID, true));
        assert!(list[0].last_used.is_some());
        state.remove_paired(LEGACY_ID).unwrap();
        assert!(!dir.join(LEGACY_TOKEN_FILE).exists());
        assert_eq!(get(port, &host, &legacy, None).0, 403);
        assert!(state.remove_paired("../addons-token").is_err(), "tylko identyfikatory z listy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tekst_od_dodatku_do_okna() {
        assert_eq!(clean_label("  Brave\u{202e}  \n Beta\u{0}", 40), "Brave Beta");
        assert_eq!(clean_label(&"ą".repeat(50), 40).chars().count(), 40);
        let browser = clean_label("X{version}", 40);
        assert_eq!(crate::prefs::addon_title(&browser, "1.2"), "X(version), dodatek 1.2");
        assert_eq!(crate::prefs::extension_id("chrome-extension://abcdef/"), "abcdef");
        assert!(is_extension_origin("chrome-extension://abcdefghijklmnopabcdefghijklmnop"));
        assert!(is_extension_origin("moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d"));
        assert_eq!(
            crate::prefs::extension_id("moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d"),
            "1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d"
        );
        for origin in [
            "chrome-extension://",
            "chrome-extension://abc{ago}",
            "chrome-extension://abc/",
            "chrome-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d",
            "https://abc",
            "null",
            "moz-extension://",
            "moz-extension://abcdef",
            "moz-extension://1B2C3D4E-5F60-4A1B-8C2D-3E4F5A6B7C8D",
            "moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8d/",
            "moz-extension://1b2c3d4e05f60-4a1b-8c2d-3e4f5a6b7c8d",
            "moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8g",
            "moz-extension://1b2c3d4e-5f60-4a1b-8c2d-3e4f5a6b7c8dd",
        ] {
            assert!(!is_extension_origin(origin), "{origin}");
        }
        assert!(valid_id("0123456789abcdef"));
        assert!(!valid_id("0123456789ABCDEF"));
        assert!(!valid_id("../../etc/passwd"));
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

    /// Dwa zgłoszenia z tym samym zdjęciem naraz: drugie czeka, aż pierwsze przekaże swój plik do okna (albo usunie
    /// go po błędzie), i dopiero wtedy go używa – nigdy pliku, który za chwilę może zniknąć.
    #[test]
    fn to_samo_zdjecie_z_dwoch_zgloszen_naraz() {
        let dir = temp_dir("naraz");
        let (mut state, _port, token) = receiver(&dir);
        let config = state.server.as_ref().unwrap().config.clone();
        let body = json!({ "name": "Naraz", "images": [{ "data_base64": b64(PNG) }] }).to_string();
        let (saved_tx, saved_rx) = crossbeam_channel::bounded::<()>(0);
        let (go_tx, go_rx) = crossbeam_channel::bounded::<()>(0);
        let first = {
            let (config, token, tx, body) = (config.clone(), token.clone(), state.tx.clone(), body.clone());
            std::thread::spawn(move || {
                AFTER_SAVE.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        saved_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    }));
                });
                open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default())
            })
        };
        saved_rx.recv_timeout(Duration::from_secs(5)).expect("pierwsze zgłoszenie zapisało plik");
        // Blokada pliku – dla innego procesu AsOne (osobny uchwyt pliku jest jak inny proces).
        let other_process = std::fs::File::open(dir.join(SAVE_LOCK)).unwrap();
        assert!(matches!(other_process.try_lock(), Err(std::fs::TryLockError::WouldBlock)), "zapis zablokowany także między procesami");
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        let second = {
            let (config, token, tx) = (config.clone(), token.clone(), state.tx.clone());
            std::thread::spawn(move || {
                let reply = open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default());
                done_tx.send(()).unwrap();
                reply
            })
        };
        assert!(done_rx.recv_timeout(Duration::from_millis(300)).is_err(), "drugie zgłoszenie czeka na pierwsze");
        go_tx.send(()).unwrap();
        let (first, second) = (first.join().unwrap(), second.join().unwrap());
        assert_eq!((first.status, second.status), (200, 200), "{} {}", first.body, second.body);
        assert_eq!((first.body["duplicates"].as_u64(), second.body["duplicates"].as_u64()), (Some(0), Some(1)));
        let file = dir.join("zdjecia").canonicalize().unwrap().join("Naraz").join("image.png");
        assert_eq!(state.try_recv().map(|launch| launch.paths), Some(vec![file.clone()]));
        assert_eq!(state.try_recv().map(|launch| launch.paths), Some(vec![file.clone()]));
        assert!(file.exists());
        other_process.try_lock().expect("po zapisie blokada zwolniona");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Dodatek usunięty, gdy jego zgłoszenie czeka na zapis poprzedniego: po odczekaniu token jest sprawdzany
    /// ponownie, więc zgłoszenie nic nie zapisuje.
    #[test]
    fn usuniecie_dodatku_w_kolejce_do_zapisu() {
        let dir = temp_dir("kolejka");
        let (mut state, _port, token) = receiver(&dir);
        let config = state.server.as_ref().unwrap().config.clone();
        let (saved_tx, saved_rx) = crossbeam_channel::bounded::<()>(0);
        let (go_tx, go_rx) = crossbeam_channel::bounded::<()>(0);
        let first = {
            let (config, token, tx) = (config.clone(), token.clone(), state.tx.clone());
            std::thread::spawn(move || {
                AFTER_SAVE.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        saved_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                    }));
                });
                let body = json!({ "name": "Pierwszy", "images": [{ "data_base64": b64(PNG) }] }).to_string();
                open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default())
            })
        };
        saved_rx.recv_timeout(Duration::from_secs(5)).expect("pierwsze zgłoszenie zapisało plik");
        let second = {
            let (config, token, tx) = (config.clone(), token.clone(), state.tx.clone());
            std::thread::spawn(move || {
                let body = json!({ "name": "Drugi", "images": [{ "data_base64": b64(JPEG) }] }).to_string();
                open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default())
            })
        };
        std::thread::sleep(Duration::from_millis(200));
        let id = ok(state.paired())[0].id.clone();
        state.remove_paired(&id).unwrap();
        go_tx.send(()).unwrap();
        assert_eq!(first.join().unwrap().status, 200, "pierwsze było już po sprawdzeniu");
        let second = second.join().unwrap();
        assert_eq!(second.status, 403, "{}", second.body);
        assert!(state.try_recv().is_some());
        assert_eq!(state.try_recv(), None, "drugie nie trafia do okna");
        assert!(!dir.join("zdjecia").join("Drugi").exists(), "drugie nic nie zapisało");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bez blokady między procesami (tu: w miejscu pliku blokady jest katalog) zgłoszenie odrzucone po zapisie nie
    /// usuwa swoich plików – inny proces z blokadą mógł już użyć ich jako kopii.
    #[test]
    fn bez_blokady_pliki_zostaja() {
        let dir = temp_dir("bez-blokady");
        let (state, _port, token) = receiver(&dir);
        std::fs::create_dir_all(dir.join(SAVE_LOCK)).unwrap();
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
                let body = json!({ "name": "Bez blokady", "images": [{ "data_base64": b64(PNG) }] }).to_string();
                open(body.as_bytes(), &token, Some(EXT), &config, &tx, &egui::Context::default())
            })
        };
        saved_rx.recv_timeout(Duration::from_secs(5)).expect("zgłoszenie zapisało plik");
        let mut state = state;
        state.sync(false, "", &egui::Context::default());
        go_tx.send(()).unwrap();
        let reply = request.join().unwrap();
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(state.try_recv(), None);
        assert!(dir.join("zdjecia").join("Bez-blokady").join("image.png").exists(), "plik zostaje");
        let _ = std::fs::remove_dir_all(&dir);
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

    /// Dwa okna zapisują ten sam plik naraz: każdy zapis się udaje, plik jest cały, bez plików tymczasowych.
    #[test]
    fn zdjecie_wyslane_drugi_raz() {
        let dir = temp_dir("powtorki");
        let folder = dir.join("zdjecia");
        let png = |n: u8| [PNG, &[n]].concat();
        let first = save_images(&folder, "Kubek", &[("kubek.png".into(), png(1)), ("talerz.png".into(), png(2))], true).unwrap();
        let target = folder.canonicalize().unwrap().join("Kubek");
        assert_eq!(first.paths, vec![target.join("kubek.png"), target.join("talerz.png")]);
        assert_eq!((first.written.len(), first.duplicates), (2, 0));

        // Te same zdjęcia (także pod inną nazwą) i jedno nowe o powtórzonej nazwie.
        let images = [("kubek.png".into(), png(1)), ("zdjecie.png".into(), png(2)), ("kubek.png".into(), png(3))];
        let second = save_images(&folder, "Kubek", &images, true).unwrap();
        assert_eq!(second.paths, vec![target.join("kubek.png"), target.join("talerz.png"), target.join("kubek-2.png")]);
        assert_eq!(second.written, vec![target.join("kubek-2.png")]);
        assert_eq!(second.duplicates, 2);

        // Ten sam plik w innym produkcie – osobny folder, zapisany.
        let other = save_images(&folder, "Talerz", &[("kubek.png".into(), png(1))], true).unwrap();
        assert_eq!((other.written.len(), other.duplicates), (1, 0));

        // Te same bajty w pliku, którego okno nie otworzy (inne rozszerzenie) – to nie kopia zdjęcia.
        std::fs::write(target.join("kopia.bin"), png(7)).unwrap();
        let unsupported = save_images(&folder, "Kubek", &[("nowe.png".into(), png(7))], true).unwrap();
        assert_eq!((unsupported.paths, unsupported.duplicates), (vec![target.join("nowe.png")], 0));

        // Bez blokady między procesami – zawsze nowy plik, jak przed sprawdzaniem powtórek.
        let unlocked = save_images(&folder, "Kubek", &[("kubek.png".into(), png(1))], false).unwrap();
        assert_eq!((unlocked.written.len(), unlocked.duplicates), (1, 0));
        assert_eq!(unlocked.paths, vec![target.join("kubek-3.png")]);

        // Dowiązanie w folderze produktu do pliku o tej samej treści – nie jest kopią (zdjęcie zapisane).
        #[cfg(unix)]
        {
            let outside = dir.join("poza.png");
            std::fs::write(&outside, png(9)).unwrap();
            std::os::unix::fs::symlink(&outside, target.join("link.png")).unwrap();
            let linked = save_images(&folder, "Kubek", &[("link.png".into(), png(9))], true).unwrap();
            assert_eq!((linked.written.len(), linked.duplicates), (1, 0));
            assert_eq!(linked.paths, vec![target.join("link-2.png")]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Wiele zdjęć o tym samym rozmiarze pliku (np. BMP o tych samych wymiarach): kopia znaleziona po treści, a nowe
    /// zdjęcia – także z tego samego zgłoszenia – rozpoznane bez mylenia ze sobą.
    #[test]
    fn wiele_zdjec_tej_samej_wielkosci() {
        let dir = temp_dir("rozmiar");
        let folder = dir.join("zdjecia");
        let bmp = |n: u16| [b"BM".as_slice(), &n.to_le_bytes(), &[0; 64]].concat();
        let existing: Vec<(String, Vec<u8>)> = (0..20).map(|n| (format!("stare-{n}.bmp"), bmp(n))).collect();
        save_images(&folder, "Bmp", &existing, true).unwrap();
        let target = folder.canonicalize().unwrap().join("Bmp");

        let mut images: Vec<(String, Vec<u8>)> = (100..120).map(|n| (format!("nowe-{n}.bmp"), bmp(n))).collect();
        images.push(("kopia.bmp".into(), bmp(7)));
        images.push(("znowu.bmp".into(), bmp(105)));
        let saved = save_images(&folder, "Bmp", &images, true).unwrap();
        assert_eq!((saved.written.len(), saved.duplicates), (20, 2));
        assert_eq!(saved.paths.len(), 21);
        assert_eq!(saved.paths[20], target.join("stare-7.bmp"));
        assert_eq!(saved.paths[5], target.join("nowe-105.bmp"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zapis_z_dwoch_okien_naraz() {
        let dir = temp_dir("zapis");
        let path = dir.join("wpis.used");
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || (0..50).try_for_each(|_| write_private(&path, generate_token()?.as_bytes())))
            })
            .collect();
        for writer in writers {
            writer.join().unwrap().unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap().len(), 48);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["wpis.used"]);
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
