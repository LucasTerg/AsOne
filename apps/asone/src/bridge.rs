//! Mostek na stałe (Preferencje › Dodatki przeglądarki): AsOne bez okna (`asone --mostek`) uruchamiany przy
//! logowaniu odbiera zdjęcia z dodatku przeglądarki także wtedy, gdy żadne okno AsOne nie jest otwarte.
//!
//! - Ten sam odbiornik co w oknie ([`crate::addons`]): te same zabezpieczenia, port, połączone dodatki i folder
//!   zapisu – z ustawień okna, czytanych co [`CHECK_EVERY`]. Opcja „Odbieraj zdjęcia z przeglądarki” dotyczy
//!   tylko okna: mostek działa, dopóki jest zainstalowany.
//! - Zdjęcia: mostek zapisuje je i uruchamia `asone --name <nazwa> -- <pliki>`. Okno z „Jednym oknem programu”
//!   przejmuje je, inaczej otwiera się nowe – tak jak przy otwieraniu plików z menedżera plików.
//! - „Połącz z AsOne”: pytanie trafia do okien AsOne przez pliki w katalogu `mostek` w katalogu danych
//!   ([`QUESTION`], odpowiedź w [`ANSWER`]). Każde otwarte okno je pokazuje i co [`WINDOW_POLL`] potwierdza
//!   ([`SEEN`]); gdy żadne nie potwierdzi w [`ACK_TIMEOUT`] (albo potwierdzenie przestanie się odnawiać, bo okno
//!   zamknięto), mostek otwiera nowe okno. Katalog ma prawa tylko dla właściciela.
//! - Działa jedna kopia: blokada pliku [`LOCK`]. Po tej samej blokadzie okno poznaje, że mostek działa.
//! - Linux i FreeBSD: autostart to plik `.desktop` w `~/.config/autostart` – uruchamiany w sesji pulpitu, więc
//!   mostek może otwierać okna. „Odinstaluj” usuwa wpis, a mostek kończy się sam w ciągu [`CHECK_EVERY`].
//!   Aktualizacja AppImage przestawia wpis na nowy plik (`crate::update`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::LaunchArgs;
use crate::addons::{ReceiverState, Wake};
use crate::prefs::PairRequest;

/// Argument trybu bez okna.
pub const ARG: &str = "--mostek";
/// Katalog mostka w katalogu danych AsOne.
const DIR: &str = "mostek";
const LOCK: &str = "blokada";
/// Pytanie o połączenie dodatku czekające na odpowiedź w oknie.
const QUESTION: &str = "pytanie.json";
/// Odpowiedź z okna.
const ANSWER: &str = "odpowiedz.json";
/// Klucz pytania, które okno pokazuje (odnawiane co [`WINDOW_POLL`]).
const SEEN: &str = "widziane";
/// Potwierdzenie starsze niż to – okno, które pokazywało pytanie, zamknięto.
const SEEN_FRESH: Duration = Duration::from_secs(3);
/// Jak często mostek sprawdza kolejkę i pytanie o połączenie.
const TICK: Duration = Duration::from_millis(200);
/// Jak często mostek sprawdza swój wpis autostartu i folder z ustawień (i ponawia nieudane otwarcie okna).
const CHECK_EVERY: Duration = Duration::from_secs(2);
/// Tyle prób otwarcia okna ze zdjęciami (co [`CHECK_EVERY`]), zanim mostek się podda.
const OPEN_TRIES: u32 = 5;
/// Tyle mostek czeka, aż któreś okno pokaże pytanie o połączenie, zanim otworzy nowe.
const ACK_TIMEOUT: Duration = Duration::from_millis(1500);
/// Jak często okno sprawdza pytanie od mostka.
const WINDOW_POLL: Duration = Duration::from_secs(1);
/// Numery pytań od mostka w oknie – inny zakres niż pytania odbiornika okna (osobne liczniki w dwóch procesach).
const BRIDGE_ID: u64 = 1 << 63;
/// Plik ustawień okna (zapis eframe) i klucz ustawień AsOne w nim.
const APP_RON: &str = "app.ron";

fn data_dir() -> Option<PathBuf> {
    eframe::storage_dir("asone")
}

fn bridge_dir() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join(DIR))
}

/// Mostek działa – trzyma blokadę (w tym albo innym procesie).
pub fn running() -> bool {
    bridge_dir().is_some_and(|dir| locked(&dir.join(LOCK)))
}

fn locked(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else { return false };
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// Blokada jednej kopii mostka; `None` – już działa inna. Kilka prób: okno sprawdzające [`running`] też na
/// chwilę bierze blokadę (np. Preferencje tuż po „Zainstaluj”).
fn acquire_retrying(path: &Path) -> Result<Option<std::fs::File>, String> {
    for _ in 0..10 {
        if let Some(lock) = acquire(path)? {
            return Ok(Some(lock));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(None)
}

fn acquire(path: &Path) -> Result<Option<std::fs::File>, String> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).map_err(|e| e.to_string())?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.to_string()),
    }
}

/// Folder na zdjęcia z ustawień okna (puste – domyślny). Ustawienia zapisuje eframe w `app.ron`.
fn folder_setting(data: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(data.join(APP_RON)) else { return String::new() };
    let Ok(values) = ron::from_str::<std::collections::HashMap<String, String>>(&text) else { return String::new() };
    values.get(crate::settings::STORAGE_KEY).map(|s| crate::settings::settings_from_ron(s).addons_folder).unwrap_or_default()
}

// --- Pytanie o połączenie: pliki między mostkiem a oknami --------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Question {
    /// Losowy klucz pytania: odpowiedź i potwierdzenie z innego pytania (np. sprzed ponownego uruchomienia
    /// mostka, z tym samym numerem) nie pasują.
    key: String,
    browser: String,
    addon: String,
    version: String,
    origin: String,
    replaces: bool,
}

impl Question {
    fn new(key: String, r: &PairRequest) -> Self {
        Self {
            key,
            browser: r.browser.clone(),
            addon: r.addon.clone(),
            version: r.version.clone(),
            origin: r.origin.clone(),
            replaces: r.replaces,
        }
    }

    /// Pytanie w oknie; numer z zakresu [`BRIDGE_ID`], różny dla różnych kluczy.
    fn request(&self) -> PairRequest {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.key.hash(&mut hasher);
        PairRequest {
            id: hasher.finish() | BRIDGE_ID,
            browser: self.browser.clone(),
            addon: self.addon.clone(),
            version: self.version.clone(),
            origin: self.origin.clone(),
            replaces: self.replaces,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Answer {
    key: String,
    allow: bool,
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    crate::addons::write_private(path, &serde_json::to_vec(value).map_err(|e| e.to_string())?)
}

/// Strona okna: pytanie od mostka, sprawdzane co [`WINDOW_POLL`].
pub struct WindowSide {
    dir: PathBuf,
    /// Klucz i pytanie w oknie.
    question: Option<(String, PairRequest)>,
    checked: Option<Instant>,
    /// Mostek zainstalowany (sprawdzane razem z pytaniem).
    installed: bool,
    answered: Option<String>,
}

impl WindowSide {
    pub fn new() -> Option<Self> {
        bridge_dir().map(Self::in_dir)
    }

    fn in_dir(dir: PathBuf) -> Self {
        Self { dir, question: None, checked: None, installed: false, answered: None }
    }

    /// Pytanie od mostka do pokazania w oknie (po odpowiedzi tego okna – już nie).
    pub fn question(&mut self) -> Option<PairRequest> {
        if self.checked.is_none_or(|at| at.elapsed() >= WINDOW_POLL) {
            self.checked = Some(Instant::now());
            self.installed = installed();
            self.question = read_json::<Question>(&self.dir.join(QUESTION)).map(|q| (q.key.clone(), q.request()));
            // Potwierdzenie odnawiane, dopóki okno pokazuje pytanie – po zamknięciu okna wygasa.
            if let Some((key, _)) = &self.question
                && self.answered.as_ref() != Some(key)
            {
                let _ = write_json(&self.dir.join(SEEN), key);
            }
        }
        let (key, request) = self.question.as_ref()?;
        (self.answered.as_ref() != Some(key)).then(|| request.clone())
    }

    /// Odpowiedź na pytanie od mostka; `false` – to nie jego pytanie.
    pub fn answer(&mut self, id: u64, allow: bool) -> bool {
        let Some((key, _)) = self.question.as_ref().filter(|(_, q)| id & BRIDGE_ID != 0 && q.id == id) else { return false };
        if write_json(&self.dir.join(ANSWER), &Answer { key: key.clone(), allow }).is_ok() {
            self.answered = Some(key.clone());
        }
        true
    }

    /// Mostek zainstalowany – okno sprawdza wtedy pytania co [`WINDOW_POLL`], także bez ruchu w oknie.
    pub fn poll_interval(&self) -> Option<Duration> {
        self.installed.then_some(WINDOW_POLL)
    }
}

/// Pytanie wystawione oknom.
struct Published {
    /// Numer pytania w odbiorniku mostka.
    id: u64,
    key: String,
    at: Instant,
    /// Mostek otworzył już dla niego okno.
    opened: bool,
}

/// Strona mostka: pytanie wystawione oknom i czekanie na odpowiedź.
struct BridgeSide {
    dir: PathBuf,
    published: Option<Published>,
}

impl BridgeSide {
    fn publish(&mut self, request: &PairRequest) {
        self.clear();
        let Ok(key) = crate::addons::random_hex(16) else { return };
        if write_json(&self.dir.join(QUESTION), &Question::new(key.clone(), request)).is_ok() {
            self.published = Some(Published { id: request.id, key, at: Instant::now(), opened: false });
        }
    }

    /// Któreś okno pokazuje pytanie (potwierdzenie świeże).
    fn seen(dir: &Path, key: &str) -> bool {
        let path = dir.join(SEEN);
        let fresh = std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().unwrap_or_default() < SEEN_FRESH);
        fresh && read_json::<String>(&path).is_some_and(|seen| seen == key)
    }

    fn answer(dir: &Path, key: &str) -> Option<bool> {
        read_json::<Answer>(&dir.join(ANSWER)).filter(|a| a.key == key).map(|a| a.allow)
    }

    fn clear(&mut self) {
        for name in [QUESTION, ANSWER, SEEN] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        self.published = None;
    }
}

// --- Mostek ----------------------------------------------------------------------------------------------

/// Mostek nie budzi okna – sam co [`TICK`] sprawdza kolejkę i pytanie.
#[derive(Clone)]
struct NoWake;

impl Wake for NoWake {
    fn request_repaint(&self) {}
    fn request_repaint_after(&self, _delay: Duration) {}
}

/// Otwarcie okna AsOne z plikami i nazwą.
type OpenWindow = Box<dyn FnMut(&LaunchArgs) -> Result<(), String>>;

/// Co mostek robi poza odbiornikiem – w testach podmienione.
struct Hooks {
    /// Mostek nadal zainstalowany (inaczej kończy pracę).
    installed: Box<dyn Fn() -> bool>,
    /// Folder na zdjęcia z ustawień.
    folder: Box<dyn FnMut() -> String>,
    /// Okno AsOne z plikami i nazwą (pusta lista – samo okno, np. dla pytania o połączenie).
    open: OpenWindow,
}

struct Bridge {
    receiver: ReceiverState,
    side: BridgeSide,
    hooks: Hooks,
    folder: String,
    last_check: Option<Instant>,
    /// Zdjęcia, dla których nie udało się otworzyć okna, i liczba prób – ponawiane co [`CHECK_EVERY`].
    retry: Vec<(LaunchArgs, u32)>,
}

impl Bridge {
    fn new(dir: PathBuf, receiver: ReceiverState, hooks: Hooks) -> Self {
        let side = BridgeSide { dir, published: None };
        Self { receiver, side, hooks, folder: String::new(), last_check: None, retry: Vec::new() }
    }

    /// Okno ze zdjęciami; po błędzie zgłoszenie czeka na kolejną próbę (dodatek dostał już odpowiedź).
    fn deliver(&mut self, launch: LaunchArgs, tries: u32) {
        if let Err(e) = (self.hooks.open)(&launch) {
            if tries < OPEN_TRIES {
                self.retry.push((launch, tries + 1));
            } else {
                eprintln!("asone: {}", t!("Nie udało się otworzyć okna AsOne: {e}", e = e));
            }
        }
    }

    /// Jeden obrót pętli; `false` – mostek odinstalowany, czas kończyć.
    fn tick(&mut self) -> bool {
        if self.last_check.is_none_or(|at| at.elapsed() >= CHECK_EVERY) {
            self.last_check = Some(Instant::now());
            if !(self.hooks.installed)() {
                self.finish();
                return false;
            }
            self.folder = (self.hooks.folder)();
            for (launch, tries) in std::mem::take(&mut self.retry) {
                self.deliver(launch, tries);
            }
        }
        self.receiver.sync(true, &self.folder, &NoWake);
        while let Some(launch) = self.receiver.try_recv() {
            self.deliver(launch, 1);
        }
        match self.receiver.pending_pair() {
            Some(request) => match &mut self.side.published {
                Some(published) if published.id == request.id => {
                    if let Some(allow) = BridgeSide::answer(&self.side.dir, &published.key) {
                        self.receiver.answer_pair(request.id, allow);
                        self.side.clear();
                    } else if !published.opened
                        && published.at.elapsed() >= ACK_TIMEOUT
                        && !BridgeSide::seen(&self.side.dir, &published.key)
                    {
                        // Żadne okno nie pokazuje pytania – nowe okno pokaże je od razu po otwarciu. Po błędzie
                        // kolejna próba za ACK_TIMEOUT (do końca pytania), po udanej – już bez kolejnych okien.
                        match (self.hooks.open)(&LaunchArgs::default()) {
                            Ok(()) => published.opened = true,
                            Err(e) => {
                                published.at = Instant::now();
                                eprintln!("asone: {}", t!("Nie udało się otworzyć okna AsOne: {e}", e = e));
                            }
                        }
                    }
                }
                _ => self.side.publish(&request),
            },
            None if self.side.published.is_some() => self.side.clear(),
            None => {}
        }
        true
    }

    /// Koniec pracy: najpierw odbiornik przestaje przyjmować zdjęcia, potem przyjęte (dodatek dostał już
    /// odpowiedź) trafiają do okna – ostatnia próba.
    fn finish(&mut self) {
        self.receiver.sync(false, "", &NoWake);
        let pending: Vec<_> = std::iter::from_fn(|| self.receiver.try_recv()).collect();
        for launch in std::mem::take(&mut self.retry).into_iter().map(|(launch, _)| launch).chain(pending) {
            self.deliver(launch, OPEN_TRIES);
        }
        self.retry.clear();
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.side.clear();
    }
}

/// `asone --mostek`: odbiór bez okna do odinstalowania mostka. Druga kopia kończy się od razu.
pub fn run() -> Result<(), String> {
    let (Some(data), Some(dir)) = (data_dir(), bridge_dir()) else { return Err(t!("brak katalogu danych").to_string()) };
    crate::addons::create_private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock = dir.join(LOCK);
    let Some(_lock) = acquire_retrying(&lock).map_err(|e| format!("{}: {e}", lock.display()))? else { return Ok(()) };
    // Ustawienia okna czytane od nowa tylko po zmianie pliku.
    let mut settings: Option<(std::time::SystemTime, String)> = None;
    let hooks = Hooks {
        installed: Box::new(|| installed() && !replaced()),
        folder: Box::new(move || {
            let modified = std::fs::metadata(data.join(APP_RON)).and_then(|m| m.modified()).ok();
            match (&settings, modified) {
                (Some((at, folder)), Some(now)) if *at == now => folder.clone(),
                _ => {
                    let folder = folder_setting(&data);
                    settings = modified.map(|at| (at, folder.clone()));
                    folder
                }
            }
        }),
        open: Box::new(open_window),
    };
    let mut bridge = Bridge::new(dir, ReceiverState::for_bridge(), hooks);
    while bridge.tick() {
        std::thread::sleep(TICK);
    }
    drop(bridge);
    drop(_lock);
    // AppImage zaktualizowany pod nową nazwą: wpis autostartu wskazuje już nowy plik – nowa wersja przejmuje odbiór.
    if replaced()
        && let Some(program) = autostart_entry().and_then(|entry| std::fs::read_to_string(entry).ok()).and_then(|text| entry_program(&text))
    {
        let mut command = std::process::Command::new(program);
        command.arg(ARG).env_remove(crate::platform::NEW_WINDOW_ENV);
        spawn(command)?;
    }
    Ok(())
}

/// Plik AppImage, z którego działa mostek, zniknął (aktualizacja pod nową nazwą).
fn replaced() -> bool {
    std::env::var_os("APPIMAGE").is_some_and(|path| !Path::new(&path).is_file())
}

/// Program z wpisu autostartu mostka (`Exec="<plik>" --mostek`).
fn entry_program(desktop: &str) -> Option<PathBuf> {
    let exec = desktop.lines().find_map(|line| line.strip_prefix("Exec="))?;
    let program = exec.strip_prefix('"')?.strip_suffix(&format!("\" {ARG}"))?;
    (!program.contains('"')).then(|| PathBuf::from(program)).filter(|path| path.is_absolute() && path.is_file())
}

/// Plik programu do uruchamiania: AppImage (ścieżka trwała, nie punkt montowania) albo bieżący plik.
fn program() -> Result<PathBuf, String> {
    match crate::update::appimage_path() {
        Some(path) => Ok(path),
        None => std::env::current_exe().map_err(|e| e.to_string()),
    }
}

/// Proces w tle; po jego końcu wątek go zbiera (bez procesów-zombie).
fn spawn(mut command: std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let _ = std::thread::Builder::new().name("asone-child".into()).spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn open_window(launch: &LaunchArgs) -> Result<(), String> {
    let mut command = std::process::Command::new(program()?);
    command.env_remove(crate::platform::NEW_WINDOW_ENV);
    if let Some(name) = &launch.name {
        command.arg("--name").arg(name);
    }
    if !launch.paths.is_empty() {
        command.arg("--").args(&launch.paths);
    }
    spawn(command)
}

// --- Autostart -------------------------------------------------------------------------------------------

/// Mostek na stałe działa w tej wersji AsOne; `Err` – dlaczego nie.
pub fn support() -> Result<(), String> {
    if !cfg!(all(unix, not(any(target_os = "macos", target_os = "android")))) {
        return Err(t!("W tym systemie mostek na stałe jeszcze nie działa.").to_string());
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        return Err(t!("W wersji Flatpak mostek na stałe jeszcze nie działa.").to_string());
    }
    Ok(())
}

/// Wpis autostartu mostka (Linux, FreeBSD).
pub fn autostart_entry() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("autostart").join("io.github.lucasterg.AsOne.mostek.desktop"))
}

/// Mostek zainstalowany (jest wpis autostartu).
pub fn installed() -> bool {
    support().is_ok() && autostart_entry().is_some_and(|path| path.is_file())
}

/// Treść wpisu autostartu; `None` – ścieżki nie da się bezpiecznie zapisać w `Exec=`.
fn desktop_entry(program: &Path) -> Option<String> {
    let program = program.to_str().filter(|p| !p.contains(['"', '`', '$', '\\', '%', '\n']))?;
    Some(format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={comment}\nExec=\"{program}\" {ARG}\n\
         Icon=io.github.lucasterg.AsOne\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        name = t!("AsOne – zdjęcia z przeglądarki"),
        comment = t!("Odbiera zdjęcia z dodatku przeglądarki, także gdy okno AsOne jest zamknięte"),
    ))
}

/// „Zainstaluj mostek na stałe”: wpis autostartu i uruchomienie mostka od razu.
pub fn install() -> Result<(), String> {
    support()?;
    let entry = autostart_entry().ok_or_else(|| t!("brak katalogu domowego").to_string())?;
    let program = program()?;
    let text = desktop_entry(&program)
        .ok_or_else(|| t!("Ścieżki programu nie da się zapisać w autostarcie: {path}", path = program.display()).to_string())?;
    if let Some(dir) = entry.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = entry.with_extension("desktop.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &entry)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", entry.display())
    })?;
    start()
}

/// Uruchomienie zainstalowanego mostka teraz (druga kopia i tak od razu się kończy).
pub fn start() -> Result<(), String> {
    let mut command = std::process::Command::new(program()?);
    command.arg(ARG).env_remove(crate::platform::NEW_WINDOW_ENV);
    spawn(command)
}

/// „Odinstaluj”: bez wpisu autostartu mostek kończy się sam w ciągu [`CHECK_EVERY`].
pub fn uninstall() -> Result<(), String> {
    let Some(entry) = autostart_entry() else { return Ok(()) };
    match std::fs::remove_file(&entry) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", entry.display())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asone-mostek-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn wpis_autostartu() {
        let text = desktop_entry(Path::new("/home/ja/Programy/AsOne-0.1.38-x86_64.AppImage")).unwrap();
        assert!(text.starts_with("[Desktop Entry]\n"), "{text}");
        assert!(text.contains("\nExec=\"/home/ja/Programy/AsOne-0.1.38-x86_64.AppImage\" --mostek\n"), "{text}");
        assert!(text.contains("\nNoDisplay=true\n"), "{text}");
        // Znaki, które `Exec=` traktuje specjalnie – lepiej nie zapisać niż uruchomić coś innego.
        for bad in ["/a\"b", "/a$b", "/a`b", "/a\\b", "/a%b", "/a\nb"] {
            assert!(desktop_entry(Path::new(bad)).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn program_z_wpisu_autostartu() {
        let dir = temp_dir("wpis");
        let program = dir.join("AsOne-0.1.39-x86_64.AppImage");
        std::fs::write(&program, b"").unwrap();
        let text = desktop_entry(&program).unwrap();
        assert_eq!(entry_program(&text), Some(program.clone()));
        assert_eq!(entry_program(&text.replace(" --mostek", " %F")), None, "nie wpis mostka");
        std::fs::remove_file(&program).unwrap();
        assert_eq!(entry_program(&text), None, "pliku już nie ma");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn jedna_kopia_mostka() {
        let dir = temp_dir("blokada");
        let path = dir.join(LOCK);
        assert!(!locked(&path), "bez pliku – mostek nie działa");
        let first = acquire(&path).unwrap().expect("pierwsza kopia");
        assert!(locked(&path), "okno widzi działający mostek");
        assert!(acquire(&path).unwrap().is_none(), "druga kopia się kończy");
        drop(first);
        assert!(!locked(&path), "po końcu mostka blokada znika");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folder_z_ustawien_okna() {
        let dir = temp_dir("ustawienia");
        assert_eq!(folder_setting(&dir), "", "bez ustawień – folder domyślny");
        let settings = crate::settings::Settings { addons_folder: "/zdjecia/z dodatku".into(), ..Default::default() };
        let values = std::collections::HashMap::from([
            (crate::settings::STORAGE_KEY.to_string(), ron::to_string(&settings).unwrap()),
            ("inny".to_string(), "()".to_string()),
        ]);
        std::fs::write(dir.join(APP_RON), ron::to_string(&values).unwrap()).unwrap();
        assert_eq!(folder_setting(&dir), "/zdjecia/z dodatku");
        std::fs::write(dir.join(APP_RON), "uszkodzony").unwrap();
        assert_eq!(folder_setting(&dir), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn request(id: u64) -> PairRequest {
        PairRequest {
            id,
            browser: "Brave".into(),
            addon: "AsOne".into(),
            version: "0.1.0".into(),
            origin: "chrome-extension://abcdefghijklmnopabcdefghijklmnop".into(),
            replaces: false,
        }
    }

    #[test]
    fn pytanie_od_mostka_w_oknie() {
        let dir = temp_dir("pytanie");
        let mut bridge = BridgeSide { dir: dir.clone(), published: None };
        let mut window = WindowSide::in_dir(dir.clone());
        assert!(window.question().is_none());
        bridge.publish(&request(7));
        let key = bridge.published.as_ref().unwrap().key.clone();
        assert!(!BridgeSide::seen(&dir, &key));
        window.checked = None;
        let shown = window.question().expect("okno widzi pytanie");
        assert_eq!(shown.browser, "Brave");
        assert_ne!(shown.id & BRIDGE_ID, 0, "numer spoza zakresu pytań okna");
        assert!(BridgeSide::seen(&dir, &key), "okno potwierdza pytanie");
        // Okno zamknięte bez odpowiedzi: potwierdzenie przestaje się odnawiać i wygasa.
        let old = std::time::SystemTime::now() - SEEN_FRESH - Duration::from_secs(1);
        std::fs::File::options().write(true).open(dir.join(SEEN)).unwrap().set_modified(old).unwrap();
        assert!(!BridgeSide::seen(&dir, &key), "stare potwierdzenie się nie liczy");
        window.checked = None;
        assert!(window.question().is_some());
        assert!(BridgeSide::seen(&dir, &key), "okno, które nadal pokazuje pytanie, odnawia potwierdzenie");
        assert!(BridgeSide::answer(&dir, &key).is_none());
        assert!(!window.answer(7, true), "numer z odbiornika okna – nie to pytanie");
        assert!(!window.answer(shown.id ^ 1, true), "inne pytanie");
        assert!(window.answer(shown.id, true));
        assert!(window.question().is_none(), "po odpowiedzi okno już nie pyta");
        assert_eq!(BridgeSide::answer(&dir, &key), Some(true));

        // To samo pytanie wystawione ponownie (np. po ponownym uruchomieniu mostka) ma inny klucz.
        bridge.publish(&request(7));
        let again = bridge.published.as_ref().unwrap().key.clone();
        assert_ne!(again, key);
        assert_eq!(BridgeSide::answer(&dir, &again), None, "stara odpowiedź usunięta");
        window.checked = None;
        let shown_again = window.question().expect("nowe pytanie widać mimo odpowiedzi na poprzednie");
        assert_ne!(shown_again.id, shown.id);
        bridge.clear();
        window.checked = None;
        assert!(window.question().is_none(), "pytanie usunięte");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Zgłoszenie HTTP do mostka (bez treści odpowiedzi – tylko status i JSON).
    fn post(port: u16, path: &str, origin: &str, token: Option<&str>, body: &str) -> (u16, serde_json::Value) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let token = token.map(|t| format!("X-AsOne-Token: {t}\r\n")).unwrap_or_default();
        write!(
            stream,
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\n{token}Content-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let status = reply[9..12].parse().unwrap();
        let json = reply.split_once("\r\n\r\n").map(|(_, b)| serde_json::from_str(b).unwrap_or_default()).unwrap_or_default();
        (status, json)
    }

    #[test]
    fn mostek_laczy_dodatek_i_otwiera_zdjecia() {
        let dir = temp_dir("mostek");
        let data = dir.join("dane");
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<LaunchArgs>::new()));
        let installed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (opened2, installed2, photos) = (opened.clone(), installed.clone(), dir.join("zdjecia").display().to_string());
        let hooks = Hooks {
            installed: Box::new(move || installed2.load(std::sync::atomic::Ordering::Relaxed)),
            folder: Box::new(move || photos.clone()),
            open: Box::new(move |launch: &LaunchArgs| {
                opened2.lock().unwrap().push(launch.clone());
                Ok(())
            }),
        };
        let receiver = ReceiverState::for_test(&data);
        let mut bridge = Bridge::new(data.join(DIR), receiver, hooks);
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        assert!(bridge.tick());
        let port = bridge.receiver.port_for_test().expect("mostek nasłuchuje");
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

        // „Połącz z AsOne”: pytanie trafia do pliku, okno odpowiada „Zezwól”, dodatek dostaje token.
        let pair =
            std::thread::spawn(move || post(port, "/pair", origin, None, r#"{"browser":"Brave","addon":"AsOne","version":"0.1.0"}"#));
        let mut window = WindowSide::in_dir(data.join(DIR));
        let deadline = Instant::now() + Duration::from_secs(10);
        let question = loop {
            assert!(bridge.tick());
            window.checked = None;
            if let Some(q) = window.question() {
                break q;
            }
            assert!(Instant::now() < deadline, "brak pytania od mostka");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(question.origin, origin);
        assert!(window.answer(question.id, true));
        while !pair.is_finished() {
            assert!(bridge.tick());
            assert!(Instant::now() < deadline, "brak odpowiedzi mostka");
            std::thread::sleep(Duration::from_millis(20));
        }
        let (status, reply) = pair.join().unwrap();
        assert_eq!(status, 200, "{reply}");
        let token = reply["token"].as_str().expect("token").to_string();
        assert!(bridge.tick());
        assert!(!data.join(DIR).join(QUESTION).exists(), "po odpowiedzi pytanie znika");
        assert!(opened.lock().unwrap().is_empty(), "okno pokazało pytanie – mostek nie otwiera nowego");

        // Zdjęcie: mostek zapisuje je w folderze z ustawień i otwiera okno z plikiem i nazwą.
        // 1×1 PNG (nagłówek wystarcza do rozpoznania formatu).
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
        let png = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png);
        let body = format!(r#"{{"name":"Kubek ceramiczny","images":[{{"filename":"kubek.png","data_base64":"{png}"}}]}}"#);
        let token2 = token.clone();
        let open = std::thread::spawn(move || post(port, "/open", origin, Some(&token), &body));
        while !open.is_finished() {
            assert!(bridge.tick());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(open.join().unwrap().0, 200);
        assert!(bridge.tick());
        let launches = opened.lock().unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].name.as_deref(), Some("Kubek ceramiczny"));
        assert_eq!(launches[0].paths.len(), 1);
        assert!(launches[0].paths[0].starts_with(dir.join("zdjecia")), "{:?}", launches[0].paths);
        drop(launches);

        // „Odinstaluj” tuż po przyjęciu kolejnego zdjęcia: mostek kończy pracę przy najbliższym sprawdzeniu,
        // ale przyjęte zdjęcie (dodatek dostał już odpowiedź) jeszcze otwiera.
        let body = format!(r#"{{"name":"Talerz","images":[{{"filename":"talerz.png","data_base64":"{png}"}}]}}"#);
        assert_eq!(post(port, "/open", origin, Some(&token2), &body).0, 200);
        installed.store(false, std::sync::atomic::Ordering::Relaxed);
        bridge.last_check = None;
        assert!(!bridge.tick());
        assert_eq!(opened.lock().unwrap().last().and_then(|l| l.name.as_deref()), Some("Talerz"));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "odbiornik zatrzymany");
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mostek_ponawia_otwarcie_okna() {
        let dir = temp_dir("ponawianie");
        let data = dir.join("dane");
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        // Pierwsze dwie próby się nie udają, potem okno się otwiera.
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let fail_first = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(2));
        let (calls2, fail2) = (calls.clone(), fail_first.clone());
        let hooks = Hooks {
            installed: Box::new(|| true),
            folder: Box::new(String::new),
            open: Box::new(move |l: &LaunchArgs| {
                calls2.lock().unwrap().push(l.name.clone());
                let left = fail2.load(std::sync::atomic::Ordering::Relaxed);
                if left > 0 {
                    fail2.store(left - 1, std::sync::atomic::Ordering::Relaxed);
                    return Err("brak programu".into());
                }
                Ok(())
            }),
        };
        let mut bridge = Bridge::new(data.join(DIR), ReceiverState::for_test(&data), hooks);
        bridge.deliver(LaunchArgs { paths: Vec::new(), name: Some("Kubek".into()) }, 1);
        assert_eq!(bridge.retry.len(), 1, "czeka na kolejną próbę");
        for _ in 0..2 {
            bridge.last_check = None;
            assert!(bridge.tick());
        }
        assert!(bridge.retry.is_empty());
        assert_eq!(calls.lock().unwrap().len(), 3, "dwie nieudane próby i udana");

        // Bez skutku – mostek poddaje się po OPEN_TRIES próbach.
        fail_first.store(u32::MAX, std::sync::atomic::Ordering::Relaxed);
        calls.lock().unwrap().clear();
        bridge.deliver(LaunchArgs { paths: Vec::new(), name: Some("Talerz".into()) }, 1);
        for _ in 0..OPEN_TRIES + 2 {
            bridge.last_check = None;
            assert!(bridge.tick());
        }
        assert!(bridge.retry.is_empty());
        assert_eq!(calls.lock().unwrap().len(), OPEN_TRIES as usize);
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mostek_otwiera_okno_dla_pytania_bez_okien() {
        let dir = temp_dir("bez-okien");
        let data = dir.join("dane");
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<LaunchArgs>::new()));
        // Pierwsza próba otwarcia okna się nie udaje – mostek próbuje ponownie.
        let failed = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (opened2, failed2) = (opened.clone(), failed.clone());
        let hooks = Hooks {
            installed: Box::new(|| true),
            folder: Box::new(String::new),
            open: Box::new(move |l: &LaunchArgs| {
                if failed2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                    return Err("brak programu".into());
                }
                opened2.lock().unwrap().push(l.clone());
                Ok(())
            }),
        };
        let mut bridge = Bridge::new(data.join(DIR), ReceiverState::for_test(&data), hooks);
        assert!(bridge.tick());
        let port = bridge.receiver.port_for_test().unwrap();
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
        let pair = std::thread::spawn(move || post(port, "/pair", origin, None, r#"{"browser":"Chrome"}"#));
        let deadline = Instant::now() + ACK_TIMEOUT * 2 + Duration::from_secs(10);
        while opened.lock().unwrap().is_empty() {
            assert!(bridge.tick());
            assert!(Instant::now() < deadline, "mostek nie otworzył okna");
            std::thread::sleep(Duration::from_millis(50));
        }
        {
            let launches = opened.lock().unwrap();
            assert_eq!(launches.len(), 1);
            assert!(launches[0].paths.is_empty() && launches[0].name.is_none(), "samo okno");
        }
        // Nowe okno odmawia; dodatek dostaje odmowę, okno nie otwiera się drugi raz.
        let mut window = WindowSide::in_dir(data.join(DIR));
        let question = window.question().expect("nowe okno widzi pytanie");
        assert!(window.answer(question.id, false));
        while !pair.is_finished() {
            assert!(bridge.tick());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pair.join().unwrap().0, 403);
        assert_eq!(opened.lock().unwrap().len(), 1, "po udanym otwarciu – bez kolejnych okien");
        assert_eq!(failed.load(std::sync::atomic::Ordering::Relaxed), 2, "nieudana próba i udana");
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
