//! Ustawienia zapamiętywane między uruchomieniami (Ustawienia › Preferencje).

use asone_core::finish::{ExportLimits, MIB};
use asone_core::naming::{Date, DateFormat, DatePosition, NamingOptions, Separator, slugify};
use serde::{Deserialize, Serialize};

use crate::theme::{Appearance, ThemeKind};

pub const STORAGE_KEY: &str = "asone-settings";

/// Dostępne skale interfejsu (%), przełączane przyciskami −/+ na pasku tytułu.
pub const UI_SCALES: [u32; 9] = [75, 85, 100, 110, 125, 150, 175, 200, 250];

/// Widok listy plików.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListView {
    /// Siatka miniatur (rozmiar suwakiem, nazwy opcjonalnie).
    #[default]
    Thumbnails,
    /// Wiersze: miniatura + pełna, zawijana nazwa.
    List,
    /// Tabela: nazwa, wymiary, rozmiar, typ.
    Details,
}

/// Ustawienia listy plików.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListOptions {
    pub view: ListView,
    /// Bok miniatury w siatce (w liście – połowa).
    pub thumb_size: f32,
    /// Nazwy pod miniaturami.
    pub show_names: bool,
}

impl Default for ListOptions {
    fn default() -> Self {
        Self { view: ListView::Thumbnails, thumb_size: 120.0, show_names: true }
    }
}

/// Co pokazuje zakładka zdjęcia.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabTitle {
    /// Skrócona w środku nazwa z zachowaną końcówką (`#3 · nazwa…-1.jpg`) i elastyczna szerokość.
    Compact,
    /// `#3 · pełna-nazwa-pliku.jpg`
    #[default]
    Full,
    /// Tylko numer kolejności: `#3` (pełna nazwa w podpowiedzi).
    NumberOnly,
}

impl TabTitle {
    pub const ALL: [TabTitle; 3] = [TabTitle::Full, TabTitle::Compact, TabTitle::NumberOnly];

    pub fn label(self) -> &'static str {
        match self {
            TabTitle::Compact => t!("Skrócona nazwa (#1 · nazwa…-1.jpg)"),
            TabTitle::Full => t!("Pokazuj pełną nazwę (#1 · nazwa)"),
            TabTitle::NumberOnly => t!("Pokazuj tylko numer kolejności (#1)"),
        }
    }
}

/// Format plików z „Zapisz z zakładek”.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFormat {
    /// JPEG (bez przezroczystości) – jak dotąd.
    #[default]
    Jpeg,
    /// PNG – bezstratnie, z przezroczystością (usunięte tło bez „Białe tło”).
    Png,
    /// WebP bezstratny – z przezroczystością, zwykle mniejszy niż PNG.
    WebP,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 3] = [ExportFormat::Jpeg, ExportFormat::Png, ExportFormat::WebP];

    pub fn to_core(self) -> asone_core::format::OutputFormat {
        use asone_core::format::OutputFormat;
        match self {
            ExportFormat::Jpeg => OutputFormat::Jpeg,
            ExportFormat::Png => OutputFormat::Png,
            ExportFormat::WebP => OutputFormat::WebP,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Jpeg => t!("JPG (bez przezroczystości)"),
            ExportFormat::Png => t!("PNG (z przezroczystością)"),
            ExportFormat::WebP => t!("WebP bezstratny (z przezroczystością)"),
        }
    }
}

/// Klucz API do pokazania: początek i koniec, np. `r8_A…x9Kq` (całości nie widać).
pub fn masked_key(key: &str) -> String {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len());
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// Retusz LaMa (Big-LaMa w ONNX, Apache-2.0): plik modelu.
pub const LAMA_URL: &str = "https://huggingface.co/Carve/LaMa-ONNX/resolve/main/lama_fp32.onnx";
pub const LAMA_PAGE: &str = "https://huggingface.co/Carve/LaMa-ONNX";
pub const LAMA_FILE: &str = "lama-fp32.onnx";

/// Plik modelu do pobrania w Preferencjach: usuwanie tła (RMBG) albo retusz (LaMa).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFile {
    Rmbg(AiModel),
    Lama,
}

impl ModelFile {
    pub fn label(self) -> &'static str {
        match self {
            ModelFile::Rmbg(m) => m.label(),
            ModelFile::Lama => "LaMa (Big-LaMa, ~208 MB)",
        }
    }

    pub fn download_url(self) -> &'static str {
        match self {
            ModelFile::Rmbg(m) => m.download_url(),
            ModelFile::Lama => LAMA_URL,
        }
    }

    pub fn page_url(self) -> &'static str {
        match self {
            ModelFile::Rmbg(m) => m.page_url(),
            ModelFile::Lama => LAMA_PAGE,
        }
    }

    /// Czy pobieranie wymaga tokenu Hugging Face (tylko RMBG-2.0) – inne modele są publiczne i tokenu nie dostają.
    pub fn needs_token(self) -> bool {
        matches!(self, ModelFile::Rmbg(m) if m.needs_token())
    }

    /// Nazwa pliku modelu (też na zapasowym serwerze, [`crate::mirror`]).
    pub fn file_name(self) -> &'static str {
        match self {
            ModelFile::Rmbg(m) => m.file_name(),
            ModelFile::Lama => LAMA_FILE,
        }
    }
}

/// Model edycji zdjęcia poleceniem na Replicate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditModel {
    /// FLUX.1 Kontext Pro – 0,04 USD za obraz (cennik Replicate z 20.11.2026).
    #[default]
    KontextPro,
    /// FLUX.1 Kontext Max – dokładniejszy, 0,08 USD za obraz.
    KontextMax,
}

impl EditModel {
    pub const ALL: [EditModel; 2] = [EditModel::KontextPro, EditModel::KontextMax];

    /// Identyfikator modelu na Replicate.
    pub fn id(self) -> &'static str {
        match self {
            EditModel::KontextPro => "black-forest-labs/flux-kontext-pro",
            EditModel::KontextMax => "black-forest-labs/flux-kontext-max",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EditModel::KontextPro => "FLUX.1 Kontext Pro",
            EditModel::KontextMax => t!("FLUX.1 Kontext Max (dokładniejszy)"),
        }
    }

    /// Cena jednego obrazu (cennik Replicate z 20.11.2026).
    pub fn price(self) -> &'static str {
        match self {
            EditModel::KontextPro => "0,04 $",
            EditModel::KontextMax => "0,08 $",
        }
    }

    pub fn page_url(self) -> String {
        format!("https://replicate.com/{}", self.id())
    }
}

/// Gotowe polecenia edycji AI: (etykieta w bieżącym języku, polecenie dla modelu – po angielsku,
/// tak rozumie najlepiej).
pub fn ai_presets() -> [(&'static str, &'static str); 5] {
    [
        (
            t!("Białe tło i delikatny cień"),
            "Place the product on a pure white background with a soft, natural shadow under it. \
             Keep the product exactly the same: shape, colors, text and logos.",
        ),
        (
            t!("Usuń napisy i znaki wodne"),
            "Remove all watermarks, captions and overlaid text that are not printed on the product. \
             Keep everything else exactly the same.",
        ),
        (
            t!("Popraw światło i kolory"),
            "Improve the lighting to bright, even studio light with natural colors and crisp details. \
             Do not change the product's shape, text or logos.",
        ),
        (
            t!("Usuń kurz i rysy"),
            "Remove dust, scratches and small blemishes from the product surface. Keep everything else exactly the same.",
        ),
        (
            t!("Produkt we wnętrzu"),
            "Place the product in a bright, modern home interior with realistic lighting and shadows. \
             Keep the product exactly the same, including text and logos.",
        ),
    ]
}

/// Wygląd paska menu (tytułowego).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BarStyle {
    /// Płaski pasek oddzielony od reszty cienką ciemną linią – delikatny.
    #[default]
    Flat,
    /// Połysk: błysk w górnej połowie, ku dołowi ciemniej.
    Gloss,
    /// Bez efektu (jednolity, bez linii).
    Plain,
}

impl BarStyle {
    pub const ALL: [BarStyle; 3] = [BarStyle::Flat, BarStyle::Gloss, BarStyle::Plain];

    pub fn label(self) -> &'static str {
        match self {
            BarStyle::Flat => t!("Płaski z linią (delikatny)"),
            BarStyle::Gloss => t!("Połysk"),
            BarStyle::Plain => t!("Bez efektu"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CanvasColor {
    /// Z motywu.
    #[default]
    Theme,
    Black,
    DarkGray,
    MediumGray,
    LightGray,
    White,
    Custom,
}

impl CanvasColor {
    pub const ALL: [CanvasColor; 7] = [
        CanvasColor::Theme,
        CanvasColor::Black,
        CanvasColor::DarkGray,
        CanvasColor::MediumGray,
        CanvasColor::LightGray,
        CanvasColor::White,
        CanvasColor::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CanvasColor::Theme => t!("Z motywu"),
            CanvasColor::Black => t!("Czarny"),
            CanvasColor::DarkGray => t!("Ciemnoszary"),
            CanvasColor::MediumGray => t!("Szary"),
            CanvasColor::LightGray => t!("Jasnoszary"),
            CanvasColor::White => t!("Biały"),
            CanvasColor::Custom => t!("Własny"),
        }
    }
}

/// Model usuwania tła.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiModel {
    /// BRIA RMBG-1.4 – publiczny, bez rejestracji.
    #[default]
    Rmbg14,
    /// BRIA RMBG-2.0 – dokładniejszy; repozytorium wymaga tokenu Hugging Face i akceptacji licencji.
    Rmbg20,
    /// BRIA RMBG-3.0 online przez fal.ai (`bria/rmbg-3`) – zdjęcie jest wysyłane, płatne za zdjęcie.
    Rmbg30Fal,
}

impl AiModel {
    pub const ALL: [AiModel; 3] = [AiModel::Rmbg14, AiModel::Rmbg20, AiModel::Rmbg30Fal];

    pub fn label(self) -> &'static str {
        match self {
            AiModel::Rmbg14 => "RMBG-1.4 (BRIA, ~176 MB)",
            AiModel::Rmbg20 => "RMBG-2.0 (BRIA, ~1 GB)",
            AiModel::Rmbg30Fal => "RMBG-3.0 online (fal.ai)",
        }
    }

    /// Model działa na serwerze (zdjęcie wysyłane przez internet), nie lokalnie.
    pub fn is_online(self) -> bool {
        self == AiModel::Rmbg30Fal
    }

    /// Strona modelu (licencja, akceptacja warunków, cena).
    pub fn page_url(self) -> &'static str {
        match self {
            AiModel::Rmbg14 => "https://huggingface.co/briaai/RMBG-1.4",
            AiModel::Rmbg20 => "https://huggingface.co/briaai/RMBG-2.0",
            AiModel::Rmbg30Fal => "https://fal.ai/models/bria/rmbg-3",
        }
    }

    /// Bezpośredni link do pliku ONNX (pusty dla modelu online).
    pub fn download_url(self) -> &'static str {
        match self {
            AiModel::Rmbg14 => "https://huggingface.co/briaai/RMBG-1.4/resolve/main/onnx/model.onnx",
            AiModel::Rmbg20 => "https://huggingface.co/briaai/RMBG-2.0/resolve/main/onnx/model.onnx",
            AiModel::Rmbg30Fal => "",
        }
    }

    pub fn needs_token(self) -> bool {
        self == AiModel::Rmbg20
    }

    /// Nazwa pliku ONNX (pusta dla modelu online).
    pub fn file_name(self) -> &'static str {
        match self {
            AiModel::Rmbg14 => "rmbg-1.4.onnx",
            AiModel::Rmbg20 => "rmbg-2.0.onnx",
            AiModel::Rmbg30Fal => "",
        }
    }
}

/// Format daty dopisywanej automatycznie do nazwy pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateFormatPref {
    /// `2026-12-01`
    #[default]
    YmdDash,
    /// `20261201`
    YmdCompact,
    /// `01-12-2026`
    DmyDash,
}

impl DateFormatPref {
    pub const ALL: [DateFormatPref; 3] = [DateFormatPref::YmdDash, DateFormatPref::YmdCompact, DateFormatPref::DmyDash];

    pub fn label(self) -> &'static str {
        match self {
            DateFormatPref::YmdDash => t!("RRRR-MM-DD (2026-12-01)"),
            DateFormatPref::YmdCompact => t!("RRRRMMDD (20261201)"),
            DateFormatPref::DmyDash => t!("DD-MM-RRRR (01-12-2026)"),
        }
    }

    pub fn to_core(self) -> DateFormat {
        match self {
            DateFormatPref::YmdDash => DateFormat::YmdDash,
            DateFormatPref::YmdCompact => DateFormat::YmdCompact,
            DateFormatPref::DmyDash => DateFormat::DmyDash,
        }
    }
}

/// Miejsce dopisywania daty w nazwie pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatePositionPref {
    /// Na początku: `2026-12-01-marka-model-1.jpg`.
    #[default]
    Prefix,
    /// Po nazwie, przed numerem: `marka-model-2026-12-01-1.jpg`.
    BeforeNumber,
    /// Na końcu (po numerze): `marka-model-1-2026-12-01.jpg`.
    Suffix,
}

impl DatePositionPref {
    pub const ALL: [DatePositionPref; 3] = [DatePositionPref::Prefix, DatePositionPref::BeforeNumber, DatePositionPref::Suffix];

    pub fn label(self) -> &'static str {
        match self {
            DatePositionPref::Prefix => t!("Przed nazwą (2026-12-01-nazwa-1)"),
            DatePositionPref::BeforeNumber => t!("Przed numerem (nazwa-2026-12-01-1)"),
            DatePositionPref::Suffix => t!("Na końcu (nazwa-1-2026-12-01)"),
        }
    }

    pub fn to_core(self) -> DatePosition {
        match self {
            DatePositionPref::Prefix => DatePosition::Prefix,
            DatePositionPref::BeforeNumber => DatePosition::BeforeNumber,
            DatePositionPref::Suffix => DatePosition::Suffix,
        }
    }
}

/// Separator słów w nazwie pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeparatorPref {
    #[default]
    Dash,
    Underscore,
}

impl SeparatorPref {
    pub const ALL: [SeparatorPref; 2] = [SeparatorPref::Dash, SeparatorPref::Underscore];

    pub fn label(self) -> &'static str {
        match self {
            SeparatorPref::Dash => t!("Myślnik (-)"),
            SeparatorPref::Underscore => t!("Podkreślnik (_)"),
        }
    }

    pub fn to_core(self) -> Separator {
        match self {
            SeparatorPref::Dash => Separator::Dash,
            SeparatorPref::Underscore => Separator::Underscore,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // --- Interfejs ---
    pub theme: ThemeKind,
    pub canvas_color: CanvasColor,
    pub canvas_custom: [u8; 3],
    /// Skala całego interfejsu w %.
    pub ui_scale: u32,
    pub show_tooltips: bool,
    /// Język interfejsu (domyślnie jak w systemie).
    pub language: crate::i18n::Language,
    /// Wygląd paska menu.
    pub bar_style: BarStyle,
    /// AppImage: sprawdzanie nowej wersji przy starcie (GitHub).
    pub check_updates: bool,
    /// Jedno okno programu: pliki otwierane z menedżera plików (np. Dolphin) trafiają do już
    /// otwartego okna zamiast do nowego (desktop).
    pub single_instance: bool,
    /// Odbiornik dodatku przeglądarki (desktop): nasłuch na 127.0.0.1:47321 – zob. `crate::addons`.
    pub addons_receive: bool,
    /// Folder na zdjęcia z dodatku (pusty = `Pobrane/AsOne`).
    pub addons_folder: String,
    /// Ostatnio otwierane foldery (ekran startowy), najnowsze pierwsze.
    pub recent_folders: Vec<String>,

    // --- Replicate (edycja AI online, płatna) ---
    /// Jeden przełącznik dla wszystkich funkcji Replicate (np. gdy brak środków na koncie).
    pub replicate_enabled: bool,
    /// Klucz API Replicate (`r8_…`, zapisywany lokalnie). Pusty = zmienna `REPLICATE_API_TOKEN`
    /// albo plik `~/.config/asone/replicate-token`.
    pub replicate_key: String,
    pub replicate_model: EditModel,

    // --- Retusz LaMa (lokalnie) ---
    /// Retusz LaMa włączony (wyłączony – „nie używam”: wszystkie opcje LaMa znikają).
    pub lama_enabled: bool,
    /// Ścieżka pliku modelu LaMa (pusta = domyślna w katalogu danych AsOne).
    pub lama_path: String,

    // --- Powiększanie waifu2x (lokalnie) ---
    /// waifu2x włączony (wyłączony – „nie używam”: wszystkie opcje waifu2x znikają).
    pub waifu2x_enabled: bool,
    pub waifu2x_style: crate::waifu2x::Style,
    /// Odszumianie: `None` – bez, 0–3 – coraz mocniejsze.
    pub waifu2x_noise: Option<u8>,
    /// Skala: 2 albo 4.
    pub waifu2x_scale: u32,
    pub animations: bool,
    /// Systemowy pasek tytułu zamiast własnego (Linux/Windows).
    pub system_title_bar: bool,
    /// Pasek zakładek zdjęć pod zdjęciem zamiast nad nim.
    pub photo_tabs_bottom: bool,
    /// Pełna nazwa na zakładce albo tylko numer `#n`.
    pub tab_title: TabTitle,
    /// Lista plików: widok, rozmiar miniatur, nazwy.
    pub list: ListOptions,

    // --- Ustawienia › Ukryj ---
    pub hide_gimp: bool,
    pub hide_delete_from_disk: bool,
    pub hide_inspection: bool,
    pub hide_mask_toggle: bool,
    /// Wybór formatu (JPG / PNG / WebP) na górnym pasku – ukryty: zawsze format z Preferencji.
    pub hide_export_format: bool,

    // --- AI (usuwanie tła) ---
    pub ai_model: AiModel,
    /// Ścieżka pliku RMBG-1.4 (pusta = domyślna w katalogu danych AsOne).
    pub ai_path_14: String,
    /// Ścieżka pliku RMBG-2.0 (pusta = domyślna w katalogu danych AsOne).
    pub ai_path_20: String,
    /// Akceleracja GPU lokalnych modeli ONNX (DirectML na Windows, CoreML na macOS, WebGPU na Linuksie;
    /// z powrotem na CPU przy błędzie).
    pub ai_gpu: bool,
    /// Token Hugging Face (tylko do pobrania RMBG-2.0; zapisywany lokalnie).
    pub hf_token: String,
    /// Klucz API fal.ai (RMBG-3.0 online; zapisywany lokalnie). Pusty = zmienna środowiskowa `FAL_KEY`.
    pub fal_key: String,

    // --- Eksport (górny pasek) ---
    /// Format zapisywanych plików (domyślnie JPEG – jak dotąd).
    pub export_format: ExportFormat,
    pub quality: u8,
    pub limit_long_side: bool,
    pub max_long_side: u32,
    /// Numer pierwszego pliku w paczce („Start nr”).
    pub start_number: u32,
    /// Podfolder obok zdjęć, gdy nie wybrano folderu.
    pub out_subfolder: String,

    // --- Limity „na sztywno” (pilnowane przy każdym eksporcie) ---
    pub enforce_dimensions: bool,
    pub max_width: u32,
    pub max_height: u32,
    pub enforce_file_size: bool,
    pub max_file_mb: f32,
    pub min_quality: u8,
    pub min_side: u32,
    /// Przy zmniejszaniu dużych zdjęć ramka / marginesy do 100 px zostają w pełnych pikselach.
    pub keep_frame: bool,

    // --- Nazwy i schowek (wszystkie domyślnie wyłączone = dotychczasowe zachowanie) ---
    /// Automatyczne wklejanie ze schowka po najechaniu kursorem na pole „Wklej nazwę” (desktop).
    pub auto_paste_on_hover: bool,
    /// Zezwól na zapis i zmianę nazw bez wpisywania nazwy (sama numeracja: 1.jpg, 2.jpg, 3.jpg…).
    pub allow_empty_name: bool,
    /// Dopisuj automatycznie bieżącą datę do nazw plików.
    pub append_date: bool,
    pub date_format: DateFormatPref,
    pub date_position: DatePositionPref,
    /// Liczba cyfr numeracji: 1 = bez zer (1, 2), 2 = 01, 02, 3 = 001, 002.
    pub number_pad: u8,
    /// Zamieniaj wszystkie litery w nazwie pliku na małe.
    pub name_lowercase: bool,
    /// Separator słów w nazwie pliku (`-` lub `_`).
    pub name_separator: SeparatorPref,
    /// Stały prefiks przed nazwą (pusty = brak).
    pub name_prefix: String,
    /// Stały sufiks po nazwie, przed numerem (pusty = brak).
    pub name_suffix: String,
    /// Wyczyść pole nazwy po udanym eksporcie (wygodne przy seryjnej obróbce kolejnych produktów).
    pub clear_name_after_export: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::System,
            canvas_color: CanvasColor::Theme,
            canvas_custom: [0x28, 0x28, 0x28],
            ui_scale: 100,
            show_tooltips: true,
            language: crate::i18n::Language::Auto,
            bar_style: BarStyle::Flat,
            check_updates: true,
            single_instance: false,
            addons_receive: false,
            addons_folder: String::new(),
            recent_folders: Vec::new(),
            replicate_enabled: true,
            replicate_key: String::new(),
            replicate_model: EditModel::KontextPro,
            lama_enabled: true,
            lama_path: String::new(),
            waifu2x_enabled: true,
            waifu2x_style: crate::waifu2x::Style::Photo,
            waifu2x_noise: Some(1),
            waifu2x_scale: 2,
            animations: true,
            system_title_bar: false,
            photo_tabs_bottom: false,
            tab_title: TabTitle::Full,
            list: ListOptions::default(),
            hide_gimp: false,
            hide_delete_from_disk: false,
            hide_inspection: false,
            hide_mask_toggle: false,
            hide_export_format: false,
            ai_model: AiModel::Rmbg14,
            ai_path_14: String::new(),
            ai_path_20: String::new(),
            ai_gpu: false,
            hf_token: String::new(),
            fal_key: String::new(),
            export_format: ExportFormat::Jpeg,
            quality: 90,
            limit_long_side: false,
            max_long_side: 1200,
            start_number: 1,
            out_subfolder: "web".into(),
            enforce_dimensions: true,
            max_width: 3000,
            max_height: 3600,
            enforce_file_size: true,
            max_file_mb: 3.0,
            min_quality: 65,
            min_side: 500,
            keep_frame: true,
            auto_paste_on_hover: false,
            allow_empty_name: false,
            append_date: false,
            date_format: DateFormatPref::YmdDash,
            date_position: DatePositionPref::Prefix,
            number_pad: 1,
            name_lowercase: false,
            name_separator: SeparatorPref::Dash,
            name_prefix: String::new(),
            name_suffix: String::new(),
            clear_name_after_export: false,
        }
    }
}

/// Ustawienia z zapisanego tekstu (RON, format eframe), odporne na wartości, których ta wersja nie zna –
/// np. opcja dodana w nowszej wersji, a potem powrót do starszej. Gdy całość się nie wczyta, każde pole
/// sprawdzane jest osobno: nieczytelne bierze wartość domyślną, reszta zostaje (wcześniej jeden nieznany
/// wariant kasował wszystkie ustawienia, a program zapisywał potem same domyślne).
pub fn settings_from_ron(text: &str) -> Settings {
    if let Ok(settings) = ron::from_str::<Settings>(text) {
        return settings;
    }
    let Some(fields) = top_level_fields(text) else {
        return Settings::default();
    };
    let ok: Vec<&str> = fields.into_iter().filter(|f| ron::from_str::<Settings>(&format!("({f})")).is_ok()).collect();
    ron::from_str(&format!("({})", ok.join(","))).unwrap_or_default()
}

/// Pola struktury RON `(a: 1, b: Wariant, c: (x: 2), d: "tekst, z przecinkiem")` jako osobne fragmenty
/// `nazwa: wartość` (przecinki tylko na najwyższym poziomie, poza napisami).
fn top_level_fields(text: &str) -> Option<Vec<&str>> {
    let body = text.trim();
    let body = body.strip_prefix('(')?.strip_suffix(')')?;
    let (mut fields, mut depth, mut start) = (Vec::new(), 0i32, 0usize);
    let (mut in_str, mut escaped) = (false, false);
    for (i, c) in body.char_indices() {
        if in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                fields.push(body[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    fields.push(body[start..].trim());
    fields.retain(|f| !f.is_empty());
    Some(fields)
}

/// Elementy, które można ukryć (Ustawienia › Ukryj).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HideItem {
    Gimp,
    DeleteFromDisk,
    Inspection,
    MaskToggle,
    ExportFormat,
}

impl HideItem {
    pub const ALL: [HideItem; 5] =
        [HideItem::Gimp, HideItem::DeleteFromDisk, HideItem::Inspection, HideItem::MaskToggle, HideItem::ExportFormat];

    pub fn label(self) -> &'static str {
        match self {
            HideItem::Gimp => t!("Edytuj w GIMP"),
            HideItem::DeleteFromDisk => t!("Usuń z dysku"),
            HideItem::Inspection => t!("Inspekcja tła"),
            HideItem::MaskToggle => t!("Maska aktywna (usunięte tło, PNG)"),
            HideItem::ExportFormat => t!("Wybór formatu (JPG / PNG / WebP) na górnym pasku"),
        }
    }
}

impl Settings {
    /// Ile folderów pamięta ekran startowy.
    pub const MAX_RECENT: usize = 12;

    /// Dopisuje foldery na początek „Ostatnich” (bez powtórzeń, najwyżej [`Self::MAX_RECENT`]).
    pub fn remember_folders(&mut self, dirs: &[String]) {
        for dir in dirs.iter().rev() {
            self.recent_folders.retain(|d| d != dir);
            self.recent_folders.insert(0, dir.clone());
        }
        self.recent_folders.truncate(Self::MAX_RECENT);
    }

    pub fn hidden_mut(&mut self, item: HideItem) -> &mut bool {
        match item {
            HideItem::Gimp => &mut self.hide_gimp,
            HideItem::DeleteFromDisk => &mut self.hide_delete_from_disk,
            HideItem::Inspection => &mut self.hide_inspection,
            HideItem::MaskToggle => &mut self.hide_mask_toggle,
            HideItem::ExportFormat => &mut self.hide_export_format,
        }
    }

    pub fn hidden(&self, item: HideItem) -> bool {
        match item {
            HideItem::Gimp => self.hide_gimp,
            HideItem::DeleteFromDisk => self.hide_delete_from_disk,
            HideItem::Inspection => self.hide_inspection,
            HideItem::MaskToggle => self.hide_mask_toggle,
            HideItem::ExportFormat => self.hide_export_format,
        }
    }

    /// Nazwa domyślnego podfolderu zapisu (obok zdjęć); pusta lub same znaki `/` `\\` → „web”.
    pub fn out_subfolder_name(&self) -> String {
        let name = self.out_subfolder.trim().trim_matches(['/', '\\']).trim();
        if name.is_empty() { "web".into() } else { name.to_string() }
    }

    /// Czy lokalne modele ONNX (RMBG, LaMa, waifu2x) mają próbować akceleracji GPU z powrotem na CPU.
    pub fn ai_gpu_active(&self) -> bool {
        self.ai_gpu && crate::ai::gpu_available()
    }

    /// waifu2x widoczny: włączony i ta wersja uruchamia modele lokalnie.
    pub fn waifu2x_active(&self) -> bool {
        self.waifu2x_enabled && crate::ai::AVAILABLE
    }

    /// Wybrany wariant waifu2x (skala tylko 2× albo 4×).
    pub fn waifu2x_variant(&self) -> crate::waifu2x::Variant {
        crate::waifu2x::Variant {
            style: self.waifu2x_style,
            noise: self.waifu2x_noise.map(|n| n.min(3)),
            scale: if self.waifu2x_scale >= 4 { 4 } else { 2 },
        }
    }

    /// Retusz LaMa widoczny: włączony i ta wersja uruchamia modele lokalnie.
    pub fn lama_active(&self) -> bool {
        self.lama_enabled && crate::ai::AVAILABLE
    }

    /// Plik modelu LaMa: wpisany w Ustawieniach (jeśli istnieje) albo domyślny w katalogu danych.
    pub fn lama_model_path(&self) -> std::path::PathBuf {
        let custom = std::path::PathBuf::from(self.lama_path.trim());
        if !self.lama_path.trim().is_empty() && custom.is_file() {
            return custom;
        }
        default_models_dir().join(LAMA_FILE)
    }

    /// Klucz Replicate: wpisany w Ustawieniach, zmienna `REPLICATE_API_TOKEN` albo plik
    /// `~/.config/asone/replicate-token` (desktop).
    pub fn replicate_api_key(&self) -> String {
        let key = self.replicate_key.trim();
        if !key.is_empty() {
            return key.to_string();
        }
        if let Ok(k) = std::env::var("REPLICATE_API_TOKEN")
            && !k.trim().is_empty()
        {
            return k.trim().to_string();
        }
        // Plik czytany raz na uruchomienie (funkcja jest wołana co klatkę).
        #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
        {
            static FILE_KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            FILE_KEY
                .get_or_init(|| {
                    std::env::var_os("HOME")
                        .or_else(|| std::env::var_os("USERPROFILE"))
                        .and_then(|home| std::fs::read_to_string(std::path::PathBuf::from(home).join(".config/asone/replicate-token")).ok())
                        .map(|k| k.trim().to_string())
                        .unwrap_or_default()
                })
                .clone()
        }
        #[cfg(any(target_os = "android", target_arch = "wasm32"))]
        String::new()
    }

    /// Funkcje Replicate widoczne: włączone, ta wersja je obsługuje i jest klucz.
    pub fn replicate_active(&self) -> bool {
        self.replicate_enabled && crate::ai::REPLICATE_AVAILABLE && !self.replicate_api_key().is_empty()
    }

    /// Klucz fal.ai: wpisany w Ustawieniach albo ze zmiennej środowiskowej `FAL_KEY`.
    pub fn fal_api_key(&self) -> String {
        let key = self.fal_key.trim();
        if key.is_empty() { std::env::var("FAL_KEY").unwrap_or_default().trim().to_string() } else { key.to_string() }
    }

    /// Ścieżka pliku modelu: wpisana w Ustawieniach albo domyślna w katalogu danych AsOne.
    pub fn ai_model_path(&self) -> std::path::PathBuf {
        let custom = match self.ai_model {
            AiModel::Rmbg14 => self.ai_path_14.trim(),
            AiModel::Rmbg20 => self.ai_path_20.trim(),
            AiModel::Rmbg30Fal => return std::path::PathBuf::new(),
        };
        if !custom.is_empty() {
            let p = std::path::PathBuf::from(custom);
            if p.is_file() {
                return p;
            }
        }
        let fname = self.ai_model.file_name();
        let default = default_models_dir().join(fname);
        if default.is_file() {
            return default;
        }
        // Sprawdź inne standardowe lokalizacje (np. uruchomienie w Flatpaku, dev lub home)
        if let Some(user_home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
            for sub in [".local/share/asone/models", ".local/share/io.github.lucasterg.asone/models", ".cache/asone/models"] {
                let candidate = user_home.join(sub).join(fname);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        default
    }

    pub fn limits(&self) -> ExportLimits {
        ExportLimits {
            max_width: self.enforce_dimensions.then_some(self.max_width.max(16)),
            max_height: self.enforce_dimensions.then_some(self.max_height.max(16)),
            max_bytes: self.enforce_file_size.then(|| (self.max_file_mb.max(0.05) as f64 * MIB as f64) as u64),
            // Zawsze: zapisane zdjęcie ma co najmniej 500 px na każdym boku (dopełnienie białym tłem).
            min_side: Some(self.min_side.max(asone_core::finish::MIN_SIDE)),
            min_quality: self.min_quality.clamp(1, 100),
            keep_frame: self.keep_frame,
        }
    }

    /// `system_dark` – system prosi o ciemny wygląd (motyw „Jak w systemie”).
    pub fn appearance(&self, system_dark: bool) -> Appearance {
        let gray = |v: u8| Some(egui::Color32::from_gray(v));
        let canvas = match self.canvas_color {
            CanvasColor::Theme => None,
            CanvasColor::Black => gray(0),
            CanvasColor::DarkGray => gray(0x28),
            CanvasColor::MediumGray => gray(0x50),
            CanvasColor::LightGray => gray(0xA0),
            CanvasColor::White => gray(0xFF),
            CanvasColor::Custom => {
                let [r, g, b] = self.canvas_custom;
                Some(egui::Color32::from_rgb(r, g, b))
            }
        };
        Appearance { kind: self.theme, system_dark, canvas, show_tooltips: self.show_tooltips, animations: self.animations }
    }

    /// Następna/poprzednia skala z listy (przyciski −/+).
    pub fn step_ui_scale(&mut self, up: bool) {
        let cur = self.ui_scale;
        self.ui_scale = if up {
            UI_SCALES.iter().copied().find(|&s| s > cur).unwrap_or(*UI_SCALES.last().unwrap_or(&cur))
        } else {
            UI_SCALES.iter().rev().copied().find(|&s| s < cur).unwrap_or(UI_SCALES[0])
        };
    }

    /// Opcje formatowania nazw plików wynikowych dla rdzenia (`asone_core::naming`).
    pub fn naming_options(&self, today: Date) -> NamingOptions {
        NamingOptions {
            separator: self.name_separator.to_core(),
            lowercase: self.name_lowercase,
            zero_pad: self.number_pad.clamp(1, 3),
            prefix: self.name_prefix.clone(),
            suffix: self.name_suffix.clone(),
            date: self.append_date.then_some((today, self.date_format.to_core(), self.date_position.to_core())),
        }
    }

    /// Nazwa pliku zdjęcia nr `index` z „Zapisz z zakładek” – z rozszerzeniem wybranego formatu (JPG / PNG / WebP).
    /// Jedna dla zakładek, podglądów nazw i zapisu, żeby wszędzie było to samo rozszerzenie.
    pub fn output_file_name(&self, raw: &str, index: usize, version: Option<u8>, naming: &NamingOptions) -> String {
        asone_core::naming::build_filename_with(raw, index, version, self.export_format.to_core().ext(), naming)
    }

    /// Czy wolno zapisać / zmienić nazwy dla podanej nazwy bazowej (`allow_empty_name` znosi wymóg).
    pub fn has_effective_name(&self, raw: &str) -> bool {
        self.allow_empty_name || !slugify(raw).is_empty()
    }

    /// Przywraca domyślne wartości jednej sekcji Preferencji.
    pub fn reset_section(&mut self, section: PrefsSection) {
        let d = Settings::default();
        match section {
            PrefsSection::Interface => {
                self.theme = d.theme;
                self.canvas_color = d.canvas_color;
                self.canvas_custom = d.canvas_custom;
                self.ui_scale = d.ui_scale;
                self.show_tooltips = d.show_tooltips;
                self.language = d.language;
                self.bar_style = d.bar_style;
                self.check_updates = d.check_updates;
                self.animations = d.animations;
                self.system_title_bar = d.system_title_bar;
                self.photo_tabs_bottom = d.photo_tabs_bottom;
                self.tab_title = d.tab_title;
                self.hide_gimp = d.hide_gimp;
                self.hide_delete_from_disk = d.hide_delete_from_disk;
                self.hide_inspection = d.hide_inspection;
                self.hide_mask_toggle = d.hide_mask_toggle;
                self.hide_export_format = d.hide_export_format;
                self.single_instance = d.single_instance;
            }
            PrefsSection::Ai => {
                self.ai_model = d.ai_model;
                self.ai_path_14 = d.ai_path_14;
                self.ai_path_20 = d.ai_path_20;
                self.ai_gpu = d.ai_gpu;
            }
            PrefsSection::Retouch => {
                self.lama_enabled = d.lama_enabled;
                self.lama_path = d.lama_path;
                self.ai_gpu = d.ai_gpu;
            }
            PrefsSection::Upscale => {
                self.waifu2x_enabled = d.waifu2x_enabled;
                self.waifu2x_style = d.waifu2x_style;
                self.waifu2x_noise = d.waifu2x_noise;
                self.waifu2x_scale = d.waifu2x_scale;
                self.ai_gpu = d.ai_gpu;
            }
            PrefsSection::Replicate => {
                // Klucz zostaje – „Przywróć domyślne” nie kasuje danych logowania.
                self.replicate_enabled = d.replicate_enabled;
                self.replicate_model = d.replicate_model;
            }
            PrefsSection::Export => {
                self.enforce_dimensions = d.enforce_dimensions;
                self.max_width = d.max_width;
                self.max_height = d.max_height;
                self.enforce_file_size = d.enforce_file_size;
                self.max_file_mb = d.max_file_mb;
                self.min_quality = d.min_quality;
                self.min_side = d.min_side;
                self.keep_frame = d.keep_frame;
                self.out_subfolder = d.out_subfolder;
                self.export_format = d.export_format;
            }
            PrefsSection::Naming => {
                self.auto_paste_on_hover = d.auto_paste_on_hover;
                self.allow_empty_name = d.allow_empty_name;
                self.append_date = d.append_date;
                self.date_format = d.date_format;
                self.date_position = d.date_position;
                self.number_pad = d.number_pad;
                self.name_lowercase = d.name_lowercase;
                self.name_separator = d.name_separator;
                self.name_prefix = d.name_prefix;
                self.name_suffix = d.name_suffix;
                self.clear_name_after_export = d.clear_name_after_export;
            }
            // Token dodatku jest w osobnym pliku – „Przywróć domyślne” go nie zmienia.
            PrefsSection::Addons => {
                self.addons_receive = d.addons_receive;
                self.addons_folder = d.addons_folder;
            }
            // Zewnętrzne dodatki są w katalogu danych, nie w ustawieniach okna.
            PrefsSection::Plugins => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PrefsSection {
    #[default]
    Interface,
    Export,
    Naming,
    Ai,
    Retouch,
    Upscale,
    Replicate,
    Addons,
    Plugins,
}

/// Katalog modeli AI w danych aplikacji (np. `~/.local/share/asone/models`).
pub fn default_models_dir() -> std::path::PathBuf {
    #[cfg(target_os = "android")]
    {
        // Prywatny katalog aplikacji wyłączony z kopii zapasowej (`getNoBackupFilesDir()`, obok `files/`): modele
        // (setki MB) da się pobrać od nowa, a powyżej 25 MB Android przestałby robić kopię ustawień z `files/`.
        crate::ANDROID_APP
            .get()
            .and_then(|app| app.internal_data_path())
            .and_then(|files| files.parent().map(|data| data.join("no_backup")))
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("models")
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    {
        eframe::storage_dir("asone").unwrap_or_else(|| std::path::PathBuf::from(".")).join("models")
    }
    #[cfg(target_arch = "wasm32")]
    {
        std::path::PathBuf::from("models")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domyslne_limity() {
        let l = Settings::default().limits();
        assert_eq!((l.max_width, l.max_height), (Some(3000), Some(3600)));
        assert_eq!(l.max_bytes, Some(3 * MIB));
        assert_eq!(l.min_side, Some(500));
        // Niższej wartości z ustawień nie da się wymusić.
        let low = Settings { min_side: 100, ..Settings::default() };
        assert_eq!(low.limits().min_side, Some(500));
    }

    #[test]
    fn klucz_zamaskowany() {
        assert_eq!(masked_key("r8_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ab"), "r8_A…89ab");
        assert_eq!(masked_key("krotki"), "••••••");
    }

    #[test]
    fn ostatnie_foldery() {
        let mut s = Settings::default();
        s.remember_folders(&["/a".into(), "/b".into()]);
        s.remember_folders(&["/c".into(), "/a".into()]);
        assert_eq!(s.recent_folders, ["/c", "/a", "/b"]);
        let many: Vec<String> = (0..20).map(|i| format!("/d{i}")).collect();
        s.remember_folders(&many);
        assert_eq!(s.recent_folders.len(), Settings::MAX_RECENT);
        assert_eq!(s.recent_folders[0], "/d0");
    }

    #[test]
    fn skala_interfejsu_krokami() {
        let mut s = Settings::default();
        s.step_ui_scale(true);
        assert_eq!(s.ui_scale, 110);
        s.ui_scale = 75;
        s.step_ui_scale(false);
        assert_eq!(s.ui_scale, 75);
        s.ui_scale = 105;
        s.step_ui_scale(false);
        assert_eq!(s.ui_scale, 100);
    }

    #[test]
    fn stare_ustawienia_bez_nowych_pol() {
        // Brakujące pola biorą wartości domyślne (#[serde(default)]).
        let s: Settings = serde_json_like("{\"quality\":77}");
        assert_eq!(s.quality, 77);
        assert_eq!(s.max_width, 3000);
        assert!(!s.auto_paste_on_hover);
        assert!(!s.allow_empty_name);
        assert!(!s.append_date);
        assert_eq!(s.number_pad, 1);
        assert!(!s.name_lowercase);
        assert!(!s.clear_name_after_export);
        assert!(!s.ai_gpu);
        assert_eq!(s.tab_title, TabTitle::Full);
        assert!(!s.single_instance);
        assert!(!s.addons_receive);
        assert!(s.addons_folder.is_empty());
        assert_eq!(s.export_format, ExportFormat::Jpeg);
        assert!(!s.hide_export_format);
    }

    #[test]
    fn format_eksportu_i_jedno_okno_z_resetem() {
        let mut s = Settings { export_format: ExportFormat::Png, single_instance: true, ..Settings::default() };
        let text = ron::to_string(&s).unwrap();
        assert_eq!(settings_from_ron(&text), s);
        assert_eq!(s.export_format.to_core().ext(), "png");
        s.reset_section(PrefsSection::Export);
        assert_eq!(s.export_format, ExportFormat::Jpeg);
        s.reset_section(PrefsSection::Interface);
        assert!(!s.single_instance);

        let mut s = Settings { addons_receive: true, addons_folder: "/zdjecia".into(), ..Settings::default() };
        assert_eq!(settings_from_ron(&ron::to_string(&s).unwrap()), s);
        s.reset_section(PrefsSection::Addons);
        assert!(!s.addons_receive && s.addons_folder.is_empty());
    }

    #[test]
    fn token_tylko_dla_rmbg20() {
        assert!(ModelFile::Rmbg(AiModel::Rmbg20).needs_token());
        assert!(!ModelFile::Rmbg(AiModel::Rmbg14).needs_token());
        assert!(!ModelFile::Lama.needs_token());
    }

    #[test]
    fn akceleracja_gpu_domyslnie_wylaczona_i_reset() {
        let mut s = Settings::default();
        assert!(!s.ai_gpu);
        assert!(!s.ai_gpu_active());

        s.ai_gpu = true;
        assert_eq!(s.ai_gpu_active(), crate::ai::gpu_available());

        s.reset_section(PrefsSection::Ai);
        assert!(!s.ai_gpu);
    }

    #[test]
    fn domyslny_tytul_zakladki_i_zgodnosc_starych_wartosci() {
        assert_eq!(TabTitle::default(), TabTitle::Full);
        let mut s = Settings::default();
        assert_eq!(s.tab_title, TabTitle::Full);
        s.tab_title = TabTitle::Compact;
        s.reset_section(PrefsSection::Interface);
        assert_eq!(s.tab_title, TabTitle::Full);

        assert_eq!(serde_json::from_str::<TabTitle>("\"Full\"").unwrap(), TabTitle::Full);
        assert_eq!(serde_json::from_str::<TabTitle>("\"NumberOnly\"").unwrap(), TabTitle::NumberOnly);
        assert_eq!(serde_json::from_str::<TabTitle>("\"Compact\"").unwrap(), TabTitle::Compact);
    }

    #[test]
    fn domyslne_nazewnictwo_i_reset() {
        let mut s = Settings::default();
        assert!(!s.has_effective_name(""));
        assert!(s.has_effective_name("123-marka"));

        s.auto_paste_on_hover = true;
        s.allow_empty_name = true;
        s.append_date = true;
        s.number_pad = 3;
        s.name_lowercase = true;
        s.name_prefix = "sklep".into();
        s.clear_name_after_export = true;
        assert!(s.has_effective_name(""));

        s.reset_section(PrefsSection::Naming);
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn nieznana_wartosc_nie_kasuje_reszty() {
        let mut s = Settings { quality: 77, start_number: 5, check_updates: false, hide_delete_from_disk: true, ..Settings::default() };
        s.recent_folders = vec!["/zdjęcia, „sklep”".into()];
        s.list.thumb_size = 160.0;
        let text = ron::to_string(&s).unwrap();
        assert_eq!(settings_from_ron(&text), s, "zwykły zapis wczytuje się bez zmian");

        // Wariant z nowszej wersji (np. tryb zakładek, którego ta wersja nie zna) – tylko to pole wraca do domyślnego.
        let newer = text.replacen("tab_title:Full", "tab_title:Wide", 1);
        assert_ne!(newer, text);
        let loaded = settings_from_ron(&newer);
        assert_eq!(loaded.tab_title, TabTitle::default());
        assert_eq!((loaded.quality, loaded.start_number), (77, 5));
        assert!(!loaded.check_updates && loaded.hide_delete_from_disk);
        assert_eq!(loaded.recent_folders, s.recent_folders);
        assert_eq!(loaded.list.thumb_size, 160.0);

        // Nieznany wariant w zagnieżdżonej strukturze – wraca tylko ta struktura; nowe pole z nowszej wersji jest pomijane.
        let nested = text.replacen("view:Thumbnails", "view:Mosaic", 1).replacen("(", "(future_option:Some(3),", 1);
        let loaded = settings_from_ron(&nested);
        assert_eq!(loaded.list, ListOptions::default());
        assert_eq!(loaded.quality, 77);

        assert_eq!(settings_from_ron("to nie są ustawienia"), Settings::default());
    }

    fn serde_json_like(text: &str) -> Settings {
        // Ręczna mapa klucz → u8 podana do serde (jak zapisane wcześniej ustawienia z mniejszą liczbą pól).
        let map: std::collections::BTreeMap<String, u8> = text
            .trim_matches(|c| c == '{' || c == '}')
            .split(',')
            .filter_map(|kv| kv.split_once(':'))
            .map(|(k, v)| (k.trim_matches('"').to_string(), v.parse().unwrap()))
            .collect();
        Settings::deserialize(serde::de::value::MapDeserializer::<_, serde::de::value::Error>::new(map.into_iter())).unwrap()
    }

    #[test]
    fn nazwa_pliku_z_rozszerzeniem_wybranego_formatu() {
        // Zakładki, podglądy nazw i zapis biorą nazwę z tej samej funkcji – z rozszerzeniem wybranego formatu.
        let mut s = Settings::default();
        let naming = NamingOptions::default();
        assert_eq!(s.output_file_name("Buty", 1, None, &naming), "Buty-1.jpg");
        for (format, ext) in [(ExportFormat::Png, ".png"), (ExportFormat::WebP, ".webp"), (ExportFormat::Jpeg, ".jpg")] {
            s.export_format = format;
            for name in [s.output_file_name("Buty", 1, None, &naming), s.output_file_name("", 2, Some(2), &naming)] {
                assert!(name.ends_with(ext) && name.matches('.').count() == 1, "{name}");
            }
        }
    }
}
