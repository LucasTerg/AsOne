//! Mostek na stałe (Preferencje › Dodatki przeglądarki): AsOne bez okna (`asone --mostek`) uruchamiany przy
//! logowaniu odbiera zdjęcia z dodatku przeglądarki także wtedy, gdy żadne okno AsOne nie jest otwarte.
//!
//! - Ten sam odbiornik co w oknie ([`crate::addons`]): te same zabezpieczenia, port, połączone dodatki i folder
//!   zapisu – z ustawień okna (zapisywanych od razu po „Zastosuj”), sprawdzanych co [`CHECK_EVERY`]. Gdy pliku
//!   ustawień nie da się odczytać, zostaje ostatni folder. Opcja „Odbieraj zdjęcia z przeglądarki” dotyczy tylko
//!   okna: mostek działa, dopóki jest zainstalowany.
//! - Zdjęcia: mostek zapisuje je i uruchamia `asone --name <nazwa> -- <pliki>`. Okno z „Jednym oknem programu”
//!   przejmuje je, inaczej otwiera się nowe – tak jak przy otwieraniu plików z menedżera plików. Gdy proces nie
//!   wystartuje albo zakończy się błędem przed [`EARLY_EXIT`], mostek ponawia (do [`OPEN_TRIES`] prób).
//! - „Połącz z AsOne”: pytanie trafia do okien AsOne przez pliki w katalogu `mostek` w katalogu danych
//!   ([`QUESTION`], odpowiedź w [`ANSWER`]). Każde otwarte okno je pokazuje i co [`WINDOW_POLL`] potwierdza
//!   ([`SEEN`]). Gdy żadne nie potwierdza (od [`ACK_TIMEOUT`] po pytaniu albo [`OPEN_GRACE`] po otwarciu okna,
//!   także gdy okno z pytaniem zamknięto), mostek otwiera nowe – najwyżej [`PAIR_OPENS`] razy na pytanie.
//!   Katalog ma prawa tylko dla właściciela.
//! - Działa jedna kopia: blokada pliku [`LOCK`]. Po tej samej blokadzie okno poznaje, że mostek działa.
//! - Linux i FreeBSD: autostart to plik `.desktop` w `~/.config/autostart` – uruchamiany w sesji pulpitu, więc
//!   mostek może otwierać okna. „Odinstaluj” usuwa wpis, a mostek kończy się sam w ciągu [`CHECK_EVERY`].
//!   Wpis wyłączony w ustawieniach pulpitu ([`entry_enabled`]) to mostek odinstalowany. Aktualizacja AppImage
//!   przestawia wiersz `Exec=` na nowy plik i usuwa stary ([`replace_program`]) pod blokadą [`ENTRY_LOCK`],
//!   wspólną z „Zainstaluj” i „Odinstaluj”. Mostek po podmianie swojego pliku ([`stamp`]) uruchamia nową wersję.
//! - Flatpak: z piaskownicy nie da się zapisać `~/.config/autostart`, więc wpis tworzy i usuwa system przez portal
//!   „Background” ([`portal`]; w GNOME pyta wtedy o zgodę). Katalog autostartu gospodarza AsOne czyta tylko do
//!   odczytu (`--filesystem=xdg-config/autostart:ro`), a gdy go nie widać (nie istniał przy starcie piaskownicy),
//!   o stanie mówi znacznik [`PORTAL_MARK`]. Po `flatpak update` mostek działa na starej wersji do ponownego
//!   zalogowania – piaskownica zostaje przy plikach, z którymi wystartowała.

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
/// Blokada zmian wpisu autostartu (Preferencje i aktualizacja AppImage).
const ENTRY_LOCK: &str = "blokada-wpisu";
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
/// Proces okna, który kończy się błędem przed tym czasem, nie otworzył zdjęć (np. okno nie wystartowało).
const EARLY_EXIT: Duration = Duration::from_secs(10);
/// Tyle mostek czeka, aż któreś okno pokaże pytanie o połączenie, zanim otworzy nowe.
const ACK_TIMEOUT: Duration = Duration::from_millis(1500);
/// Tyle nowe okno ma na pokazanie pytania (start AppImage i okna), zanim mostek spróbuje ponownie.
const OPEN_GRACE: Duration = Duration::from_secs(10);
/// Najwięcej okien otwieranych dla jednego pytania o połączenie.
const PAIR_OPENS: u32 = 3;
/// Jak często okno sprawdza pytanie od mostka.
const WINDOW_POLL: Duration = Duration::from_secs(1);
/// Numery pytań od mostka w oknie – inny zakres niż pytania odbiornika okna (osobne liczniki w dwóch procesach).
const BRIDGE_ID: u64 = 1 << 63;
/// Plik ustawień okna (zapis eframe) i klucz ustawień AsOne w nim.
const APP_RON: &str = "app.ron";
/// Flatpak: znacznik mostka zainstalowanego przez portal – gdy katalogu autostartu gospodarza nie widać w piaskownicy.
const PORTAL_MARK: &str = "autostart-portal";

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
/// `None` – plik jest, ale nie da się go odczytać (mostek zostaje wtedy przy ostatnim folderze).
fn folder_setting(data: &Path) -> Option<String> {
    let text = match std::fs::read_to_string(data.join(APP_RON)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(String::new()),
        Err(_) => return None,
    };
    let values = ron::from_str::<std::collections::HashMap<String, String>>(&text).ok()?;
    match values.get(crate::settings::STORAGE_KEY) {
        // Ustawienia AsOne nieczytelne – lepiej zostać przy ostatnim folderze niż przejść na domyślny. Poprawny
        // RON czyta `settings_from_ron` (starsze ustawienia: pola, które się da).
        Some(settings) => ron::from_str::<ron::Value>(settings).ok().map(|_| crate::settings::settings_from_ron(settings).addons_folder),
        None => Some(String::new()),
    }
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
    /// Od kiedy mostek może otworzyć dla niego okno, jeśli żadne go nie pokazuje.
    next_open: Instant,
    /// Ile okien mostek otworzył dla tego pytania.
    opens: u32,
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
            self.published = Some(Published { id: request.id, key, next_open: Instant::now() + ACK_TIMEOUT, opens: 0 });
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

/// Koniec uruchomionego procesu okna: `true` – zakończył się błędem przed [`EARLY_EXIT`].
type Exit = std::sync::mpsc::Receiver<bool>;
/// Otwarcie okna AsOne z plikami i nazwą.
type OpenWindow = Box<dyn FnMut(&LaunchArgs) -> Result<Exit, String>>;

/// Co mostek robi poza odbiornikiem – w testach podmienione.
struct Hooks {
    /// Mostek nadal zainstalowany (inaczej kończy pracę).
    installed: Box<dyn Fn() -> bool>,
    /// Folder na zdjęcia z ustawień (`None` – nieczytelne, zostaje poprzedni).
    folder: Box<dyn FnMut() -> Option<String>>,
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
    /// Uruchomione okna ze zdjęciami, które mogą jeszcze zakończyć się błędem (do [`EARLY_EXIT`] od startu).
    watching: Vec<(LaunchArgs, u32, Exit, Instant)>,
}

impl Bridge {
    fn new(dir: PathBuf, receiver: ReceiverState, hooks: Hooks) -> Self {
        let side = BridgeSide { dir, published: None };
        Self { receiver, side, hooks, folder: String::new(), last_check: None, retry: Vec::new(), watching: Vec::new() }
    }

    /// Okno ze zdjęciami; po błędzie zgłoszenie czeka na kolejną próbę (dodatek dostał już odpowiedź).
    fn deliver(&mut self, launch: LaunchArgs, tries: u32) {
        match (self.hooks.open)(&launch) {
            Ok(exit) => self.watching.push((launch, tries, exit, Instant::now())),
            Err(e) => self.failed(launch, tries, &e),
        }
    }

    fn failed(&mut self, launch: LaunchArgs, tries: u32, error: &str) {
        if tries < OPEN_TRIES {
            self.retry.push((launch, tries + 1));
        } else {
            eprintln!("asone: {}", t!("Nie udało się otworzyć okna AsOne: {e}", e = error));
        }
    }

    /// Okna, których proces zakończył się błędem tuż po starcie – zdjęcia do ponownej próby.
    fn check_exits(&mut self) {
        for (launch, tries, exit, started) in std::mem::take(&mut self.watching) {
            match exit.try_recv() {
                Ok(true) => self.failed(launch, tries, t!("okno zakończyło się błędem")),
                Err(std::sync::mpsc::TryRecvError::Empty) if started.elapsed() < EARLY_EXIT => {
                    self.watching.push((launch, tries, exit, started))
                }
                // Okno przejęło zdjęcia albo działa dłużej niż EARLY_EXIT (już pracuje).
                _ => {}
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
            if let Some(folder) = (self.hooks.folder)() {
                self.folder = folder;
            }
            for (launch, tries) in std::mem::take(&mut self.retry) {
                self.deliver(launch, tries);
            }
        }
        self.receiver.sync(true, &self.folder, &NoWake);
        while let Some(launch) = self.receiver.try_recv() {
            self.deliver(launch, 1);
        }
        self.check_exits();
        match self.receiver.pending_pair() {
            Some(request) => match &mut self.side.published {
                Some(published) if published.id == request.id => {
                    if let Some(allow) = BridgeSide::answer(&self.side.dir, &published.key) {
                        self.receiver.answer_pair(request.id, allow);
                        self.side.clear();
                    } else if published.opens < PAIR_OPENS
                        && Instant::now() >= published.next_open
                        && !BridgeSide::seen(&self.side.dir, &published.key)
                    {
                        // Żadne okno nie pokazuje pytania – nowe okno pokaże je od razu po otwarciu. Liczy się
                        // potwierdzenie z okna, nie sam start procesu: bez niego kolejna próba po OPEN_GRACE.
                        match (self.hooks.open)(&LaunchArgs::default()) {
                            Ok(_) => {
                                published.opens += 1;
                                published.next_open = Instant::now() + OPEN_GRACE;
                            }
                            Err(e) => {
                                published.next_open = Instant::now() + ACK_TIMEOUT;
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
        // Okna uruchomione przed chwilą mogą jeszcze zakończyć się błędem – ich zdjęcia też dostają ostatnią próbę.
        loop {
            self.check_exits();
            if self.watching.is_empty() {
                break;
            }
            std::thread::sleep(TICK);
        }
        for launch in std::mem::take(&mut self.retry).into_iter().map(|(launch, _)| launch).chain(pending) {
            self.deliver(launch, OPEN_TRIES);
        }
        self.retry.clear();
        self.watching.clear();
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
    // Plik, z którego działa mostek (nie ten, którym otwiera okna – [`program`] przy usuniętym AppImage bierze
    // nowy z wpisu): po jego podmianie albo usunięciu (aktualizacja, także pod tą samą nazwą) odbiór przejmuje
    // nowa wersja z wpisu autostartu.
    let origin = own_program().map(|path| {
        let stamp = stamp(&path);
        (path, stamp)
    });
    let replaced = move || origin.as_ref().is_some_and(|(path, at_start)| changed_since(path, *at_start));
    // Ustawienia okna czytane od nowa tylko po zmianie pliku.
    let mut checked: Option<std::time::SystemTime> = None;
    let hooks = Hooks {
        installed: Box::new({
            let replaced = replaced.clone();
            move || installed() && !replaced()
        }),
        folder: Box::new(move || {
            let modified = std::fs::metadata(data.join(APP_RON)).and_then(|m| m.modified()).ok();
            if modified.is_some() && modified == checked {
                return None;
            }
            let folder = folder_setting(&data);
            // Nieczytelny plik (np. w trakcie zapisu) – kolejna próba przy następnym sprawdzeniu.
            checked = if folder.is_some() { modified } else { None };
            folder
        }),
        open: Box::new(open_window),
    };
    let mut bridge = Bridge::new(dir, ReceiverState::for_bridge(), hooks);
    while bridge.tick() {
        std::thread::sleep(TICK);
    }
    drop(bridge);
    drop(_lock);
    // Następca z wpisu autostartu: program zaktualizowany (wpis wskazuje nowy plik albo ten sam, podmieniony)
    // albo mostek zainstalowany ponownie, zanim ten skończył pracę – nowa kopia nie dostała wtedy blokady.
    // Zwykłe „Odinstaluj”: wpisu nie ma, mostek po prostu się kończy.
    if (replaced() || installed())
        && let Some(program) = successor()
    {
        let mut command = std::process::Command::new(program);
        // Bez `APPIMAGE` starej wersji: następca bez niej uznałby się za usunięty i uruchamiał kolejnego
        // (AppImage ustawia ją sobie sam).
        command.arg(ARG).env_remove(crate::platform::NEW_WINDOW_ENV).env_remove("APPIMAGE");
        spawn(command)?;
    }
    Ok(())
}

/// Program następcy mostka: z wpisu autostartu, a we Flatpaku ten sam program w piaskownicy (wpis z portalu
/// uruchamia go przez `flatpak run`).
fn successor() -> Option<PathBuf> {
    if flatpak_id().is_some() {
        return program().ok();
    }
    autostart_entry()
        .and_then(|entry| std::fs::read_to_string(entry).ok())
        .and_then(|text| entry_exec(&text))
        .filter(|program| program.is_file())
}

/// Odcisk pliku programu: rozmiar i czas zmiany (`None` – pliku nie ma). Inny niż na starcie – program podmieniono.
fn stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Plik, z którego działa ten proces: AppImage (także już usunięty) albo bieżący plik programu.
fn own_program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

/// Program podmieniony albo usunięty od startu; `at_start` – odcisk ze startu (`None` – pliku już wtedy nie było,
/// np. aktualizacja usunęła go tuż po uruchomieniu mostka).
fn changed_since(path: &Path, at_start: Option<(u64, std::time::SystemTime)>) -> bool {
    at_start.is_none() || stamp(path) != at_start
}

/// Klucz i wartość wiersza wpisu `.desktop`; spacje wokół `=` się pomija (jak w specyfikacji wpisów pulpitu).
fn entry_key_value(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

/// Program z wpisu autostartu mostka: `Exec="<plik>" --mostek` albo, poprawione ręcznie, `Exec=<plik> --mostek`.
fn entry_exec(desktop: &str) -> Option<PathBuf> {
    let exec = desktop.lines().filter_map(entry_key_value).find_map(|(key, value)| (key == "Exec").then_some(value))?;
    let (program, args) = match exec.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?,
        None => exec.split_once(' ')?,
    };
    (args.trim() == ARG).then(|| PathBuf::from(program)).filter(|path| path.is_absolute())
}

/// Plik programu do uruchamiania: AppImage (ścieżka trwała, nie punkt montowania) albo bieżący plik. Gdy
/// AppImage zniknął (aktualizacja pod nową nazwą) – program z wpisu autostartu, nigdy punkt montowania.
fn program() -> Result<PathBuf, String> {
    let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from) else {
        return std::env::current_exe().map_err(|e| e.to_string());
    };
    if appimage.is_file() {
        return Ok(appimage);
    }
    autostart_entry()
        .and_then(|entry| std::fs::read_to_string(entry).ok())
        .and_then(|text| entry_exec(&text))
        .filter(|program| program.is_file())
        .ok_or_else(|| t!("Plik AsOne zniknął (aktualizacja?) – uruchom AsOne ponownie: {path}", path = appimage.display()).to_string())
}

/// Proces w tle; po jego końcu wątek go zbiera (bez procesów-zombie) i zgłasza, czy zakończył się błędem
/// przed [`EARLY_EXIT`]. Dłużej działający proces to okno, które już pracuje – jego błąd nie oznacza zgubionych
/// zdjęć, a ponowienie mogłoby je zdublować.
fn spawn(mut command: std::process::Command) -> Result<Exit, String> {
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel();
    let started = Instant::now();
    let _ = std::thread::Builder::new().name("asone-child".into()).spawn(move || {
        let failed = child.wait().is_ok_and(|status| !status.success() && started.elapsed() < EARLY_EXIT);
        let _ = tx.send(failed);
    });
    Ok(rx)
}

fn open_window(launch: &LaunchArgs) -> Result<Exit, String> {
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
    Ok(())
}

/// Identyfikator aplikacji, gdy AsOne działa w piaskownicy Flatpaka (`FLATPAK_ID`).
fn flatpak_id() -> Option<String> {
    let id = std::env::var("FLATPAK_ID").ok()?;
    let valid = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    valid.then_some(id)
}

/// Katalog ustawień użytkownika: `XDG_CONFIG_HOME`, gdy to ścieżka bezwzględna, inaczej `~/.config`.
fn config_dir(xdg: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>) -> Option<PathBuf> {
    xdg.map(PathBuf::from).filter(|dir| dir.is_absolute()).or_else(|| home.map(|home| PathBuf::from(home).join(".config")))
}

/// Wpis autostartu mostka (Linux, FreeBSD). Flatpak: wpis `<id aplikacji>.desktop`, który tworzy portal
/// w katalogu gospodarza (`HOST_XDG_CONFIG_HOME`).
pub fn autostart_entry() -> Option<PathBuf> {
    let var = std::env::var_os;
    if let Some(id) = flatpak_id() {
        return config_dir(var("HOST_XDG_CONFIG_HOME"), var("HOME")).map(|dir| dir.join("autostart").join(format!("{id}.desktop")));
    }
    config_dir(var("XDG_CONFIG_HOME"), var("HOME")).map(|dir| dir.join("autostart").join("io.github.lucasterg.AsOne.mostek.desktop"))
}

/// Mostek zainstalowany: jest wpis autostartu i pulpit go nie wyłączył.
pub fn installed() -> bool {
    if support().is_err() {
        return false;
    }
    let Some(entry) = autostart_entry() else { return false };
    if flatpak_id().is_some() {
        return bridge_dir().is_some_and(|dir| portal_installed(&entry, &dir.join(PORTAL_MARK)));
    }
    std::fs::read_to_string(entry).is_ok_and(|text| entry_enabled(&text))
}

/// Flatpak: wpis z portalu jest, pulpit go nie wyłączył i uruchamia mostek. Katalog autostartu gospodarza widać
/// w piaskownicy tylko wtedy, gdy istniał przy jej starcie – inaczej o stanie mówi znacznik `mark`.
fn portal_installed(entry: &Path, mark: &Path) -> bool {
    if !entry.parent().is_some_and(Path::is_dir) {
        return mark.is_file();
    }
    std::fs::read_to_string(entry).is_ok_and(|text| entry_enabled(&text) && entry_runs_bridge(&text))
}

/// Wpis z portalu uruchamia mostek: `Exec=flatpak run --command=asone <id> --mostek` (słowa bywają w cudzysłowie).
fn entry_runs_bridge(desktop: &str) -> bool {
    desktop
        .lines()
        .filter_map(entry_key_value)
        .any(|(key, value)| key == "Exec" && value.split_whitespace().any(|word| word.trim_matches(['\'', '"']) == ARG))
}

/// Wpis nie jest wyłączony w ustawieniach pulpitu (`Hidden=true`, `X-GNOME-Autostart-enabled=false`).
fn entry_enabled(desktop: &str) -> bool {
    !desktop.lines().filter_map(entry_key_value).any(|(key, value)| {
        (key == "Hidden" && value.eq_ignore_ascii_case("true"))
            || (key == "X-GNOME-Autostart-enabled" && value.eq_ignore_ascii_case("false"))
    })
}

/// Wiersz `Exec=` mostka; `None` – ścieżki nie da się bezpiecznie zapisać w `Exec=`.
fn exec_line(program: &Path) -> Option<String> {
    let program = program.to_str().filter(|p| !p.contains(['"', '`', '$', '\\', '%', '\n']))?;
    Some(format!("Exec=\"{program}\" {ARG}"))
}

/// Treść wpisu autostartu; `None` – ścieżki nie da się bezpiecznie zapisać w `Exec=`.
fn desktop_entry(program: &Path) -> Option<String> {
    let exec = exec_line(program)?;
    Some(format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={comment}\n{exec}\n\
         Icon=io.github.lucasterg.AsOne\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
        name = t!("AsOne – zdjęcia z przeglądarki"),
        comment = t!("Odbiera zdjęcia z dodatku przeglądarki, także gdy okno AsOne jest zamknięte"),
    ))
}

/// Blokada zmian wpisu autostartu – „Zainstaluj”, „Odinstaluj” i aktualizacja AppImage nie nadpisują sobie zmian.
fn lock_entry(dir: &Path) -> Result<std::fs::File, String> {
    crate::addons::create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(ENTRY_LOCK);
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path);
    let file = file.map_err(|e| format!("{}: {e}", path.display()))?;
    file.lock().map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(file)
}

fn unsafe_path(program: &Path) -> String {
    t!("Ścieżki programu nie da się zapisać w autostarcie: {path}", path = program.display()).to_string()
}

fn write_entry(entry: &Path, program: &Path) -> Result<(), String> {
    write_text(entry, &desktop_entry(program).ok_or_else(|| unsafe_path(program))?)
}

/// Zapis przez plik tymczasowy i zamianę nazwy – przerwany zapis nie zostawia uciętego wpisu.
fn write_text(entry: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = entry.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = entry.with_extension("desktop.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, entry)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", entry.display())
    })
}

fn paths() -> Result<(PathBuf, PathBuf), String> {
    let entry = autostart_entry().ok_or_else(|| t!("brak katalogu domowego").to_string())?;
    let dir = bridge_dir().ok_or_else(|| t!("brak katalogu danych").to_string())?;
    Ok((entry, dir))
}

/// „Zainstaluj mostek na stałe”: wpis autostartu i uruchomienie mostka od razu.
pub fn install() -> Result<(), String> {
    support()?;
    let (entry, dir) = paths()?;
    if flatpak_id().is_some() {
        let _lock = lock_entry(&dir)?;
        sync_mark(&dir.join(PORTAL_MARK), true, || portal::autostart(true))?;
    } else {
        // Program ustalany pod blokadą: aktualizacja usuwa stary plik pod tą samą blokadą, więc wpis nie wskaże
        // usuniętego pliku.
        let _lock = lock_entry(&dir)?;
        let program = program()?;
        if !program.is_file() {
            return Err(unsafe_path(&program));
        }
        write_entry(&entry, &program)?;
    }
    start()
}

/// Uruchomienie zainstalowanego mostka teraz (druga kopia i tak od razu się kończy).
pub fn start() -> Result<(), String> {
    let mut command = std::process::Command::new(program()?);
    command.arg(ARG).env_remove(crate::platform::NEW_WINDOW_ENV);
    spawn(command).map(drop)
}

/// „Odinstaluj”: bez wpisu autostartu mostek kończy się sam w ciągu [`CHECK_EVERY`].
pub fn uninstall() -> Result<(), String> {
    let (entry, dir) = paths()?;
    if flatpak_id().is_some() {
        let _lock = lock_entry(&dir)?;
        return sync_mark(&dir.join(PORTAL_MARK), false, || portal::autostart(false));
    }
    remove_entry(&entry, &dir)
}

/// Odpowiedź portalu na prośbę o autostart mostka.
struct PortalAnswer {
    /// Czy wpis autostartu jest włączony po odpowiedzi – także po odmowie, bo portal wtedy go wyłącza; `None` – bez
    /// odpowiedzi, stan nieznany.
    entry: Option<bool>,
    /// Wynik dla użytkownika.
    result: Result<(), String>,
}

impl PortalAnswer {
    fn failed(error: String) -> Self {
        Self { entry: None, result: Err(error) }
    }
}

/// Flatpak: znacznik zgodny z wpisem autostartu po prośbie do portalu (`request`). Nowy powstaje dopiero po zgodzie –
/// niedokończona prośba (np. okno zamknięte w trakcie) nie udaje instalacji; przed prośbą tylko próba zapisu, więc
/// pełny dysk przerywa, zanim system cokolwiek zmieni. Istniejący zostaje do odpowiedzi – przy niewidocznym katalogu
/// autostartu to on trzyma mostek przy życiu. Potem odpowiada wpisowi z odpowiedzi portalu, a bez odpowiedzi – stanowi
/// sprzed prośby.
fn sync_mark(mark: &Path, enable: bool, request: impl FnOnce() -> PortalAnswer) -> Result<(), String> {
    let had_mark = mark.is_file();
    if enable && !had_mark {
        std::fs::write(mark, b"").and_then(|()| std::fs::remove_file(mark)).map_err(|e| format!("{}: {e}", mark.display()))?;
    }
    let answer = request();
    let marked = if answer.entry.unwrap_or(had_mark) {
        std::fs::write(mark, b"")
    } else {
        std::fs::remove_file(mark).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
    };
    answer.result?;
    marked.map_err(|e| format!("{}: {e}", mark.display()))
}

/// Portal „Background” (Flatpak): wpis autostartu mostka tworzy i usuwa system. Odpowiedź przychodzi sygnałem
/// `Response` obiektu prośby – w GNOME dopiero po decyzji użytkownika, dlatego Preferencje wołają to w tle.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod portal {
    use std::collections::HashMap;
    use std::time::Duration;

    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";
    /// Czas na odpowiedź – także na decyzję użytkownika w oknie zgody.
    const WAIT: Duration = Duration::from_secs(180);
    /// Czas na odpowiedź na samo wywołanie D-Bus (okno zgody nie blokuje wywołania).
    const CALL: Duration = Duration::from_secs(25);

    fn failed(e: impl std::fmt::Display) -> String {
        t!("Portal systemu: {e}", e = e)
    }

    /// Włącza (`true`) albo wyłącza uruchamianie mostka (`asone --mostek`) przy logowaniu.
    pub fn autostart(enable: bool) -> super::PortalAnswer {
        match ask(enable) {
            Ok((code, entry)) => answer(enable, code, entry),
            Err(error) => super::PortalAnswer::failed(error),
        }
    }

    /// Wynik z kodu odpowiedzi i stanu wpisu. Portal przy odmowie wyłącza autostart, więc „Odinstaluj” się wtedy udaje.
    pub(super) fn answer(enable: bool, code: u32, entry: bool) -> super::PortalAnswer {
        let result = match code {
            _ if entry == enable => Ok(()),
            1 => Err(t!("Anulowano w oknie systemu.").to_string()),
            0 if enable => Err(t!("System nie pozwolił uruchamiać mostka przy logowaniu.").to_string()),
            _ => Err(t!("System odmówił.").to_string()),
        };
        super::PortalAnswer { entry: Some(entry), result }
    }

    /// Prośba do portalu: kod odpowiedzi i czy wpis autostartu jest po niej włączony.
    fn ask(enable: bool) -> Result<(u32, bool), String> {
        let conn = zbus::blocking::connection::Builder::session().and_then(|b| b.method_timeout(CALL).build()).map_err(failed)?;
        let sender = conn.unique_name().map(|name| name.trim_start_matches(':').replace('.', "_")).ok_or_else(|| failed("?"))?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let token = format!("asone_mostek_{}_{nanos}", std::process::id());
        let handle = ObjectPath::try_from(format!("{PATH}/request/{sender}/{token}")).map_err(failed)?;
        // Nasłuch przed wywołaniem – szybka odpowiedź nie przepadnie.
        let request = zbus::blocking::Proxy::new(&conn, DEST, handle.clone(), REQUEST).map_err(failed)?;
        let mut responses = request.receive_signal("Response").map_err(failed)?;
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("handle_token", Value::from(token.as_str()));
        options.insert("reason", Value::from(t!("Odbiera zdjęcia z dodatku przeglądarki, także gdy okno AsOne jest zamknięte")));
        options.insert("autostart", Value::from(enable));
        options.insert("commandline", Value::from(vec!["asone", super::ARG]));
        options.insert("dbus-activatable", Value::from(false));
        let reply = conn
            .call_method(Some(DEST), PATH, Some("org.freedesktop.portal.Background"), "RequestBackground", &("", options))
            .map_err(failed)?;
        let returned: OwnedObjectPath = reply.body().deserialize().map_err(failed)?;
        let request_path = returned.clone();
        if returned.as_str() != handle.as_str() {
            // Starszy portal z inną ścieżką prośby niż przewidziana.
            let request = zbus::blocking::Proxy::new(&conn, DEST, returned.into_inner(), REQUEST).map_err(failed)?;
            responses = request.receive_signal("Response").map_err(failed)?;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        crate::platform::spawn_detached("portal", move || {
            let _ = tx.send(responses.next());
        });
        let no_answer = || t!("Portal systemu nie odpowiedział.").to_string();
        let Ok(message) = rx.recv_timeout(WAIT) else {
            // „Close” kończy okno zgody – późna zgoda nie zmieni już wpisu. Zamknięcie połączenia kończy wątek nasłuchu.
            let _ = conn.call_method(Some(DEST), request_path.as_str(), Some(REQUEST), "Close", &());
            let _ = conn.close();
            return Err(no_answer());
        };
        let message = message.ok_or_else(no_answer)?;
        let (code, results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize().map_err(failed)?;
        Ok((code, results.get("autostart").is_some_and(|value| matches!(&**value, Value::Bool(true)))))
    }
}

#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "android")))))]
mod portal {
    pub fn autostart(_enable: bool) -> super::PortalAnswer {
        super::PortalAnswer::failed(t!("W tym systemie mostek na stałe jeszcze nie działa.").to_string())
    }
}

fn remove_entry(entry: &Path, dir: &Path) -> Result<(), String> {
    let _lock = lock_entry(dir)?;
    match std::fs::remove_file(entry) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", entry.display())),
        _ => Ok(()),
    }
}

/// Aktualizacja AppImage pod nową nazwą: wpis autostartu wskazujący stary plik → nowy, potem usunięcie starego
/// pliku – pod blokadą wpisu, więc „Zainstaluj” w tej samej chwili nie zapisze wpisu na usuwany plik. `Err` –
/// wpisu nie dało się przestawić albo rozpoznać: stary plik zostaje (wpis dalej działa).
pub fn replace_program(old: &Path, new: &Path) -> Result<(), String> {
    match (support(), paths()) {
        (Ok(()), Ok((entry, dir))) => replace_in_entry(&entry, &dir, old, new),
        _ => {
            let _ = std::fs::remove_file(old);
            Ok(())
        }
    }
}

fn replace_in_entry(entry: &Path, dir: &Path, old: &Path, new: &Path) -> Result<(), String> {
    let _lock = lock_entry(dir)?;
    retarget_locked(entry, old, new)?;
    let _ = std::fs::remove_file(old);
    Ok(())
}

/// Przestawia tylko wiersz `Exec=` – reszta wpisu (np. autostart wyłączony w ustawieniach pulpitu) zostaje.
/// `Ok` także bez wpisu (np. „Odinstaluj” przed chwilą – wpis nie wraca) i gdy wpis wskazuje inny plik.
fn retarget_locked(entry: &Path, old: &Path, new: &Path) -> Result<(), String> {
    let text = match std::fs::read_to_string(entry) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", entry.display())),
    };
    match entry_exec(&text) {
        Some(program) if program == old => {
            let exec = exec_line(new).ok_or_else(|| unsafe_path(new))?;
            let mut updated = String::with_capacity(text.len() + 16);
            for line in text.lines() {
                let is_exec = entry_key_value(line).is_some_and(|(key, _)| key == "Exec");
                updated.push_str(if is_exec { &exec } else { line });
                updated.push('\n');
            }
            write_text(entry, &updated)
        }
        Some(_) => Ok(()),
        // Nie wiadomo, który plik uruchamia wpis – stary plik musi zostać.
        None => Err(t!("Nie rozpoznano wpisu autostartu: {path}", path = entry.display()).to_string()),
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
        let program = Path::new("/home/ja/Programy/AsOne-0.1.39-x86_64.AppImage");
        let text = desktop_entry(program).unwrap();
        assert_eq!(entry_exec(&text).as_deref(), Some(program));
        assert_eq!(entry_exec(&text.replace(" --mostek", " %F")), None, "nie wpis mostka");
        assert_eq!(entry_exec(&desktop_entry(Path::new("AsOne.AppImage")).unwrap()), None, "ścieżka względna");
        let unquoted = text.replace(&format!("Exec=\"{}\"", program.display()), &format!("Exec={}", program.display()));
        assert_eq!(entry_exec(&unquoted).as_deref(), Some(program), "bez cudzysłowu");
        let spaced = text.replace("Exec=", "Exec = ");
        assert_eq!(entry_exec(&spaced).as_deref(), Some(program), "spacje wokół =");
        assert_eq!(entry_exec(&text.replace("Exec=", "# Exec=")), None, "komentarz");
    }

    #[test]
    fn wpis_autostartu_przy_aktualizacji() {
        let dir = temp_dir("aktualizacja");
        let (entry, locks) = (dir.join("autostart").join("mostek.desktop"), dir.join("mostek"));
        let read = || entry_exec(&std::fs::read_to_string(&entry).unwrap());
        let file = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, b"AppImage").unwrap();
            path
        };
        // Brak wpisu (mostek nie zainstalowany albo „Odinstaluj” przed chwilą) – aktualizacja go nie tworzy,
        // stary plik znika.
        let (old, new) = (file("AsOne-0.1.38-x86_64.AppImage"), file("AsOne-0.1.39-x86_64.AppImage"));
        replace_in_entry(&entry, &locks, &old, &new).unwrap();
        assert!(!entry.exists() && !old.exists());
        // Wpis na stary plik – przestawiony na nowy, stary plik znika.
        let old = file("AsOne-0.1.38-x86_64.AppImage");
        write_entry(&entry, &old).unwrap();
        replace_in_entry(&entry, &locks, &old, &new).unwrap();
        assert_eq!(read().as_deref(), Some(new.as_path()));
        assert!(!old.exists());
        // Wpis wskazuje inny plik – wpis bez zmian, stary plik znika.
        let old = file("AsOne-0.1.38-x86_64.AppImage");
        replace_in_entry(&entry, &locks, &old, Path::new("/d/inny.AppImage")).unwrap();
        assert_eq!(read().as_deref(), Some(new.as_path()));
        assert!(!old.exists());
        // Nowej ścieżki nie da się zapisać w `Exec=` – błąd, wpis i stary plik zostają.
        assert!(replace_in_entry(&entry, &locks, &new, Path::new("/d/z$/AsOne.AppImage")).is_err());
        assert_eq!(read().as_deref(), Some(new.as_path()));
        assert!(new.exists());
        // Wpis bez cudzysłowu i ze spacjami wokół `=` też się przestawia; reszta wpisu (autostart wyłączony
        // w pulpicie) zostaje.
        std::fs::write(&entry, format!("[Desktop Entry]\nExec = {} --mostek\nHidden = true\n", new.display())).unwrap();
        replace_in_entry(&entry, &locks, &new, &old).unwrap();
        let text = std::fs::read_to_string(&entry).unwrap();
        assert_eq!(entry_exec(&text).as_deref(), Some(old.as_path()));
        assert_eq!(text.lines().filter(|line| line.contains("Exec")).count(), 1, "jeden wiersz Exec: {text}");
        assert!(!entry_enabled(&text), "wyłączony autostart dalej wyłączony");
        // Nierozpoznany wpis – błąd, stary plik zostaje.
        let old = file("AsOne-0.1.38-x86_64.AppImage");
        std::fs::write(&entry, "[Desktop Entry]\nExec=asone\n").unwrap();
        assert!(replace_in_entry(&entry, &locks, &old, &new).is_err());
        assert!(old.exists());
        // „Odinstaluj” i potem aktualizacja: wpis nie wraca.
        remove_entry(&entry, &locks).unwrap();
        replace_in_entry(&entry, &locks, &old, &new).unwrap();
        assert!(!entry.exists());
        remove_entry(&entry, &locks).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wpis_wylaczony_w_pulpicie() {
        let text = desktop_entry(Path::new("/d/AsOne.AppImage")).unwrap();
        assert!(entry_enabled(&text));
        assert!(!entry_enabled(&format!("{text}Hidden=true\n")));
        assert!(!entry_enabled(&text.replace("X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled=false")));
        // Spacje wokół `=` są dozwolone w specyfikacji wpisów pulpitu.
        assert!(!entry_enabled(&format!("{text}Hidden = true\n")));
        assert!(!entry_enabled(&text.replace("X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled = false")));
        assert!(entry_enabled(&format!("{text}Hidden=false\n# Hidden=true\n")));
    }

    // Ścieżki uniksowe (`/x/cfg` nie jest bezwzględna w Windows); katalog ustawień liczy się tylko we Flatpaku.
    #[cfg(unix)]
    #[test]
    fn katalog_ustawien() {
        let home = Some("/home/ja".into());
        assert_eq!(config_dir(Some("/x/cfg".into()), home.clone()), Some(PathBuf::from("/x/cfg")));
        assert_eq!(config_dir(Some("wzgledny".into()), home.clone()), Some(PathBuf::from("/home/ja/.config")), "tylko ścieżka bezwzględna");
        assert_eq!(config_dir(None, home), Some(PathBuf::from("/home/ja/.config")));
        assert_eq!(config_dir(None, None), None);
    }

    /// Wpis, który tworzy portal „Background” dla Flatpaka.
    const PORTAL_ENTRY: &str = "[Desktop Entry]\nType=Application\nName=io.github.lucasterg.AsOne\n\
        Exec=flatpak run --command=asone io.github.lucasterg.AsOne --mostek\nX-Flatpak=io.github.lucasterg.AsOne\n";

    #[test]
    fn wpis_z_portalu_uruchamia_mostek() {
        assert!(entry_runs_bridge(PORTAL_ENTRY));
        assert!(entry_runs_bridge(&PORTAL_ENTRY.replace(" --mostek", " '--mostek'")), "w cudzysłowie");
        assert!(!entry_runs_bridge(&PORTAL_ENTRY.replace(" --mostek", "")), "samo okno");
        assert!(!entry_runs_bridge(&PORTAL_ENTRY.replace(" --mostek", " --mostek-inny")));
        assert!(!entry_runs_bridge(&PORTAL_ENTRY.replace("Exec=", "# Exec=")), "komentarz");
    }

    #[test]
    fn stan_mostka_we_flatpaku() {
        let dir = temp_dir("flatpak");
        let (autostart, mark) = (dir.join("autostart"), dir.join("znacznik"));
        let entry = autostart.join("io.github.lucasterg.AsOne.desktop");
        // Katalogu autostartu nie widać w piaskownicy – decyduje znacznik.
        assert!(!portal_installed(&entry, &mark));
        std::fs::write(&mark, b"").unwrap();
        assert!(portal_installed(&entry, &mark));
        // Katalog widać – decyduje wpis, nie znacznik.
        std::fs::create_dir_all(&autostart).unwrap();
        assert!(!portal_installed(&entry, &mark), "bez wpisu");
        std::fs::write(&entry, PORTAL_ENTRY).unwrap();
        assert!(portal_installed(&entry, &mark));
        std::fs::remove_file(&mark).unwrap();
        assert!(portal_installed(&entry, &mark), "znacznik niepotrzebny");
        std::fs::write(&entry, format!("{PORTAL_ENTRY}Hidden=true\n")).unwrap();
        assert!(!portal_installed(&entry, &mark), "wyłączony w ustawieniach pulpitu");
        std::fs::write(&entry, PORTAL_ENTRY.replace(" --mostek", "")).unwrap();
        assert!(!portal_installed(&entry, &mark), "wpis bez mostka");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn znacznik_zgodny_z_portalem() {
        let dir = temp_dir("znacznik");
        let mark = dir.join("znacznik");
        let answer = |entry, result: Result<(), &str>| PortalAnswer { entry, result: result.map_err(str::to_string) };
        // Zainstaluj: znacznik dopiero po zgodzie – nie ma go w trakcie prośby, po odmowie (portal wyłącza wtedy wpis) ani
        // bez odpowiedzi.
        assert_eq!(sync_mark(&mark, true, || answer(Some(false), Err("odmowa"))), Err("odmowa".into()));
        assert!(!mark.exists());
        assert!(sync_mark(&mark, true, || answer(None, Err("cisza"))).is_err());
        assert!(!mark.exists());
        sync_mark(&mark, true, || {
            assert!(!mark.exists(), "bez znacznika w trakcie prośby");
            answer(Some(true), Ok(()))
        })
        .unwrap();
        assert!(mark.is_file());
        // Próba zapisu przed prośbą: bez możliwości zapisu (tu: katalog zamiast pliku) portal nie dostaje prośby.
        let blocked = dir.join("zablokowany");
        std::fs::create_dir_all(blocked.join("x")).unwrap();
        assert!(sync_mark(&blocked.join("x"), true, || unreachable!("prośba mimo błędu zapisu")).is_err());
        // Ponowna instalacja bez odpowiedzi nie zabiera znacznika poprzedniej; odrzucona – tak, bo wpisu już nie ma.
        assert!(sync_mark(&mark, true, || answer(None, Err("cisza"))).is_err());
        assert!(mark.is_file(), "znacznik poprzedniej instalacji");
        assert!(sync_mark(&mark, true, || answer(Some(false), Err("odmowa"))).is_err());
        assert!(!mark.exists(), "odmowa wyłączyła wpis");
        // Odinstaluj: znacznik zostaje w trakcie prośby i bez odpowiedzi, znika z wyłączonym wpisem.
        sync_mark(&mark, true, || answer(Some(true), Ok(()))).unwrap();
        assert!(sync_mark(&mark, false, || answer(None, Err("cisza"))).is_err());
        assert!(mark.is_file(), "bez odpowiedzi zostaje");
        sync_mark(&mark, false, || {
            assert!(mark.is_file(), "znacznik w trakcie prośby");
            answer(Some(false), Ok(()))
        })
        .unwrap();
        assert!(!mark.exists());
        assert!(sync_mark(&mark, false, || answer(None, Err("cisza"))).is_err());
        assert!(!mark.exists(), "odinstalowanie bez odpowiedzi nie tworzy znacznika");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
    #[test]
    fn odpowiedz_portalu() {
        let short = |a: PortalAnswer| (a.entry, a.result.is_ok());
        assert_eq!(short(portal::answer(true, 0, true)), (Some(true), true));
        assert_eq!(short(portal::answer(true, 0, false)), (Some(false), false), "zgoda bez autostartu");
        assert_eq!(short(portal::answer(true, 1, false)), (Some(false), false));
        // Odmowa przy „Odinstaluj” też wyłącza wpis – cel osiągnięty.
        assert_eq!(short(portal::answer(false, 1, false)), (Some(false), true));
        assert_eq!(short(portal::answer(false, 0, false)), (Some(false), true));
        assert_eq!(short(portal::answer(false, 2, true)), (Some(true), false));
    }

    #[test]
    fn odcisk_programu() {
        let dir = temp_dir("odcisk");
        let path = dir.join("AsOne.AppImage");
        std::fs::write(&path, b"stara wersja").unwrap();
        let before = stamp(&path);
        assert!(before.is_some());
        assert_eq!(stamp(&path), before, "bez zmian – ten sam program");
        // Aktualizacja pod tą samą nazwą: nowy plik zamiast starego.
        std::fs::write(dir.join("nowy"), b"nowa wersja programu").unwrap();
        std::fs::rename(dir.join("nowy"), &path).unwrap();
        assert_ne!(stamp(&path), before);
        assert!(changed_since(&path, before));
        assert!(!changed_since(&path, stamp(&path)), "nowa wersja – bez zmian od swojego startu");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(stamp(&path), None, "plik zniknął");
        assert!(changed_since(&path, before));
        assert!(changed_since(&path, None), "pliku nie było już na starcie – odbiór przejmuje następca");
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
        assert_eq!(folder_setting(&dir).as_deref(), Some(""), "bez ustawień – folder domyślny");
        let settings = crate::settings::Settings { addons_folder: "/zdjecia/z dodatku".into(), ..Default::default() };
        let values = std::collections::HashMap::from([
            (crate::settings::STORAGE_KEY.to_string(), ron::to_string(&settings).unwrap()),
            ("inny".to_string(), "()".to_string()),
        ]);
        std::fs::write(dir.join(APP_RON), ron::to_string(&values).unwrap()).unwrap();
        assert_eq!(folder_setting(&dir).as_deref(), Some("/zdjecia/z dodatku"));
        // Nieczytelny plik albo ustawienia AsOne – mostek zostaje przy ostatnim folderze.
        std::fs::write(dir.join(APP_RON), "uszkodzony").unwrap();
        assert_eq!(folder_setting(&dir), None);
        let values = std::collections::HashMap::from([(crate::settings::STORAGE_KEY.to_string(), "(addons_folder: ".to_string())]);
        std::fs::write(dir.join(APP_RON), ron::to_string(&values).unwrap()).unwrap();
        assert_eq!(folder_setting(&dir), None);
        // Ustawienia bez tego klucza (okno jeszcze nic nie zapisało) – folder domyślny.
        let values = std::collections::HashMap::from([("inny".to_string(), "()".to_string())]);
        std::fs::write(dir.join(APP_RON), ron::to_string(&values).unwrap()).unwrap();
        assert_eq!(folder_setting(&dir).as_deref(), Some(""));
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

    /// Proces okna, który przejął zdjęcia (`false`) albo zakończył się błędem tuż po starcie (`true`).
    fn exited(failed: bool) -> Exit {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(failed).unwrap();
        rx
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
            folder: Box::new(move || Some(photos.clone())),
            open: Box::new(move |launch: &LaunchArgs| {
                opened2.lock().unwrap().push(launch.clone());
                Ok(exited(false))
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
            folder: Box::new(|| None),
            open: Box::new(move |l: &LaunchArgs| {
                calls2.lock().unwrap().push(l.name.clone());
                let left = fail2.load(std::sync::atomic::Ordering::Relaxed);
                if left > 0 {
                    fail2.store(left - 1, std::sync::atomic::Ordering::Relaxed);
                    return Err("brak programu".into());
                }
                Ok(exited(false))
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
    fn mostek_ponawia_gdy_okno_konczy_sie_bledem() {
        let dir = temp_dir("blad-okna");
        let data = dir.join("dane");
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        // Proces okna startuje, ale pierwszy kończy się błędem tuż po starcie (okno się nie otworzyło).
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let calls2 = calls.clone();
        let hooks = Hooks {
            installed: Box::new(|| true),
            folder: Box::new(|| None),
            open: Box::new(move |_: &LaunchArgs| Ok(exited(calls2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0))),
        };
        let mut bridge = Bridge::new(data.join(DIR), ReceiverState::for_test(&data), hooks);
        bridge.deliver(LaunchArgs { paths: Vec::new(), name: Some("Kubek".into()) }, 1);
        assert!(bridge.tick());
        assert_eq!(bridge.retry.len(), 1, "błąd okna – zdjęcia czekają na kolejną próbę");
        bridge.last_check = None;
        assert!(bridge.tick());
        assert!(bridge.retry.is_empty() && bridge.watching.is_empty(), "drugie okno przejęło zdjęcia");
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn odinstalowanie_ponawia_okno_ktore_zakonczylo_sie_bledem() {
        let dir = temp_dir("blad-przy-koncu");
        let data = dir.join("dane");
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let installed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (calls2, installed2) = (calls.clone(), installed.clone());
        let hooks = Hooks {
            installed: Box::new(move || installed2.load(std::sync::atomic::Ordering::Relaxed)),
            folder: Box::new(|| None),
            open: Box::new(move |_: &LaunchArgs| Ok(exited(calls2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0))),
        };
        let mut bridge = Bridge::new(data.join(DIR), ReceiverState::for_test(&data), hooks);
        // Okno kończy się błędem tuż przed „Odinstaluj” – zanim mostek to zauważył.
        bridge.deliver(LaunchArgs { paths: Vec::new(), name: Some("Kubek".into()) }, 1);
        installed.store(false, std::sync::atomic::Ordering::Relaxed);
        bridge.last_check = None;
        assert!(!bridge.tick());
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2, "ostatnia próba po błędzie okna");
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
            folder: Box::new(|| None),
            open: Box::new(move |l: &LaunchArgs| {
                if failed2.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                    return Err("brak programu".into());
                }
                opened2.lock().unwrap().push(l.clone());
                Ok(exited(false))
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
        assert_eq!(opened.lock().unwrap().len(), 1, "okno pokazało pytanie – bez kolejnych okien");
        assert_eq!(failed.load(std::sync::atomic::Ordering::Relaxed), 2, "nieudana próba i udana");
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mostek_otwiera_okno_ponownie_bez_potwierdzenia() {
        let dir = temp_dir("bez-potwierdzenia");
        let data = dir.join("dane");
        std::fs::create_dir_all(data.join(DIR)).unwrap();
        // Proces startuje, ale pytania nie pokazuje (np. starsza wersja przejęła wywołanie albo okno zamknięto).
        let opens = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let opens2 = opens.clone();
        let hooks = Hooks {
            installed: Box::new(|| true),
            folder: Box::new(|| None),
            open: Box::new(move |_: &LaunchArgs| {
                opens2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(exited(false))
            }),
        };
        let mut bridge = Bridge::new(data.join(DIR), ReceiverState::for_test(&data), hooks);
        assert!(bridge.tick());
        let port = bridge.receiver.port_for_test().unwrap();
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
        let pair = std::thread::spawn(move || post(port, "/pair", origin, None, r#"{"browser":"Chrome"}"#));
        let count = || opens.load(std::sync::atomic::Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(10);
        while count() == 0 {
            assert!(bridge.tick());
            assert!(Instant::now() < deadline, "mostek nie otworzył okna");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Przed OPEN_GRACE – bez kolejnego okna.
        assert!(bridge.tick());
        assert_eq!(count(), 1);
        // Okno, które pokazuje pytanie (świeże potwierdzenie), wstrzymuje kolejne próby także po OPEN_GRACE.
        let mut window = WindowSide::in_dir(data.join(DIR));
        let question = window.question().expect("okno widzi pytanie");
        bridge.side.published.as_mut().unwrap().next_open = Instant::now();
        assert!(bridge.tick());
        assert_eq!(count(), 1);
        // Okno zamknięte bez odpowiedzi (potwierdzenie wygasło) – kolejne okno, najwyżej PAIR_OPENS razy.
        let old = std::time::SystemTime::now() - SEEN_FRESH - Duration::from_secs(1);
        std::fs::File::options().write(true).open(data.join(DIR).join(SEEN)).unwrap().set_modified(old).unwrap();
        for _ in 0..PAIR_OPENS + 2 {
            bridge.side.published.as_mut().unwrap().next_open = Instant::now();
            assert!(bridge.tick());
        }
        assert_eq!(count(), PAIR_OPENS);
        assert!(window.answer(question.id, true));
        while !pair.is_finished() {
            assert!(bridge.tick());
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pair.join().unwrap().0, 200);
        drop(bridge);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
