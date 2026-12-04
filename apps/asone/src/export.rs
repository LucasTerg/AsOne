//! Eksport „Zapisz z zakładek”.
//!
//! * Desktop/Android: GPU offscreen (ten sam shader co podgląd) → pula `rayon`:
//!   Lanczos3 (`fast_image_resize`) → MozJPEG Progressive → zapis atomowy do folderu.
//! * Przeglądarka: odczyt z GPU jest tam asynchroniczny, więc wynik składa rdzeń na CPU
//!   (identyczna semantyka: `asone_core::compose`), a pliki trafiają do „Pobranych”.
//!
//! W obu przypadkach plik powstaje z czystych pikseli – bez EXIF, GPS, ICC i XMP. Format: JPEG
//! albo bezstratny z przezroczystością (PNG, WebP) – wtedy bez „Białe tło” marginesy i usunięte tło
//! zostają przezroczyste.
//!
//! „Zapisz” (desktop): ten sam obraz wynikowy zapisany w miejsce otwartego pliku, w jego formacie;
//! poprzednia wersja pliku trafia do systemowego kosza.

use std::time::Duration;

use asone_core::batch::bg_rgb8;
use asone_core::edits::EditParams;
use asone_core::finish::{ExportLimits, Finished, finish_rgba, finish_with_margins};
use asone_core::format::OutputFormat;
use crossbeam_channel::Receiver;

#[cfg(not(target_arch = "wasm32"))]
use crate::renderer::OffscreenSource;

#[derive(Clone, Debug)]
pub struct ExportSettings {
    pub format: OutputFormat,
    /// Jakość JPEG 1..=100.
    pub quality: u8,
    /// Limit dłuższego boku w px (`None` = bez zmniejszania).
    pub max_long_side: Option<u32>,
    /// Folder docelowy (desktop/Android). W przeglądarce pliki są pobierane.
    pub out_dir: std::path::PathBuf,
    /// Limity z Preferencji (domyślnie 3000×3600 i 3 MB) – pilnowane zawsze.
    pub limits: ExportLimits,
}

/// Jeden plik do zapisania (migawka stanu dokumentu z chwili kliknięcia).
pub struct ExportItem {
    pub file_name: String,
    pub edits: EditParams,
    /// Obraz warstwy (smartfon); położenie w `edits.overlay`.
    pub overlay: Option<std::sync::Arc<image::RgbaImage>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub gpu: OffscreenSource,
    #[cfg(target_arch = "wasm32")]
    pub source: crate::platform::ImageSource,
    #[cfg(target_arch = "wasm32")]
    pub mask: Vec<u8>,
    #[cfg(target_arch = "wasm32")]
    pub max_texture_dim: u32,
}

#[derive(Debug)]
pub enum ExportMsg {
    Saved { file_name: String, bytes: u64, size: [u32; 2], quality: u8, format: OutputFormat, notes: Vec<String> },
    Failed { file_name: String, error: String },
    Finished { elapsed: Duration },
}

/// Warstwa (smartfon), zmniejszenie, limity i kompresja jednego obrazu. `pixels` – RGBA8 dla formatów
/// z przezroczystością ([`OutputFormat::has_alpha`]), w przeciwnym razie RGB8.
fn finish_image(
    size: [u32; 2],
    mut pixels: Vec<u8>,
    edits: &EditParams,
    overlay: Option<&image::RgbaImage>,
    settings: &ExportSettings,
) -> Result<Finished, String> {
    let alpha = settings.format.has_alpha();
    if let (Some(img), Some(rect)) = (overlay, edits.overlay) {
        if alpha {
            asone_core::compose::draw_overlay_rgba(size, &mut pixels, img, rect)?;
        } else {
            asone_core::compose::draw_overlay(size, &mut pixels, img, rect)?;
        }
    }
    if alpha {
        let bg = edits.bg_color.map(|_| bg_rgb8(edits));
        return finish_rgba(size, pixels, settings.max_long_side, settings.format, bg, &settings.limits);
    }
    // Z warstwą w marginesie ramka nie jest odtwarzana osobno (warstwa zostałaby zamalowana tłem).
    let margins = if edits.overlay.is_some() { [0; 4] } else { edits.margins };
    finish_with_margins(size, pixels, margins, settings.max_long_side, settings.quality, bg_rgb8(edits), &settings.limits)
}

/// Obraz wynikowy z GPU: RGBA8 dla formatów z przezroczystością, RGB8 dla JPEG.
#[cfg(not(target_arch = "wasm32"))]
fn render(
    shared: &crate::renderer::GpuShared,
    item: &ExportItem,
    format: OutputFormat,
) -> Result<([u32; 2], Vec<u8>), String> {
    if format.has_alpha() {
        crate::renderer::render_offscreen_rgba(shared, &item.gpu, &item.edits)
    } else {
        crate::renderer::render_offscreen(shared, &item.gpu, &item.edits)
    }
}

fn saved(file_name: String, f: Finished, format: OutputFormat) -> ExportMsg {
    ExportMsg::Saved { file_name, bytes: f.bytes.len() as u64, size: f.size, quality: f.quality, format, notes: f.notes }
}

/// Zapis gotowego pliku: na dysk (desktop) albo do Galerii (Android, MediaStore przez Kotlin).
#[cfg(not(target_arch = "wasm32"))]
fn store(target: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        crate::android::save_image(&name, bytes).map(drop)
    }
    #[cfg(not(target_os = "android"))]
    asone_core::batch::write_atomic(target, bytes)
}

/// Desktop/Android: renderowanie na GPU w wątku eksportu, kompresja równolegle w puli `rayon`.
#[cfg(not(target_arch = "wasm32"))]
pub fn start_export(
    shared: std::sync::Arc<crate::renderer::GpuShared>,
    items: Vec<ExportItem>,
    settings: ExportSettings,
    sources: Vec<std::path::PathBuf>,
    ctx: egui::Context,
) -> Receiver<ExportMsg> {
    use asone_core::batch::check_target;

    let (tx, rx) = crossbeam_channel::unbounded();
    crate::platform::spawn_detached("export", move || {
        let started = crate::platform::Instant::now();
        let send = |msg| {
            let _ = tx.send(msg);
            ctx.request_repaint();
        };
        // Android: zapis przez powłokę Kotlin do Galerii (MediaStore), bez folderu na dysku.
        if !cfg!(target_os = "android")
            && let Err(e) = std::fs::create_dir_all(&settings.out_dir)
        {
            for item in &items {
                send(ExportMsg::Failed {
                    file_name: item.file_name.clone(),
                    error: format!("Nie można utworzyć folderu: {e}"),
                });
            }
            send(ExportMsg::Finished { elapsed: started.elapsed() });
            return;
        }

        let pool = crate::platform::Tasks::new("encode", 4);
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
        // Ogranicza liczbę pełnych bitmap w pamięci naraz.
        let (slot_tx, slot_rx) = crossbeam_channel::bounded::<()>(workers);
        let (done_tx, done_rx) = crossbeam_channel::unbounded::<()>();
        let mut spawned = 0usize;

        for item in items {
            let target = settings.out_dir.join(&item.file_name);
            if !cfg!(target_os = "android")
                && let Err(error) = check_target(&target, &sources)
            {
                send(ExportMsg::Failed { file_name: item.file_name, error });
                continue;
            }
            let _ = slot_tx.send(());
            // Renderowanie na GPU odbywa się sekwencyjnie w tym wątku…
            match render(&shared, &item, settings.format) {
                Ok((size, rgb)) => {
                    // …a skalowanie + kompresja równolegle w puli rayon.
                    let (tx, ctx, slot_rx, done_tx) = (tx.clone(), ctx.clone(), slot_rx.clone(), done_tx.clone());
                    let settings = settings.clone();
                    spawned += 1;
                    pool.spawn(move || {
                        let msg = match finish_image(size, rgb, &item.edits, item.overlay.as_deref(), &settings)
                            .and_then(|f| store(&target, &f.bytes).map(|()| f))
                        {
                            Ok(f) => saved(item.file_name, f, settings.format),
                            Err(error) => ExportMsg::Failed { file_name: item.file_name, error },
                        };
                        let _ = slot_rx.recv();
                        let _ = tx.send(msg);
                        ctx.request_repaint();
                        let _ = done_tx.send(());
                    });
                }
                Err(error) => {
                    let _ = slot_rx.recv();
                    send(ExportMsg::Failed { file_name: item.file_name, error });
                }
            }
        }
        for _ in 0..spawned {
            let _ = done_rx.recv();
        }
        send(ExportMsg::Finished { elapsed: started.elapsed() });
    });
    rx
}

/// Przeglądarka: każde zdjęcie to osobne zadanie między klatkami (UI pokazuje postęp).
#[cfg(target_arch = "wasm32")]
pub fn start_export(items: Vec<ExportItem>, settings: ExportSettings, ctx: egui::Context) -> Receiver<ExportMsg> {
    use crate::platform::{Instant, Tasks};

    let (tx, rx) = crossbeam_channel::unbounded();
    let started = Instant::now();
    for item in items {
        let (tx, ctx, settings) = (tx.clone(), ctx.clone(), settings.clone());
        Tasks.spawn(move || {
            let result = crate::loader::decode_for_gpu(&item.source, item.max_texture_dim).and_then(|(img, _)| {
                let (size, pixels) = if settings.format.has_alpha() {
                    asone_core::compose::compose_rgba(&img, Some(&item.mask), &item.edits)
                } else {
                    asone_core::compose::compose_rgb(&img, Some(&item.mask), &item.edits)
                };
                let f = finish_image(size, pixels, &item.edits, item.overlay.as_deref(), &settings)?;
                crate::platform::download(&item.file_name, &f.bytes, settings.format.mime())?;
                Ok(f)
            });
            let msg = match result {
                Ok(f) => saved(item.file_name, f, settings.format),
                Err(error) => ExportMsg::Failed { file_name: item.file_name, error },
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }
    Tasks.spawn(move || {
        let _ = tx.send(ExportMsg::Finished { elapsed: started.elapsed() });
        ctx.request_repaint();
    });
    rx
}

/// Wynik „Zapisz”: rozmiar pliku i czy poprzednia wersja trafiła do kosza (`false` – pliku już nie było).
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
#[derive(Debug)]
pub struct SavedInPlace {
    pub bytes: u64,
    pub trashed: bool,
}

/// „Zapisz”: obraz wynikowy (kadr, marginesy, tło, maska, warstwa) w miejsce otwartego pliku, w jego
/// formacie (po rozszerzeniu), bez zmniejszania i limitów eksportu. JPEG w jakości `quality`, pozostałe
/// bezstratnie z przezroczystością.
///
/// Kolejność chroni oryginał: nowa wersja najpierw w pełni zapisana obok (plik tymczasowy z nazwą
/// unikalną dla procesu i zapisu), potem poprzednia do systemowego kosza, na końcu zamiana nazw. Gdy
/// kosz nie działa – nic nie jest nadpisywane; gdy nie uda się ostatnia zamiana – nowa wersja zostaje
/// w pliku tymczasowym, a błąd podaje jego nazwę.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub fn save_in_place(
    shared: std::sync::Arc<crate::renderer::GpuShared>,
    item: ExportItem,
    target: std::path::PathBuf,
    quality: u8,
    ctx: egui::Context,
) -> Receiver<Result<SavedInPlace, String>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    crate::platform::spawn_detached("save", move || {
        let result = (|| {
            let format = OutputFormat::from_path(&target)
                .ok_or_else(|| t!("Nie umiem zapisać w tym formacie – użyj „Zapisz z zakładek”").to_string())?;
            let (size, mut pixels) = render(&shared, &item, format)?;
            if let (Some(img), Some(rect)) = (item.overlay.as_deref(), item.edits.overlay) {
                if format.has_alpha() {
                    asone_core::compose::draw_overlay_rgba(size, &mut pixels, img, rect)?;
                } else {
                    asone_core::compose::draw_overlay(size, &mut pixels, img, rect)?;
                }
            }
            let bytes = if format.has_alpha() {
                asone_core::format::encode_rgba(format, size, &pixels)?
            } else {
                asone_core::jpeg::encode_jpeg(&pixels, size, quality.clamp(1, 100))?
            };
            drop(pixels);
            replace_with_backup(&target, &bytes, |path| crate::platform::move_to_trash(std::slice::from_ref(&path.to_path_buf())))
                .map(|trashed| SavedInPlace { bytes: bytes.len() as u64, trashed })
        })();
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    rx
}

/// Podmiana pliku z kopią poprzedniej wersji (`backup` – np. do kosza). Zwraca, czy była poprzednia
/// wersja. Patrz [`save_in_place`].
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn replace_with_backup(
    target: &std::path::Path,
    bytes: &[u8],
    backup: impl FnOnce(&std::path::Path) -> Result<(), String>,
) -> Result<bool, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let staging = target.with_file_name(format!(".{name}.asone-{}-{n}.part", std::process::id()));
    // Plik tymczasowy od początku prywatny (0600); przed podmianą dostaje uprawnienia oryginału.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Błąd otwarcia (np. taki plik już jest) – nie sprzątamy cudzego pliku.
    let mut file = options.open(&staging).map_err(|e| t!("Błąd zapisu: {e} – nic nie nadpisano", e = e))?;
    let written = {
        use std::io::Write;
        file.write_all(bytes).and_then(|()| file.sync_all())
    };
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&staging);
        return Err(t!("Błąd zapisu: {e} – nic nie nadpisano", e = e));
    }
    let original = std::fs::metadata(target).ok();
    let existed = original.is_some();
    if let Some(meta) = &original {
        let _ = std::fs::set_permissions(&staging, meta.permissions());
    }
    sync_dir(target);
    if existed && let Err(e) = backup(target) {
        let _ = std::fs::remove_file(&staging);
        return Err(t!("{e} – poprzedniej wersji nie da się przenieść do kosza, więc nic nie nadpisano", e = crate::i18n::tr_core(&e)));
    }
    std::fs::rename(&staging, target).map_err(|e| {
        t!(
            "Błąd zapisu: {e} – poprzednia wersja jest w koszu, nowa w pliku {staging}",
            e = e,
            staging = staging.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        )
    })?;
    sync_dir(target);
    Ok(existed)
}

/// Utrwala wpisy katalogu pliku (nowa nazwa po `rename`) – POSIX; na innych systemach nic.
/// Najlepszy wysiłek: plik jest już zapisany i zsynchronizowany, a błąd tu go nie cofa.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn sync_dir(path: &std::path::Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Warstwa (smartfon) trafia do zapisanego JPEG w swoim miejscu; bez obrazu warstwy – samo tło.
    #[test]
    fn warstwa_w_zapisanym_pliku() {
        let size = [600, 500];
        let rgb = vec![255u8; 600 * 500 * 3];
        let edits = EditParams { margins: [0, 0, 0, 100], overlay: Some([20.0, 100.0, 60.0, 200.0]), ..Default::default() };
        let phone = image::RgbaImage::from_pixel(30, 100, image::Rgba([0, 0, 200, 255]));
        let mut settings = ExportSettings {
            format: OutputFormat::Jpeg,
            quality: 95,
            max_long_side: None,
            out_dir: std::path::PathBuf::new(),
            limits: ExportLimits::default(),
        };
        let f = finish_image(size, rgb.clone(), &edits, Some(&phone), &settings).unwrap();
        let img = image::load_from_memory(&f.bytes).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (600, 500));
        let p = img.get_pixel(50, 200).0;
        assert!(p[2] > 150 && p[0] < 60, "smartfon: {p:?}");
        assert!(img.get_pixel(50, 50).0.iter().all(|&c| c > 240), "tło nad smartfonem");
        let f = finish_image(size, rgb, &edits, None, &settings).unwrap();
        let img = image::load_from_memory(&f.bytes).unwrap().to_rgb8();
        assert!(img.get_pixel(50, 200).0.iter().all(|&c| c > 240));

        // PNG bez tła: margines przezroczysty, smartfon w nim nieprzezroczysty.
        settings.format = OutputFormat::Png;
        let edits = EditParams { bg_color: None, ..edits };
        let mut rgba = vec![255u8; 600 * 500 * 4];
        for p in rgba.as_chunks_mut::<4>().0 {
            p[3] = 0;
        }
        let f = finish_image(size, rgba, &edits, Some(&phone), &settings).unwrap();
        let img = image::load_from_memory(&f.bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(50, 50)[3], 0, "przezroczyste tło nad smartfonem");
        let p = img.get_pixel(50, 200).0;
        assert!(p[3] == 255 && p[2] > 150, "smartfon: {p:?}");
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    #[test]
    fn zapisz_z_kopia_poprzedniej_wersji() {
        let dir = std::env::temp_dir().join(format!("asone-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("Kubek.jpg");
        let backup_dir = dir.join("kosz");
        std::fs::create_dir_all(&backup_dir).unwrap();
        std::fs::write(&target, b"stary").unwrap();
        let to_backup = |p: &std::path::Path| std::fs::rename(p, backup_dir.join("Kubek.jpg")).map_err(|e| e.to_string());
        assert_eq!(replace_with_backup(&target, b"nowy", to_backup), Ok(true));
        assert_eq!(std::fs::read(&target).unwrap(), b"nowy");
        assert_eq!(std::fs::read(backup_dir.join("Kubek.jpg")).unwrap(), b"stary");

        // Kosz nie działa – oryginał zostaje, bez plików tymczasowych.
        let err = replace_with_backup(&target, b"trzeci", |_| Err("Kosz: brak".into())).unwrap_err();
        assert!(err.contains("Kosz: brak"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"nowy");
        let leftovers = std::fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part")).count();
        assert_eq!(leftovers, 0);

        // Uprawnienia oryginału zostają (prywatny plik nie staje się czytelny dla innych).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
            replace_with_backup(&target, b"czwarty", |p| std::fs::remove_file(p).map_err(|e| e.to_string())).unwrap();
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
