//! Ustawienia › Preferencje (sekcje po lewej, Anuluj / Zastosuj / OK).

use egui::{RichText, Ui, vec2};

use crate::addon_store::{ADDONS, Addon, Download, Icon, Source};
use crate::settings::{
    AiModel, BarStyle, CanvasColor, DateFormatPref, DatePositionPref, EditModel, HideItem, ModelFile, PrefsSection, SeparatorPref,
    Settings, TabTitle, UI_SCALES,
};
use crate::theme::{self, ThemeKind};

#[derive(Default)]
pub struct PrefsDialog {
    pub open: bool,
    pub section: PrefsSection,
    draft: Settings,
    /// Dla którego modelu jest otwarte okno „Wybierz…” pliku.
    pick_target: Option<ModelFile>,
}

/// Co okno Preferencji zleca aplikacji.
#[derive(Default)]
pub struct PrefsResult {
    /// Zastosuj (okno zostaje) lub OK (okno się zamyka).
    pub apply: Option<Settings>,
    /// „Pobierz model”: model, plik docelowy, token Hugging Face.
    pub download: Option<(ModelFile, std::path::PathBuf, String)>,
    /// „Wybierz…” plik modelu (okno systemowe).
    pub pick_model: Option<ModelFile>,
    /// Android: pole tekstowe do edycji w systemowym oknie (cel, bieżąca wartość).
    pub edit_text: Option<(crate::platform::TextTarget, String)>,
    /// Wznów automatyczne wklejanie ze schowka w bieżącej sesji.
    pub resume_hover_paste: bool,
    /// „Usuń” połączony dodatek przeglądarki (id z listy).
    pub remove_addon: Option<String>,
    /// „Wybierz…” folder na zdjęcia z dodatku (okno systemowe).
    pub pick_addons_folder: bool,
    /// Mostek na stałe: zainstaluj, uruchom albo odinstaluj (od razu, bez „Zastosuj”).
    pub bridge: Option<BridgeAction>,
    /// „Pobierz” plik dodatku (numer na liście `addon_store::ADDONS`).
    pub download_addon: Option<usize>,
    /// Zewnętrzne dodatki: „Załaduj…” (`false`) albo „Załaduj folder…” (`true`).
    pub plugin_pick: Option<bool>,
    /// „Wczytaj ponownie” – odczyt listy od nowa.
    pub plugin_reload: bool,
    /// „Wyrzuć” – paczka albo folder z listy.
    pub plugin_remove: Option<std::path::PathBuf>,
    /// Przełącznik trybu dewelopera (od razu, bez „Zastosuj”).
    pub plugin_developer: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeAction {
    Install,
    Start,
    Uninstall,
}

/// Mostek na stałe (`crate::bridge`) w Preferencjach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeView {
    /// Działa w tej wersji AsOne; `Err` – dlaczego nie.
    pub support: Result<(), String>,
    pub installed: bool,
    pub running: bool,
    /// „Zainstaluj” / „Uruchom” / „Odinstaluj” w toku.
    pub busy: bool,
}

/// Stan odbiornika dodatku przeglądarki (`crate::addons`) pokazywany w Preferencjach.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ReceiverStatus {
    #[default]
    Off,
    Listening(u16),
    /// Port zajęty przez inny program (mostek `asone-bridge`, drugie okno AsOne) – kolejna próba za chwilę.
    PortBusy(u16),
    /// Port trzyma mostek na stałe AsOne (`crate::bridge`) – odbiera on, a zdjęcia przekazuje oknu.
    Bridge(u16),
    Error(String),
}

/// Dodatki przeglądarki: stan, połączone dodatki i folder domyślny (tylko desktop, tylko przy otwartej sekcji).
pub struct AddonsView {
    /// Opcja w zastosowanych ustawieniach (szkic może się różnić do „Zastosuj”).
    pub enabled: bool,
    pub status: ReceiverStatus,
    pub paired: PairedList,
    pub default_folder: String,
    pub bridge: BridgeView,
    /// Pobieranie pliku dodatku: numer na liście `addon_store::ADDONS` i stan.
    pub download: (usize, Download),
}

/// Zewnętrzne dodatki (`crate::plugins`, tylko desktop, tylko przy otwartej sekcji).
pub struct PluginsView {
    pub developer: bool,
    pub rows: Vec<PluginRow>,
    pub error: Option<String>,
}

/// Dodatek na liście „Zewnętrzne dodatki”.
pub struct PluginRow {
    /// Paczka w katalogu danych albo folder autora; też klucz przycisków.
    pub path: std::path::PathBuf,
    pub folder: bool,
    /// Nazwa i wersja; `None` – dodatku nie udało się odczytać.
    pub title: Option<String>,
    pub id: String,
    pub signer: String,
    pub status: PluginStatus,
    /// Dodatek przeglądarki z pliku dodatku: `Some(połączony)`.
    pub browser: Option<bool>,
    pub network: Vec<String>,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginStatus {
    Active,
    /// Wczytany, ale bez zaufanego podpisu – działa tylko w trybie dewelopera.
    NeedsDeveloper,
    Error(String),
}

/// Lista w Preferencjach: połączone dodatki i błąd odczytu katalogu połączeń. Token wklejony ręcznie jest
/// w osobnym pliku, więc widać go (i da się usunąć) także przy takim błędzie.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairedList {
    pub addons: Vec<PairedAddon>,
    pub error: Option<String>,
}

/// Pytanie dodatku o połączenie z AsOne („Zezwól” / „Odrzuć” w oknie).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairRequest {
    pub id: u64,
    /// Przeglądarka, nazwa i wersja – tak, jak przedstawia się sam dodatek.
    pub browser: String,
    pub addon: String,
    pub version: String,
    /// `chrome-extension://<identyfikator>` albo `moz-extension://<uuid>` – z nagłówka `Origin` (ustawia go
    /// przeglądarka, nie dodatek).
    pub origin: String,
    /// Ten dodatek jest już połączony w tej przeglądarce – nowe połączenie zastąpi poprzednie.
    pub replaces: bool,
}

/// Połączony dodatek na liście w Preferencjach.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairedAddon {
    pub id: String,
    pub browser: String,
    pub addon: String,
    pub version: String,
    pub origin: String,
    /// Chwila połączenia i ostatniej wysyłki – sekundy od 1970 (UTC).
    pub added: u64,
    pub last_used: Option<u64>,
    /// Token wklejony ręcznie w AsOne 0.1.37 (przed parowaniem).
    pub legacy: bool,
}

/// Identyfikator dodatku z adresu `chrome-extension://<identyfikator>/` albo `moz-extension://<uuid>/`.
pub fn extension_id(origin: &str) -> &str {
    let id = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    id.trim_end_matches('/')
}

/// „Brave, dodatek 0.1.0” – jak dodatek się przedstawił.
pub fn addon_title(browser: &str, version: &str) -> String {
    match (browser.is_empty(), version.is_empty()) {
        (false, false) => t!("{browser}, dodatek {version}", browser = browser, version = version),
        (false, true) => t!("{browser}, dodatek", browser = browser),
        (true, false) => t!("Dodatek {version}", version = version),
        (true, true) => t!("Dodatek").to_string(),
    }
}

/// „5 min temu” – od chwili `then` do `now` (sekundy od 1970).
pub fn time_ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..60 => t!("przed chwilą").to_string(),
        60..3600 => t!("{n} min temu", n = secs / 60),
        3600..86400 => t!("{n} godz. temu", n = secs / 3600),
        _ => t!("{n} temu", n = crate::i18n::count((secs / 86400) as usize, "dzień", "dni", "dni", "day", "days")),
    }
}

/// Android: pole klucza otwiera systemowe okno z klawiaturą (pola egui jej tam nie dostają).
fn native_text(ui: &Ui, field: &egui::Response, target: crate::platform::TextTarget, current: &str, result: &mut PrefsResult) {
    if cfg!(target_os = "android") && field.gained_focus() {
        result.edit_text = Some((target, current.to_string()));
        ui.memory_mut(|m| m.surrender_focus(field.id));
    }
}

/// Stan pobierania modelu pokazywany w Preferencjach.
pub struct DownloadView {
    pub model: ModelFile,
    pub done: u64,
    pub total: Option<u64>,
}

impl PrefsDialog {
    pub fn open(&mut self, section: PrefsSection, current: &Settings) {
        self.open = true;
        self.section = section;
        self.draft = current.clone();
    }

    /// Android: tekst z systemowego okna edycji trafia do szkicu ustawień.
    pub fn set_text(&mut self, target: crate::platform::TextTarget, text: String) {
        match target {
            crate::platform::TextTarget::FalKey => self.draft.fal_key = text.trim().to_string(),
            crate::platform::TextTarget::ReplicateKey => self.draft.replicate_key = text.trim().to_string(),
            _ => {}
        }
    }

    /// Folder na zdjęcia z dodatku wybrany w oknie „Wybierz…” trafia do szkicu ustawień.
    pub fn set_addons_folder(&mut self, path: std::path::PathBuf) {
        self.draft.addons_folder = path.display().to_string();
    }

    /// Folder z pola w szkicu (start okna „Wybierz…”).
    pub fn draft_addons_folder(&self) -> &str {
        &self.draft.addons_folder
    }

    /// Plik wybrany w oknie „Wybierz…” trafia do szkicu ustawień.
    pub fn set_model_path(&mut self, path: std::path::PathBuf) {
        let p = path.display().to_string();
        match self.pick_target.take() {
            Some(ModelFile::Lama) => self.draft.lama_path = p,
            _ => match self.draft.ai_model {
                AiModel::Rmbg14 => self.draft.ai_path_14 = p,
                AiModel::Rmbg20 => self.draft.ai_path_20 = p,
                AiModel::Rmbg30Fal => {}
            },
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        download: Option<&DownloadView>,
        hover_paste_paused: bool,
        addons: Option<&AddonsView>,
        plugins: Option<&PluginsView>,
    ) -> PrefsResult {
        let mut result = PrefsResult::default();
        if !self.open {
            return result;
        }
        let mut open = true;
        let mut close = false;
        // Stały rozmiar startowy; panele wypełniają dokładnie wnętrze okna, więc okno nie „rośnie”
        // z klatki na klatkę (jak przy liczeniu wysokości z `available_height`).
        let size = vec2(740.0, 560.0);
        egui::Window::new(t!("Preferencje"))
            .id(egui::Id::new("asone_prefs"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .movable(true)
            .constrain(true)
            .default_size(size)
            .min_size(vec2(580.0, 360.0))
            .default_pos(ctx.content_rect().center() - size / 2.0)
            .show(ctx, |ui| {
                let pal = theme::p();
                // Dolny pasek akcji: Anuluj / Zastosuj / OK
                egui::Panel::bottom("prefs_buttons").resizable(false).frame(egui::Frame::NONE).show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ok = egui::Button::new(RichText::new("OK").color(pal.on_accent)).fill(pal.accent).min_size(vec2(84.0, 26.0));
                        if ui.add(ok).clicked() {
                            result.apply = Some(self.draft.clone());
                            close = true;
                        }
                        if ui.add(egui::Button::new(t!("Zastosuj")).min_size(vec2(84.0, 26.0))).clicked() {
                            result.apply = Some(self.draft.clone());
                        }
                        if ui.add(egui::Button::new(t!("Anuluj")).min_size(vec2(84.0, 26.0))).clicked() {
                            close = true;
                        }
                    });
                });
                // Lewa kolumna: kategorie preferencji
                egui::Panel::left("prefs_sections").exact_size(176.0).resizable(false).frame(egui::Frame::NONE).show(ui, |ui| {
                    ui.add_space(4.0);
                    let naming_label = if crate::platform::CAN_HOVER_PASTE { t!("Nazwy i schowek") } else { t!("Nazwy plików") };
                    for (section, label) in [
                        (PrefsSection::Interface, t!("Interfejs")),
                        (PrefsSection::Export, t!("Eksport i limity")),
                        (PrefsSection::Naming, naming_label),
                        (PrefsSection::Ai, t!("Usuwanie tła (AI)")),
                        (PrefsSection::Retouch, t!("Retusz (LaMa)")),
                        (PrefsSection::Upscale, t!("Powiększanie (waifu2x)")),
                        (PrefsSection::Replicate, t!("Replicate (AI online)")),
                        (PrefsSection::Addons, t!("Dodatki przeglądarki")),
                        (PrefsSection::Plugins, t!("Zewnętrzne dodatki")),
                    ] {
                        if matches!(section, PrefsSection::Addons | PrefsSection::Plugins) && !crate::platform::CAN_RECEIVE_ADDONS {
                            continue;
                        }
                        if ui.add_sized(vec2(164.0, 26.0), egui::Button::selectable(self.section == section, label)).clicked() {
                            self.section = section;
                        }
                    }
                });
                // Prawa część: zawartość sekcji w wyśrodkowanej kolumnie (maks. 500 px)
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        let avail = ui.available_width();
                        let column = avail.min(500.0);
                        let left = ui.cursor().min.x + ((avail - column) / 2.0).max(0.0);
                        let rect = egui::Rect::from_min_size(egui::pos2(left, ui.cursor().min.y), vec2(column, f32::INFINITY));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            ui.set_width(column);
                            ui.add_space(4.0);
                            match self.section {
                                PrefsSection::Interface => interface_page(ui, &mut self.draft),
                                PrefsSection::Export => export_page(ui, &mut self.draft),
                                PrefsSection::Naming => naming_page(ui, &mut self.draft, hover_paste_paused, &mut result),
                                PrefsSection::Ai => ai_page(ui, &mut self.draft, download, &mut result),
                                PrefsSection::Retouch => retouch_page(ui, &mut self.draft, download, &mut result),
                                PrefsSection::Upscale => upscale_page(ui, &mut self.draft),
                                PrefsSection::Replicate => replicate_page(ui, &mut self.draft, &mut result),
                                PrefsSection::Addons => addons_page(ui, &mut self.draft, addons, &mut result),
                                PrefsSection::Plugins => plugins_page(ui, plugins, &mut result),
                            }
                        });
                    });
                });
            });
        if !open || close {
            self.open = false;
        }
        if let Some(target) = result.pick_model {
            self.pick_target = Some(target);
        }
        result
    }
}

/// Okno zastępcze czeka na zamknięcie starszego okna AsOne (Jedno okno programu) – tylko desktop.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::instance::waiting_for_older_window;
#[cfg(any(target_arch = "wasm32", target_os = "android"))]
fn waiting_for_older_window() -> bool {
    false
}

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(label);
    add(ui);
    ui.end_row();
}

fn row_enabled(ui: &mut Ui, enabled: bool, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_enabled_ui(enabled, |ui| {
        ui.label(label);
    });
    ui.add_enabled_ui(enabled, add);
    ui.end_row();
}

/// Wspólny przełącznik akceleracji GPU dla lokalnych modeli ONNX (RMBG, LaMa, waifu2x).
fn gpu_accel_row(ui: &mut Ui, s: &mut Settings) {
    let pal = theme::p();
    row(ui, t!("Obliczenia"), |ui| {
        ui.vertical(|ui| {
            let available = crate::ai::gpu_available();
            let mut checked = s.ai_gpu && available;
            let label = if cfg!(target_os = "linux") {
                t!("Akceleracja GPU (WebGPU / Vulkan)")
            } else {
                t!("Akceleracja GPU (DirectML / CoreML)")
            };
            if ui.add_enabled(available, egui::Checkbox::new(&mut checked, label)).changed() {
                s.ai_gpu = checked;
            }
            let note = if available {
                t!("Wspólne dla RMBG, LaMa i waifu2x; w razie błędu sterownika lub braku pamięci automatycznie wraca na procesor (CPU).")
            } else if cfg!(target_os = "linux") {
                t!("Potrzebna wtyczka WebGPU dołączana do paczek AsOne (libonnxruntime_providers_webgpu.so obok programu albo w ../lib) – tutaj jej brak, więc modele lokalne działają na procesorze (CPU).")
            } else {
                t!("Dostępne na Windows (DirectML), macOS (CoreML) i Linuksie (WebGPU) – na tym systemie modele lokalne działają na procesorze (CPU).")
            };
            ui.colored_label(pal.text_dim, egui::RichText::new(note).small());
        });
    });
}

fn interface_page(ui: &mut Ui, s: &mut Settings) {
    ui.heading(t!("Interfejs"));
    ui.add_space(6.0);
    egui::Grid::new("prefs_interface").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        // Opis w obu językach – do znalezienia także przy niezrozumiałym języku.
        row(ui, "Język / Language", |ui| {
            egui::ComboBox::from_id_salt("language").width(220.0).selected_text(s.language.label()).show_ui(ui, |ui| {
                for lang in crate::i18n::Language::ALL {
                    ui.selectable_value(&mut s.language, lang, lang.label());
                }
            });
        });
        row(ui, "Motyw", |ui| {
            egui::ComboBox::from_id_salt("theme").width(220.0).selected_text(s.theme.label()).show_ui(ui, |ui| {
                for kind in ThemeKind::ALL {
                    ui.selectable_value(&mut s.theme, kind, kind.label());
                }
            });
        });
        row(ui, t!("Kolor płótna"), |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("canvas").width(150.0).selected_text(s.canvas_color.label()).show_ui(ui, |ui| {
                    for c in CanvasColor::ALL {
                        ui.selectable_value(&mut s.canvas_color, c, c.label());
                    }
                });
                if s.canvas_color == CanvasColor::Custom {
                    egui::color_picker::color_edit_button_srgb(ui, &mut s.canvas_custom);
                    let [r, g, b] = s.canvas_custom;
                    ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
                }
            });
        });
        row(ui, t!("Skala interfejsu"), |ui| {
            egui::ComboBox::from_id_salt("ui_scale").width(120.0).selected_text(format!("{} %", s.ui_scale)).show_ui(ui, |ui| {
                for v in UI_SCALES {
                    ui.selectable_value(&mut s.ui_scale, v, format!("{v} %"));
                }
            });
        });
        row(ui, t!("Zakładki zdjęć"), |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut s.photo_tabs_bottom, false, t!("Na górze"));
                ui.radio_value(&mut s.photo_tabs_bottom, true, t!("Na dole"));
            });
        });
        row(ui, t!("Na zakładce"), |ui| {
            ui.vertical(|ui| {
                for mode in TabTitle::ALL {
                    ui.radio_value(&mut s.tab_title, mode, mode.label());
                }
            });
        });
        row(ui, "", |ui| {
            ui.checkbox(&mut s.show_tooltips, t!("Pokaż podpowiedzi"));
        });
        if cfg!(not(target_arch = "wasm32")) {
            row(ui, "", |ui| {
                ui.checkbox(&mut s.check_updates, t!("Sprawdzaj aktualizacje przy starcie (wersja AppImage)"))
                    .on_hover_text(t!("Pyta GitHub o najnowsze wydanie; nowa wersja pobiera się dopiero po kliknięciu „Zaktualizuj”."));
            });
        }
        row(ui, "", |ui| {
            ui.checkbox(&mut s.animations, t!("Animacje (menu, przewijanie)"));
        });
        if crate::platform::CAN_SINGLE_INSTANCE {
            row(ui, "", |ui| {
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.single_instance, t!("Jedno okno programu")).on_hover_text(t!(
                        "Zdjęcia otwierane z menedżera plików (np. „Otwórz za pomocą” w Dolphinie), gdy AsOne już działa, \
                             trafiają do otwartego okna zamiast do nowego. Wyłączone – każde otwarcie to osobne okno."
                    ));
                    if s.single_instance && waiting_for_older_window() {
                        ui.colored_label(
                            theme::p().text_dim,
                            RichText::new(t!(
                                "Działa starsza wersja AsOne bez obsługi nazwy produktu – otwierane pliki trafiają jeszcze do niej. \
                                 To okno przejmie je samo, gdy tamto zostanie zamknięte."
                            ))
                            .small(),
                        );
                    }
                });
            });
        }
        row(ui, t!("Pasek menu"), |ui| {
            ui.vertical(|ui| {
                for style in BarStyle::ALL {
                    ui.radio_value(&mut s.bar_style, style, style.label());
                }
            });
        });
        if cfg!(not(any(target_os = "macos", target_os = "android", target_arch = "wasm32"))) {
            row(ui, "", |ui| {
                ui.checkbox(&mut s.system_title_bar, t!("Systemowy pasek tytułu"))
                    .on_hover_text(t!("Zamiast paska AsOne z menu i przyciskami okna – np. dla menedżerów kafelkowych."));
            });
        }
    });
    ui.add_space(8.0);
    ui.label(RichText::new("Ukryj").strong());
    for item in HideItem::ALL {
        ui.checkbox(s.hidden_mut(item), item.label());
    }
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Interface);
    }
}

fn addons_page(ui: &mut Ui, s: &mut Settings, view: Option<&AddonsView>, result: &mut PrefsResult) {
    let pal = theme::p();
    ui.heading(t!("Dodatki przeglądarki"));
    ui.add_space(4.0);
    ui.label(t!("Dodatek AsOne wysyła zdjęcia zaznaczone na stronie albo w wiadomości i nazwę produktu prosto do tego okna."));
    ui.add_space(6.0);
    egui::Grid::new("prefs_addons").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        if let Some(view) = view {
            row(ui, t!("Pobierz dodatek"), |ui| store_rows(ui, &view.download, result));
        }
        row(ui, "", |ui| {
            ui.checkbox(&mut s.addons_receive, t!("Odbieraj zdjęcia z przeglądarki")).on_hover_text(t!(
                "AsOne nasłuchuje tylko na tym komputerze (127.0.0.1) i przyjmuje zdjęcia wyłącznie od połączonych dodatków."
            ));
        });
        let Some(view) = view else { return };
        row(ui, t!("Stan"), |ui| {
            ui.vertical(|ui| {
                match &view.status {
                    ReceiverStatus::Off if view.bridge.running => {
                        ui.colored_label(pal.ok(), t!("✔ W tym oknie wyłączony – zdjęcia odbiera mostek na stałe"))
                    }
                    ReceiverStatus::Off => ui.colored_label(pal.text_dim, t!("Wyłączony")),
                    ReceiverStatus::Listening(port) => ui.colored_label(pal.ok(), t!("✔ Odbiera na 127.0.0.1:{port}", port = port)),
                    ReceiverStatus::PortBusy(port) => ui.colored_label(
                        pal.warning,
                        t!(
                            "Port {port} zajęty – zdjęcia odbiera inny program (np. mostek asone-bridge albo drugie okno AsOne). \
                             AsOne co kilka sekund sprawdza, czy port się zwolnił.",
                            port = port
                        ),
                    ),
                    ReceiverStatus::Bridge(port) => ui.colored_label(
                        pal.ok(),
                        t!("✔ Odbiera mostek na stałe (127.0.0.1:{port}) i przekazuje zdjęcia do okna AsOne", port = port),
                    ),
                    ReceiverStatus::Error(e) => ui.colored_label(pal.warning, t!("Nie działa: {e}", e = e)),
                };
                if s.addons_receive != view.enabled {
                    ui.small(t!("Zmiana zadziała po „Zastosuj”."));
                }
            });
        });
        row(ui, t!("Połączone"), |ui| {
            ui.vertical(|ui| {
                let paired = &view.paired;
                if let Some(e) = &paired.error {
                    ui.colored_label(pal.warning, t!("Nie udało się odczytać listy: {e}", e = e));
                } else if paired.addons.is_empty() {
                    ui.colored_label(pal.text_dim, t!("Brak połączonych dodatków."));
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                for addon in &paired.addons {
                    // Identyfikatory przycisków z id dodatku, nie z miejsca na liście: „Usuń” trafia w dodatek,
                    // przy którym zaczęło się kliknięcie, także gdy lista zmieni się w jego trakcie.
                    ui.push_id(&addon.id, |ui| {
                        ui.horizontal(|ui| {
                            let title = if addon.legacy {
                                t!("Token wklejony ręcznie").to_string()
                            } else {
                                addon_title(&addon.browser, &addon.version)
                            };
                            let label = ui.label(title);
                            if !addon.legacy {
                                label.on_hover_text(t!(
                                    "{addon}\nIdentyfikator: {id}\nPołączono {ago}",
                                    addon = addon.addon,
                                    id = extension_id(&addon.origin),
                                    ago = time_ago(now, addon.added)
                                ));
                            }
                            let used = match addon.last_used {
                                Some(at) => t!("ostatnio wysłał {ago}", ago = time_ago(now, at)),
                                None => t!("jeszcze nic nie wysłał").to_string(),
                            };
                            ui.colored_label(pal.text_dim, used);
                            if ui
                                .small_button(t!("Usuń"))
                                .on_hover_text(t!("Dodatek przestaje działać od razu – żeby znowu wysyłać zdjęcia, połącz go ponownie."))
                                .clicked()
                            {
                                result.remove_addon = Some(addon.id.clone());
                            }
                        });
                    });
                }
                ui.small(t!("W Opcjach dodatku kliknij „Połącz z AsOne” – AsOne zapyta o zgodę."));
            });
        });
        row(ui, t!("Folder"), |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut s.addons_folder).hint_text(&view.default_folder).desired_width(250.0));
                    if ui.button(t!("Wybierz…")).clicked() {
                        result.pick_addons_folder = true;
                    }
                });
                ui.small(t!("Każdy produkt trafia do podfolderu z jego nazwą. Puste pole – folder domyślny."));
            });
        });
    });
    if let Some(view) = view {
        ui.add_space(12.0);
        ui.label(RichText::new(t!("Zaawansowane")).strong());
        ui.add_space(4.0);
        bridge_row(ui, &view.bridge, result);
    }
    ui.add_space(8.0);
    ui.colored_label(
        pal.text_dim,
        RichText::new(t!("Osobny mostek asone-bridge nie jest potrzebny – zatrzymaj go, bo zajmuje ten sam port.")).small(),
    );
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Addons);
    }
}

/// Preferencje › Zewnętrzne dodatki (zgłoszenie #20, etap 1): „Załaduj…”, lista i tryb dewelopera.
fn plugins_page(ui: &mut Ui, view: Option<&PluginsView>, result: &mut PrefsResult) {
    let pal = theme::p();
    ui.heading(t!("Zewnętrzne dodatki"));
    ui.add_space(4.0);
    ui.label(t!("Dodatki dokładają funkcje, których nie ma w samym AsOne. Dodatek to plik .asone – AsOne sprawdza jego podpis bez \
         internetu i ładuje tylko dodatki podpisane zaufanym kluczem."));
    let Some(view) = view else { return };
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(t!("Załaduj…")).on_hover_text(t!("Wybierz plik dodatku .asone.")).clicked() {
            result.plugin_pick = Some(false);
        }
        if view.developer
            && ui.button(t!("Załaduj folder…")).on_hover_text(t!("Folder dodatku z plikiem asone-addon.json, bez podpisu.")).clicked()
        {
            result.plugin_pick = Some(true);
        }
        if ui.button(t!("Wczytaj ponownie")).on_hover_text(t!("Czyta pliki dodatków od nowa, np. po zmianie.")).clicked() {
            result.plugin_reload = true;
        }
    });
    ui.add_space(6.0);
    if let Some(e) = &view.error {
        ui.colored_label(pal.warning, t!("Nie udało się odczytać listy: {e}", e = e));
    }
    if view.rows.is_empty() {
        ui.colored_label(pal.text_dim, t!("Brak załadowanych dodatków."));
    }
    for row in &view.rows {
        // Identyfikatory przycisków ze ścieżki, nie z miejsca na liście (jak przy połączonych dodatkach).
        ui.push_id(&row.path, |ui| {
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(row.title.as_deref().unwrap_or(t!("Nie udało się odczytać dodatku")));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(t!("Wyrzuć"))
                            .on_hover_text(if row.folder {
                                t!("Usuwa dodatek z listy – folderu nie rusza.")
                            } else {
                                t!("Usuwa dodatek z AsOne.")
                            })
                            .clicked()
                        {
                            result.plugin_remove = Some(row.path.clone());
                        }
                    });
                });
                match &row.status {
                    PluginStatus::Active => ui.colored_label(pal.ok(), t!("✔ Załadowany")),
                    PluginStatus::NeedsDeveloper => ui.colored_label(pal.warning, t!("Nie działa bez trybu dewelopera")),
                    PluginStatus::Error(e) => ui.colored_label(pal.warning, crate::i18n::tr_core(e)),
                };
                let small = |ui: &mut Ui, text: String| {
                    ui.colored_label(pal.text_dim, RichText::new(text).small());
                };
                if row.title.is_some() {
                    small(ui, format!("{} · {}", row.id, row.signer));
                }
                if row.folder || row.title.is_none() {
                    small(ui, row.path.display().to_string());
                }
                match row.browser {
                    Some(true) => small(ui, t!("Dodatek przeglądarki: połączony").to_string()),
                    Some(false) => {
                        small(ui, t!("Dodatek przeglądarki: niepołączony – kliknij „Połącz z AsOne” w jego Opcjach").to_string())
                    }
                    None => {}
                }
                if !row.network.is_empty() {
                    small(ui, t!("Sieć (w kolejnych wersjach): {list}", list = row.network.join(", ")));
                }
                if row.code {
                    small(ui, t!("Kod dodatku uruchomi kolejna wersja AsOne.").to_string());
                }
            });
        });
        ui.add_space(4.0);
    }
    ui.add_space(8.0);
    ui.separator();
    let mut developer = view.developer;
    if ui.checkbox(&mut developer, t!("Tryb dewelopera")).changed() {
        result.plugin_developer = Some(developer);
    }
    ui.colored_label(
        if view.developer { pal.warning } else { pal.text_dim },
        RichText::new(t!("Pozwala ładować dodatki bez zaufanego podpisu: foldery i paczki bez podpisu albo z nieznanym kluczem. \
             Włącz go tylko do pisania i testowania własnych dodatków."))
        .small(),
    );
}

/// Dodatki do pobrania: program, przycisk i – po pobraniu pliku – gdzie on jest i co z nim zrobić.
fn store_rows(ui: &mut Ui, (current, download): &(usize, Download), result: &mut PrefsResult) {
    let pal = theme::p();
    ui.vertical(|ui| {
        egui::Grid::new("prefs_addons_store").num_columns(2).spacing(vec2(14.0, 6.0)).show(ui, |ui| {
            for (i, addon) in ADDONS.iter().enumerate() {
                store_name(ui, addon);
                match addon.source {
                    Source::File { .. } => {
                        let running = *download == Download::Running;
                        let label = if running && *current == i { t!("Pobieranie…") } else { t!("Pobierz") };
                        if ui.add_enabled(!running, store_button(label)).on_hover_text(t!("Pobiera plik dodatku z GitHuba.")).clicked() {
                            result.download_addon = Some(i);
                        }
                    }
                    Source::Page(url) => {
                        if ui.add(store_button(t!("Otwórz stronę"))).on_hover_text(url).clicked() {
                            crate::platform::open_url(url);
                        }
                    }
                    Source::Soon => {
                        ui.add_enabled(false, store_button(t!("Wkrótce")))
                            .on_disabled_hover_text(t!("Dodatek czeka na publikację w katalogu tej przeglądarki."));
                    }
                }
                ui.end_row();
            }
        });
        match download {
            Download::Idle | Download::Running => {}
            Download::Failed(e) => {
                ui.colored_label(pal.warning, e);
            }
            Download::Done(path) => {
                ui.horizontal_wrapped(|ui| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    ui.colored_label(pal.ok(), t!("✔ Pobrano {name}", name = name)).on_hover_text(path.display().to_string());
                    if let Some(dir) = path.parent()
                        && ui.small_button(t!("Otwórz folder")).clicked()
                    {
                        crate::platform::open_in_file_manager(dir);
                    }
                });
                ui.label(t!("W Thunderbirdzie otwórz Dodatki i motywy, kliknij ⚙ › „Zainstaluj dodatek z pliku…” i wskaż ten plik."));
            }
        }
    });
}

fn store_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(label).min_size(vec2(110.0, 0.0))
}

/// Ikona i nazwa programu.
fn store_name(ui: &mut Ui, addon: &Addon) {
    let icon = match addon.icon {
        Icon::Mail => egui::include_image!("../assets/icons/mail.svg"),
        Icon::Browser => egui::include_image!("../assets/icons/globe.svg"),
    };
    ui.horizontal(|ui| {
        ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(16.0, 16.0)).tint(theme::p().icon));
        ui.label(addon.programs);
    });
}

/// Mostek na stałe: stan oraz „Zainstaluj” / „Odinstaluj” (działa od razu, bez „Zastosuj”).
fn bridge_row(ui: &mut Ui, bridge: &BridgeView, result: &mut PrefsResult) {
    let pal = theme::p();
    egui::Grid::new("prefs_addons_bridge").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row(ui, t!("Mostek na stałe"), |ui| {
            ui.vertical(|ui| {
                ui.label(t!("Odbiera zdjęcia także przy zamkniętym oknie: uruchamia się przy logowaniu, bez okna, i otwiera AsOne, gdy dodatek coś wyśle."));
                if let Err(e) = &bridge.support {
                    ui.colored_label(pal.text_dim, e);
                    return;
                }
                match (bridge.installed, bridge.running) {
                    (true, true) => ui.colored_label(pal.ok(), t!("✔ Zainstalowany i działa")),
                    (true, false) => ui.colored_label(pal.warning, t!("Zainstalowany, ale nie działa – uruchomi się przy logowaniu.")),
                    (false, true) => ui.colored_label(pal.text_dim, t!("Odinstalowany – kończy pracę…")),
                    (false, false) => ui.colored_label(pal.text_dim, t!("Nie zainstalowany")),
                };
                if bridge.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t!("Czekam na system…"));
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    if bridge.installed {
                        if !bridge.running && ui.button(t!("Uruchom")).clicked() {
                            result.bridge = Some(BridgeAction::Start);
                        }
                        if ui.button(t!("Odinstaluj")).on_hover_text(t!("Usuwa wpis autostartu; mostek kończy pracę po chwili.")).clicked() {
                            result.bridge = Some(BridgeAction::Uninstall);
                        }
                    } else if ui
                        .button(t!("Zainstaluj mostek na stałe"))
                        .on_hover_text(t!("Dodaje AsOne do programów uruchamianych przy logowaniu i od razu uruchamia mostek."))
                        .clicked()
                    {
                        result.bridge = Some(BridgeAction::Install);
                    }
                });
                ui.small(t!("O połączenie nowego dodatku mostek pyta w oknie AsOne – gdy żadne nie jest otwarte, otwiera je."));
            });
        });
    });
}

fn export_page(ui: &mut Ui, s: &mut Settings) {
    let pal = theme::p();
    ui.heading(t!("Eksport i limity"));
    ui.colored_label(
        pal.text_dim,
        t!("Limity działają przy każdym zapisie – także wtedy, gdy ktoś zapomni ustawić zmniejszanie na górnym pasku."),
    );
    ui.add_space(6.0);
    egui::Grid::new("prefs_export").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row(ui, t!("Maks. wymiary"), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.enforce_dimensions, "");
                ui.add_enabled_ui(s.enforce_dimensions, |ui| {
                    ui.add(egui::DragValue::new(&mut s.max_width).range(16..=16384).suffix(" px"));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut s.max_height).range(16..=16384).suffix(" px"));
                    ui.colored_label(pal.text_dim, t!("(szer. × wys.)"));
                });
            });
        });
        row(ui, t!("Maks. rozmiar pliku"), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.enforce_file_size, "");
                ui.add_enabled(
                    s.enforce_file_size,
                    egui::DragValue::new(&mut s.max_file_mb).range(0.05..=100.0).speed(0.05).fixed_decimals(2).suffix(" MB"),
                );
            });
        });
        row(ui, t!("Najniższa jakość"), |ui| {
            ui.add_enabled(s.enforce_file_size, egui::Slider::new(&mut s.min_quality, 30..=95).suffix(" %"))
                .on_hover_text(t!("Do tej jakości wolno zejść, żeby zmieścić plik w limicie; dalej zdjęcie jest zmniejszane."));
        });
        row(ui, t!("Min. bok"), |ui| {
            let floor = asone_core::finish::MIN_SIDE;
            s.min_side = s.min_side.max(floor);
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut s.min_side).range(floor..=4000).suffix(" px"))
                    .on_hover_text(t!("Nie mniej niż {floor} px.", floor = floor));
                ui.colored_label(pal.text_dim, t!("mniejsze zdjęcia dopełniane białym tłem"));
            });
        });
        row(ui, t!("Ramka przy zmniejszaniu"), |ui| {
            ui.vertical(|ui| {
                ui.checkbox(&mut s.keep_frame, t!("zachowaj ramkę w pełnych pikselach")).on_hover_text(t!(
                    "Gdy zdjęcie z marginesami trzeba zmniejszyć (limit wymiarów, „Max dłuższy bok”), \
                         marginesy do {max} px zostają w pliku dokładnie takie, jak ustawione (np. ramka 5 px), \
                         a zmniejsza się samo zdjęcie. Większe marginesy (np. kwadrat 1:1) skalują się razem ze zdjęciem.",
                    max = asone_core::finish::FRAME_MAX
                ));
                ui.colored_label(
                    pal.text_dim,
                    t!(
                        "np. ramka 5 px na zdjęciu 4000×5000 → plik 2880×3600 z ramką 5 px (ramki do {max} px)",
                        max = asone_core::finish::FRAME_MAX
                    ),
                );
            });
        });
        row(ui, t!("Format plików"), |ui| {
            ui.vertical(|ui| {
                for f in crate::settings::ExportFormat::ALL {
                    ui.radio_value(&mut s.export_format, f, f.label());
                }
                ui.colored_label(
                    pal.text_dim,
                    t!("PNG i WebP zapisują bezstratnie: bez „Białe tło” usunięte tło i marginesy są przezroczyste. \
                        Wybór jest też na górnym pasku – można go ukryć w Interfejs › Ukryj."),
                );
            });
        });
        row(ui, t!("Domyślny folder zapisu"), |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.out_subfolder).hint_text("web").desired_width(140.0))
                    .on_hover_text(t!("Podfolder tworzony obok zdjęć, gdy nie wybrano innego folderu przyciskiem „Folder”."));
                ui.colored_label(pal.text_dim, t!("podfolder obok zdjęć (np. web)"));
            });
        });
    });
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne (3000 × 3600, 3 MB)")).clicked() {
        s.reset_section(PrefsSection::Export);
    }
}

fn pad_label(pad: u8) -> &'static str {
    match pad {
        2 => t!("2 cyfry (01, 02, 10)"),
        3 => t!("3 cyfry (001, 002, 010)"),
        _ => t!("Bez zer (1, 2, 10)"),
    }
}

fn naming_page(ui: &mut Ui, s: &mut Settings, hover_paste_paused: bool, result: &mut PrefsResult) {
    let pal = theme::p();
    let title = if crate::platform::CAN_HOVER_PASTE { t!("Nazwy i schowek") } else { t!("Nazwy plików") };
    ui.heading(title);
    ui.colored_label(
        pal.text_dim,
        t!("Domyślnie wszystkie opcje poniżej są wyłączone (AsOne działa bez zmian). Włącz wybrane reguły poniżej."),
    );
    ui.add_space(8.0);

    if crate::platform::CAN_HOVER_PASTE {
        ui.label(RichText::new(t!("Schowek")).strong());
        ui.add_space(4.0);
        egui::Grid::new("prefs_clipboard").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
            row(ui, t!("Auto-wklejanie"), |ui| {
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.auto_paste_on_hover, t!("Wczytuj nazwę ze schowka po najechaniu na pole"));
                    ui.colored_label(
                        pal.text_dim,
                        t!(
                            "Gdy pole „Wklej nazwę” jest puste – wklei od razu. Gdy coś już wpisano – \
                             zapyta, czy wprowadzić nową nazwę (z opcją wyłączenia na tę sesję)."
                        ),
                    );
                    if cfg!(target_arch = "wasm32") {
                        ui.colored_label(
                            pal.text_dim,
                            t!("W przeglądarce wymaga zezwolenia na odczyt schowka (działa w Chrome/Edge; Firefox i Safari wymagają kliknięcia „Wklej”)."),
                        );
                    }
                    if hover_paste_paused && s.auto_paste_on_hover {
                        ui.horizontal(|ui| {
                            ui.colored_label(pal.warning, t!("Wstrzymano na resztę bieżącej sesji."));
                            if ui.small_button(t!("Wznów teraz")).clicked() {
                                result.resume_hover_paste = true;
                            }
                        });
                    }
                });
            });
        });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
    }
    ui.label(RichText::new(t!("Nazewnictwo przy zapisie")).strong());
    ui.add_space(4.0);
    egui::Grid::new("prefs_naming").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row(ui, t!("Zapis bez nazwy"), |ui| {
            ui.vertical(|ui| {
                ui.checkbox(&mut s.allow_empty_name, t!("Pozwól zapisać bez wklejania nazwy (sama numeracja 1, 2, 3…)"));
                ui.colored_label(
                    pal.text_dim,
                    t!("Gdy pole nazwy jest puste, pliki zostaną ponumerowane od „Start nr” (np. 1.jpg, 2.jpg, 3.jpg)."),
                );
            });
        });
        row(ui, t!("Data w nazwie"), |ui| {
            ui.checkbox(&mut s.append_date, t!("Dopisuj bieżącą datę automatycznie"));
        });
        row(ui, t!("Format daty"), |ui| {
            ui.add_enabled_ui(s.append_date, |ui| {
                egui::ComboBox::from_id_salt("date_format").width(240.0).selected_text(s.date_format.label()).show_ui(ui, |ui| {
                    for fmt in DateFormatPref::ALL {
                        ui.selectable_value(&mut s.date_format, fmt, fmt.label());
                    }
                });
            });
        });
        row(ui, t!("Miejsce daty"), |ui| {
            ui.add_enabled_ui(s.append_date, |ui| {
                egui::ComboBox::from_id_salt("date_position").width(260.0).selected_text(s.date_position.label()).show_ui(ui, |ui| {
                    for pos in DatePositionPref::ALL {
                        ui.selectable_value(&mut s.date_position, pos, pos.label());
                    }
                });
            });
        });
        row(ui, t!("Numeracja"), |ui| {
            s.number_pad = s.number_pad.clamp(1, 3);
            egui::ComboBox::from_id_salt("number_pad").width(200.0).selected_text(pad_label(s.number_pad)).show_ui(ui, |ui| {
                for pad in [1u8, 2, 3] {
                    ui.selectable_value(&mut s.number_pad, pad, pad_label(pad));
                }
            });
        });
        row(ui, t!("Separator"), |ui| {
            egui::ComboBox::from_id_salt("name_separator").width(180.0).selected_text(s.name_separator.label()).show_ui(ui, |ui| {
                for sep in SeparatorPref::ALL {
                    ui.selectable_value(&mut s.name_separator, sep, sep.label());
                }
            });
        });
        row(ui, t!("Wielkość liter"), |ui| {
            ui.checkbox(&mut s.name_lowercase, t!("Wszystko małymi literami (np. nazwa-marka-model-1.jpg)"));
        });
        row(ui, t!("Stały prefiks"), |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.name_prefix).hint_text(t!("np. sklep")).desired_width(170.0));
                ui.colored_label(pal.text_dim, t!("przed nazwą (pusty = brak)"));
            });
        });
        row(ui, t!("Stały sufiks"), |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut s.name_suffix).hint_text(t!("np. hd")).desired_width(170.0));
                ui.colored_label(pal.text_dim, t!("po nazwie, przed numerem"));
            });
        });
        row(ui, t!("Po zapisie"), |ui| {
            ui.checkbox(&mut s.clear_name_after_export, t!("Wyczyść pole „Wklej nazwę” po udanym eksporcie"))
                .on_hover_text(t!("Przydatne w parze z auto-wklejaniem ze schowka przy obróbce kolejnych produktów."));
        });
    });

    ui.add_space(10.0);
    let opts = s.naming_options(crate::platform::local_date());
    let start = s.start_number.max(1) as usize;
    let ex1 = s.output_file_name("Nazwa-MARKA-Model", start, None, &opts);
    let ex2 = s.output_file_name("Nazwa-MARKA-Model", start + 1, None, &opts);
    egui::Frame::new()
        .fill(pal.field)
        .corner_radius(egui::CornerRadius::same(pal.radius))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.label(RichText::new(t!("Podgląd nazw")).strong());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(pal.text_dim, t!("Z nazwą:"));
                ui.monospace(format!("{ex1},  {ex2}"));
            });
            if s.allow_empty_name {
                let n1 = s.output_file_name("", start, None, &opts);
                let n2 = s.output_file_name("", start + 1, None, &opts);
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(pal.text_dim, t!("Bez nazwy:"));
                    ui.monospace(format!("{n1},  {n2}"));
                });
            }
        });

    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Naming);
    }
}

/// Retusz LaMa: opis, plik modelu, pobieranie.
fn retouch_page(ui: &mut Ui, s: &mut Settings, download: Option<&DownloadView>, result: &mut PrefsResult) {
    let pal = theme::p();
    ui.heading(t!("Retusz (LaMa)"));
    ui.colored_label(
        pal.text_dim,
        t!("Usuwa kurz, rysy, napisy, metki i drobne przedmioty: zaznacz je prostokątem (narzędzie M) i wybierz \
         „Usuń obiekt (LaMa)” w panelu albo pod prawym przyciskiem na zdjęciu. Model dorysowuje tło z otoczenia – \
         lokalnie, bez wysyłania zdjęcia i bez opłat."),
    );
    ui.add_space(4.0);
    ui.colored_label(
        pal.text_dim,
        t!("Najlepiej działa na małych obszarach na jednolitym albo powtarzalnym tle. Duże obszary i fragmenty samego \
         produktu mogą wyjść rozmyte – wtedy Cofnij nie pomoże, ale „Przywróć oryginał” wczyta plik od nowa."),
    );
    if !crate::ai::AVAILABLE {
        ui.colored_label(
            pal.warning,
            t!("Retusz LaMa działa lokalnie na Linux, Windows, macOS i Androidzie – w tej wersji jest niedostępny."),
        );
    }
    ui.add_space(8.0);
    ui.checkbox(&mut s.lama_enabled, egui::RichText::new(t!("Używam retuszu LaMa")).strong())
        .on_hover_text(t!("Odznacz („nie używam”): znikają wszystkie opcje LaMa – zakładka w „Narzędziach AI”, przycisk przy zaznaczeniu i pozycja w menu zdjęcia."));
    ui.add_space(6.0);
    egui::Grid::new("prefs_lama").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row(ui, t!("Model"), |ui| {
            ui.horizontal(|ui| {
                ui.label(t!("Big-LaMa (Apache-2.0), wejście 512 × 512, kilka sekund na procesorze"));
                ui.hyperlink_to(t!("strona modelu"), crate::settings::LAMA_PAGE);
            });
        });
        if crate::ai::AVAILABLE {
            gpu_accel_row(ui, s);
        }
        row(ui, t!("Plik modelu"), |ui| {
            ui.horizontal(|ui| {
                let default = crate::settings::default_models_dir().join(crate::settings::LAMA_FILE);
                ui.add(egui::TextEdit::singleline(&mut s.lama_path).hint_text(default.display().to_string()).desired_width(300.0));
                if crate::platform::CAN_PICK_FOLDER && ui.button(t!("Wybierz…")).clicked() {
                    result.pick_model = Some(ModelFile::Lama);
                }
            });
        });
        row(ui, "", |ui| {
            match std::fs::metadata(s.lama_model_path()) {
                Ok(m) if m.is_file() => {
                    ui.colored_label(pal.ok(), t!("✔ Plik jest ({mb} MB)", mb = format!("{:.0}", m.len() as f64 / 1_048_576.0)))
                }
                _ => ui.colored_label(pal.warning, t!("Brak pliku – pobierz model poniżej (ok. 208 MB) albo wskaż plik .onnx")),
            };
        });
        row(ui, t!("Pobieranie"), |ui| {
            ui.vertical(|ui| {
                match download {
                    Some(d) if d.model == ModelFile::Lama => {
                        let frac = d.total.map_or(0.0, |t| d.done as f32 / t.max(1) as f32);
                        let text = match d.total {
                            Some(t) => format!("{:.0} / {:.0} MB", d.done as f64 / 1_048_576.0, t as f64 / 1_048_576.0),
                            None => format!("{:.0} MB", d.done as f64 / 1_048_576.0),
                        };
                        ui.add(egui::ProgressBar::new(frac).desired_width(300.0).text(format!("LaMa · {text}")));
                    }
                    _ => {
                        if ui.add_enabled(crate::ai::AVAILABLE && download.is_none(), egui::Button::new(t!("Pobierz model"))).clicked() {
                            result.download = Some((ModelFile::Lama, s.lama_model_path(), String::new()));
                        }
                    }
                }
                ui.horizontal(|ui| {
                    ui.small(t!("lub pobierz ręcznie:"));
                    ui.hyperlink_to(egui::RichText::new(crate::settings::LAMA_URL).small(), crate::settings::LAMA_URL);
                });
            });
        });
    });
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Retouch);
    }
}

/// waifu2x: opis, „Używam”, domyślne ustawienia, katalog modeli.
fn upscale_page(ui: &mut Ui, s: &mut Settings) {
    use crate::waifu2x::{MAX_INPUT_SIDE, NOISE_LEVELS, Style, models_dir, noise_label};
    let pal = theme::p();
    ui.heading(t!("Powiększanie (waifu2x)"));
    ui.colored_label(
        pal.text_dim,
        t!("waifu2x to sieć neuronowa autora nagadomi (model swin_unet z projektu nunif): powiększa 2× albo 4× z ostrymi \
         krawędziami, bez jasnych obwódek, i usuwa artefakty JPEG. Najlepiej na małych zdjęciach i czystych tłach – \
         np. zamiast dopełniać białym tłem do 500 px. Lokalnie, bez opłat."),
    );
    ui.add_space(4.0);
    ui.colored_label(
        pal.text_dim,
        t!(
            "Modele (ok. 20 MB na wariant) pobierają się same przy pierwszym użyciu z unlimited.waifu2x.net. \
             Dłuższy bok zdjęcia najwyżej {max} px; czas: kilka–kilkadziesiąt sekund.",
            max = MAX_INPUT_SIDE
        ),
    );
    if !crate::ai::AVAILABLE {
        ui.colored_label(pal.warning, t!("waifu2x działa lokalnie na Linux, Windows, macOS i Androidzie – w tej wersji jest niedostępny."));
    }
    ui.add_space(8.0);
    ui.checkbox(&mut s.waifu2x_enabled, egui::RichText::new(t!("Używam waifu2x")).strong()).on_hover_text(t!(
        "Odznacz („nie używam”): znikają wszystkie opcje waifu2x – zakładka w „Narzędziach AI” i pozycja w menu zdjęcia."
    ));
    ui.add_space(6.0);
    let w2x_on = s.waifu2x_enabled;
    egui::Grid::new("prefs_w2x").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row_enabled(ui, w2x_on, t!("Rodzaj"), |ui| {
            ui.horizontal(|ui| {
                for style in Style::ALL {
                    ui.radio_value(&mut s.waifu2x_style, style, style.label());
                }
            });
        });
        row_enabled(ui, w2x_on, t!("Skala"), |ui| {
            ui.horizontal(|ui| {
                for scale in [2u32, 4] {
                    ui.radio_value(&mut s.waifu2x_scale, scale, format!("{scale}×"));
                }
            });
        });
        row_enabled(ui, w2x_on, t!("Odszumianie"), |ui| {
            egui::ComboBox::from_id_salt("prefs_w2x_noise").selected_text(noise_label(s.waifu2x_noise)).show_ui(ui, |ui| {
                for n in NOISE_LEVELS {
                    ui.selectable_value(&mut s.waifu2x_noise, n, noise_label(n));
                }
            });
        });
        row_enabled(ui, w2x_on, t!("Modele"), |ui| {
            ui.vertical(|ui| {
                let dir = models_dir();
                let count = std::fs::read_dir(&dir)
                    .map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "onnx")).count())
                    .unwrap_or(0);
                ui.small(t!("{dir} (pobrane warianty: {count})", dir = dir.display(), count = count));
                ui.horizontal_wrapped(|ui| {
                    ui.hyperlink_to(egui::RichText::new("unlimited.waifu2x.net").small(), "https://unlimited.waifu2x.net/");
                    ui.small("·");
                    ui.hyperlink_to(egui::RichText::new(t!("projekt nunif (MIT)")).small(), "https://github.com/nagadomi/nunif");
                });
            });
        });
        if crate::ai::AVAILABLE {
            gpu_accel_row(ui, s);
        }
    });
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Upscale);
    }
}

/// Replicate: jeden przełącznik dla wszystkich płatnych funkcji, klucz i model edycji.
fn replicate_page(ui: &mut Ui, s: &mut Settings, result: &mut PrefsResult) {
    let pal = theme::p();
    ui.heading(t!("Replicate (edycja AI online)"));
    ui.colored_label(
        pal.text_dim,
        t!("Edycja zdjęcia poleceniem (np. białe tło z cieniem, usunięcie napisów). Płatne za każdy obraz z kredytu \
         konta Replicate; zdjęcie jest wysyłane na serwery Replicate (dane zapytań kasowane po godzinie)."),
    );
    ui.add_space(8.0);
    ui.checkbox(&mut s.replicate_enabled, egui::RichText::new(t!("Włącz funkcje Replicate")).strong())
        .on_hover_text(t!("Wyłączone: znikają wszystkie płatne przyciski Replicate (panel „Edycja AI” i menu zdjęcia)."));
    if !crate::ai::REPLICATE_AVAILABLE {
        ui.colored_label(
            pal.warning,
            t!("W przeglądarce Replicate nie działa – blokuje zapytania ze stron WWW. Użyj wersji na komputer albo Androida."),
        );
    }
    ui.add_space(6.0);
    ui.add_enabled_ui(s.replicate_enabled, |ui| {
        egui::Grid::new("prefs_replicate").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
            row(ui, t!("Klucz API"), |ui| {
                ui.vertical(|ui| {
                    let field =
                        ui.add(egui::TextEdit::singleline(&mut s.replicate_key).password(true).hint_text("r8_…").desired_width(300.0));
                    native_text(ui, &field, crate::platform::TextTarget::ReplicateKey, &s.replicate_key, result);
                    ui.horizontal_wrapped(|ui| {
                        ui.hyperlink_to(egui::RichText::new(t!("utwórz klucz")).small(), "https://replicate.com/account/api-tokens");
                        ui.small("·");
                        ui.hyperlink_to(egui::RichText::new(t!("kredyt i rozliczenia")).small(), "https://replicate.com/account/billing");
                    });
                    let key = s.replicate_api_key();
                    if key.is_empty() {
                        ui.colored_label(pal.warning, egui::RichText::new(t!("brak klucza – funkcje Replicate są ukryte")).small());
                    } else if s.replicate_key.trim().is_empty() {
                        ui.colored_label(
                            pal.ok(),
                            egui::RichText::new(t!(
                                "✔ klucz {key} – z REPLICATE_API_TOKEN albo ~/.config/asone/replicate-token",
                                key = crate::settings::masked_key(&key)
                            ))
                            .small(),
                        );
                    } else {
                        ui.colored_label(
                            pal.ok(),
                            egui::RichText::new(t!("✔ zapisany klucz {key}", key = crate::settings::masked_key(&key))).small(),
                        );
                    }
                    ui.small(t!("Klucz wpisany tutaj jest zapisywany tylko lokalnie, w ustawieniach AsOne."));
                });
            });
            row(ui, t!("Model"), |ui| {
                ui.vertical(|ui| {
                    for model in EditModel::ALL {
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut s.replicate_model,
                                model,
                                t!("{model} – {price} za obraz", model = model.label(), price = model.price()),
                            );
                            ui.hyperlink_to(egui::RichText::new("strona").small(), model.page_url());
                        });
                    }
                    ui.small(t!("Ceny z cennika Replicate z 20.11.2026; wyniki wolno używać komercyjnie (strona modelu)."));
                });
            });
            row(ui, t!("Wysyłane"), |ui| {
                ui.vertical(|ui| {
                    ui.small(t!("obraz z zakładki (kadr, marginesy, smartfon) jako JPEG do 1536 px"));
                    ui.small(t!("wynik (ok. 1 Mpx) zastępuje zdjęcie w zakładce – „Przywróć oryginał” wraca do pliku"));
                });
            });
        });
    });
    ui.add_space(10.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Replicate);
    }
}

/// RMBG-3.0 online (fal.ai): koszt, klucz API, co jest wysyłane.
fn online_rows(ui: &mut Ui, s: &mut Settings, result: &mut PrefsResult) {
    let pal = theme::p();
    row(ui, t!("Wymagania"), |ui| {
        ui.vertical(|ui| {
            ui.colored_label(pal.warning, t!("internet · konto fal.ai z doładowanymi kredytami"));
            ui.horizontal_wrapped(|ui| {
                ui.small(t!("0,018 USD za zdjęcie (cennik fal.ai z 20.11.2026) –"));
                ui.hyperlink_to(egui::RichText::new(t!("aktualna cena")).small(), s.ai_model.page_url());
            });
            ui.small(t!("kilka–kilkanaście sekund na zdjęcie (wysyłanie + model na serwerze)"));
        });
    });
    row(ui, t!("Klucz fal.ai"), |ui| {
        ui.vertical(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut s.fal_key)
                    .password(true)
                    .hint_text(t!("klucz API fal.ai (albo zmienna FAL_KEY)"))
                    .desired_width(300.0),
            );
            native_text(ui, &field, crate::platform::TextTarget::FalKey, &s.fal_key, result);
            ui.horizontal_wrapped(|ui| {
                ui.hyperlink_to(egui::RichText::new(t!("utwórz klucz")).small(), "https://fal.ai/dashboard/keys");
                ui.small("·");
                ui.hyperlink_to(egui::RichText::new(t!("saldo i zużycie")).small(), "https://fal.ai/dashboard/usage-billing");
                ui.small("·");
                ui.hyperlink_to(egui::RichText::new(t!("historia zapytań")).small(), "https://fal.ai/dashboard/requests");
            });
            ui.small(t!("Klucz jest zapisywany tylko lokalnie, w ustawieniach AsOne."));
            let key = s.fal_api_key();
            if !key.is_empty() {
                let from = if s.fal_key.trim().is_empty() { t!(" – ze zmiennej FAL_KEY") } else { "" };
                ui.colored_label(
                    pal.ok(),
                    egui::RichText::new(format!("{}{from}", t!("✔ zapisany klucz {key}", key = crate::settings::masked_key(&key)))).small(),
                );
            }
        });
    });
    row(ui, t!("Licencja"), |ui| {
        ui.vertical(|ui| {
            ui.colored_label(pal.ok(), t!("do zastosowań komercyjnych"));
            ui.horizontal_wrapped(|ui| {
                ui.small(t!("fal.ai: „Commercial use” – model trenowany wyłącznie na licencjonowanych danych –"));
                ui.hyperlink_to(egui::RichText::new(t!("warunki na stronie modelu")).small(), s.ai_model.page_url());
            });
        });
    });
    row(ui, t!("Wysyłane"), |ui| {
        ui.vertical(|ui| {
            ui.small(t!(
                "zdjęcie jako JPEG (dłuższy bok do {side} px, bez metadanych) do fal.ai, model bria/rmbg-3",
                side = crate::ai::FAL_UPLOAD_SIDE
            ));
            ui.small(t!("wynik: maska przezroczystości w rozmiarze zdjęcia – dalej jak przy modelach lokalnych"));
        });
    });
}

fn ai_page(ui: &mut Ui, s: &mut Settings, download: Option<&DownloadView>, result: &mut PrefsResult) {
    let pal = theme::p();
    ui.heading(t!("Usuwanie tła (AI)"));
    if s.ai_model.is_online() {
        ui.colored_label(pal.warning, t!("RMBG-3.0 online: zdjęcie jest wysyłane do fal.ai, każde usunięcie tła jest płatne."));
    } else if crate::ai::model_available(AiModel::Rmbg20) {
        ui.colored_label(pal.text_dim, t!("Modele BRIA RMBG-1.4 i 2.0 działają lokalnie – zdjęcia nie są nigdzie wysyłane."));
    } else {
        ui.colored_label(pal.text_dim, t!("Model BRIA RMBG-1.4 działa lokalnie – zdjęcia nie są nigdzie wysyłane."));
    }
    if !crate::ai::AVAILABLE {
        ui.colored_label(
            pal.warning,
            t!("Na tej platformie działa model online RMBG-3.0 (fal.ai); modele lokalne – tylko na Linux, Windows, macOS i Androidzie."),
        );
    }
    // Model, który tu nie zadziała (lokalny bez ONNX Runtime, RMBG-2.0 na telefonie) – w szkicu od razu inny
    // (zapis dopiero po OK): lokalny RMBG-1.4, a bez modeli lokalnych – online.
    if !crate::ai::model_available(s.ai_model) {
        s.ai_model = if crate::ai::model_available(AiModel::Rmbg14) { AiModel::Rmbg14 } else { AiModel::Rmbg30Fal };
    }
    ui.add_space(6.0);
    egui::Grid::new("prefs_ai").num_columns(2).spacing(vec2(14.0, 8.0)).show(ui, |ui| {
        row(ui, t!("Model"), |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("ai_model").width(220.0).selected_text(s.ai_model.label()).show_ui(ui, |ui| {
                    for m in AiModel::ALL.into_iter().filter(|m| crate::ai::model_available(*m)) {
                        ui.selectable_value(&mut s.ai_model, m, m.label());
                    }
                });
                ui.hyperlink_to(t!("strona modelu"), s.ai_model.page_url());
            });
        });
        if s.ai_model.is_online() {
            online_rows(ui, s, result);
            return;
        }
        row(ui, t!("Wymagania"), |ui| {
            let (weights, run) = crate::ai::memory_need_gb(s.ai_model);
            let (text, color) = match s.ai_model {
                AiModel::Rmbg14 if cfg!(target_os = "android") => {
                    (t!("ok. {gb} GB RAM · kilka sekund na zdjęcie", gb = format!("{:.0}", weights + run)), pal.text_dim)
                }
                AiModel::Rmbg14 => (t!("ok. {gb} GB RAM · ok. 1 s na zdjęcie", gb = format!("{:.0}", weights + run)), pal.text_dim),
                AiModel::Rmbg20 => (
                    t!("ok. {gb} GB wolnej pamięci RAM · 15–20 s na zdjęcie (procesor)", gb = format!("{:.0}", (weights + run).ceil())),
                    pal.warning,
                ),
                AiModel::Rmbg30Fal => (String::new(), pal.text_dim),
            };
            ui.vertical(|ui| {
                ui.colored_label(color, text);
                if let Some(free) = crate::ai::free_memory_bytes() {
                    ui.small(t!("teraz wolne: {gb} GB (RAM + swap)", gb = format!("{:.1}", free as f64 / (1u64 << 30) as f64)));
                }
            });
        });
        gpu_accel_row(ui, s);
        row(ui, t!("Plik modelu"), |ui| {
            ui.horizontal(|ui| {
                let default = crate::settings::default_models_dir().join(s.ai_model.file_name());
                let field = match s.ai_model {
                    AiModel::Rmbg14 => &mut s.ai_path_14,
                    AiModel::Rmbg20 | AiModel::Rmbg30Fal => &mut s.ai_path_20,
                };
                ui.add(egui::TextEdit::singleline(field).hint_text(default.display().to_string()).desired_width(300.0));
                if crate::platform::CAN_PICK_FOLDER && ui.button(t!("Wybierz…")).clicked() {
                    result.pick_model = Some(ModelFile::Rmbg(s.ai_model));
                }
            });
        });
        row(ui, "", |ui| {
            let path = s.ai_model_path();
            match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => {
                    ui.colored_label(pal.ok(), t!("✔ Plik jest ({mb} MB)", mb = format!("{:.0}", m.len() as f64 / 1_048_576.0)))
                }
                _ => ui.colored_label(pal.warning, t!("Brak pliku – pobierz model poniżej albo wskaż istniejący plik .onnx")),
            };
        });
        row(ui, t!("Pobieranie"), |ui| {
            ui.vertical(|ui| {
                match download {
                    Some(d) if matches!(d.model, ModelFile::Rmbg(_)) => {
                        let frac = d.total.map_or(0.0, |t| d.done as f32 / t.max(1) as f32);
                        let text = match d.total {
                            Some(t) => format!("{:.0} / {:.0} MB", d.done as f64 / 1_048_576.0, t as f64 / 1_048_576.0),
                            None => format!("{:.0} MB", d.done as f64 / 1_048_576.0),
                        };
                        ui.add(egui::ProgressBar::new(frac).desired_width(300.0).text(format!("{} · {text}", d.model.label())));
                    }
                    _ => {
                        // Bez tokenu RMBG-2.0 pobiera się tylko z zapasowego serwera (gdy wydanie go ma).
                        #[cfg(not(target_arch = "wasm32"))]
                        let mirrored = crate::mirror::source(s.ai_model.file_name()).is_some();
                        #[cfg(target_arch = "wasm32")]
                        let mirrored = false;
                        let needs_token = s.ai_model.needs_token() && s.hf_token.trim().is_empty() && !mirrored;
                        let button = ui.add_enabled(crate::ai::AVAILABLE && !needs_token, egui::Button::new(t!("Pobierz model")));
                        let button = if needs_token {
                            button.on_disabled_hover_text(t!("RMBG-2.0 wymaga tokenu Hugging Face (poniżej)"))
                        } else {
                            button
                        };
                        if button.clicked() {
                            result.download = Some((ModelFile::Rmbg(s.ai_model), s.ai_model_path(), s.hf_token.clone()));
                        }
                    }
                }
                ui.horizontal(|ui| {
                    ui.small(t!("lub pobierz ręcznie:"));
                    ui.hyperlink_to(egui::RichText::new(s.ai_model.download_url()).small(), s.ai_model.download_url());
                });
            });
        });
        // Token jest tylko dla RMBG-2.0 – bez tego modelu (Android) pole by myliło.
        if !crate::ai::model_available(AiModel::Rmbg20) {
            return;
        }
        row(ui, t!("Token Hugging Face"), |ui| {
            ui.vertical(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut s.hf_token)
                        .password(true)
                        .hint_text(t!("hf_…  (potrzebny tylko dla RMBG-2.0)"))
                        .desired_width(300.0),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.small(t!("klucz (token) po rejestracji na huggingface.co jest darmowy –"));
                    ui.hyperlink_to(egui::RichText::new(t!("utwórz token (Read)")).small(), "https://huggingface.co/settings/tokens");
                });
                ui.small(t!("dla RMBG-2.0 zaakceptuj też licencję na stronie modelu. Token jest zapisywany tylko lokalnie."));
            });
        });
    });
    ui.add_space(8.0);
    let note = if s.ai_model.is_online() {
        t!("RMBG-3.0 przez fal.ai: także do zastosowań komercyjnych; zapytania rozlicza fal.ai (przedpłacone kredyty).")
    } else {
        t!("Lokalne modele BRIA RMBG-1.4 i 2.0 są darmowe do użytku niekomercyjnego; do komercyjnego potrzebna jest umowa \
         z BRIA – albo RMBG-3.0 przez fal.ai.")
    };
    ui.colored_label(pal.text_dim, egui::RichText::new(note).small());
    ui.add_space(6.0);
    if ui.button(t!("Przywróć domyślne")).clicked() {
        s.reset_section(PrefsSection::Ai);
    }
}
