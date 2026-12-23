//! Główny stan aplikacji. Układ okna (styl Photoshop): pasek tytułu z menu,
//! górny pasek eksportu, lewy pasek narzędzi, prawy inspektor i centralny dok zakładek.

mod files;
mod inspector;
mod metadata;
mod panels;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use asone_core::naming::NamingOptions;
use crossbeam_channel::{Receiver, Sender};
use egui::{Key, Ui};
use egui_dock::{DockArea, DockState};

use crate::ai::{AiWorker, DownloadMsg, OnnxBackgroundRemover};
use crate::canvas::{BrushSettings, Tool, zoom_at};
use crate::document::{AiState, DocId, Document, LoadState, PxRect, ThumbState, fill_rect, union_opt};
use crate::export::ExportMsg;
use crate::loader::{LoadResult, Loader};
use crate::platform::{self, ImageSource, Instant, PickerEvent, Pickers, Tasks};
use crate::prefs::{DownloadView, PrefsDialog};
use crate::renderer::GpuShared;
use crate::settings::{STORAGE_KEY, Settings};
use crate::tabs::{AppTab, RecentPreview, Viewer, photo_tab_order, reorder_list_by_tabs, reorder_photo_tabs};
use crate::theme;
use crate::titlebar::{self, MenuAction};

pub(crate) enum ReportEntry {
    Saved { name: String, bytes: u64, size: [u32; 2], quality: u8, format: asone_core::format::OutputFormat, notes: Vec<String> },
    Failed { name: String, error: String },
}

/// „Zapisz” w toku: zdjęcie i wynik z wątku zapisu.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub(crate) struct SaveJob {
    id: DocId,
    rx: Receiver<Result<crate::export::SavedInPlace, String>>,
}

pub(crate) struct ExportJob {
    rx: Receiver<ExportMsg>,
    total: usize,
    entries: Vec<ReportEntry>,
    out_dir: Option<PathBuf>,
    archive_stem: String,
    started_name: String,
    started_name_epoch: u64,
}

pub(crate) struct ExportReport {
    entries: Vec<ReportEntry>,
    elapsed: Duration,
    out_dir: Option<PathBuf>,
    archive_stem: String,
}

/// Wyniki operacji w tle (auto-kadr, ZIP, PDF).
pub(crate) enum OpsMsg {
    Toast(String, bool),
    AutoCrop { id: DocId, rect: Option<PxRect> },
}

/// Pobieranie modelu AI w toku.
pub(crate) struct AiDownload {
    rx: Receiver<DownloadMsg>,
    model: crate::settings::ModelFile,
    done: u64,
    total: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AboutTab {
    #[default]
    About,
    Contributors,
    Models,
}

/// Propozycja nowej nazwy ze schowka, gdy w polu „Wklej nazwę” jest już inny tekst.
#[derive(Clone, Debug)]
pub(crate) struct PasteConfirm {
    /// Oryginalny oczyszczony tekst ze schowka (do zapamiętania po kliknięciu „Zostaw obecną”).
    pub source_clip: String,
    /// Proponowana nowa nazwa (edytowalna w oknie potwierdzenia).
    pub proposed: String,
    /// Checkbox „Nie wklejaj już nazwy automatycznie w tej sesji”.
    pub pause_session: bool,
}

#[derive(Default)]
pub(crate) struct Dialogs {
    delete: Option<Vec<DocId>>,
    clear_list: bool,
    /// „Zmień tylko nazwę”: podgląd zmian do potwierdzenia.
    rename: Option<Vec<(DocId, asone_core::rename::RenamePlan)>>,
    /// Auto-wklejanie ze schowka przy istniejącej nazwie w polu.
    paste_confirm: Option<PasteConfirm>,
    about: bool,
    about_tab: AboutTab,
    shortcuts: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum HoverPasteDecision {
    Ignore,
    PasteDirectly(String),
    AskConfirm(String),
}

pub(crate) fn normalize_clipboard_name(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decide_hover_paste(current_name: &str, raw_clipboard: &str, ignored_clip: Option<&str>, paused_session: bool) -> HoverPasteDecision {
    if paused_session {
        return HoverPasteDecision::Ignore;
    }
    let clip = normalize_clipboard_name(raw_clipboard);
    if clip.is_empty() {
        return HoverPasteDecision::Ignore;
    }
    let current = normalize_clipboard_name(current_name);
    if current.is_empty() {
        return HoverPasteDecision::PasteDirectly(clip);
    }
    if current == clip || ignored_clip == Some(clip.as_str()) {
        return HoverPasteDecision::Ignore;
    }
    HoverPasteDecision::AskConfirm(clip)
}

pub struct AsOneApp {
    dock: DockState<AppTab>,
    dock_style: egui_dock::Style,
    docs: HashMap<DocId, Document>,
    /// Kolejność plików – wspólna dla listy i zakładek ze zdjęciami.
    order: Vec<DocId>,
    last_tabs: Vec<DocId>,
    selected: HashSet<DocId>,
    next_id: u64,

    settings: Settings,
    applied_scale: u32,
    /// Wygląd systemu przy ostatnim ustawieniu motywu (motyw „Jak w systemie” śledzi zmiany).
    applied_system_dark: bool,
    applied_decorations: Option<bool>,
    prefs: PrefsDialog,

    base_name: String,
    name_epoch: u64,
    out_dir: Option<PathBuf>,
    /// Wykrywanie wejścia kursora nad pole „Wklej nazwę” i stan sesji auto-wklejania.
    name_field_hovered: bool,
    window_was_focused: bool,
    auto_paste_paused_session: bool,
    hover_ignored_clip: Option<String>,

    tool: Tool,
    brush: BrushSettings,
    inspection: bool,
    active_doc: Option<DocId>,
    copy_crop_too: bool,
    folder_input: String,
    /// Ekran startowy: podglądy folderów z „Ostatnich”.
    recent_previews: HashMap<String, RecentPreview>,
    /// Polecenie dla edycji AI (Replicate) z panelu.
    ai_prompt: String,
    /// Wybrana zakładka w sekcji „Narzędzia AI”.
    ai_tool: AiTool,
    /// Samoaktualizacja AppImage.
    #[cfg(not(target_arch = "wasm32"))]
    update: Option<UpdateState>,
    #[cfg(not(target_arch = "wasm32"))]
    update_rx: Option<Receiver<UpdateMsg>>,
    /// Pobieranie pliku dodatku z Preferencji: numer na liście `addon_store::ADDONS`, stan i wynik z wątku.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    addon_download: (usize, crate::addon_store::Download),
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    addon_rx: Option<Receiver<Result<PathBuf, String>>>,
    /// „Zainstaluj” / „Uruchom” / „Odinstaluj” mostka na stałe w toku – wynik z wątku (portal Flatpaka może czekać
    /// na decyzję użytkownika).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    bridge_rx: Option<Receiver<Result<(), String>>>,
    /// Android: dokąd trafi tekst z systemowego okna edycji.
    #[cfg(target_os = "android")]
    text_target: platform::TextTarget,

    gpu: Option<Arc<GpuShared>>,
    loader: Loader,
    ai: AiWorker,
    pickers: Pickers,
    ops: Tasks,
    ops_tx: Sender<OpsMsg>,
    ops_rx: Receiver<OpsMsg>,
    /// Pliki czekające na wybór miejsca zapisu ZIP/PDF.
    pending_save: Vec<PathBuf>,
    pending_pdf: Vec<DocId>,
    export: Option<ExportJob>,
    /// „Zapisz” (nadpisanie otwartych plików) w toku.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    saving: Vec<SaveJob>,
    /// Jedno okno programu: nasłuch na pliki z kolejnych uruchomień (gdy włączone w Preferencjach).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    instance: crate::instance::InstanceState,
    /// Odbiornik dodatku przeglądarki (gdy włączony w Preferencjach).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    addons: crate::addons::ReceiverState,
    /// Pytanie dodatku o połączenie, dla którego okno już wysunięto na wierzch.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pair_shown: Option<u64>,
    /// Zewnętrzny dodatek pasujący do tego pytania (nazwa, wersja, podpis); `None` – do policzenia na nowo
    /// (nowe pytanie albo zmiana dodatków w Preferencjach).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pair_plugin: Option<Option<String>>,
    /// Czy okno miało fokus w poprzedniej klatce – po powrocie do okna opis dodatku liczony od nowa.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pair_focused: bool,
    /// Zewnętrzne dodatki w katalogu danych i ich lista dla Preferencji (odczyt przy otwarciu sekcji).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    plugins: crate::plugins::Plugins,
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    plugin_list: Option<crate::plugins::PluginList>,
    report: Option<ExportReport>,
    ai_download: Option<AiDownload>,
    dialogs: Dialogs,
    toast: Option<(String, bool, Instant)>,
    /// Ustawienia zastosowane w Preferencjach – zapis na dysk w następnej klatce, bez czekania na autozapis
    /// (mostek na stałe czyta z pliku folder na zdjęcia z dodatku).
    save_now: bool,
    /// Prawy panel: „Narzędzia” albo „Metadane”.
    inspector_tab: InspectorTab,
    /// Wąskie okno (telefon w pionie): panel Narzędzia/Metadane zwinięty do samego paska.
    inspector_collapsed: bool,
    /// Android: zdjęcia z okna wyboru, zanim przyjdzie koniec wyboru.
    #[cfg(target_os = "android")]
    android_picked: Vec<ImageSource>,
    /// Android: ostatnio ustawiony kolor ikon paska stanu (jasny motyw = ciemne ikony).
    #[cfg(target_os = "android")]
    android_light_bars: Option<bool>,
    meta: HashMap<DocId, metadata::MetaState>,
    meta_channel: metadata::MetaChannel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InspectorTab {
    #[default]
    Tools,
    Metadata,
}

/// Samoaktualizacja AppImage: stan paska u góry okna.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum UpdateState {
    Available(crate::update::Release),
    Downloading { version: String, progress: std::sync::Arc<std::sync::atomic::AtomicU32> },
    Ready { path: PathBuf, version: String },
    Failed(String),
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum UpdateMsg {
    Checked { result: Result<Option<crate::update::Release>, String>, manual: bool },
    Installed(Result<(PathBuf, String), String>),
}

/// Zakładki sekcji „Narzędzia AI” w panelu (kolejne narzędzia dochodzą jako kolejne zakładki).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AiTool {
    /// Retusz LaMa (lokalnie).
    #[default]
    Lama,
    /// Powiększanie waifu2x (lokalnie).
    Waifu2x,
    /// Edycja poleceniem przez Replicate (online, płatna).
    Replicate,
}

/// Wąskie okno w pionie (telefon trzymany pionowo, zwężone okno): panel Narzędzia/Metadane
/// idzie na dół pod zdjęcie, a ekran startowy układa przyciski jeden pod drugim.
pub(crate) fn narrow_layout(ctx: &egui::Context) -> bool {
    let r = ctx.content_rect();
    r.width() < 760.0 && r.height() > r.width() * 1.05
}

/// Układ startowy: „Opcje listy” nad „Listą plików”; zdjęcia otwierają się obok (po prawej).
/// Telefon: wszystko jako zakładki na jednym pasku (bez wąskich kolumn).
fn default_dock() -> DockState<AppTab> {
    if platform::COMPACT_LAYOUT {
        return DockState::new(vec![AppTab::FileList, AppTab::ListTools]).with_translations(dock_translations());
    }
    let mut dock = DockState::new(vec![AppTab::FileList]).with_translations(dock_translations());
    // Ułamek dotyczy górnej części (tu: Opcje listy).
    dock.main_surface_mut().split_above(egui_dock::NodeIndex::root(), 0.2, vec![AppTab::ListTools]);
    dock
}

/// Napisy menu doku w bieżącym języku (egui_dock ma tylko angielskie – polskie uzupełniamy).
fn dock_translations() -> egui_dock::Translations {
    let mut t = egui_dock::Translations::english();
    if crate::i18n::is_english() {
        return t;
    }
    t.tab_context_menu.close_button = t!("Zamknij").into();
    t.tab_context_menu.eject_button = t!("Odłącz").into();
    t.tab_context_menu.hide_tab_bar_button = t!("Ukryj pasek zakładek").into();
    t.tab_context_menu.show_tab_bar_button = t!("Pokaż pasek zakładek").into();
    t.leaf.close_button_disabled_tooltip = t!("Tej zakładki nie można zamknąć").into();
    t.leaf.close_all_button = t!("Zamknij wszystkie").into();
    t.leaf.close_all_button_disabled_tooltip = t!("Niektórych zakładek nie można zamknąć").into();
    t.leaf.minimize_button = t!("Zwiń").into();
    t
}

impl AsOneApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        #[allow(unused_mut)]
        let mut settings: Settings =
            cc.storage.and_then(|s| s.get_string(STORAGE_KEY)).map(|text| crate::settings::settings_from_ron(&text)).unwrap_or_default();
        crate::i18n::set_language(settings.language);
        if settings.hf_token.trim().is_empty() {
            if let Ok(tok) = std::env::var("HF_TOKEN") {
                settings.hf_token = tok;
            } else if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
                let flatpak_ron = home.join(".local/share/io.github.lucasterg.asone/app.ron");
                if let Ok(content) = std::fs::read_to_string(&flatpak_ron)
                    && let Some(pos) = content.find("hf_token:\\\"")
                {
                    let rem = &content[pos + 11..];
                    if let Some(end) = rem.find("\\\"") {
                        let tok = &rem[..end];
                        if !tok.is_empty() {
                            settings.hf_token = tok.to_string();
                        }
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            crate::web::register_context(ctx);
            if let Some(theme) = crate::web::url_params().theme {
                settings.theme = theme;
            }
        }
        theme::watch_system_scheme(ctx);
        theme::apply(ctx, &settings.appearance(theme::system_dark(ctx)));
        egui_extras::install_image_loaders(ctx);
        theme::install_fonts(ctx);
        // Ctrl+0 / Ctrl+1 / Ctrl± obsługujemy sami (zdjęcie vs. skala interfejsu).
        ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let gpu = cc.wgpu_render_state.as_ref().map(GpuShared::new);
        #[cfg(target_os = "android")]
        crate::android::set_context(ctx);
        let remover = Arc::new(OnnxBackgroundRemover::default());
        let (ops_tx, ops_rx) = crossbeam_channel::unbounded();
        let mut app = Self {
            dock: default_dock(),
            dock_style: theme::dock_style(&theme::current_style(ctx)),
            docs: HashMap::new(),
            order: Vec::new(),
            last_tabs: Vec::new(),
            selected: HashSet::new(),
            next_id: 1,
            applied_scale: 0,
            applied_system_dark: false,
            applied_decorations: None,
            prefs: PrefsDialog::default(),
            base_name: String::new(),
            name_epoch: 0,
            out_dir: cfg!(target_os = "android").then(|| PathBuf::from(platform::ANDROID_DEFAULT_OUTPUT)),
            name_field_hovered: false,
            window_was_focused: false,
            auto_paste_paused_session: false,
            hover_ignored_clip: None,
            tool: Tool::Move,
            brush: BrushSettings::default(),
            inspection: false,
            active_doc: None,
            copy_crop_too: false,
            folder_input: platform::ANDROID_DEFAULT_INPUT.to_string(),
            loader: Loader::new(ctx.clone(), gpu.clone()),
            ai: AiWorker::new(remover, ctx.clone()),
            pickers: Pickers::new(ctx.clone()),
            ops: Tasks::new("ops", 2),
            ops_tx,
            ops_rx,
            pending_save: Vec::new(),
            pending_pdf: Vec::new(),
            gpu,
            export: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            saving: Vec::new(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            instance: crate::instance::InstanceState::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            addons: crate::addons::ReceiverState::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            pair_shown: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            pair_plugin: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            pair_focused: false,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            plugins: crate::plugins::Plugins::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            plugin_list: None,
            report: None,
            ai_download: None,
            dialogs: Dialogs::default(),
            toast: None,
            save_now: false,
            inspector_tab: InspectorTab::default(),
            inspector_collapsed: false,
            #[cfg(target_os = "android")]
            android_picked: Vec::new(),
            #[cfg(target_os = "android")]
            android_light_bars: None,
            meta: HashMap::new(),
            recent_previews: HashMap::new(),
            ai_prompt: String::new(),
            ai_tool: AiTool::default(),
            #[cfg(not(target_arch = "wasm32"))]
            update: None,
            #[cfg(not(target_arch = "wasm32"))]
            update_rx: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            addon_download: Default::default(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            addon_rx: None,
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            bridge_rx: None,
            #[cfg(target_os = "android")]
            text_target: platform::TextTarget::Name,
            meta_channel: metadata::MetaChannel::default(),
            settings,
        };
        app.apply_view_settings(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        if app.settings.check_updates && crate::update::appimage_path().is_some() {
            app.check_updates(ctx, false);
        }
        app
    }

    /// Pliki z wiersza poleceń / „Otwórz za pomocą” oraz opcjonalna nazwa (`--name`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_launch(mut self, launch: crate::LaunchArgs) -> Self {
        self.apply_launch(launch);
        self
    }

    /// Nazwa i pliki z uruchomienia (wiersz poleceń albo kolejne uruchomienie w trybie jednego okna).
    /// Nazwa dotyczy całego okna, także zdjęć otwartych wcześniej – zob. [`launch_name_applies`].
    #[cfg(not(target_arch = "wasm32"))]
    fn apply_launch(&mut self, launch: crate::LaunchArgs) {
        let paths_given = !launch.paths.is_empty();
        let files = asone_core::imageio::expand_paths(launch.paths);
        if let Some(name) = launch.name
            && launch_name_applies(paths_given, &files)
        {
            self.apply_name(&name);
        }
        self.open_files(files);
    }

    pub(super) fn bump_name_epoch(&mut self) {
        self.name_epoch = self.name_epoch.wrapping_add(1);
    }

    fn apply_name(&mut self, raw: &str) -> bool {
        let line = normalize_clipboard_name(raw);
        if line.is_empty() {
            return false;
        }
        self.base_name = line;
        self.bump_name_epoch();
        self.hover_ignored_clip = None;
        self.dialogs.paste_confirm = None;
        true
    }

    /// Zdjęcia (już po rozwinięciu folderów) na listę i od razu do zakładek.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.open_sources(files.into_iter().map(ImageSource::Path).collect(), 0);
    }

    /// Zdjęcia na listę i od razu do zakładek – pliki z uruchomienia albo z „Udostępnij → AsOne”
    /// (Android). `skipped` – ilu nie udało się odczytać (do komunikatu).
    #[cfg(not(target_arch = "wasm32"))]
    fn open_sources(&mut self, sources: Vec<ImageSource>, skipped: usize) {
        let keys: Vec<String> = sources.iter().map(ImageSource::key).collect();
        self.add_sources(sources, skipped);
        // Także zdjęcia, które już były na liście (np. po zamknięciu zakładki) – open_doc
        // tylko aktywuje istniejącą zakładkę, bez duplikatu.
        // Klucz ścieżki to `canonicalize` (zapytanie do dysku) – liczony raz na zdjęcie z listy,
        // a nie przy każdym porównaniu (setki plików z „Otwórz za pomocą”).
        // Przy powtórzonym kluczu – pierwsze zdjęcie w kolejności listy (jak wcześniej `find`).
        let mut by_key: HashMap<String, DocId> = HashMap::new();
        for id in &self.order {
            if let Some(d) = self.docs.get(id) {
                by_key.entry(d.source.key()).or_insert(*id);
            }
        }
        let ids: Vec<DocId> = keys.iter().filter_map(|k| by_key.get(k).copied()).collect();
        for id in ids {
            self.open_doc(id);
        }
    }

    /// Jedno okno programu: włącza / wyłącza nasłuch według Preferencji, a pliki z kolejnego
    /// uruchomienia (np. „Otwórz” w Dolphinie) otwiera tutaj i wyciąga okno na wierzch.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn poll_instance(&mut self, ctx: &egui::Context) {
        // Wyłączenie opcji zatrzymuje nasłuch, a przyjęte już pliki zostają w kolejce do otwarcia.
        if let Some(error) = self.instance.sync(self.settings.single_instance, ctx) {
            self.toast(t!("Jedno okno programu: {e}", e = error), true);
        }
        let mut any = false;
        while let Some(launch) = self.instance.try_recv() {
            any = true;
            self.apply_launch(launch);
        }
        if any {
            bring_to_front(ctx);
        }
    }

    /// Dodatek przeglądarki: nasłuch według Preferencji; zdjęcia i nazwa z dodatku otwierają się tutaj
    /// tak jak pliki z kolejnego uruchomienia (zob. [`Self::apply_launch`]).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn poll_addons(&mut self, ctx: &egui::Context) {
        self.addons.sync(self.settings.addons_receive, &self.settings.addons_folder, ctx);
        // Mostek na stałe pyta o połączenie dodatku przez plik – okno sprawdza go także bez ruchu w oknie.
        if let Some(every) = self.addons.bridge_poll_interval() {
            ctx.request_repaint_after(every);
        }
        let mut any = false;
        while let Some(launch) = self.addons.try_recv() {
            any = true;
            self.apply_launch(launch);
        }
        if any {
            bring_to_front(ctx);
        }
    }

    /// „Połącz z AsOne” w dodatku: okno wysuwa się na wierzch i pyta o zgodę.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn pair_dialog(&mut self, ctx: &egui::Context) {
        // Dodatki mogły się zmienić w innym oknie AsOne – po powrocie do okna opis od nowa (nie w każdej klatce).
        let focused = ctx.input(|i| i.focused);
        if focused && !self.pair_focused {
            self.pair_plugin = None;
        }
        self.pair_focused = focused;
        let Some(request) = self.addons.pending_question() else {
            self.pair_shown = None;
            return;
        };
        if self.pair_shown != Some(request.id) {
            self.pair_shown = Some(request.id);
            self.pair_plugin = None;
            bring_to_front(ctx);
        }
        let plugins = &self.plugins;
        let plugin = self
            .pair_plugin
            .get_or_insert_with(|| {
                plugins
                    .for_origin(&request.origin)
                    .map(|(m, signer)| format!("{} {} ({})", m.name, m.version, crate::plugins::signer_label(&signer)))
            })
            .clone();
        let pal = theme::p();
        let mut answer = None;
        egui::Window::new(t!("Połączyć dodatek z AsOne?"))
            .id(egui::Id::new("asone_addon_pair"))
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("Dodatek przeglądarki chce wysyłać zdjęcia i nazwy produktów do tego okna AsOne."));
                ui.add_space(6.0);
                egui::Grid::new("addon_pair_grid").num_columns(2).spacing(egui::vec2(10.0, 4.0)).show(ui, |ui| {
                    let dash = |s: &str| if s.is_empty() { "—".to_string() } else { s.to_string() };
                    ui.colored_label(pal.text_dim, t!("Przeglądarka:"));
                    ui.label(dash(&request.browser));
                    ui.end_row();
                    ui.colored_label(pal.text_dim, t!("Dodatek:"));
                    ui.label(dash(format!("{} {}", request.addon, request.version).trim()));
                    ui.end_row();
                    ui.colored_label(pal.text_dim, t!("Identyfikator:"));
                    ui.monospace(crate::prefs::extension_id(&request.origin));
                    ui.end_row();
                    if let Some(plugin) = &plugin {
                        ui.colored_label(pal.text_dim, t!("Zewnętrzny dodatek:"));
                        ui.label(plugin);
                        ui.end_row();
                    }
                });
                if request.replaces {
                    ui.add_space(4.0);
                    ui.colored_label(
                        pal.warning,
                        t!("Ten dodatek jest już połączony w tej przeglądarce – nowe połączenie zastąpi poprzednie."),
                    );
                }
                ui.add_space(6.0);
                ui.colored_label(
                    pal.text_dim,
                    egui::RichText::new(t!("Zezwól tylko wtedy, gdy przed chwilą kliknięto „Połącz z AsOne” w Opcjach dodatku.")).small(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(t!("Zezwól")).clicked() {
                        answer = Some(true);
                    }
                    if ui.button(t!("Odrzuć")).clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(allow) = answer {
            self.addons.answer_question(request.id, allow);
        }
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    fn pair_dialog(&mut self, _ctx: &egui::Context) {}

    /// Stan odbiornika dla Preferencji – tylko przy otwartej sekcji.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn addons_view(&mut self) -> Option<crate::prefs::AddonsView> {
        if !self.prefs.open || self.prefs.section != crate::settings::PrefsSection::Addons {
            return None;
        }
        if let Some(rx) = &self.addon_rx {
            use crate::addon_store::Download;
            use crossbeam_channel::TryRecvError;
            let done = match rx.try_recv() {
                Ok(Ok(path)) => Some(Download::Done(path)),
                Ok(Err(e)) => Some(Download::Failed(e)),
                // Wątek skończył bez wyniku – przycisk „Pobierz” znowu działa.
                Err(e @ TryRecvError::Disconnected) => Some(Download::Failed(t!("Pobieranie: {e}", e = e))),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(done) = done {
                self.addon_rx = None;
                self.addon_download.1 = done;
            }
        }
        Some(crate::prefs::AddonsView {
            enabled: self.settings.addons_receive,
            status: self.addons.status().clone(),
            paired: self.addons.paired(),
            default_folder: self.addons.default_folder().display().to_string(),
            bridge: crate::prefs::BridgeView {
                support: crate::bridge::support(),
                installed: crate::bridge::installed(),
                running: crate::bridge::running(),
                busy: self.bridge_rx.is_some(),
            },
            download: self.addon_download.clone(),
        })
    }

    /// „Pobierz” przy dodatku w Preferencjach: plik do folderu pobranych, w tle.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn start_addon_download(&mut self, ctx: &egui::Context, index: usize) {
        use crate::addon_store::{ADDONS, Download, Source, download};
        let Some(Source::File { url, sha256 }) = ADDONS.get(index).map(|addon| &addon.source) else { return };
        if self.addon_rx.is_some() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = ctx.clone();
        platform::spawn_detached("addon-download", move || {
            let _ = tx.send(download(url, sha256, &crate::addons::downloads_dir()));
            ctx.request_repaint();
        });
        self.addon_rx = Some(rx);
        self.addon_download = (index, Download::Running);
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    fn addons_view(&mut self) -> Option<crate::prefs::AddonsView> {
        None
    }

    /// Zewnętrzne dodatki dla Preferencji – tylko przy otwartej sekcji; lista czytana przy jej otwarciu i po zmianach.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn plugins_view(&mut self) -> Option<crate::prefs::PluginsView> {
        use crate::plugins::Source;
        use crate::prefs::{PluginRow, PluginStatus};
        if !self.prefs.open || self.prefs.section != crate::settings::PrefsSection::Plugins {
            self.plugin_list = None;
            return None;
        }
        let plugins = &self.plugins;
        let list = self.plugin_list.get_or_insert_with(|| plugins.list());
        let paired = self.addons.paired();
        let rows = list
            .items
            .iter()
            .map(|item| {
                let (path, folder) = match &item.source {
                    Source::Package(path) => (path.clone(), false),
                    Source::Folder(path) => (path.clone(), true),
                };
                match &item.loaded {
                    Ok((m, signer)) => PluginRow {
                        path,
                        folder,
                        title: Some(format!("{} {}", m.name, m.version)),
                        id: m.id.clone(),
                        signer: crate::plugins::signer_label(signer),
                        status: if item.active { PluginStatus::Active } else { PluginStatus::NeedsDeveloper },
                        browser: m
                            .chrome_id
                            .as_ref()
                            .map(|id| paired.addons.iter().any(|a| crate::prefs::extension_id(&a.origin) == id.as_str())),
                        network: m.network.clone(),
                        code: m.code.is_some(),
                    },
                    Err(e) => PluginRow {
                        path,
                        folder,
                        title: None,
                        id: String::new(),
                        signer: String::new(),
                        status: PluginStatus::Error(e.clone()),
                        browser: None,
                        network: Vec::new(),
                        code: false,
                    },
                }
            })
            .collect();
        Some(crate::prefs::PluginsView { developer: list.developer, rows, error: list.error.clone() })
    }

    #[cfg(any(target_arch = "wasm32", target_os = "android"))]
    fn plugins_view(&mut self) -> Option<crate::prefs::PluginsView> {
        None
    }

    /// Wynik „Załaduj…” w Preferencjach › Zewnętrzne dodatki.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn load_plugin(&mut self, path: &std::path::Path) {
        match self.plugins.load(path) {
            Ok(name) => self.toast(t!("Załadowano dodatek „{name}”", name = name), false),
            Err(e) => self.toast(t!("Nie udało się załadować dodatku: {e}", e = crate::i18n::tr_core(&e)), true),
        }
        self.plugins_changed();
    }

    /// Po zmianie dodatków (załadowanie, „Wyrzuć”, tryb dewelopera, „Wczytaj ponownie”): lista w Preferencjach
    /// i opis dodatku w otwartym pytaniu o połączenie liczone od nowa.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn plugins_changed(&mut self) {
        self.plugin_list = None;
        self.pair_plugin = None;
    }

    /// Android: zdarzenia z powłoki Kotlin (zdjęcia, schowek, tekst) i kolor ikon paska stanu.
    #[cfg(target_os = "android")]
    fn poll_android(&mut self) {
        use crate::android::Event;
        for event in crate::android::take_events() {
            match event {
                // Kotlin czyta zdjęcia po kolei (jeden wątek), więc w buforze są tylko zdjęcia bieżącego
                // odczytu – do jego zakończenia (PickFinished albo Shared).
                Event::Picked(source) => self.android_picked.push(source),
                Event::PickFinished { failed, .. } => {
                    let picked = std::mem::take(&mut self.android_picked);
                    self.pickers.inject(PickerEvent::Files(picked, failed));
                }
                Event::Shared { text, given, ok, failed } => {
                    if given > 0 {
                        // Od razu w zakładce – także gdy na liście są już inne zdjęcia.
                        let picked = std::mem::take(&mut self.android_picked);
                        self.open_sources(picked, failed);
                    }
                    match shared_text(&text, given, ok) {
                        SharedText::Name(name) => {
                            self.apply_name(&name);
                        }
                        SharedText::LinkOnly => {
                            self.toast(t!("Udostępniono tylko adres strony – zaznacz na stronie nazwę produktu i udostępnij ją"), false)
                        }
                        SharedText::Ignore => {}
                    }
                }
                Event::Clipboard(text) => self.pickers.inject(PickerEvent::Pasted { text, auto: false }),
                Event::Text(text) => match self.text_target {
                    platform::TextTarget::Name => {
                        self.base_name = text.trim().to_string();
                        self.bump_name_epoch();
                    }
                    platform::TextTarget::AiPrompt => self.ai_prompt = text.trim().to_string(),
                    target => self.prefs.set_text(target, text),
                },
            }
        }
        let light = !theme::p().is_dark();
        if self.android_light_bars != Some(light) {
            crate::android::set_light_system_bars(light);
            self.android_light_bars = Some(light);
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        // Komunikaty z asone-core (np. błędy zapisu) – w bieżącym języku.
        let text = text.into();
        let text = crate::i18n::tr_core(&text).into_owned();
        self.toast = Some((text, error, Instant::now()));
    }

    /// Motyw, skala interfejsu i pasek tytułu wg ustawień.
    fn apply_view_settings(&mut self, ctx: &egui::Context) {
        let system_dark = theme::system_dark(ctx);
        self.applied_system_dark = system_dark;
        theme::apply(ctx, &self.settings.appearance(system_dark));
        self.dock_style = theme::dock_style(&theme::current_style(ctx));
        self.dock.translations = dock_translations();
        if self.applied_scale != self.settings.ui_scale {
            ctx.set_zoom_factor(self.settings.ui_scale as f32 / 100.0);
            self.applied_scale = self.settings.ui_scale;
        }
        if cfg!(not(any(target_os = "macos", target_os = "android", target_arch = "wasm32"))) {
            let decorations = self.settings.system_title_bar;
            if self.applied_decorations != Some(decorations) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(decorations));
                self.applied_decorations = Some(decorations);
            }
        }
    }

    pub(super) fn naming_options(&self) -> NamingOptions {
        self.settings.naming_options(platform::local_date())
    }

    fn numbering(&self, open: &[DocId]) -> HashMap<DocId, (usize, Option<String>)> {
        let has_name = self.settings.has_effective_name(&self.base_name);
        let naming = self.naming_options();
        let start = self.settings.start_number.max(1) as usize;
        open.iter()
            .enumerate()
            .map(|(i, id)| {
                let version = self.docs.get(id).and_then(|d| d.version);
                (*id, (start + i, has_name.then(|| self.settings.output_file_name(&self.base_name, start + i, version, &naming))))
            })
            .collect()
    }

    fn handle_pasted_text(&mut self, text: String, auto: bool) {
        if !auto {
            if !self.apply_name(&text) {
                self.toast(t!("Schowek jest pusty"), true);
            }
            return;
        }
        if !self.settings.auto_paste_on_hover || self.dialogs.paste_confirm.is_some() {
            return;
        }
        match decide_hover_paste(&self.base_name, &text, self.hover_ignored_clip.as_deref(), self.auto_paste_paused_session) {
            HoverPasteDecision::Ignore => {}
            HoverPasteDecision::PasteDirectly(line) => {
                self.base_name = line;
                self.bump_name_epoch();
                self.hover_ignored_clip = None;
                self.toast(t!("Wklejono nazwę ze schowka"), false);
            }
            HoverPasteDecision::AskConfirm(line) => {
                self.dialogs.paste_confirm = Some(PasteConfirm { source_clip: line.clone(), proposed: line, pause_session: false });
            }
        }
    }

    /// Lista i zakładki mają jedną kolejność.
    fn sync_order(&mut self) {
        let tabs = photo_tab_order(&self.dock);
        if tabs == self.last_tabs {
            return;
        }
        let mut a = tabs.clone();
        let mut b = self.last_tabs.clone();
        a.sort();
        b.sort();
        if a == b {
            // Przeciągnięto zakładkę: lista idzie za zakładkami.
            reorder_list_by_tabs(&mut self.order, &tabs);
        } else {
            // Otwarto/zamknięto zakładkę: zakładki idą za listą.
            let open: HashSet<DocId> = tabs.iter().copied().collect();
            let desired: Vec<DocId> = self.order.iter().copied().filter(|d| open.contains(d)).collect();
            reorder_photo_tabs(&mut self.dock, &desired);
        }
        self.last_tabs = photo_tab_order(&self.dock);
    }

    fn update_active_doc(&mut self, open: &[DocId]) {
        if let Some((_, AppTab::Photo(id))) = self.dock.find_active_focused() {
            self.active_doc = Some(*id);
        }
        if self.active_doc.is_some_and(|id| !open.contains(&id)) {
            self.active_doc = open.last().copied();
        }
    }

    // --- Wyniki pracy w tle ----------------------------------------------------------------

    fn poll_background(&mut self, ctx: &egui::Context) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        {
            self.poll_saving();
            self.poll_instance(ctx);
            self.poll_addons(ctx);
        }
        for msg in self.loader.rx.try_iter().collect::<Vec<_>>() {
            match msg {
                LoadResult::FolderPreview { dir, exists, count, image } => {
                    let preview = if exists {
                        let thumb = image.map(|img| ctx.load_texture(format!("recent-{dir}"), img, egui::TextureOptions::LINEAR));
                        RecentPreview::Ready { count, thumb }
                    } else {
                        RecentPreview::Missing
                    };
                    self.recent_previews.insert(dir, preview);
                }
                LoadResult::Thumbnail { id, dims, image } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        let tex = ctx.load_texture(format!("thumb-{}", id.0), image, egui::TextureOptions::LINEAR);
                        doc.thumb = ThumbState::Ready(tex);
                        doc.dims = Some(dims);
                    }
                }
                LoadResult::Flattened { id, gpu, mask, ai_proxy, content, thumb, ai } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.busy = None;
                        doc.dims = Some([content.width(), content.height()]);
                        doc.gpu = Some(gpu);
                        doc.mask_cpu = mask;
                        doc.mask_dirty = None;
                        doc.downscaled_from = None;
                        doc.ai_proxy = Some(ai_proxy);
                        doc.edits = crate::document::EditParams { bg_color: doc.edits.bg_color, ..Default::default() };
                        doc.margins_linked = false;
                        doc.mask_touched = false;
                        doc.selection = None;
                        doc.overlay_image = None;
                        doc.overlay_texture = None;
                        doc.content = Some(content);
                        doc.thumb = ThumbState::Ready(ctx.load_texture(format!("thumb-{}", id.0), thumb, egui::TextureOptions::LINEAR));
                        doc.ai = AiState::Idle;
                        doc.load = LoadState::Ready;
                        doc.camera.needs_fit = true;
                        doc.reset_history();
                        let size = format!("{}×{}", doc.dims.map_or(0, |d| d[0]), doc.dims.map_or(0, |d| d[1]));
                        self.toast(
                            if ai {
                                t!("Edycja AI gotowa ({size} px) – oryginał: „Przywróć oryginał”", size = size)
                            } else {
                                t!("Zdjęcie spłaszczone – kadr obejmuje teraz całość (oryginał: „Przywróć oryginał”)").to_string()
                            },
                            false,
                        );
                    }
                }
                LoadResult::Repainted { id, gpu, ai_proxy, content, thumb, seconds } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.busy = None;
                        doc.gpu = Some(gpu);
                        doc.mask_dirty = None;
                        doc.ai_proxy = Some(ai_proxy);
                        doc.content = Some(content);
                        doc.thumb = ThumbState::Ready(ctx.load_texture(format!("thumb-{}", id.0), thumb, egui::TextureOptions::LINEAR));
                        doc.selection = None;
                        doc.load = LoadState::Ready;
                    }
                    self.toast(t!("Retusz LaMa gotowy ({s} s) – oryginał: „Przywróć oryginał”", s = format!("{seconds:.1}")), false);
                }
                LoadResult::Upscaled { id, gpu, ai_proxy, content, thumb, mask, scale, seconds } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.busy = None;
                        let size = [content.width(), content.height()];
                        doc.dims = Some(size);
                        doc.gpu = Some(gpu);
                        doc.mask_cpu = mask;
                        doc.mask_dirty = None;
                        doc.downscaled_from = None;
                        doc.ai_proxy = Some(ai_proxy);
                        doc.content = Some(content);
                        doc.thumb = ThumbState::Ready(ctx.load_texture(format!("thumb-{}", id.0), thumb, egui::TextureOptions::LINEAR));
                        // Kadr jest względny (zostaje); marginesy i warstwa są w px – rosną razem ze zdjęciem.
                        doc.edits.margins = doc.edits.margins.map(|m| m * scale);
                        doc.edits.overlay = doc.edits.overlay.map(|r| r.map(|v| v * scale as f32));
                        doc.selection = None;
                        doc.load = LoadState::Ready;
                        doc.camera.needs_fit = true;
                        doc.reset_history();
                        self.toast(
                            t!(
                                "waifu2x: {w}×{h} px ({s} s) – oryginał: „Przywróć oryginał”",
                                w = size[0],
                                h = size[1],
                                s = format!("{seconds:.1}")
                            ),
                            false,
                        );
                    }
                }
                LoadResult::FlattenFailed { id, error } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.busy = None;
                        doc.load = LoadState::Ready;
                    }
                    self.toast(error, true);
                }
                LoadResult::Full { id, gpu, mask, has_alpha, downscaled_from, ai_proxy } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.dims.get_or_insert(downscaled_from.unwrap_or(gpu.size));
                        doc.gpu = Some(gpu);
                        doc.mask_cpu = mask;
                        doc.mask_dirty = None;
                        doc.downscaled_from = downscaled_from;
                        doc.ai_proxy = Some(ai_proxy);
                        doc.load = LoadState::Ready;
                        doc.camera.needs_fit = true;
                        if has_alpha {
                            doc.edits.use_bg_removal = true;
                            doc.mask_touched = true;
                        }
                        doc.reset_history();
                    }
                }
                LoadResult::Failed { id, thumbnail, error } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        if thumbnail {
                            doc.thumb = ThumbState::Failed(error);
                        } else {
                            doc.load = LoadState::Failed(error);
                        }
                    }
                }
            }
        }

        for msg in self.ai.rx.try_iter().collect::<Vec<_>>() {
            self.ai.job_finished();
            match msg {
                crate::ai::AiResult::Done { id, mask } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        if let Some(size) = doc.src_size().filter(|s| mask.len() == s[0] as usize * s[1] as usize) {
                            doc.begin_mask_change();
                            doc.mask_cpu = mask;
                            doc.mask_dirty = Some(PxRect { x0: 0, y0: 0, x1: size[0], y1: size[1] });
                            doc.edits.use_bg_removal = true;
                            doc.mask_touched = true;
                        }
                        doc.ai = AiState::Idle;
                    }
                }
                crate::ai::AiResult::Failed { id, error } => {
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.ai = AiState::Failed(error);
                    }
                }
            }
        }

        self.ai.release_when_idle();
        self.poll_metadata();
        #[cfg(target_os = "android")]
        self.poll_android();

        for event in self.pickers.rx.try_iter().collect::<Vec<_>>() {
            match event {
                PickerEvent::Files(sources, skipped) => self.add_sources(sources, skipped),
                PickerEvent::OutputFolder(dir) => self.out_dir = Some(dir),
                PickerEvent::AddonsFolder(dir) => self.prefs.set_addons_folder(dir),
                #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
                PickerEvent::Plugin(path) => self.load_plugin(&path),
                #[cfg(any(target_arch = "wasm32", target_os = "android"))]
                PickerEvent::Plugin(_) => {}
                PickerEvent::OverlayImage(id, result) => match result {
                    Ok(img) => {
                        if let Some(doc) = self.docs.get_mut(&id) {
                            doc.set_overlay(img);
                            self.tool = Tool::Move;
                        }
                    }
                    Err(e) => self.toast(e, true),
                },
                PickerEvent::Pasted { text, auto } => self.handle_pasted_text(text, auto),
                PickerEvent::SaveTarget(kind, path) => self.save_archive(kind, path),
                PickerEvent::ModelFile(path) => self.prefs.set_model_path(path),
            }
        }

        for msg in self.ops_rx.try_iter().collect::<Vec<_>>() {
            match msg {
                OpsMsg::Toast(text, error) => self.toast(text, error),
                OpsMsg::AutoCrop { id, rect } => match (rect, self.docs.get_mut(&id)) {
                    (Some(r), Some(doc)) => {
                        if let Some(src) = doc.src_size() {
                            doc.edits.set_crop_px(r, src);
                            let msg = t!("Kadr do obiektu: {w} × {h} px", w = r.width(), h = r.height());
                            self.toast(msg, false);
                        }
                    }
                    (None, Some(_)) => self.toast(t!("Nie znaleziono obiektu na jasnym tle"), true),
                    _ => {}
                },
            }
        }

        if let Some(dl) = &mut self.ai_download {
            let mut finished = None;
            for msg in dl.rx.try_iter() {
                match msg {
                    DownloadMsg::Progress { done, total } => {
                        dl.done = done;
                        dl.total = total;
                    }
                    DownloadMsg::Done(path) => finished = Some(Ok(path)),
                    DownloadMsg::Failed(e) => finished = Some(Err(e)),
                }
            }
            match finished {
                Some(Ok(path)) => {
                    self.ai_download = None;
                    self.toast(t!("Model zapisany: {path}", path = path.display()), false);
                }
                Some(Err(e)) => {
                    self.ai_download = None;
                    self.toast(e, true);
                }
                None => {}
            }
        }

        if let Some(job) = &mut self.export {
            let mut finished = None;
            for msg in job.rx.try_iter() {
                match msg {
                    ExportMsg::Saved { file_name, bytes, size, quality, format, notes } => {
                        job.entries.push(ReportEntry::Saved { name: file_name, bytes, size, quality, format, notes })
                    }
                    ExportMsg::Failed { file_name, error } => job.entries.push(ReportEntry::Failed { name: file_name, error }),
                    ExportMsg::Finished { elapsed } => finished = Some(elapsed),
                }
            }
            if let Some(elapsed) = finished
                && let Some(job) = self.export.take()
            {
                let any_saved = job.entries.iter().any(|e| matches!(e, ReportEntry::Saved { .. }));
                let all_ok = job.entries.iter().all(|e| matches!(e, ReportEntry::Saved { .. }));
                if should_clear_name_after_export(
                    self.settings.clear_name_after_export,
                    any_saved,
                    all_ok,
                    &self.base_name,
                    &job.started_name,
                    self.name_epoch,
                    job.started_name_epoch,
                ) {
                    self.base_name.clear();
                    self.bump_name_epoch();
                    self.hover_ignored_clip = None;
                }
                self.report = Some(ExportReport { entries: job.entries, elapsed, out_dir: job.out_dir, archive_stem: job.archive_stem });
            }
        }
    }

    // --- Menu i skróty ---------------------------------------------------------------------

    fn menu_action(&mut self, ctx: &egui::Context, action: MenuAction, open: &[DocId]) {
        match action {
            MenuAction::AddFiles => self.pickers.pick_images(),
            MenuAction::AddFolder => self.pickers.pick_image_folder(),
            MenuAction::Export => self.start_export(ctx, open),
            MenuAction::RenameOnly => self.prepare_rename(open),
            MenuAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            MenuAction::Preferences(section) => self.prefs.open(section, &self.settings),
            MenuAction::SetTheme(kind) => {
                self.settings.theme = kind;
                self.apply_view_settings(ctx);
            }
            MenuAction::UiZoomIn | MenuAction::UiZoomOut => {
                self.settings.step_ui_scale(action == MenuAction::UiZoomIn);
                self.apply_view_settings(ctx);
            }
            MenuAction::UiZoomReset => {
                self.settings.ui_scale = 100;
                self.apply_view_settings(ctx);
            }
            MenuAction::FitImage => {
                if let Some(doc) = self.active_doc.and_then(|id| self.docs.get_mut(&id)) {
                    doc.camera.needs_fit = true;
                }
            }
            MenuAction::ActualSize => {
                if let Some(doc) = self.active_doc.and_then(|id| self.docs.get_mut(&id)) {
                    let center = doc.canvas.view_center();
                    let factor = 1.0 / doc.camera.zoom;
                    zoom_at(&mut doc.camera, center, factor);
                }
            }
            MenuAction::ToggleInspection => {
                if !self.settings.hide_inspection {
                    self.inspection = !self.inspection;
                }
            }
            MenuAction::Undo | MenuAction::Redo => {
                // Podczas pracy w tle (zapis, spłaszczanie…) historia jest zablokowana jak płótno.
                if let Some(doc) = self.active_doc.and_then(|id| self.docs.get_mut(&id)).filter(|d| d.busy.is_none()) {
                    doc.step_history(action == MenuAction::Redo);
                }
            }
            MenuAction::SetTabTitle(mode) => self.settings.tab_title = mode,
            MenuAction::TogglePhotoTabsBottom => self.settings.photo_tabs_bottom = !self.settings.photo_tabs_bottom,
            MenuAction::ToggleHidden(item) => {
                let hidden = self.settings.hidden_mut(item);
                *hidden = !*hidden;
            }
            MenuAction::Shortcuts => self.dialogs.shortcuts = true,
            MenuAction::About => self.dialogs.about = true,
            MenuAction::PromoFilm => crate::platform::open_url(&crate::platform::promo_url()),
            MenuAction::AppImageHub => crate::platform::open_url("https://appimage.github.io/AsOne/"),
            MenuAction::CheckUpdates =>
            {
                #[cfg(not(target_arch = "wasm32"))]
                if crate::update::appimage_path().is_some() {
                    self.check_updates(ctx, true);
                } else {
                    crate::platform::open_url(crate::update::RELEASES_PAGE);
                    self.toast(t!("Aktualizuje się sama wersja AppImage – pozostałe: strona wydań na GitHubie"), false);
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, open: &[DocId]) {
        let (ui_in, ui_out, open_files, quit, f1) = ctx.input(|i| {
            let c = i.modifiers.command;
            (
                c && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
                c && i.key_pressed(Key::Minus),
                c && i.key_pressed(Key::O),
                c && i.key_pressed(Key::Q),
                i.key_pressed(Key::F1),
            )
        });
        if ui_in {
            self.menu_action(ctx, MenuAction::UiZoomIn, open);
        }
        if ui_out {
            self.menu_action(ctx, MenuAction::UiZoomOut, open);
        }
        if open_files && platform::CAN_PICK_FILES {
            self.pickers.pick_images();
        }
        if quit && cfg!(not(target_arch = "wasm32")) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if f1 {
            self.dialogs.shortcuts = true;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // Ctrl+Z – Cofnij; Ctrl+Shift+Z lub Ctrl+Y – Ponów (pole tekstowe ma własne Cofnij, stąd test wyżej).
        let (undo, redo) = ctx.input_mut(|i| {
            let redo =
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z) || i.consume_key(egui::Modifiers::COMMAND, Key::Y);
            let undo = !redo && i.consume_key(egui::Modifiers::COMMAND, Key::Z);
            (undo, redo)
        });
        if undo || redo {
            self.menu_action(ctx, if redo { MenuAction::Redo } else { MenuAction::Undo }, open);
        }
        let (tool_key, enter, brush_down, brush_up, delete, shift, escape, fit, actual, save, inspect) = ctx.input(|i| {
            let plain = !i.modifiers.any();
            let tool_key = Tool::ALL.into_iter().find(|t| plain && i.key_pressed(t.key()));
            (
                tool_key,
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::OpenBracket),
                i.key_pressed(Key::CloseBracket),
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.modifiers.shift,
                i.key_pressed(Key::Escape),
                i.modifiers.command && i.key_pressed(Key::Num0),
                i.modifiers.command && i.key_pressed(Key::Num1),
                i.modifiers.command && i.key_pressed(Key::S),
                plain && i.key_pressed(Key::I),
            )
        });
        if let Some(t) = tool_key {
            self.tool = t;
        }
        if inspect && !self.settings.hide_inspection {
            self.inspection = !self.inspection;
        }
        if enter && self.tool == Tool::Crop {
            self.tool = Tool::Move;
        }
        if brush_down {
            self.brush.radius = (self.brush.radius / 1.25).max(1.0);
        }
        if brush_up {
            self.brush.radius = (self.brush.radius * 1.25).min(1000.0);
        }
        if save {
            self.start_export(ctx, open);
        }
        if fit {
            self.menu_action(ctx, MenuAction::FitImage, open);
        }
        if actual {
            self.menu_action(ctx, MenuAction::ActualSize, open);
        }
        // W trakcie zapisu („Zapisz”) zdjęcie jest zablokowane – zmiana maski przepadłaby po ponownym wczytaniu.
        let Some(doc) = self.active_doc.and_then(|id| self.docs.get_mut(&id)).filter(|d| d.busy.is_none()) else { return };
        if delete && let (Some(sel), Some(size)) = (doc.selection, doc.src_size()) {
            doc.begin_mask_change();
            let dirty = fill_rect(&mut doc.mask_cpu, size, sel, if shift { 255 } else { 0 });
            doc.mask_dirty = union_opt(doc.mask_dirty, dirty);
            doc.edits.use_bg_removal = true;
            doc.mask_touched = true;
        }
        if escape {
            doc.selection = None;
        }
    }

    /// Przeglądarka: pliki pobrane przez stronę (`?file=`, `?url=`, `?sample`) – na listę i do zakładek.
    #[cfg(target_arch = "wasm32")]
    fn poll_web_files(&mut self) {
        for (text, error) in crate::web::take_notices() {
            self.toast(text, error);
        }
        let files = crate::web::take_incoming();
        if files.is_empty() {
            return;
        }
        let first_new = self.order.len();
        let sources = files.into_iter().map(|(name, bytes)| ImageSource::from_bytes(name, bytes)).collect();
        self.add_sources(sources, 0);
        for id in self.order[first_new..].to_vec() {
            self.open_doc(id);
        }
    }

    fn start_model_download(&mut self, ctx: &egui::Context, model: crate::settings::ModelFile, path: PathBuf, token: String) {
        if self.ai_download.is_some() {
            return;
        }
        #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
        {
            let rx = crate::ai::download_model(model, path, token, ctx.clone());
            self.ai_download = Some(AiDownload { rx, model, done: 0, total: None });
        }
        #[cfg(not(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
        {
            let _ = (ctx, model, path, token);
            self.toast(t!("Pobieranie modeli AI działa w wersjach na Linux, Windows, macOS i Androida"), true);
        }
    }

    /// Sprawdzenie najnowszego wydania w tle (`manual` – z menu: komunikat także „masz najnowszą”).
    #[cfg(not(target_arch = "wasm32"))]
    fn check_updates(&mut self, ctx: &egui::Context, manual: bool) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let ctx = ctx.clone();
        platform::spawn_detached("update-check", move || {
            let _ = tx.send(UpdateMsg::Checked { result: crate::update::check(), manual });
            ctx.request_repaint();
        });
        self.update_rx = Some(rx);
        if manual {
            self.toast(t!("Sprawdzanie aktualizacji…"), false);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_update(&mut self) {
        let Some(rx) = &self.update_rx else { return };
        let msgs: Vec<UpdateMsg> = rx.try_iter().collect();
        for msg in msgs {
            match msg {
                UpdateMsg::Checked { result: Ok(Some(release)), .. } => self.update = Some(UpdateState::Available(release)),
                UpdateMsg::Checked { result: Ok(None), manual } => {
                    if manual {
                        self.toast(t!("Masz najnowszą wersję AsOne ({version})", version = env!("CARGO_PKG_VERSION")), false);
                    }
                }
                UpdateMsg::Checked { result: Err(e), manual } => {
                    if manual {
                        self.toast(e, true);
                    }
                }
                UpdateMsg::Installed(Ok((path, version))) => self.update = Some(UpdateState::Ready { path, version }),
                UpdateMsg::Installed(Err(e)) => self.update = Some(UpdateState::Failed(e)),
            }
        }
    }

    /// Pasek u góry okna: nowa wersja / pobieranie / gotowe do uruchomienia.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_bar(&mut self, ui: &mut Ui) {
        self.poll_update();
        let Some(state) = &self.update else { return };
        let pal = theme::p();
        let mut action: Option<u8> = None; // 0 – zaktualizuj, 1 – później/zamknij, 2 – uruchom ponownie, 3 – strona
        let frame = egui::Frame::new().fill(pal.accent.gamma_multiply(0.22)).inner_margin(egui::Margin::symmetric(10, 5));
        egui::Panel::top("update_bar").frame(frame).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| match state {
                UpdateState::Available(r) => {
                    ui.label(t!(
                        "Dostępna nowa wersja AsOne {new} (masz {current}).",
                        new = r.version,
                        current = env!("CARGO_PKG_VERSION")
                    ));
                    if ui.button(egui::RichText::new(t!("Zaktualizuj")).strong()).clicked() {
                        action = Some(0);
                    }
                    if ui.button(t!("Później")).clicked() {
                        action = Some(1);
                    }
                    if ui.link(t!("Co nowego")).clicked() {
                        action = Some(3);
                    }
                }
                UpdateState::Downloading { version, progress } => {
                    ui.label(t!("Pobieranie AsOne {version}…", version = version));
                    let f = progress.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
                    ui.add(egui::ProgressBar::new(f).desired_width(240.0).show_percentage());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                }
                UpdateState::Ready { version, .. } => {
                    ui.label(t!("AsOne {version} jest gotowy.", version = version));
                    if ui.button(egui::RichText::new(t!("Uruchom ponownie")).strong()).clicked() {
                        action = Some(2);
                    }
                    if ui.button(t!("Później")).clicked() {
                        action = Some(1);
                    }
                }
                UpdateState::Failed(e) => {
                    ui.colored_label(pal.danger, t!("Aktualizacja nie powiodła się: {error}", error = e));
                    if ui.link(t!("Strona wydań")).clicked() {
                        action = Some(3);
                    }
                    if ui.button(t!("Zamknij")).clicked() {
                        action = Some(1);
                    }
                }
            });
        });
        match action {
            Some(0) => {
                if let (Some(UpdateState::Available(release)), Some(current)) = (self.update.take(), crate::update::appimage_path()) {
                    let progress = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
                    let (tx, rx) = crossbeam_channel::unbounded();
                    let (p, ctx) = (progress.clone(), ui.ctx().clone());
                    let version = release.version.clone();
                    platform::spawn_detached("update-install", move || {
                        let result = crate::update::install(&release, &current, &p).map(|path| (path, release.version.clone()));
                        let _ = tx.send(UpdateMsg::Installed(result));
                        ctx.request_repaint();
                    });
                    self.update_rx = Some(rx);
                    self.update = Some(UpdateState::Downloading { version, progress });
                }
            }
            Some(1) => self.update = None,
            Some(2) => {
                if let Some(UpdateState::Ready { path, .. }) = &self.update {
                    // Nowa wersja otwiera własne okno (to jeszcze nasłuchuje przy „Jedno okno programu”).
                    match std::process::Command::new(path).env(crate::platform::NEW_WINDOW_ENV, "1").spawn() {
                        Ok(_) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.update = Some(UpdateState::Failed(format!("{}: {e}", path.display()))),
                    }
                }
            }
            Some(3) => crate::platform::open_url(crate::update::RELEASES_PAGE),
            _ => {}
        }
    }

    fn window_title(&self) -> String {
        match self.active_doc.and_then(|id| self.docs.get(&id)) {
            Some(doc) => format!("AsOne — {}", doc.file_name),
            None => t!("AsOne — zdjęcia produktowe do internetu").into(),
        }
    }
}

impl AsOneApp {
    /// Cały interfejs (pasek tytułu, panele, dok, okna).
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.handle_dropped_files(&ctx);
        self.sync_order();

        let open = photo_tab_order(&self.dock);
        let numbering = self.numbering(&open);
        self.handle_shortcuts(&ctx, &open);

        let title = self.window_title();
        let history = self.active_doc.and_then(|id| self.docs.get(&id)).map(|d| &d.history);
        let state = titlebar::MenuState {
            inspection: self.inspection,
            can_undo: history.is_some_and(|h| h.can_undo()),
            can_redo: history.is_some_and(|h| h.can_redo()),
        };
        for action in titlebar::title_bar(ui, &title, &self.settings, state) {
            self.menu_action(&ctx, action, &open);
        }
        self.top_bar(ui, &open);
        #[cfg(not(target_arch = "wasm32"))]
        self.update_bar(ui);
        self.tool_bar(ui);
        self.inspector(ui, &open, &numbering);

        // Ekran startowy (pusta lista): podglądy ostatnich folderów wczytywane w tle.
        if self.order.is_empty() && platform::CAN_PICK_FOLDER {
            for dir in &self.settings.recent_folders {
                if !self.recent_previews.contains_key(dir) {
                    self.recent_previews.insert(dir.clone(), RecentPreview::Loading);
                    self.loader.request_folder_preview(dir.clone());
                }
            }
        }

        let mut actions = Vec::new();
        let mut list = self.settings.list;
        {
            let style = self.dock_style.clone();
            let dock = &mut self.dock;
            let mut viewer = Viewer {
                docs: &mut self.docs,
                order: &self.order,
                numbering: &numbering,
                selected: &mut self.selected,
                settings: &self.settings,
                list: &mut list,
                gpu: self.gpu.as_ref(),
                tool: self.tool,
                brush: &self.brush,
                inspection: self.inspection,
                actions: &mut actions,
                folder_input: &mut self.folder_input,
                recent: &self.recent_previews,
            };
            // Tło pod dokiem w kolorze doku: zaokrąglone rogi pasków zakładek nie odsłaniają
            // czarnego tła okna (widoczne w jasnych motywach).
            egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(theme::p().dock)).show(ui, |ui| {
                DockArea::new(dock)
                    .style(style)
                    .show_close_buttons(true)
                    .show_add_buttons(false)
                    .show_leaf_close_all_buttons(false)
                    .show_leaf_collapse_buttons(false)
                    .draggable_tabs(true)
                    .show_inside(ui, &mut viewer);
            });
        }
        self.settings.list = list;
        self.apply_actions(actions);
        self.sync_order();

        let open = photo_tab_order(&self.dock);
        self.update_active_doc(&open);
        // Historia: zmiana staje się krokiem Cofnij, gdy nic nie jest przeciągane ani wpisywane.
        if !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            for doc in self.docs.values_mut() {
                doc.commit_history();
            }
        }
        self.report_window(&ctx);
        self.dialogs_ui(&ctx);
        self.pair_dialog(&ctx);
        let view = self.ai_download.as_ref().map(|d| DownloadView { model: d.model, done: d.done, total: d.total });
        let addons = self.addons_view();
        let plugins = self.plugins_view();
        let prefs = self.prefs.show(&ctx, view.as_ref(), self.auto_paste_paused_session, addons.as_ref(), plugins.as_ref());
        if prefs.resume_hover_paste {
            self.auto_paste_paused_session = false;
            self.hover_ignored_clip = None;
        }
        if let Some(new) = prefs.apply {
            let enabled_hover = !self.settings.auto_paste_on_hover && new.auto_paste_on_hover;
            let release_ai = self.settings.ai_gpu != new.ai_gpu
                || self.settings.ai_model != new.ai_model
                || self.settings.ai_path_14 != new.ai_path_14
                || self.settings.ai_path_20 != new.ai_path_20;
            self.settings = new;
            self.save_now = true;
            ctx.request_repaint();
            crate::i18n::set_language(self.settings.language);
            if enabled_hover {
                self.auto_paste_paused_session = false;
                self.hover_ignored_clip = None;
            }
            if release_ai {
                self.ai.release_now();
            }
            self.apply_view_settings(&ctx);
        }
        if let Some(target) = prefs.pick_model {
            let current = match target {
                crate::settings::ModelFile::Lama => self.settings.lama_model_path(),
                crate::settings::ModelFile::Rmbg(_) => self.settings.ai_model_path(),
            };
            self.pickers.pick_model_file(current.parent().map(|p| p.to_path_buf()));
        }
        if let Some((model, path, token)) = prefs.download {
            self.start_model_download(&ctx, model, path, token);
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        {
            if let Some(id) = prefs.remove_addon
                && let Err(e) = self.addons.remove_paired(&id)
            {
                self.toast(t!("Nie udało się usunąć dodatku: {e}", e = e), true);
            }
            if let Some(rx) = &self.bridge_rx {
                let done = match rx.try_recv() {
                    Ok(result) => Some(result),
                    // Wątek nie wystartował albo skończył bez wyniku – akcja się nie wykonała.
                    Err(crossbeam_channel::TryRecvError::Disconnected) => Some(Err(t!("akcja nie została wykonana").to_string())),
                    Err(crossbeam_channel::TryRecvError::Empty) => None,
                };
                if let Some(result) = done {
                    self.bridge_rx = None;
                    match result {
                        Ok(()) => ctx.request_repaint_after(std::time::Duration::from_secs(1)),
                        Err(e) => self.toast(t!("Mostek na stałe: {e}", e = e), true),
                    }
                }
            }
            if let Some(action) = prefs.bridge
                && self.bridge_rx.is_none()
            {
                // W tle: we Flatpaku wpis autostartu tworzy portal systemu, który może pytać użytkownika o zgodę.
                let (tx, rx) = crossbeam_channel::bounded(1);
                let repaint = ctx.clone();
                platform::spawn_detached("bridge-action", move || {
                    let result = match action {
                        crate::prefs::BridgeAction::Install => crate::bridge::install(),
                        crate::prefs::BridgeAction::Start => crate::bridge::start(),
                        crate::prefs::BridgeAction::Uninstall => crate::bridge::uninstall(),
                    };
                    let _ = tx.send(result);
                    repaint.request_repaint();
                });
                self.bridge_rx = Some(rx);
            }
            if let Some(index) = prefs.download_addon {
                self.start_addon_download(&ctx, index);
            }
            if prefs.pick_addons_folder {
                let typed = self.prefs.draft_addons_folder().trim();
                let start = if typed.is_empty() { self.addons.default_folder().to_path_buf() } else { PathBuf::from(typed) };
                self.pickers.pick_addons_folder(Some(start));
            }
            if let Some(folder) = prefs.plugin_pick {
                self.pickers.pick_plugin(folder);
            }
            if let Some(path) = prefs.plugin_remove {
                use crate::plugins::Source;
                let source = self.plugin_list.as_ref().and_then(|list| {
                    list.items
                        .iter()
                        .map(|item| &item.source)
                        .find(|s| matches!(s, Source::Package(p) | Source::Folder(p) if *p == path))
                        .cloned()
                });
                if let Some(source) = source
                    && let Err(e) = self.plugins.remove(&source)
                {
                    self.toast(t!("Nie udało się wyrzucić dodatku: {e}", e = e), true);
                }
                self.plugins_changed();
            }
            if let Some(on) = prefs.plugin_developer {
                if let Err(e) = self.plugins.set_developer(on) {
                    self.toast(t!("Tryb dewelopera: {e}", e = e), true);
                }
                self.plugins_changed();
            }
            if prefs.plugin_reload {
                self.plugins_changed();
            }
        }
        #[cfg(target_os = "android")]
        if let Some((target, current)) = prefs.edit_text {
            self.text_target = target;
            crate::android::edit_text(target.title(), &current, target.secret());
        }
        if self.settings.hide_inspection {
            self.inspection = false;
        }
        self.overlays(&ctx);
        titlebar::resize_edges(&ctx, &self.settings);

        ctx.output_mut(|o| {
            for cmd in &o.commands {
                if let egui::OutputCommand::OpenUrl(open_url) = cmd {
                    crate::platform::open_url(&open_url.url);
                }
            }
        });
    }
}

impl eframe::App for AsOneApp {
    /// Android: odsuwa cały interfejs od zegara, paska gestów i wycięcia aparatu
    /// (`safe_area_insets` – egui wtedy rysuje tylko w bezpiecznym obszarze).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "android")]
        {
            // Marginesy liczy powłoka Kotlin (WindowInsets) i przysyła przez JNI.
            let ppp = ctx.pixels_per_point().max(0.1);
            let [left, top, right, bottom] = crate::android::insets_px().map(|v| v.max(0) as f32 / ppp);
            raw_input.safe_area_insets = Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { left, right, top, bottom }));
        }
        let _ = (ctx, raw_input);
    }

    /// Android: tło pod paskiem stanu i paskiem gestów w kolorze belki tytułu.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if cfg!(target_os = "android") {
            theme::p().chrome.to_normalized_gamma_f32()
        } else {
            // Domyślny kolor eframe.
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.save_now)
            && let Some(storage) = frame.storage_mut()
        {
            eframe::App::save(self, storage);
            storage.flush();
        }
        if self.settings.theme == theme::ThemeKind::System && theme::system_dark(ctx) != self.applied_system_dark {
            self.apply_view_settings(ctx);
        }
        // W przeglądarce zadania „w tle” wykonujemy między klatkami.
        if platform::run_pending_tasks(12.0) {
            ctx.request_repaint();
        }
        self.poll_background(ctx);
        #[cfg(target_arch = "wasm32")]
        self.poll_web_files();
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
    }

    /// Android zamyka aplikacje bez ostrzeżenia – zapis ustawień częściej niż domyślne 30 s.
    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(if cfg!(target_os = "android") { 5 } else { 30 })
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // egui 0.36 daje główny Ui na cały ekran (viewport_rect), mimo `safe_area_insets` –
        // na Androidzie rysujemy więc w obszarze bez pasków systemowych i wycięcia aparatu.
        if cfg!(target_os = "android") {
            let safe = ui.ctx().content_rect();
            ui.scope_builder(egui::UiBuilder::new().max_rect(safe), |ui| self.draw(ui));
            // Tekst wpisuje się w oknie systemowym (Kotlin) – egui nie może włączać klawiatury
            // GameActivity: ta przejmuje fokus SurfaceView i gryzie się z oknem edycji.
            ui.ctx().output_mut(|o| o.ime = None);
        } else {
            self.draw(ui);
        }
    }
}

fn should_clear_name_after_export(
    enabled: bool,
    any_saved: bool,
    all_ok: bool,
    current_name: &str,
    started_name: &str,
    current_epoch: u64,
    started_epoch: u64,
) -> bool {
    enabled && any_saved && all_ok && current_name == started_name && current_epoch == started_epoch
}

/// Okno na wierzch po plikach z kolejnego uruchomienia albo z dodatku przeglądarki.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn bring_to_front(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
}

/// Czy nazwa z uruchomienia (`--name`, IPC) ma zastąpić bieżącą. Sama nazwa (bez ścieżek, np. z dodatku
/// do przeglądarki) – tak. Zgłoszenie ze ścieżkami, z których żadna nie jest istniejącym obrazem, nie
/// zmienia nazwy pracy nad zdjęciami otwartymi wcześniej.
#[cfg(not(target_arch = "wasm32"))]
fn launch_name_applies(paths_given: bool, files: &[PathBuf]) -> bool {
    !paths_given || files.iter().any(|f| f.is_file())
}

/// Co zrobić z tekstem z „Udostępnij → AsOne” (Android).
#[cfg(any(target_os = "android", test))]
#[derive(Debug, PartialEq)]
enum SharedText {
    /// Nazwa produktu do pola nazwy.
    Name(String),
    /// Sam adres strony (przycisk „Udostępnij” w przeglądarce) – podpowiedź zamiast nazwy.
    LinkOnly,
    Ignore,
}

/// Tekst z „Udostępnij → AsOne”: zaznaczona na stronie nazwa produktu, czasem z adresem strony
/// (przeglądarki dopisują link do zaznaczenia i biorą tekst w cudzysłów). Adresy są pomijane.
/// Jak przy `--name` ([`launch_name_applies`]): gdy udostępniono zdjęcia, a żadnego nie udało się
/// wczytać, nazwa pracy nad zdjęciami otwartymi wcześniej się nie zmienia.
#[cfg(any(target_os = "android", test))]
fn shared_text(text: &str, images_given: usize, images_ok: usize) -> SharedText {
    if images_given > 0 && images_ok == 0 {
        return SharedText::Ignore;
    }
    let is_link = |word: &str| {
        let w = word.trim_start_matches(['"', '„', '“', '«', '\'']).to_ascii_lowercase();
        w.starts_with("http://") || w.starts_with("https://")
    };
    let words: Vec<&str> = text.split_whitespace().filter(|w| !is_link(w)).collect();
    let mut name = words.join(" ");
    // Cudzysłów wokół całego tekstu (nie pojedynczy znak, np. cale w „Monitor 27"”).
    for (open, close) in [('"', '"'), ('„', '”'), ('“', '”'), ('«', '»')] {
        if let Some(inner) = name.strip_prefix(open).and_then(|n| n.strip_suffix(close)) {
            name = inner.trim().to_string();
            break;
        }
    }
    if !name.is_empty() {
        SharedText::Name(name)
    } else if images_given == 0 && text.split_whitespace().any(is_link) {
        SharedText::LinkOnly
    } else {
        SharedText::Ignore
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn klucz_zdjecia_z_bajtow_po_zawartosci() {
        let key = |name: &str, bytes: &[u8]| ImageSource::from_bytes(name.into(), bytes.to_vec()).key();
        // Różne zdjęcia o tej samej nazwie i długości – różne klucze.
        assert_ne!(key("image.bmp", b"czerwony"), key("image.bmp", b"niebiesk"));
        // To samo zdjęcie pod inną nazwą – duplikat.
        assert_eq!(key("share_1.jpg", b"zdjecie"), key("share_2.jpg", b"zdjecie"));
    }

    #[test]
    fn tekst_z_udostepnij() {
        use SharedText::*;
        let name = |s: &str| Name(s.to_string());
        // Zaznaczony tekst – sam albo z linkiem do zaznaczenia, w cudzysłowie.
        assert_eq!(shared_text("  Kubek   ASONE Classic\n", 0, 0), name("Kubek ASONE Classic"));
        assert_eq!(shared_text("\"Kubek ASONE Classic\"\nhttps://sklep.pl/kubek#:~:text=Kubek", 0, 0), name("Kubek ASONE Classic"));
        assert_eq!(shared_text("„Kubek ASONE” https://sklep.pl/k", 0, 0), name("Kubek ASONE"));
        // Cudzysłów, który jest częścią nazwy, zostaje.
        assert_eq!(shared_text("Monitor 27\"", 0, 0), name("Monitor 27\""));
        assert_eq!(shared_text("\"Monitor 27\"\"", 0, 0), name("Monitor 27\""));
        // Sam adres strony – także w cudzysłowie.
        assert_eq!(shared_text("https://sklep.pl/kubek", 0, 0), LinkOnly);
        assert_eq!(shared_text("HTTPS://SKLEP.PL", 0, 0), LinkOnly);
        assert_eq!(shared_text("\"https://sklep.pl/kubek\"", 0, 0), LinkOnly);
        assert_eq!(shared_text("„https://sklep.pl/kubek”", 0, 0), LinkOnly);
        // Zdjęcie z adresem strony (bez podpowiedzi) i zdjęcie bez tekstu.
        assert_eq!(shared_text("https://sklep.pl/kubek", 1, 1), Ignore);
        assert_eq!(shared_text("", 2, 2), Ignore);
        // Zdjęcia z nazwą: choć jedno wczytane – nazwa; żadne – nazwa bez zmian.
        assert_eq!(shared_text("Kubek ASONE", 2, 1), name("Kubek ASONE"));
        assert_eq!(shared_text("Kubek ASONE", 2, 0), Ignore);
    }

    #[test]
    fn nazwa_z_uruchomienia_tylko_gdy_otwiera_sie_zdjecie() {
        let dir = std::env::temp_dir().join(format!("asone-launch-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("zdjecie.jpg");
        std::fs::write(&existing, b"x").unwrap();
        let missing = dir.join("brak.jpg");

        // Sama nazwa (np. dodatek do przeglądarki) – ustawia.
        assert!(launch_name_applies(false, &[]));
        // Ścieżki bez żadnego obrazu (po rozwinięciu folderów i filtrze rozszerzeń) – nie ustawia.
        assert!(!launch_name_applies(true, &[]));
        // Ścieżka obrazu, którego nie ma na dysku – nie ustawia.
        assert!(!launch_name_applies(true, std::slice::from_ref(&missing)));
        // Co najmniej jeden istniejący obraz – ustawia.
        assert!(launch_name_applies(true, &[missing, existing]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn czyszczenie_nazwy_po_eksporcie_nie_kasuje_nowej_z_ipc() {
        // Nazwa bez zmian od startu eksportu i bez błędów → czyści.
        assert!(should_clear_name_after_export(true, true, true, "Produkt A", "Produkt A", 1, 1));
        // Użytkownik lub IPC wpisali inną nazwę w trakcie eksportu → zachowuje nową.
        assert!(!should_clear_name_after_export(true, true, true, "Produkt B", "Produkt A", 2, 1));
        // Nowe zgłoszenie IPC ustawiło nawet tę samą nazwę (wyższa epoka) → zachowuje.
        assert!(!should_clear_name_after_export(true, true, true, "Produkt A", "Produkt A", 2, 1));
        // Błąd eksportu albo wyłączona opcja → zachowuje.
        assert!(!should_clear_name_after_export(true, true, false, "Produkt A", "Produkt A", 1, 1));
        assert!(!should_clear_name_after_export(false, true, true, "Produkt A", "Produkt A", 1, 1));
    }

    #[test]
    fn decyzje_auto_wklejania_po_najechaniu() {
        // Puste pole → wkleja od razu i czyści białe znaki.
        assert_eq!(
            decide_hover_paste("", "  123-Marka\nModel  ", None, false),
            HoverPasteDecision::PasteDirectly("123-Marka Model".into())
        );
        // Pusty schowek → cisza.
        assert_eq!(decide_hover_paste("", "  \n\t ", None, false), HoverPasteDecision::Ignore);
        // Ta sama nazwa co już wpisana → cisza.
        assert_eq!(decide_hover_paste("123-Marka Model", "123-Marka  Model", None, false), HoverPasteDecision::Ignore);
        // Inna nazwa w schowku → pytanie użytkownika.
        assert_eq!(decide_hover_paste("Stara nazwa", "Nowa nazwa", None, false), HoverPasteDecision::AskConfirm("Nowa nazwa".into()));
        // Odrzucony już wcześniej ten sam schowek → nie pyta ponownie.
        assert_eq!(decide_hover_paste("Stara nazwa", "Nowa nazwa", Some("Nowa nazwa"), false), HoverPasteDecision::Ignore);
        // Nowy tekst w schowku po wcześniejszym odrzuceniu → znów pyta.
        assert_eq!(
            decide_hover_paste("Stara nazwa", "Inna nazwa", Some("Nowa nazwa"), false),
            HoverPasteDecision::AskConfirm("Inna nazwa".into())
        );
        // Wstrzymane w tej sesji → zawsze cisza.
        assert_eq!(decide_hover_paste("", "123-Marka", None, true), HoverPasteDecision::Ignore);
        assert_eq!(decide_hover_paste("Stara", "Nowa", None, true), HoverPasteDecision::Ignore);
    }
}
