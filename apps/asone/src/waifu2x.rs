//! Powiększanie waifu2x (swin_unet z projektu nunif autora waifu2x) lokalnie przez ONNX Runtime.
//!
//! Modele ONNX (ok. 20 MB każdy) pobierane przy pierwszym użyciu wariantu z unlimited.waifu2x.net.
//! Wejście `x`: RGB 0..1 (NCHW), kafelek T×T; wyjście `y`: (T·skala − 2·offset)², czyli wnętrze
//! kafelka bez pasa `offset/skala` px z każdej strony. Obraz dopełniamy z brzegów (odbicie dla
//! zdjęć, powielenie dla grafiki), tniemy na kafelki z zakładką i łączymy je płynnie (bez szwów).

use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::{Deserialize, Serialize};

/// Bok kafelka wejścia (dla swin_unet: (T − 16) dzielne przez 12 i 16).
const TILE: u32 = 256;
/// Zakładka sąsiednich kafelków (px wejścia) – płynne przejście zamiast szwu.
const BLEND: u32 = 16;
/// Największy dłuższy bok zdjęcia do powiększenia (waifu2x jest dla małych zdjęć; większe trwałyby minuty).
/// Na Androidzie mniej – procesor telefonu liczy kilka razy wolniej (Pixel 9 Pro: ×2 800×600 ≈ 47 s,
/// 1000×750 ≈ 80 s, 1000×1000 ≈ 2 min; ×4 800×600 ≈ 68 s, 1000×750 ≈ 2 min).
pub const MAX_INPUT_SIDE: u32 = if cfg!(target_os = "android") { 1000 } else { 2000 };

/// Rodzaj obrazu – wybiera model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    /// Zdjęcia (model „photo”).
    #[default]
    Photo,
    /// Grafika, rendery, czyste tła (model „art”).
    Art,
}

impl Style {
    pub const ALL: [Style; 2] = [Style::Photo, Style::Art];

    pub fn label(self) -> &'static str {
        match self {
            Style::Photo => t!("Zdjęcie"),
            Style::Art => t!("Grafika / render"),
        }
    }

    fn dir(self) -> &'static str {
        match self {
            Style::Photo => "photo",
            Style::Art => "art",
        }
    }
}

/// Poziomy odszumiania do wyboru w interfejsie.
pub const NOISE_LEVELS: [Option<u8>; 5] = [None, Some(0), Some(1), Some(2), Some(3)];

pub fn noise_label(noise: Option<u8>) -> &'static str {
    match noise {
        None => t!("bez odszumiania"),
        Some(0) => t!("bardzo słabe (0)"),
        Some(1) => t!("słabe (1)"),
        Some(2) => t!("średnie (2)"),
        _ => t!("mocne (3)"),
    }
}

/// Wariant modelu: rodzaj obrazu, odszumianie (`None` – bez), skala 2× albo 4×.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variant {
    pub style: Style,
    pub noise: Option<u8>,
    pub scale: u32,
}

impl Variant {
    fn method(self) -> String {
        match self.noise {
            Some(n) => format!("noise{}_scale{}x", n.min(3), self.scale),
            None => format!("scale{}x", self.scale),
        }
    }

    pub fn url(self) -> String {
        format!("https://unlimited.waifu2x.net/models/swin_unet/{}/{}.onnx", self.style.dir(), self.method())
    }

    pub fn file_name(self) -> String {
        format!("waifu2x-swin_unet-{}-{}.onnx", self.style.dir(), self.method())
    }

    /// Pas na brzegu (px wyjścia), którego model nie oddaje.
    fn offset(self) -> u32 {
        8 * self.scale
    }
}

/// Katalog modeli waifu2x w danych AsOne.
pub fn models_dir() -> PathBuf {
    crate::settings::default_models_dir().join("waifu2x")
}

/// Powiększony obraz (rozmiar × skala); alfa skalowana zwykłym filtrem.
/// `progress` – postęp 0–1000 (kafelki), np. dla paska w interfejsie.
pub fn upscale(
    image: &RgbaImage,
    variant: Variant,
    use_gpu: bool,
    progress: Option<&std::sync::atomic::AtomicU32>,
) -> Result<RgbaImage, String> {
    let (w, h) = image.dimensions();
    if w.max(h) > MAX_INPUT_SIDE {
        return Err(t!("waifu2x jest dla mniejszych zdjęć – dłuższy bok najwyżej {max} px", max = MAX_INPUT_SIDE));
    }
    let model = ensure_model(variant)?;
    let s = variant.scale;
    let pad = variant.offset() / s;
    let step = TILE - 2 * pad - BLEND;
    let (nx, ny) = (w.div_ceil(step).max(1), h.div_ceil(step).max(1));
    // Piksele spoza zdjęcia: odbicie (zdjęcia) albo powielenie brzegu (grafika).
    let reflect = variant.style == Style::Photo;
    let src = |x: i64, y: i64| -> [f32; 3] {
        let fold = |v: i64, n: i64| -> u32 {
            if reflect && n > 1 {
                let period = 2 * (n - 1);
                let m = v.rem_euclid(period);
                (if m >= n { period - m } else { m }) as u32
            } else {
                v.clamp(0, n - 1) as u32
            }
        };
        let p = image.get_pixel(fold(x, w as i64), fold(y, h as i64));
        [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]
    };

    let (ow, oh) = (w * s, h * s);
    let mut acc = vec![0f32; (ow * oh * 3) as usize];
    let mut weight = vec![0f32; (ow * oh) as usize];
    let out_tile = TILE * s - 2 * variant.offset();
    let ramp = (BLEND * s) as f32;
    let mut session = Session::open(&model, use_gpu)?;
    for ty in 0..ny {
        for tx in 0..nx {
            // Kafelek wejścia: od (tx·step − pad, ty·step − pad), T×T.
            let (x0, y0) = ((tx * step) as i64 - pad as i64, (ty * step) as i64 - pad as i64);
            let plane = (TILE * TILE) as usize;
            let mut input = vec![0f32; 3 * plane];
            for y in 0..TILE {
                for x in 0..TILE {
                    let p = src(x0 + x as i64, y0 + y as i64);
                    let i = (y * TILE + x) as usize;
                    input[i] = p[0];
                    input[plane + i] = p[1];
                    input[2 * plane + i] = p[2];
                }
            }
            let y_out = session.run(&input, TILE)?;
            if let Some(p) = progress {
                let done = ty * nx + tx + 1;
                p.store(done * 1000 / (nx * ny), std::sync::atomic::Ordering::Relaxed);
            }
            let oplane = (out_tile * out_tile) as usize;
            if y_out.len() != 3 * oplane {
                return Err(t!("waifu2x: nieoczekiwany rozmiar wyniku ({n} wartości)", n = y_out.len()));
            }
            // Wynik odpowiada wejściu od (tx·step, ty·step) – w skali wyjścia.
            let (bx, by) = (tx * step * s, ty * step * s);
            for y in 0..out_tile {
                let gy = by + y;
                if gy >= oh {
                    break;
                }
                // Waga: narasta na zakładce z sąsiednim kafelkiem (brzegi obrazu – pełna).
                let wy = edge_weight(y, out_tile, ramp, ty > 0, ty + 1 < ny);
                for x in 0..out_tile {
                    let gx = bx + x;
                    if gx >= ow {
                        break;
                    }
                    let wgt = wy * edge_weight(x, out_tile, ramp, tx > 0, tx + 1 < nx);
                    let o = (y * out_tile + x) as usize;
                    let g = (gy * ow + gx) as usize;
                    for c in 0..3 {
                        acc[g * 3 + c] += y_out[c * oplane + o].clamp(0.0, 1.0) * wgt;
                    }
                    weight[g] += wgt;
                }
            }
        }
    }

    // Alfa: zwykłe skalowanie (zdjęcia produktów rzadko mają przezroczystość w samych pikselach).
    let alpha = asone_core::imageio::resize_rgba(image, [ow, oh], asone_core::imageio::lanczos3())?;
    let mut out = RgbaImage::new(ow, oh);
    for (i, p) in out.pixels_mut().enumerate() {
        let wgt = weight[i].max(1e-6);
        for c in 0..3 {
            p[c] = (acc[i * 3 + c] / wgt * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        p[3] = alpha.as_raw()[i * 4 + 3];
    }
    Ok(out)
}

/// Waga piksela kafelka: 1 w środku, liniowo w dół na zakładce z sąsiadem (`before`/`after`).
fn edge_weight(i: u32, len: u32, ramp: f32, before: bool, after: bool) -> f32 {
    let mut w = 1.0f32;
    if before {
        w = w.min((i as f32 + 0.5) / ramp);
    }
    if after {
        w = w.min((len as f32 - i as f32 - 0.5) / ramp);
    }
    w.clamp(1e-3, 1.0)
}

/// Plik modelu wariantu – pobierany przy pierwszym użyciu (ok. 20 MB).
fn ensure_model(variant: Variant) -> Result<PathBuf, String> {
    let path = models_dir().join(variant.file_name());
    if path.is_file() {
        return Ok(path);
    }
    download(&variant.url(), variant, &path)?;
    Ok(path)
}

/// Pobiera model z `url`, a gdy się nie uda – po cichu z zapasowego serwera ([`crate::mirror`], tylko z właściwą
/// sumą SHA-256). Błąd, jeśli się pojawi, jest zawsze błędem oryginału.
#[cfg(not(target_arch = "wasm32"))]
fn download(url: &str, variant: Variant, dest: &Path) -> Result<(), String> {
    fn get(url: &str) -> Result<Vec<u8>, ureq::Error> {
        let mut resp = ureq::get(url).config().timeout_global(Some(std::time::Duration::from_secs(300))).build().call()?;
        resp.body_mut().with_config().limit(200 * 1024 * 1024).read_to_vec()
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    crate::mirror::remove_stale_parts(dest);
    let bytes = match get(url) {
        Ok(bytes) => bytes,
        Err(e) => crate::mirror::source(&format!("waifu2x/{}", variant.file_name()))
            .and_then(|(mirror_url, sum)| get(&mirror_url).ok().filter(|b| crate::mirror::sha256_hex(b) == sum))
            .ok_or_else(|| t!("waifu2x: pobieranie modelu ({e})", e = e))?,
    };
    let part = crate::mirror::part_path(dest);
    let saved = crate::mirror::create_part(&part)
        .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes))
        .and_then(|()| std::fs::rename(&part, dest));
    if saved.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    saved.map_err(|e| t!("Zapis: {e}", e = e))
}

#[cfg(target_arch = "wasm32")]
fn download(_url: &str, _variant: Variant, _dest: &Path) -> Result<(), String> {
    Err(t!("waifu2x działa lokalnie na Linux, Windows, macOS i Androidzie").into())
}

/// Sesja ONNX na czas jednego powiększenia.
struct Session {
    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    ort: crate::ai::OrtSession,
    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    model: PathBuf,
}

impl Session {
    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    fn open(model: &Path, use_gpu: bool) -> Result<Self, String> {
        let ort = crate::ai::open_ort_session(model, use_gpu, true).map_err(|e| format!("waifu2x: {e}"))?;
        Ok(Self { ort, model: model.to_path_buf() })
    }

    #[cfg(not(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
    fn open(_model: &Path, _use_gpu: bool) -> Result<Self, String> {
        Err(t!("waifu2x działa lokalnie na Linux, Windows, macOS i Androidzie").into())
    }

    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    fn run(&mut self, input: &[f32], tile: u32) -> Result<Vec<f32>, String> {
        let model = &self.model;
        self.ort.run_with_fallback(
            "waifu2x",
            |session| run_tile(session, input, tile),
            || crate::ai::open_ort_session(model, false, true).map(|s| s.into_inner()).map_err(|e| format!("waifu2x: {e}")),
        )
    }

    #[cfg(not(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
    fn run(&mut self, _input: &[f32], _tile: u32) -> Result<Vec<f32>, String> {
        Err(t!("waifu2x działa lokalnie na Linux, Windows, macOS i Androidzie").into())
    }
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn run_tile(session: &mut ort::session::Session, input: &[f32], tile: u32) -> Result<Vec<f32>, String> {
    let err = |e: ort::Error| format!("waifu2x: {e}");
    let n = tile as usize;
    let x = ort::value::TensorRef::from_array_view(([1usize, 3, n, n], input)).map_err(err)?;
    let name = session.outputs().first().map(|o| o.name().to_string()).ok_or(t!("waifu2x: model bez wyjść"))?;
    let outputs = session.run(ort::inputs![x]).map_err(err)?;
    let (_, raw) = outputs[name.as_str()].try_extract_tensor::<f32>().map_err(err)?;
    Ok(raw.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nazwy_i_adresy_modeli() {
        let v = Variant { style: Style::Photo, noise: Some(1), scale: 2 };
        assert_eq!(v.file_name(), "waifu2x-swin_unet-photo-noise1_scale2x.onnx");
        assert_eq!(v.url(), "https://unlimited.waifu2x.net/models/swin_unet/photo/noise1_scale2x.onnx");
        let v = Variant { style: Style::Art, noise: None, scale: 4 };
        assert_eq!(v.url(), "https://unlimited.waifu2x.net/models/swin_unet/art/scale4x.onnx");
        assert_eq!(v.offset(), 32);
        // Kafelek spełnia warunek swin_unet.
        const { assert!((TILE - 16).is_multiple_of(12) && (TILE - 16).is_multiple_of(16)) };
    }

    #[test]
    fn wagi_zakladki() {
        assert_eq!(edge_weight(100, 480, 32.0, false, false), 1.0);
        assert!(edge_weight(0, 480, 32.0, true, false) < 0.05);
        assert!(edge_weight(479, 480, 32.0, false, true) < 0.05);
    }

    /// Zapasowy serwer: oryginał nie odpowiada → warianty z kopii, z właściwą sumą (pobiera ok. 40 MB).
    /// `ASONE_MODEL_MIRROR=<adres> <plik testów> --ignored kopia_waifu2x_na_zywo`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "pobiera model z zapasowego serwera (ASONE_MODEL_MIRROR)"]
    fn kopia_waifu2x_na_zywo() {
        let dir = std::env::temp_dir().join(format!("asone-kopia-w2x-{}", std::process::id()));
        for v in [Variant { style: Style::Photo, noise: Some(1), scale: 2 }, Variant { style: Style::Art, noise: None, scale: 4 }] {
            let dest = dir.join(v.file_name());
            download("http://127.0.0.1:9/brak.onnx", v, &dest).unwrap();
            let (_, sum) = crate::mirror::source(&format!("waifu2x/{}", v.file_name())).unwrap();
            assert_eq!(crate::mirror::sha256_hex(&std::fs::read(&dest).unwrap()), sum);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn za_duze_zdjecie_to_blad() {
        // Za duże zdjęcie to od razu błąd z limitem w treści (w `upscale` limit jest sprawdzany przed pobraniem
        // modelu).
        let img = RgbaImage::new(MAX_INPUT_SIDE + 1, 8);
        let v = Variant { style: Style::Photo, noise: Some(1), scale: 2 };
        let err = upscale(&img, v, false, None).unwrap_err();
        assert!(err.contains(&MAX_INPUT_SIDE.to_string()), "{err}");
    }

    /// Prawdziwy model (pobiera ok. 20 MB): `cargo test -p asone waifu2x_na_zywo -- --ignored --nocapture`.
    #[test]
    #[ignore = "pobiera model waifu2x i liczy na CPU"]
    fn waifu2x_na_zywo() {
        let sample = crate::ai::test_sample();
        let img = asone_core::imageio::decode_path(&sample).unwrap();
        let small = asone_core::imageio::resize_rgba(&img, [400, 300], asone_core::imageio::lanczos3()).unwrap();
        let t = std::time::Instant::now();
        let out = upscale(&small, Variant { style: Style::Photo, noise: Some(1), scale: 2 }, crate::ai::test_gpu(), None).unwrap();
        eprintln!("waifu2x: {:?}, {:?} → {:?}", t.elapsed(), small.dimensions(), out.dimensions());
        if let Ok(p) = std::env::var("ASONE_W2X_OUT") {
            out.save(p).unwrap();
        }
        assert_eq!(out.dimensions(), (800, 600));
        // Kolor tła i kubka zachowany (bez przesunięcia kafelków).
        let (a, b) = (small.get_pixel(200, 150), out.get_pixel(400, 300));
        for c in 0..3 {
            assert!((a[c] as i32 - b[c] as i32).abs() < 25, "{a:?} vs {b:?}");
        }
    }
}
