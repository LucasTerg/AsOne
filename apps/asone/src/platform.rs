//! Różnice między platformami: zadania w tle, źródła plików, okna wyboru, zapis.
//!
//! | platforma              | zadania w tle        | wejście                      | wyjście                 |
//! |------------------------|----------------------|------------------------------|-------------------------|
//! | Linux/BSD/Windows/macOS | pula wątków `rayon` | Drag & Drop ścieżek, `rfd`   | folder na dysku         |
//! | Android                | pula wątków `rayon`  | folder wpisany w aplikacji   | `Pictures/AsOne`        |
//! | wasm (przeglądarka)    | kolejka na kolejne klatki | Drag & Drop bajtów, `rfd` | pobieranie plików     |

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crossbeam_channel::{Receiver, Sender};
use image::RgbaImage;

pub use web_time::Instant;

/// Android: dokąd trafia tekst z systemowego okna edycji (pola egui nie dostają tam klawiatury).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextTarget {
    /// „Wklej nazwę” w górnym pasku.
    #[default]
    Name,
    /// Preferencje: klucz fal.ai.
    FalKey,
    /// Preferencje: klucz Replicate.
    ReplicateKey,
    /// Panel „Edycja AI”: polecenie.
    AiPrompt,
}

impl TextTarget {
    pub fn title(self) -> &'static str {
        match self {
            TextTarget::Name => t!("Wklej nazwę"),
            TextTarget::FalKey => t!("Klucz API fal.ai"),
            TextTarget::ReplicateKey => t!("Klucz API Replicate (r8_…)"),
            TextTarget::AiPrompt => t!("Polecenie dla AI"),
        }
    }

    /// Klucze: bez podpowiedzi i autokorekty klawiatury.
    pub fn secret(self) -> bool {
        matches!(self, TextTarget::FalKey | TextTarget::ReplicateKey)
    }
}

/// Skąd pochodzi zdjęcie.
#[derive(Clone)]
pub enum ImageSource {
    /// Plik na dysku (desktop, Android).
    Path(PathBuf),
    /// Bajty pliku (przeglądarka: Drag & Drop / wybór pliku; Android: wybór zdjęć i „Udostępnij”).
    /// `hash` – skrót zawartości do wykrywania duplikatów; tworzyć przez [`ImageSource::from_bytes`].
    Bytes { name: String, bytes: Arc<[u8]>, hash: u64 },
    /// Gotowe piksele (np. zdjęcie po „Spłaszcz”) – zamiast ponownego dekodowania pliku.
    Pixels { name: String, image: Arc<RgbaImage> },
}

impl ImageSource {
    /// Zdjęcie z bajtów. Skrót zawartości liczony raz tutaj, a nie przy każdym porównaniu kluczy.
    pub fn from_bytes(name: String, bytes: impl Into<Arc<[u8]>>) -> Self {
        use std::hash::{Hash, Hasher};
        let bytes: Arc<[u8]> = bytes.into();
        let mut hasher = std::hash::DefaultHasher::new();
        bytes.hash(&mut hasher);
        ImageSource::Bytes { name, bytes, hash: hasher.finish() }
    }

    pub fn name(&self) -> String {
        match self {
            ImageSource::Path(p) => {
                p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
            }
            ImageSource::Bytes { name, .. } | ImageSource::Pixels { name, .. } => name.clone(),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            ImageSource::Path(p) => Some(p),
            ImageSource::Bytes { .. } | ImageSource::Pixels { .. } => None,
        }
    }

    pub fn size_hint(&self) -> u64 {
        match self {
            ImageSource::Path(p) => std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
            ImageSource::Bytes { bytes, .. } => bytes.len() as u64,
            ImageSource::Pixels { image, .. } => image.as_raw().len() as u64,
        }
    }

    /// Klucz do wykrywania duplikatów na liście plików.
    pub fn key(&self) -> String {
        match self {
            ImageSource::Path(p) => p.canonicalize().unwrap_or_else(|_| p.clone()).to_string_lossy().into_owned(),
            // Po zawartości, bez nazwy: to samo zdjęcie pod inną nazwą (np. z „Udostępnij” – przeglądarka
            // nadaje nazwy sama) to duplikat, a dwa różne o tej samej nazwie i długości – nie.
            ImageSource::Bytes { bytes, hash, .. } => format!("bytes:{}:{hash:016x}", bytes.len()),
            ImageSource::Pixels { name, image } => format!("{name}:{:p}", Arc::as_ptr(image)),
        }
    }

    pub fn decode(&self) -> Result<RgbaImage, String> {
        match self {
            ImageSource::Path(p) => asone_core::imageio::decode_path(p),
            ImageSource::Bytes { bytes, .. } => asone_core::imageio::decode_bytes(bytes),
            ImageSource::Pixels { image, .. } => Ok((**image).clone()),
        }
    }
}

// --- Zadania w tle -------------------------------------------------------------------------

/// Desktop/Android: pula wątków.
#[cfg(not(target_arch = "wasm32"))]
pub struct Tasks(rayon::ThreadPool);

#[cfg(not(target_arch = "wasm32"))]
impl Tasks {
    pub fn new(name: &'static str, max_threads: usize) -> Self {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, max_threads);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(move |i| format!("asone-{name}-{i}"))
            .build()
            .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().num_threads(1).build().expect(t!("pula wątków")));
        Self(pool)
    }

    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.0.spawn(job);
    }
}

/// Przeglądarka (bez wątków): zadania czekają w kolejce i są wykonywane między klatkami.
#[cfg(target_arch = "wasm32")]
pub struct Tasks;

#[cfg(target_arch = "wasm32")]
thread_local! {
    static QUEUE: std::cell::RefCell<std::collections::VecDeque<Box<dyn FnOnce()>>> = Default::default();
}

#[cfg(target_arch = "wasm32")]
impl Tasks {
    pub fn new(_name: &'static str, _max_threads: usize) -> Self {
        Tasks
    }

    pub fn spawn(&self, job: impl FnOnce() + 'static) {
        QUEUE.with(|q| q.borrow_mut().push_back(Box::new(job)));
    }
}

/// Wykonuje zaległe zadania (tylko w przeglądarce) przez maks. `budget_ms`.
/// Zwraca `true`, jeśli w kolejce coś zostało.
pub fn run_pending_tasks(budget_ms: f64) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let start = Instant::now();
        loop {
            let Some(job) = QUEUE.with(|q| q.borrow_mut().pop_front()) else { return false };
            job();
            if start.elapsed().as_secs_f64() * 1000.0 >= budget_ms {
                return QUEUE.with(|q| !q.borrow().is_empty());
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = budget_ms;
        false
    }
}

/// Uruchamia długą operację w osobnym wątku (desktop) albo jako zadanie w kolejce (wasm).
pub fn spawn_detached(name: &str, job: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let spawned = std::thread::Builder::new().name(format!("asone-{name}")).spawn(job);
        if let Err(e) = spawned {
            eprintln!("asone: nie udało się uruchomić wątku {name}: {e}");
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        Tasks.spawn(job);
    }
}

// --- Wejście / wyjście ---------------------------------------------------------------------

/// Czy platforma ma systemowe okno wyboru plików / folderów (Android: przez powłokę Kotlin).
pub const CAN_PICK_FILES: bool = true;
pub const CAN_PICK_FOLDER: bool = !cfg!(any(target_os = "android", target_arch = "wasm32"));
/// „Dodaj folder…” (wczytanie obrazów z folderu) – desktop i Android (systemowe okno folderu).
pub const CAN_ADD_FOLDER: bool = !cfg!(target_arch = "wasm32");
/// Telefon: lista, opcje i zdjęcia jako zakładki na jednym pasku (bez wąskich kolumn),
/// ekran startowy z samymi przyciskami.
pub const COMPACT_LAYOUT: bool = cfg!(target_os = "android");
/// Eksport trafia do folderu (desktop/Android) czy do pobranych plików (przeglądarka).
pub const EXPORT_TO_FOLDER: bool = !cfg!(target_arch = "wasm32");

/// Domyślny folder, z którego Android proponuje wczytać zdjęcia (tylko gdy brak okna wyboru).
pub const ANDROID_DEFAULT_INPUT: &str = "/storage/emulated/0/DCIM/Camera";
/// Folder eksportu na Androidzie – Galeria (MediaStore, Pictures/AsOne).
pub const ANDROID_DEFAULT_OUTPUT: &str = "/storage/emulated/0/Pictures/AsOne";

/// Operacje na plikach (otwórz, GIMP, kosz, ZIP, PDF) – tam, gdzie są ścieżki.
pub const FILE_OPS: bool = !cfg!(any(target_os = "android", target_arch = "wasm32"));
/// Czy można odczytać schowek przyciskiem „Wklej”.
pub const CAN_PASTE: bool = true;
/// Czy platforma obsługuje odczyt schowka przy najechaniu kursorem na pole nazwy (desktop
/// i przeglądarka po przyznaniu uprawnienia `clipboard-read`; na Androidzie brak kursora).
pub const CAN_HOVER_PASTE: bool = !cfg!(target_os = "android");
/// „Wklej smartfon” ze schowka (obraz albo skopiowany plik) – desktop.
pub const CAN_PASTE_IMAGE: bool = !cfg!(any(target_os = "android", target_arch = "wasm32"));
/// „Zapisz” (nadpisanie otwartego pliku, poprzednia wersja do kosza) – desktop.
pub const CAN_SAVE_IN_PLACE: bool = !cfg!(any(target_os = "android", target_arch = "wasm32"));
/// Zmienna środowiskowa: zawsze nowe okno, bez przekazywania plików działającemu (np. nowa wersja
/// uruchamiana po aktualizacji, gdy stare okno jeszcze nasłuchuje).
pub const NEW_WINDOW_ENV: &str = "ASONE_NEW_WINDOW";
/// Jedno okno programu (pliki z menedżera plików do już otwartego okna) – desktop.
pub const CAN_SINGLE_INSTANCE: bool = !cfg!(any(target_os = "android", target_arch = "wasm32"));
/// Odbiornik dodatku przeglądarki (Preferencje › Dodatki przeglądarki) – tylko desktop.
pub const CAN_RECEIVE_ADDONS: bool = CAN_SINGLE_INSTANCE;
/// „Wklej smartfon z pliku…” – desktop i przeglądarka.
pub const CAN_PICK_OVERLAY: bool = !cfg!(target_os = "android");

/// Do czego służy plik wybrany w oknie „Zapisz jako”.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    ZipSelected,
    ZipExport,
    PdfSelected,
}

pub enum PickerEvent {
    /// Wybrane / upuszczone obrazy i liczba pominiętych (nieobsługiwanych) plików.
    Files(Vec<ImageSource>, usize),
    OutputFolder(PathBuf),
    /// Folder na zdjęcia z dodatku przeglądarki wybrany w Preferencjach.
    AddonsFolder(PathBuf),
    /// Paczka `.asone` albo folder zewnętrznego dodatku do załadowania (Preferencje › Zewnętrzne dodatki).
    Plugin(PathBuf),
    /// Tekst ze schowka (`auto = true` dla automatycznego odczytu po najechaniu na pole).
    Pasted {
        text: String,
        auto: bool,
    },
    /// Plik modelu AI wybrany w Preferencjach.
    ModelFile(PathBuf),
    SaveTarget(SaveKind, PathBuf),
    /// Obraz warstwy („Wklej smartfon”) dla dokumentu – ze schowka albo z pliku.
    OverlayImage(crate::document::DocId, Result<RgbaImage, String>),
}

/// Okna wyboru plików działające bez blokowania UI (wynik przychodzi kanałem).
pub struct Pickers {
    tx: Sender<PickerEvent>,
    pub rx: Receiver<PickerEvent>,
    ctx: egui::Context,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    hover_inflight: Arc<AtomicBool>,
}

impl Pickers {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self { tx, rx, ctx, hover_inflight: Arc::new(AtomicBool::new(false)) }
    }

    /// Zdarzenie z innego źródła (Android: powłoka Kotlin) – obsłużone jak wynik okna.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn inject(&self, event: PickerEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }

    /// Okno „Dodaj zdjęcia…”.
    pub fn pick_images(&self) {
        #[cfg(target_os = "android")]
        crate::android::pick_images();
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let files = rfd::FileDialog::new()
                    .set_title(t!("Dodaj zdjęcia"))
                    .add_filter(t!("Obrazy"), asone_core::imageio::SUPPORTED_EXTENSIONS)
                    .pick_files();
                if let Some(files) = files {
                    let _ = tx.send(PickerEvent::Files(files.into_iter().map(ImageSource::Path).collect(), 0));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let picked =
                    rfd::AsyncFileDialog::new().add_filter(t!("Obrazy"), asone_core::imageio::SUPPORTED_EXTENSIONS).pick_files().await;
                if let Some(files) = picked {
                    let mut out = Vec::with_capacity(files.len());
                    for f in files {
                        let bytes = f.read().await;
                        out.push(ImageSource::from_bytes(f.file_name(), bytes));
                    }
                    let _ = tx.send(PickerEvent::Files(out, 0));
                    ctx.request_repaint();
                }
            });
        }
    }

    /// Przeglądarka: czyta zawartość upuszczonych plików (asynchronicznie).
    #[cfg(target_arch = "wasm32")]
    pub fn read_dropped(&self, files: Vec<egui::DroppedFileHandle>) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let mut out = Vec::new();
            let mut skipped = 0;
            for f in files {
                if !asone_core::imageio::is_supported(f.path()) {
                    skipped += 1;
                    continue;
                }
                let name = f.path().to_string_lossy().into_owned();
                match f.bytes_async().await {
                    Ok(bytes) => out.push(ImageSource::from_bytes(name, bytes)),
                    Err(_) => skipped += 1,
                }
            }
            let _ = tx.send(PickerEvent::Files(out, skipped));
            ctx.request_repaint();
        });
    }

    /// Okno wyboru folderu z obrazami (Plik › Dodaj folder…).
    pub fn pick_image_folder(&self) {
        #[cfg(target_os = "android")]
        crate::android::pick_folder();
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                if let Some(dir) = rfd::FileDialog::new().set_title(t!("Dodaj folder ze zdjęciami")).pick_folder() {
                    let files = asone_core::imageio::expand_paths([dir]);
                    let _ = tx.send(PickerEvent::Files(files.into_iter().map(ImageSource::Path).collect(), 0));
                    ctx.request_repaint();
                }
            });
        }
    }

    /// Okno wyboru pliku modelu ONNX (Preferencje › Usuwanie tła).
    pub fn pick_model_file(&self, start: Option<PathBuf>) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let mut dialog = rfd::FileDialog::new().set_title(t!("Plik modelu ONNX")).add_filter(t!("Model ONNX"), &["onnx"]);
                if let Some(dir) = start.filter(|d| d.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(path) = dialog.pick_file() {
                    let _ = tx.send(PickerEvent::ModelFile(path));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        let _ = start;
    }

    /// Okno „Zapisz jako” (ZIP / PDF).
    pub fn pick_save_target(&self, kind: SaveKind, default_name: String, start: Option<PathBuf>) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let (label, ext) = match kind {
                    SaveKind::ZipSelected | SaveKind::ZipExport => (t!("Archiwum ZIP"), "zip"),
                    SaveKind::PdfSelected => (t!("Dokument PDF"), "pdf"),
                };
                let mut dialog = rfd::FileDialog::new().set_file_name(default_name).add_filter(label, &[ext]);
                if let Some(dir) = start.filter(|d| d.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(mut path) = dialog.save_file() {
                    if path.extension().is_none() {
                        path.set_extension(ext);
                    }
                    let _ = tx.send(PickerEvent::SaveTarget(kind, path));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        let _ = (kind, default_name, start);
    }

    /// Odczyt tekstu ze schowka systemowego (desktop: arboard, także Wayland; przeglądarka: Clipboard API).
    pub fn paste_text(&self) {
        #[cfg(target_os = "android")]
        crate::android::request_clipboard();
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let text = arboard::Clipboard::new().and_then(|mut c| c.get_text());
            match text {
                Ok(t) => {
                    let _ = self.tx.send(PickerEvent::Pasted { text: t, auto: false });
                }
                Err(e) => eprintln!("asone: schowek: {e}"),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let Some(window) = web_sys::window() else { return };
                let promise = window.navigator().clipboard().read_text();
                if let Ok(v) = wasm_bindgen_futures::JsFuture::from(promise).await {
                    if let Some(t) = v.as_string() {
                        let _ = tx.send(PickerEvent::Pasted { text: t, auto: false });
                        ctx.request_repaint();
                    }
                }
            });
        }
    }

    /// Cichy odczyt tekstu ze schowka w tle (po najechaniu kursorem na pole nazwy; desktop i przeglądarka).
    pub fn paste_text_hover(&self) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            use std::sync::atomic::Ordering;
            if self.hover_inflight.swap(true, Ordering::AcqRel) {
                return;
            }
            let (tx, ctx, inflight) = (self.tx.clone(), self.ctx.clone(), self.hover_inflight.clone());
            spawn_detached("clipboard-hover", move || {
                let text = arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok();
                inflight.store(false, Ordering::Release);
                if let Some(text) = text {
                    let _ = tx.send(PickerEvent::Pasted { text, auto: true });
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            use std::sync::atomic::Ordering;
            if self.hover_inflight.swap(true, Ordering::AcqRel) {
                return;
            }
            let (tx, ctx, inflight) = (self.tx.clone(), self.ctx.clone(), self.hover_inflight.clone());
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(window) = web_sys::window() {
                    let promise = window.navigator().clipboard().read_text();
                    if let Ok(v) = wasm_bindgen_futures::JsFuture::from(promise).await
                        && let Some(text) = v.as_string()
                    {
                        let _ = tx.send(PickerEvent::Pasted { text, auto: true });
                        ctx.request_repaint();
                    }
                }
                inflight.store(false, Ordering::Release);
            });
        }
    }

    /// „Wklej smartfon”: obraz ze schowka (albo plik skopiowany w menedżerze plików).
    pub fn paste_image(&self, id: crate::document::DocId) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            spawn_detached("clipboard", move || {
                let _ = tx.send(PickerEvent::OverlayImage(id, clipboard_image()));
                ctx.request_repaint();
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        self.inject(PickerEvent::OverlayImage(id, Err(t!("Obraz ze schowka: tylko w wersji desktopowej – użyj „z pliku…”").into())));
    }

    /// „Wklej smartfon z pliku…”.
    pub fn pick_overlay_image(&self, id: crate::document::DocId) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let file = rfd::FileDialog::new()
                    .set_title(t!("Zdjęcie smartfona"))
                    .add_filter(t!("Obrazy"), asone_core::imageio::SUPPORTED_EXTENSIONS)
                    .pick_file();
                if let Some(path) = file {
                    let _ = tx.send(PickerEvent::OverlayImage(id, asone_core::imageio::decode_path(&path)));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let picked =
                    rfd::AsyncFileDialog::new().add_filter(t!("Obrazy"), asone_core::imageio::SUPPORTED_EXTENSIONS).pick_file().await;
                if let Some(f) = picked {
                    let bytes = f.read().await;
                    let _ = tx.send(PickerEvent::OverlayImage(id, asone_core::imageio::decode_bytes(&bytes)));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(target_os = "android")]
        self.inject(PickerEvent::OverlayImage(id, Err(t!("Wklejanie smartfona: na razie w wersji desktopowej i w przeglądarce").into())));
    }

    /// Okno wyboru folderu docelowego eksportu (desktop).
    pub fn pick_output_folder(&self, start: Option<PathBuf>) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let mut dialog = rfd::FileDialog::new().set_title(t!("Folder docelowy eksportu"));
                if let Some(dir) = start.filter(|d| d.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(dir) = dialog.pick_folder() {
                    let _ = tx.send(PickerEvent::OutputFolder(dir));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        let _ = start;
    }

    /// Okno wyboru folderu na zdjęcia z dodatku przeglądarki (desktop).
    pub fn pick_addons_folder(&self, start: Option<PathBuf>) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let mut dialog = rfd::FileDialog::new().set_title(t!("Folder na zdjęcia z przeglądarki"));
                if let Some(dir) = start.filter(|d| d.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(dir) = dialog.pick_folder() {
                    let _ = tx.send(PickerEvent::AddonsFolder(dir));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        let _ = start;
    }

    /// „Załaduj…” w Preferencjach › Zewnętrzne dodatki: paczka `.asone` albo – w trybie dewelopera – folder
    /// dodatku (desktop).
    pub fn pick_plugin(&self, folder: bool) {
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            run_dialog(move || {
                let picked = if folder {
                    rfd::FileDialog::new().set_title(t!("Folder dodatku z plikiem asone-addon.json")).pick_folder()
                } else {
                    rfd::FileDialog::new()
                        .set_title(t!("Zewnętrzny dodatek AsOne"))
                        .add_filter(t!("Dodatek AsOne (.asone)"), &[asone_core::plugin::EXTENSION])
                        .pick_file()
                };
                if let Some(path) = picked {
                    let _ = tx.send(PickerEvent::Plugin(path));
                    ctx.request_repaint();
                }
            });
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        let _ = folder;
    }
}

/// Obraz ze schowka: bitmapa (np. „Kopiuj obraz” w przeglądarce) albo skopiowany plik obrazu
/// (menedżer plików: ścieżka lub adres `file://`).
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
fn clipboard_image() -> Result<RgbaImage, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("Schowek: {e}"))?;
    if let Ok(img) = clipboard.get_image() {
        return RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
            .ok_or_else(|| t!("Schowek: uszkodzony obraz").to_string());
    }
    let text = clipboard.get_text().unwrap_or_default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let path = PathBuf::from(line.strip_prefix("file://").map_or_else(|| line.to_string(), percent_decode));
        if path.is_file() && asone_core::imageio::is_supported(&path) {
            return asone_core::imageio::decode_path(&path);
        }
    }
    Err(t!("W schowku nie ma obrazu – skopiuj zdjęcie smartfona (np. „Kopiuj obraz” albo Ctrl+C na pliku)").into())
}

/// `%20` → spacja itd. (adresy `file://` ze schowka).
#[cfg_attr(any(target_os = "android", target_arch = "wasm32"), allow(dead_code))]
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Linux/BSD: okno w osobnym wątku (portal XDG nie blokuje wtedy pętli zdarzeń).
/// Windows/macOS: okna systemowe muszą powstać w wątku głównym – są modalne.
#[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
fn run_dialog(f: impl FnOnce() + Send + 'static) {
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        f();
    } else {
        spawn_detached("dialog", f);
    }
}

/// Przeglądarka: zapisuje bajty jako pobierany plik.
#[cfg(target_arch = "wasm32")]
pub fn download(name: &str, bytes: &[u8], mime: &str) -> Result<(), String> {
    use wasm_bindgen::JsCast;
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let window = web_sys::window().ok_or("brak window")?;
    let document = window.document().ok_or("brak document")?;
    let parts = js_sys::Array::new();
    parts.push(&js_sys::Uint8Array::from(bytes));
    let options = web_sys::BlobPropertyBag::new();
    options.set_type(mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options).map_err(js)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(js)?;
    let a: web_sys::HtmlAnchorElement = document.create_element("a").map_err(js)?.dyn_into().map_err(|_| "a".to_string())?;
    a.set_href(&url);
    a.set_download(name);
    a.click();
    // URL zostaje do końca sesji: natychmiastowe zwolnienie potrafi przerwać pobieranie.
    Ok(())
}

/// Otwiera plik w domyślnym programie (desktop).
pub fn open_path(path: &Path) {
    open_in_file_manager(path);
}

/// Otwiera plik w GIMP-ie (zwykła instalacja albo Flatpak).
pub fn open_in_gimp(path: &Path) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    {
        use std::process::Command;
        let in_flatpak = Path::new("/.flatpak-info").exists();
        let tries: Vec<(&str, Vec<std::ffi::OsString>)> = if cfg!(target_os = "macos") {
            vec![("open", vec!["-a".into(), "GIMP".into(), path.into()])]
        } else if in_flatpak {
            // Piaskownica Flatpaka nie uruchamia programów hosta (bez dodatkowego uprawnienia).
            return Err(t!("W wersji Flatpak otwórz zdjęcie w GIMP-ie ręcznie (Otwórz folder pliku)").into());
        } else {
            vec![("gimp", vec![path.into()]), ("flatpak", vec!["run".into(), "org.gimp.GIMP".into(), path.into()])]
        };
        for (program, args) in tries {
            if Command::new(program).args(&args).spawn().is_ok() {
                return Ok(());
            }
        }
        Err(t!("Nie znaleziono GIMP-a (gimp ani flatpak org.gimp.GIMP)").into())
    }
    #[cfg(any(target_os = "android", target_arch = "wasm32"))]
    {
        let _ = path;
        Err(t!("Niedostępne na tej platformie").into())
    }
}

/// Przenosi pliki do systemowego kosza (desktop).
pub fn move_to_trash(paths: &[PathBuf]) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    {
        trash::delete_all(paths).map_err(|e| format!("Kosz: {e}"))
    }
    #[cfg(any(target_os = "android", target_arch = "wasm32"))]
    {
        let _ = paths;
        Err(t!("Kosz niedostępny na tej platformie").into())
    }
}

/// Otwiera folder w systemowym menedżerze plików (desktop).
pub fn open_in_file_manager(dir: &Path) {
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    {
        let in_flatpak = Path::new("/.flatpak-info").exists();
        if in_flatpak {
            let _ = std::process::Command::new("flatpak-spawn").args(["--host", "xdg-open"]).arg(dir).spawn();
            return;
        }
        let program = if cfg!(target_os = "windows") {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        if let Err(e) = std::process::Command::new(program).arg(dir).spawn() {
            eprintln!("asone: nie można otworzyć {}: {e}", dir.display());
        }
    }
    #[cfg(any(target_os = "android", target_arch = "wasm32"))]
    let _ = dir;
}

/// Skąd pobrano plik – adresy, które przeglądarki zapisują przy pobieraniu:
/// Linux/BSD `user.xdg.origin.url` / `user.xdg.referrer.url`, macOS `kMDItemWhereFroms`,
/// Windows `Zone.Identifier` (HostUrl / ReferrerUrl). Pary (etykieta, wartość).
pub fn download_origin(path: &Path) -> Vec<(String, String)> {
    #[allow(unused_mut)]
    let mut out: Vec<(String, String)> = Vec::new();
    let _ = path;
    #[cfg(all(unix, not(target_os = "android"), not(target_arch = "wasm32")))]
    {
        let get = |name: &str| xattr::get(path, name).ok().flatten();
        for (name, label) in [("user.xdg.origin.url", t!("Pobrano z")), ("user.xdg.referrer.url", t!("Strona, z której pobrano"))] {
            if let Some(v) = get(name) {
                let v = String::from_utf8_lossy(&v).trim_matches(char::from(0)).trim().to_string();
                if !v.is_empty() {
                    out.push((label.into(), v));
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(plist) = get("com.apple.metadata:kMDItemWhereFroms") {
                for (i, url) in printable_urls(&plist).into_iter().enumerate() {
                    out.push((if i == 0 { t!("Pobrano z") } else { t!("Strona, z której pobrano") }.into(), url));
                }
            }
            if let Some(q) = get("com.apple.quarantine") {
                let q = String::from_utf8_lossy(&q).into_owned();
                if let Some(agent) = q.split(';').nth(2).filter(|a| !a.is_empty()) {
                    out.push((t!("Pobrane przez").into(), agent.to_string()));
                }
            }
        }
    }
    #[cfg(windows)]
    {
        if let Ok(text) = std::fs::read_to_string(format!("{}:Zone.Identifier", path.display())) {
            for line in text.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("HostUrl=") {
                    out.push((t!("Pobrano z").into(), v.to_string()));
                } else if let Some(v) = line.strip_prefix("ReferrerUrl=") {
                    out.push((t!("Strona, z której pobrano").into(), v.to_string()));
                } else if line == "ZoneId=3" {
                    out.push((t!("Strefa").into(), "Internet".into()));
                }
            }
        }
    }
    out
}

/// Ciągi „http…” z binarnego plistu (macOS `kMDItemWhereFroms`).
#[cfg(target_os = "macos")]
fn printable_urls(bytes: &[u8]) -> Vec<String> {
    let mut urls = Vec::new();
    let mut i = 0;
    while let Some(p) = bytes[i..].windows(4).position(|w| w == b"http") {
        let start = i + p;
        let end = bytes[start..].iter().position(|&c| !(0x21..0x7f).contains(&c)).map_or(bytes.len(), |e| start + e);
        urls.push(String::from_utf8_lossy(&bytes[start..end]).into_owned());
        i = end;
    }
    urls
}

/// Otwiera URL w domyślnej przeglądarce internetowej (desktop/flatpak/wasm).
/// Linux/BSD: wygląd pulpitu z portalu (`org.freedesktop.appearance` / `color-scheme`):
/// `Some(true)` – ciemny, `Some(false)` – jasny albo bez preferencji, `None` – brak portalu.
#[cfg(all(unix, not(any(target_os = "android", target_os = "macos"))))]
pub fn desktop_prefers_dark() -> Option<bool> {
    use zbus::zvariant::{OwnedValue, Value};
    fn number(v: &Value<'_>) -> Option<u32> {
        match v {
            Value::U32(n) => Some(*n),
            Value::Value(inner) => number(inner),
            _ => None,
        }
    }
    let conn = zbus::blocking::Connection::session().ok()?;
    let read = |method: &str| -> Option<u32> {
        let reply = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                method,
                &("org.freedesktop.appearance", "color-scheme"),
            )
            .ok()?;
        let value: OwnedValue = reply.body().deserialize().ok()?;
        number(&value)
    };
    // ReadOne (nowsze portale) albo Read (wartość w podwójnym wariancie).
    read("ReadOne").or_else(|| read("Read")).map(|scheme| scheme == 1)
}

/// Film promocyjny na stronie (WebGPU) – w języku interfejsu.
pub fn promo_url() -> String {
    format!("https://asone.lmk.one/promo/?lang={}", if crate::i18n::is_english() { "en" } else { "pl" })
}

pub fn open_url(url: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let in_flatpak = Path::new("/.flatpak-info").exists();
        if in_flatpak && std::process::Command::new("flatpak-spawn").args(["--host", "xdg-open", url]).spawn().is_ok() {
            return;
        }
        let program = if cfg!(target_os = "windows") {
            "explorer"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        if let Err(e) = std::process::Command::new(program).arg(url).spawn() {
            eprintln!("asone: nie można otworzyć URL {url}: {e}");
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(win) = web_sys::window() {
            let _ = win.open_with_url_and_target(url, "_blank");
        }
    }
}

/// Bieżąca data lokalna (do automatycznego dopisywania w nazwach plików) bez ciężkich zależności.
pub fn local_date() -> asone_core::naming::Date {
    #[cfg(target_arch = "wasm32")]
    {
        let d = js_sys::Date::new_0();
        return asone_core::naming::Date { year: d.get_full_year() as i32, month: (d.get_month() + 1) as u8, day: d.get_date() as u8 };
    }
    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        #[repr(C)]
        struct Tm {
            sec: std::ffi::c_int,
            min: std::ffi::c_int,
            hour: std::ffi::c_int,
            mday: std::ffi::c_int,
            mon: std::ffi::c_int,
            year: std::ffi::c_int,
            wday: std::ffi::c_int,
            yday: std::ffi::c_int,
            isdst: std::ffi::c_int,
            // Zapas na pola rozszerzeń (tm_gmtoff, tm_zone na glibc/BSD/macOS/bionic).
            _extra: [usize; 4],
        }
        unsafe extern "C" {
            fn time(tloc: *mut i64) -> i64;
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        // SAFETY: `time` i `localtime_r` to standardowe funkcje POSIX; struktura `Tm`
        // odpowiada początkowi `struct tm` z zapasem na rozszerzenia platformowe.
        unsafe {
            let now = time(std::ptr::null_mut());
            let mut tm = std::mem::zeroed::<Tm>();
            if !localtime_r(&now, &mut tm).is_null() && (0..=11).contains(&tm.mon) && (1..=31).contains(&tm.mday) {
                return asone_core::naming::Date { year: tm.year + 1900, month: (tm.mon + 1) as u8, day: tm.mday as u8 };
            }
        }
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            millis: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(lp: *mut SystemTimeWin);
        }
        let mut st = SystemTimeWin { year: 0, month: 0, day_of_week: 0, day: 0, hour: 0, minute: 0, second: 0, millis: 0 };
        // SAFETY: `GetLocalTime` wypełnia przekazaną strukturę `SYSTEMTIME`.
        unsafe { GetLocalTime(&mut st) };
        if (1..=12).contains(&st.month) && (1..=31).contains(&st.day) {
            return asone_core::naming::Date { year: i32::from(st.year), month: st.month as u8, day: st.day as u8 };
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        asone_core::naming::Date::from_unix_days(secs.div_euclid(86_400))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lokalna_data_jest_poprawna() {
        let d = local_date();
        assert!(d.year >= 2024 && d.year <= 2100, "rok: {}", d.year);
        assert!((1..=12).contains(&d.month), "miesiąc: {}", d.month);
        assert!((1..=31).contains(&d.day), "dzień: {}", d.day);
    }
}
