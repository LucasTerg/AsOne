//! Formaty plików wynikowych: JPEG (bez przezroczystości) i formaty bezstratne z kanałem alfa
//! (PNG, WebP bezstratny, TIFF, BMP). Eksport proponuje JPEG, PNG i WebP; TIFF i BMP służą
//! „Zapisz” – zapisowi zdjęcia w jego własnym formacie.

use std::path::Path;

use image::{ExtendedColorType, ImageFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputFormat {
    Jpeg,
    Png,
    WebP,
    Tiff,
    Bmp,
}

impl OutputFormat {
    /// Formaty do wyboru przy eksporcie.
    pub const EXPORT: [OutputFormat; 3] = [OutputFormat::Jpeg, OutputFormat::Png, OutputFormat::WebP];

    /// Rozszerzenie nazwy pliku (bez kropki).
    pub fn ext(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "jpg",
            OutputFormat::Png => "png",
            OutputFormat::WebP => "webp",
            OutputFormat::Tiff => "tif",
            OutputFormat::Bmp => "bmp",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "image/jpeg",
            OutputFormat::Png => "image/png",
            OutputFormat::WebP => "image/webp",
            OutputFormat::Tiff => "image/tiff",
            OutputFormat::Bmp => "image/bmp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "JPG",
            OutputFormat::Png => "PNG",
            OutputFormat::WebP => "WebP",
            OutputFormat::Tiff => "TIFF",
            OutputFormat::Bmp => "BMP",
        }
    }

    /// Czy format zapisuje przezroczystość (wszystkie poza JPEG; zapis bezstratny).
    pub fn has_alpha(self) -> bool {
        self != OutputFormat::Jpeg
    }

    /// Format po rozszerzeniu pliku (wielkość liter bez znaczenia); `None` – nie umiemy w nim zapisać
    /// (np. AVIF).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => OutputFormat::Jpeg,
            "png" => OutputFormat::Png,
            "webp" => OutputFormat::WebP,
            "tif" | "tiff" => OutputFormat::Tiff,
            "bmp" => OutputFormat::Bmp,
            _ => return None,
        })
    }

    fn image_format(self) -> ImageFormat {
        match self {
            OutputFormat::Jpeg => ImageFormat::Jpeg,
            OutputFormat::Png => ImageFormat::Png,
            OutputFormat::WebP => ImageFormat::WebP,
            OutputFormat::Tiff => ImageFormat::Tiff,
            OutputFormat::Bmp => ImageFormat::Bmp,
        }
    }
}

/// Bezstratny zapis RGBA8 (bez metadanych). Obraz w pełni nieprzezroczysty zapisujemy jako RGB –
/// plik jest mniejszy, a wygląd ten sam. JPEG koduje [`crate::jpeg::encode_jpeg`].
pub fn encode_rgba(format: OutputFormat, size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>, String> {
    if format == OutputFormat::Jpeg {
        return Err("JPEG koduje encode_jpeg".into());
    }
    if rgba.len() != size[0] as usize * size[1] as usize * 4 {
        return Err("Błąd bufora".into());
    }
    let opaque = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let rgb;
    let (data, color) = if opaque {
        rgb = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>();
        (rgb.as_slice(), ExtendedColorType::Rgb8)
    } else {
        (rgba, ExtendedColorType::Rgba8)
    };
    let mut out = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(&mut out, data, size[0], size[1], color, format.image_format())
        .map_err(|e| format!("Zapis {}: {e}", format.label()))?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_po_rozszerzeniu() {
        assert_eq!(OutputFormat::from_path(Path::new("a/Kubek.JPEG")), Some(OutputFormat::Jpeg));
        assert_eq!(OutputFormat::from_path(Path::new("x.png")), Some(OutputFormat::Png));
        assert_eq!(OutputFormat::from_path(Path::new("x.WebP")), Some(OutputFormat::WebP));
        assert_eq!(OutputFormat::from_path(Path::new("x.tiff")), Some(OutputFormat::Tiff));
        assert_eq!(OutputFormat::from_path(Path::new("x.avif")), None);
        assert_eq!(OutputFormat::from_path(Path::new("bez_rozszerzenia")), None);
    }

    #[test]
    fn przezroczystosc_zostaje_w_pliku() {
        let mut rgba = vec![200u8; 4 * 3 * 4];
        rgba[3] = 0;
        rgba[7] = 128;
        for format in [OutputFormat::Png, OutputFormat::WebP, OutputFormat::Tiff, OutputFormat::Bmp] {
            let bytes = encode_rgba(format, [4, 3], &rgba).unwrap();
            let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(img.dimensions(), (4, 3), "{format:?}");
            assert_eq!(img.get_pixel(0, 0)[3], 0, "{format:?}");
            assert_eq!(img.get_pixel(1, 0)[3], 128, "{format:?}");
            assert_eq!(img.get_pixel(2, 0).0, [200, 200, 200, 200], "{format:?}");
        }
    }

    #[test]
    fn nieprzezroczysty_jako_rgb() {
        let rgba = vec![255u8; 2 * 2 * 4];
        let bytes = encode_rgba(OutputFormat::Png, [2, 2], &rgba).unwrap();
        let img = image::load_from_memory(&bytes).unwrap();
        assert!(!img.color().has_alpha());
    }
}
