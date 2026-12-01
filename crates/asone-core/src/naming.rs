//! Nazwy plików wynikowych przyjazne dla adresów URL.

/// Data kalendarzowa dopisywana opcjonalnie do nazwy pliku.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// Przelicza liczbę dni od epoki Uniksa (1970-01-01) na datę kalendarzową (algorytm Hinnanta).
    pub fn from_unix_days(days_since_epoch: i64) -> Self {
        let z = days_since_epoch + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (y + i64::from(m <= 2)) as i32;
        Self { year, month: m as u8, day: d as u8 }
    }

    /// Formatuje datę według wybranego wzoru i separatora.
    pub fn format(self, fmt: DateFormat, sep: char) -> String {
        match fmt {
            DateFormat::YmdDash => format!("{:04}{sep}{:02}{sep}{:02}", self.year, self.month, self.day),
            DateFormat::YmdCompact => format!("{:04}{:02}{:02}", self.year, self.month, self.day),
            DateFormat::DmyDash => format!("{:02}{sep}{:02}{sep}{:04}", self.day, self.month, self.year),
        }
    }
}

/// Format daty w nazwie pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateFormat {
    /// `2026-12-01` (albo `2026_12_01` przy separatorze `_`).
    #[default]
    YmdDash,
    /// `20261201`.
    YmdCompact,
    /// `01-12-2026` (albo `01_12_2026` przy separatorze `_`).
    DmyDash,
}

/// Miejsce dopisywania daty w nazwie pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DatePosition {
    /// Przed nazwą: `2026-12-01-marka-model-1.jpg`.
    #[default]
    Prefix,
    /// Po nazwie, przed numerem: `marka-model-2026-12-01-1.jpg`.
    BeforeNumber,
    /// Po numerze (na końcu, przed `-verN`): `marka-model-1-2026-12-01.jpg`.
    Suffix,
}

/// Separator słów w nazwie pliku.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Separator {
    #[default]
    Dash,
    Underscore,
}

impl Separator {
    pub fn as_char(self) -> char {
        match self {
            Separator::Dash => '-',
            Separator::Underscore => '_',
        }
    }
}

/// Opcje formatowania nazw plików wynikowych. Wartości domyślne odpowiadają
/// dotychczasowemu zachowaniu AsOne (`123-Marka-Model-1.jpg`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamingOptions {
    pub separator: Separator,
    pub lowercase: bool,
    /// Liczba cyfr numeracji: `1` = bez zer (`1, 2`), `2` = `01, 02`, `3` = `001, 002`.
    pub zero_pad: u8,
    /// Stały prefiks dodawany przed nazwą bazową (oczyszczany jak nazwa).
    pub prefix: String,
    /// Stały sufiks dodawany po nazwie bazowej (przed numerem).
    pub suffix: String,
    /// Opcjonalna data dopisywana do nazwy.
    pub date: Option<(Date, DateFormat, DatePosition)>,
}

impl Default for NamingOptions {
    fn default() -> Self {
        Self {
            separator: Separator::Dash,
            lowercase: false,
            zero_pad: 1,
            prefix: String::new(),
            suffix: String::new(),
            date: None,
        }
    }
}

/// Zamienia tekst na nazwę pliku z wybranym separatorem i opcjonalnymi małymi literami.
pub fn slugify_with(raw: &str, sep: char, lowercase: bool) -> String {
    let ascii = deunicode::deunicode(raw);
    let mut out = String::with_capacity(ascii.len());
    let mut pending_sep = false;
    for ch in ascii.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_sep && !out.is_empty() {
                out.push(sep);
            }
            pending_sep = false;
            out.push(if lowercase { ch.to_ascii_lowercase() } else { ch });
        } else {
            pending_sep = true;
        }
    }
    out
}

/// Zamienia tekst na nazwę pliku: litery ASCII (wielkość liter zostaje) i cyfry, znaki
/// diakrytyczne transliterowane, każda seria innych znaków → jeden myślnik.
pub fn slugify(raw: &str) -> String {
    slugify_with(raw, '-', false)
}

fn format_index(index: usize, zero_pad: u8) -> String {
    match zero_pad {
        2 => format!("{index:02}"),
        3 => format!("{index:03}"),
        _ => index.to_string(),
    }
}

/// Buduje nazwę pliku wynikowego, np. `("Kubek ASONE Classic", 1, "jpg")` → `Kubek-ASONE-Classic-1.jpg`.
///
/// `index` to numer porządkowy liczony od 1 (pozycja zakładki ze zdjęciem).
/// Gdy nazwa bazowa po oczyszczeniu jest pusta, zwracany jest sam numer (`1.jpg`).
pub fn build_filename(raw_input: &str, index: usize, ext: &str) -> String {
    build_filename_ver(raw_input, index, None, ext)
}

/// Jak [`build_filename`], z dopiskiem wersji: `Some(2)` → `Kubek-ASONE-Classic-2-ver2.jpg`.
pub fn build_filename_ver(raw_input: &str, index: usize, version: Option<u8>, ext: &str) -> String {
    build_filename_with(raw_input, index, version, ext, &NamingOptions::default())
}

/// Buduje nazwę pliku wynikowego według podanych opcji formatowania (data, zera wiodące,
/// wielkość liter, separator, prefiks/sufiks, opcjonalny dopisek `-verN`).
pub fn build_filename_with(
    raw_input: &str,
    index: usize,
    version: Option<u8>,
    ext: &str,
    opts: &NamingOptions,
) -> String {
    let sep = opts.separator.as_char();
    let sep_str = sep.to_string();
    let base = slugify_with(raw_input, sep, opts.lowercase);
    let prefix = slugify_with(&opts.prefix, sep, opts.lowercase);
    let suffix = slugify_with(&opts.suffix, sep, opts.lowercase);
    let date = opts.date.map(|(d, fmt, pos)| (d.format(fmt, sep), pos));
    let num = format_index(index, opts.zero_pad);
    let ext = ext.trim_start_matches('.');

    let mut parts: Vec<String> = Vec::with_capacity(6);
    if let Some((d, DatePosition::Prefix)) = &date {
        parts.push(d.clone());
    }
    if !prefix.is_empty() {
        parts.push(prefix);
    }
    if !base.is_empty() {
        parts.push(base);
    }
    if !suffix.is_empty() {
        parts.push(suffix);
    }
    if let Some((d, DatePosition::BeforeNumber)) = &date {
        parts.push(d.clone());
    }
    parts.push(num);
    if let Some((d, DatePosition::Suffix)) = &date {
        parts.push(d.clone());
    }
    if let Some(v) = version {
        parts.push(format!("ver{v}"));
    }
    format!("{}.{ext}", parts.join(&sep_str))
}

/// Nazwa bazowa archiwum (ZIP / PDF) bez numeru zdjęcia; gdy nazwa pusta, używa `fallback`.
pub fn build_archive_stem(raw_input: &str, fallback: &str, opts: &NamingOptions) -> String {
    let sep = opts.separator.as_char();
    let sep_str = sep.to_string();
    let base = slugify_with(raw_input, sep, opts.lowercase);
    let prefix = slugify_with(&opts.prefix, sep, opts.lowercase);
    let suffix = slugify_with(&opts.suffix, sep, opts.lowercase);
    let date = opts.date.map(|(d, fmt, pos)| (d.format(fmt, sep), pos));

    let mut parts: Vec<String> = Vec::with_capacity(4);
    if let Some((d, DatePosition::Prefix)) = &date {
        parts.push(d.clone());
    }
    let has_prefix = !prefix.is_empty();
    let has_suffix = !suffix.is_empty();
    if has_prefix {
        parts.push(prefix);
    }
    if !base.is_empty() {
        parts.push(base);
    } else if !has_prefix && !has_suffix {
        parts.push(slugify_with(fallback, sep, opts.lowercase));
    }
    if has_suffix {
        parts.push(suffix);
    }
    if let Some((d, DatePosition::BeforeNumber | DatePosition::Suffix)) = &date {
        parts.push(d.clone());
    }
    let joined = parts.join(&sep_str);
    if joined.is_empty() { fallback.to_string() } else { joined }
}

/// Nazwy dla `count` zdjęć numerowanych od `start` (pole „Start nr”).
pub fn plan_names_from(raw_input: &str, start: usize, count: usize) -> Vec<String> {
    plan_names_with(raw_input, start, count, &NamingOptions::default())
}

/// Nazwy dla `count` zdjęć numerowanych od `start` według `opts`.
pub fn plan_names_with(raw_input: &str, start: usize, count: usize, opts: &NamingOptions) -> Vec<String> {
    (0..count).map(|i| build_filename_with(raw_input, start + i, None, "jpg", opts)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wzor_nazwa_marka_model() {
        assert_eq!(build_filename("Maska LED ŻÓŁW Pure 1234 2.5 mm", 1, "jpg"), "Maska-LED-ZOLW-Pure-1234-2-5-mm-1.jpg");
        assert_eq!(
            build_filename_ver("Maska LED ŻÓŁW Pure 1234 2.5 mm", 1, Some(2), "jpg"),
            "Maska-LED-ZOLW-Pure-1234-2-5-mm-1-ver2.jpg"
        );
        assert_eq!(build_filename("123-marka model", 2, ".jpg"), "123-marka-model-2.jpg");
    }

    #[test]
    fn znaki_diakrytyczne() {
        assert_eq!(slugify("Zażółć gęślą jaźń"), "Zazolc-gesla-jazn");
        assert_eq!(slugify("Größe Öl"), "Grosse-Ol");
        assert_eq!(slugify("Příliš žluťoučký kůň"), "Prilis-zlutoucky-kun");
    }

    #[test]
    fn znaki_specjalne_i_spacje() {
        assert_eq!(slugify("  Buty -- Nike!!  Air  "), "Buty-Nike-Air");
        assert_eq!(slugify("Lampa (UV) 48W+ 100% #1 $5"), "Lampa-UV-48W-100-1-5");
        assert_eq!(slugify("a/b\\c_d.e,f"), "a-b-c-d-e-f");
        assert_eq!(slugify("---"), "");
    }

    #[test]
    fn numeracja_od_start_nr() {
        assert_eq!(plan_names_from("buty", 4, 2), vec!["buty-4.jpg", "buty-5.jpg"]);
    }

    #[test]
    fn pusta_nazwa() {
        assert_eq!(build_filename("", 4, "jpg"), "4.jpg");
        assert_eq!(build_filename_ver("", 3, Some(4), "png"), "3-ver4.png");
        assert_eq!(build_filename("  !!  ", 1, "jpg"), "1.jpg");
    }

    #[test]
    fn opcje_data_zera_male_separator() {
        let d = Date { year: 2026, month: 12, day: 1 };
        let opts = NamingOptions {
            separator: Separator::Dash,
            lowercase: true,
            zero_pad: 2,
            prefix: "Sklep".into(),
            suffix: "HD".into(),
            date: Some((d, DateFormat::YmdDash, DatePosition::Prefix)),
        };
        assert_eq!(
            build_filename_with("123-Marka Model", 3, Some(2), "jpg", &opts),
            "2026-12-01-sklep-123-marka-model-hd-03-ver2.jpg"
        );

        let before = NamingOptions {
            date: Some((d, DateFormat::YmdCompact, DatePosition::BeforeNumber)),
            zero_pad: 3,
            ..NamingOptions::default()
        };
        assert_eq!(build_filename_with("Buty", 7, None, "jpg", &before), "Buty-20261201-007.jpg");

        let suffix = NamingOptions {
            separator: Separator::Underscore,
            date: Some((d, DateFormat::DmyDash, DatePosition::Suffix)),
            ..NamingOptions::default()
        };
        assert_eq!(build_filename_with("Buty Air", 2, Some(3), "jpg", &suffix), "Buty_Air_2_01_12_2026_ver3.jpg");
    }

    #[test]
    fn pusta_nazwa_z_data_i_zerami() {
        let d = Date { year: 2026, month: 5, day: 9 };
        let opts = NamingOptions {
            zero_pad: 2,
            date: Some((d, DateFormat::YmdDash, DatePosition::Prefix)),
            ..NamingOptions::default()
        };
        assert_eq!(build_filename_with("", 1, None, "jpg", &opts), "2026-05-09-01.jpg");
        assert_eq!(
            build_filename_with(
                "",
                2,
                None,
                "jpg",
                &NamingOptions { date: Some((d, DateFormat::YmdDash, DatePosition::Suffix)), ..NamingOptions::default() }
            ),
            "2-2026-05-09.jpg"
        );
    }

    #[test]
    fn daty_z_dni_uniksowych() {
        assert_eq!(Date::from_unix_days(0), Date { year: 1970, month: 1, day: 1 });
        assert_eq!(Date::from_unix_days(11_016), Date { year: 2000, month: 2, day: 29 });
        assert_eq!(Date::from_unix_days(19_782), Date { year: 2024, month: 2, day: 29 });
        assert_eq!(Date::from_unix_days(20_788), Date { year: 2026, month: 12, day: 1 });
    }
}
