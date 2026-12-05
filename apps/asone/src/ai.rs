//! Usuwanie tła przez lokalne modele BRIA RMBG (ONNX Runtime przez `ort`).
//!
//! * RMBG-1.4 – publiczny, plik do pobrania bez rejestracji,
//! * RMBG-2.0 – dokładniejszy (BiRefNet); repozytorium na Hugging Face jest „gated”: do pobrania
//!   potrzebny jest darmowy token (klucz API) i akceptacja licencji na stronie modelu (wydania z zapasowym
//!   serwerem, [`crate::mirror`], pobierają go też bez tokenu),
//! * RMBG-3.0 – online przez fal.ai ([`crate::fal`]): zdjęcie jest wysyłane, płatne za zdjęcie.
//!
//! Model dostaje pomniejszoną kopię zdjęcia (≤1024 px), rozciągniętą do 1024×1024, i zwraca maskę
//! 1024×1024. Wątek roboczy skaluje ją (Lanczos3) do rozdzielczości zdjęcia, a UI wgrywa ją do
//! `mask_cpu` / `mask_texture`. Licencja modeli BRIA: użytek niekomercyjny bez umowy z BRIA.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use asone_core::imageio::resize_gray;
use crossbeam_channel::{Receiver, Sender};
use image::{GrayImage, RgbaImage};

use crate::document::DocId;
use crate::platform::{ImageSource, Tasks};
pub use crate::settings::AiModel;

/// Czy ta kompilacja potrafi uruchomić model lokalnie (ONNX Runtime: Linux, Windows, macOS, Android).
pub const AVAILABLE: bool = cfg!(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")));
/// Czy lokalne modele ONNX mogą liczyć na GPU: DirectML (Windows), CoreML (macOS), WebGPU (Linux –
/// gdy obok programu jest wtyczka ONNX Runtime, [`crate::webgpu_ep`]). Android liczy na procesorze: na Pixelu 9 Pro
/// NNAPI (TPU) nie przyjmuje modeli fp32, a WebGPU (Mali) i XNNPACK były wolniejsze od CPU.
pub fn gpu_available() -> bool {
    #[cfg(all(feature = "ai", any(target_os = "windows", target_os = "macos")))]
    {
        true
    }
    #[cfg(all(feature = "ai", target_os = "linux"))]
    {
        crate::webgpu_ep::plugin_path().is_some()
    }
    #[cfg(not(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos"))))]
    {
        false
    }
}
/// Czy model można wybrać na tej platformie. RMBG-2.0 nie na Androidzie: plik 1 GB i ok. 8 GB wolnej pamięci
/// na przebieg to za dużo na telefon (a liczyłby się minutę i dłużej).
pub fn model_available(model: AiModel) -> bool {
    model.is_online() || (AVAILABLE && !(cfg!(target_os = "android") && model == AiModel::Rmbg20))
}
/// RMBG-3.0 online (fal.ai) – wszędzie, także w przeglądarce (fal.ai pozwala na zapytania z przeglądarek).
pub const FAL_AVAILABLE: bool = true;
/// Edycja przez Replicate – wszędzie poza przeglądarką (Replicate blokuje zapytania z przeglądarek).
pub const REPLICATE_AVAILABLE: bool = !cfg!(target_arch = "wasm32");

#[derive(Debug, Clone)]
pub enum AiError {
    ModelMissing(PathBuf),
    BackendUnavailable(String),
    Inference(String),
    /// Za mało wolnej pamięci (RAM + swap) na przebieg modelu – w GB.
    NotEnoughMemory { model: AiModel, need_gb: f32, free_gb: f32 },
    /// Model online (fal.ai): brak klucza, połączenia, salda…
    Online(String),
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::ModelMissing(p) => f.write_str(&t!(
                "Brak pliku modelu: {path} – pobierz go w Ustawienia › Preferencje › Usuwanie tła (AI)",
                path = p.display()
            )),
            AiError::BackendUnavailable(s) => f.write_str(&t!("Usuwanie tła AI niedostępne: {s}", s = s)),
            AiError::Inference(s) => f.write_str(&t!("Błąd modelu: {s}", s = s)),
            AiError::NotEnoughMemory { model, need_gb, free_gb } => write!(
                f,
                "Za mało wolnej pamięci dla {}: potrzeba ok. {need_gb:.1} GB, wolne {free_gb:.1} GB (RAM + swap). \
                 Zamknij inne programy albo wybierz RMBG-1.4 (ok. 1 GB).",
                model.label()
            ),
            AiError::Online(s) => f.write_str(s),
        }
    }
}

/// Model generujący maskę alfa obiektu.
pub trait BackgroundRemover: Send + Sync {
    /// Maska 1024×1024 dla obrazu rozciągniętego do 1024×1024: 0 = tło, 255 = obiekt.
    fn predict_mask(&self, model: AiModel, path: &Path, image: &RgbaImage, use_gpu: bool) -> Result<GrayImage, AiError>;

    /// Zwalnia wczytany model (wywoływane po dłuższej bezczynności).
    fn release(&self) {}
}

/// Zmierzony szczyt pamięci RAM jednego przebiegu na CPU (ONNX Runtime bez areny, 1024×1024):
/// (wagi modelu w pamięci, obliczenia) w GB. RMBG-2.0 (BiRefNet) jest bardzo pamięciożerny.
pub fn memory_need_gb(model: AiModel) -> (f32, f32) {
    match model {
        AiModel::Rmbg14 => (0.5, 0.5),
        AiModel::Rmbg20 => (1.7, 6.0),
        AiModel::Rmbg30Fal => (0.0, 0.0),
    }
}

/// Wolna pamięć w bajtach: `MemAvailable + SwapFree` (Linux, Android); `None`, gdy nie wiadomo.
pub fn free_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb = |key: &str| -> Option<u64> {
            info.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse().ok()
        };
        Some((kb("MemAvailable:")? + kb("SwapFree:").unwrap_or(0)) * 1024)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    None
}

/// Przed przebiegiem: czy starczy pamięci (z zapasem 1 GB), żeby system nie zabił programu.
/// `on_gpu` – wczytana sesja liczy na GPU: bufory przebiegu są już przydzielone (w pamięci karty albo,
/// przy pamięci wspólnej z procesorem, w RAM) i kolejny przebieg prawie nic nie dokłada. Gdy przebieg
/// na GPU się nie uda, przed sesją CPU pamięć jest sprawdzana od nowa (w `reopen_cpu`).
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn check_memory(model: AiModel, loaded: bool, on_gpu: bool) -> Result<(), AiError> {
    if loaded && on_gpu {
        return Ok(());
    }
    let (weights, run) = memory_need_gb(model);
    let need_gb = run + if loaded { 0.0 } else { weights };
    if need_gb < 2.0 {
        return Ok(());
    }
    match free_memory_bytes() {
        Some(free) => {
            let free_gb = free as f32 / (1u64 << 30) as f32;
            if free_gb < need_gb + 1.0 { Err(AiError::NotEnoughMemory { model, need_gb, free_gb }) } else { Ok(()) }
        }
        None => Ok(()),
    }
}

/// Oddaje systemowi zwolnioną pamięć sterty (glibc trzyma ją po zwolnieniu dużych buforów).
fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: malloc_trim tylko zwalnia nieużywane strony sterty glibc.
        unsafe {
            malloc_trim(0);
        }
    }
}

pub const INPUT: u32 = 1024;

/// Dłuższy bok zdjęcia wysyłanego do RMBG-3.0 online (fal.ai).
pub const FAL_UPLOAD_SIDE: u32 = 2048;

/// Wejście modelu: NCHW f32, obraz rozciągnięty do 1024×1024.
/// RMBG-1.4: `x/255 − 0.5`; RMBG-2.0: normalizacja ImageNet.
pub fn preprocess(image: &RgbaImage, model: AiModel) -> Result<Vec<f32>, String> {
    let small = asone_core::imageio::resize_rgba(
        image,
        [INPUT, INPUT],
        fast_image_resize::ResizeAlg::Convolution(fast_image_resize::FilterType::Bilinear),
    )?;
    let (mean, std) = match model {
        AiModel::Rmbg14 => ([0.5f32; 3], [1.0f32; 3]),
        AiModel::Rmbg20 | AiModel::Rmbg30Fal => ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]),
    };
    let plane = (INPUT * INPUT) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            data[c * plane + i] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    Ok(data)
}

/// Wyjście modelu → maska 8-bit. Logity (wartości spoza 0..1) przechodzą przez sigmoid,
/// RMBG-1.4 jest dodatkowo rozciągany min–max (jak w przykładzie BRIA).
pub fn postprocess(raw: &[f32], model: AiModel) -> GrayImage {
    let logits = raw.iter().any(|&v| !(-0.001..=1.001).contains(&v));
    let mut v: Vec<f32> = if logits { raw.iter().map(|&x| 1.0 / (1.0 + (-x).exp())).collect() } else { raw.to_vec() };
    if model == AiModel::Rmbg14 {
        let (lo, hi) = v.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        if hi - lo > 1e-6 {
            v.iter_mut().for_each(|x| *x = (*x - lo) / (hi - lo));
        }
    }
    let side = (v.len() as f64).sqrt() as u32;
    GrayImage::from_raw(side, side, v.iter().map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8).collect())
        .unwrap_or_else(|| GrayImage::new(1, 1))
}

/// Sesja modelu z opcjonalnym awaryjnym przejściem z GPU na CPU podczas wykonania.
#[cfg(any(test, all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
pub(crate) struct FallbackSession<S> {
    session: Option<S>,
    pub used_gpu: bool,
}

#[cfg(any(test, all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
impl<S> FallbackSession<S> {
    pub fn new(session: S, used_gpu: bool) -> Self {
        Self { session: Some(session), used_gpu }
    }

    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn into_inner(mut self) -> S {
        self.session.take().expect("session open")
    }

    /// Uruchamia `run`; jeśli sesja korzystała z GPU i zwróciła błąd, zwalnia ją przed otwarciem
    /// sesji CPU i ponawia przebieg jeden raz na procesorze.
    pub fn run_with_fallback<T, E: std::fmt::Display>(
        &mut self,
        label: &str,
        mut run: impl FnMut(&mut S) -> Result<T, E>,
        reopen_cpu: impl FnOnce() -> Result<S, E>,
    ) -> Result<T, E> {
        let Some(session) = self.session.as_mut() else {
            let cpu = reopen_cpu()?;
            self.used_gpu = false;
            self.session = Some(cpu);
            return run(self.session.as_mut().expect("cpu session open"));
        };
        match run(session) {
            Ok(out) => Ok(out),
            Err(e) if self.used_gpu => {
                eprintln!("asone: {label} – błąd wykonania na GPU ({e}), ponawiam na CPU");
                self.session = None;
                trim_heap();
                self.used_gpu = false;
                let cpu = reopen_cpu()?;
                self.session = Some(cpu);
                run(self.session.as_mut().expect("cpu session open"))
            }
            Err(e) => Err(e),
        }
    }
}

/// Próbuje otworzyć sesję z akceleracją GPU, a w razie błędu przechodzi na CPU.
#[cfg(any(test, all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
fn open_with_fallback<S, E: std::fmt::Display>(
    prefer_gpu: bool,
    gpu_available: bool,
    model: &Path,
    try_gpu: impl FnOnce() -> Result<S, E>,
    try_cpu: impl FnOnce() -> Result<S, E>,
) -> Result<(S, bool), E> {
    if prefer_gpu && gpu_available {
        match try_gpu() {
            Ok(session) => return Ok((session, true)),
            Err(e) => eprintln!("asone: akceleracja GPU niedostępna dla {} ({e}), powrót na CPU", model.display()),
        }
    }
    try_cpu().map(|s| (s, false))
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
pub(crate) type OrtSession = FallbackSession<ort::session::Session>;

/// Wspólne ustawienia sesji (CPU i GPU).
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn session_builder(
    env: &ort::environment::Environment,
    threads: usize,
    prepacking: bool,
) -> Result<ort::session::builder::SessionBuilder, String> {
    let e2 = |e: ort::Error<ort::session::builder::SessionBuilder>| e.to_string();
    // Oszczędzanie pamięci i zgodność z DirectML: tryb sekwencyjny, bez wzorca pamięci
    // oraz bez areny CPU (arena trzyma szczyt zużycia na zawsze).
    let mut builder = ort::session::Session::builder(env)
        .map_err(|e| e.to_string())?
        .with_intra_threads(threads)
        .map_err(e2)?
        .with_parallel_execution(false)
        .map_err(e2)?
        .with_memory_pattern(false)
        .map_err(e2)?;
    if !prepacking {
        builder = builder.with_prepacking(false).map_err(e2)?;
    }
    Ok(builder)
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn cpu_ep() -> ort::ep::ExecutionProviderDispatch {
    ort::ep::CPU::default().with_arena_allocator(false).build()
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn build_session_with_eps(
    builder: ort::session::builder::SessionBuilder,
    model: &Path,
    eps: &[ort::ep::ExecutionProviderDispatch],
) -> Result<ort::session::Session, String> {
    builder
        .with_execution_providers(eps)
        .map_err(|e| e.to_string())?
        .commit_from_file(model)
        .map_err(|e| e.to_string())
}

/// Sesja na GPU (z CPU dla węzłów, których GPU nie liczy): DirectML na Windows, CoreML na macOS.
#[cfg(all(feature = "ai", any(target_os = "windows", target_os = "macos")))]
fn build_gpu_session(
    env: &ort::environment::Environment,
    builder: ort::session::builder::SessionBuilder,
    model: &Path,
) -> Result<ort::session::Session, String> {
    let _ = env;
    #[cfg(target_os = "windows")]
    let gpu = ort::ep::DirectML::default().build().error_on_failure();
    #[cfg(target_os = "macos")]
    let gpu = ort::ep::CoreML::default().build().error_on_failure();
    build_session_with_eps(builder, model, &[gpu, cpu_ep()])
}

/// Sesja na GPU przez wtyczkę WebGPU (Linux).
#[cfg(all(feature = "ai", target_os = "linux"))]
fn build_gpu_session(
    env: &ort::environment::Environment,
    builder: ort::session::builder::SessionBuilder,
    model: &Path,
) -> Result<ort::session::Session, String> {
    crate::webgpu_ep::build_session(env, builder, model)
}

/// Android: bez akceleracji – [`gpu_available`] zwraca `false`, więc [`open_with_fallback`] tego nie woła.
#[cfg(all(feature = "ai", target_os = "android"))]
fn build_gpu_session(
    _env: &ort::environment::Environment,
    _builder: ort::session::builder::SessionBuilder,
    _model: &Path,
) -> Result<ort::session::Session, String> {
    Err("Android: brak akceleracji GPU".into())
}

/// Współdzielone środowisko ONNX Runtime (w `ort` dozwolone jest tylko jedno na cały proces).
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn ort_env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: std::sync::OnceLock<ort::environment::Environment> = std::sync::OnceLock::new();
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(env) = ENV.get() {
        return Ok(env);
    }
    // Telemetria wyłączona: zdjęcia i modele zostają na urządzeniu (paczki Microsoftu, np. ta z Androida, mają ją
    // domyślnie włączoną; w binarkach pyke jej nie ma).
    let env = ort_builder()?.with_name("asone").with_telemetry(false).build().map_err(|e| e.to_string())?;
    let _ = ENV.set(env);
    Ok(ENV.get().expect("ort env initialized"))
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn ort_builder() -> Result<ort::environment::EnvironmentBuilder, String> {
    Ok(ort::init())
}

/// Android: `libonnxruntime.so` z APK (obok `libasone_app.so`) wczytywana przy pierwszym użyciu modelu – brak
/// albo uszkodzona biblioteka to błąd modelu, nie zamknięcie aplikacji (`ort::init` by spanikował).
/// `ORT_DYLIB_PATH` – inna ścieżka (testy przez `adb shell`).
#[cfg(all(feature = "ai", target_os = "android"))]
fn ort_builder() -> Result<ort::environment::EnvironmentBuilder, String> {
    let path = std::env::var_os("ORT_DYLIB_PATH").filter(|p| !p.is_empty()).unwrap_or_else(|| "libonnxruntime.so".into());
    ort::init_from(&path).map_err(|e| format!("ONNX Runtime ({}): {e}", Path::new(&path).display()))
}

/// Otwiera sesję ONNX Runtime z opcjonalną akceleracją GPU (DirectML / CoreML / WebGPU) i automatycznym
/// powrotem na CPU, jeśli rejestracja lub kompilacja grafu dla GPU się nie powiedzie.
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
pub(crate) fn open_ort_session(model: &Path, prefer_gpu: bool, prepacking: bool) -> Result<OrtSession, String> {
    let env = ort_env()?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let (session, used_gpu) = open_with_fallback(
        prefer_gpu,
        gpu_available(),
        model,
        || build_gpu_session(env, session_builder(env, threads, prepacking)?, model),
        || build_session_with_eps(session_builder(env, threads, prepacking)?, model, &[cpu_ep()]),
    )?;
    #[cfg(test)]
    eprintln!("{}: {}", model.display(), if used_gpu { "GPU" } else { "CPU" });
    Ok(FallbackSession::new(session, used_gpu))
}

/// Testy na prawdziwych modelach: `ASONE_GPU=1` – z akceleracją GPU (na Linuksie z wtyczką
/// w `ASONE_WEBGPU_EP`), inaczej na CPU.
#[cfg(test)]
pub(crate) fn test_gpu() -> bool {
    std::env::var("ASONE_GPU").as_deref() == Ok("1")
}

/// Zdjęcie do testów na prawdziwych modelach: `ASONE_SAMPLE` (np. na telefonie przez `adb shell`), inaczej
/// przykład z repozytorium.
#[cfg(test)]
pub(crate) fn test_sample() -> PathBuf {
    std::env::var_os("ASONE_SAMPLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/sample/produkt-1.jpg"))
}

#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn run_rmbg(session: &mut ort::session::Session, input: &[f32], model: AiModel) -> Result<GrayImage, String> {
    let err = |e: ort::Error| e.to_string();
    let output_name = session
        .outputs()
        .last()
        .map(|o| o.name().to_string())
        .ok_or_else(|| t!("model bez wyjść").to_string())?;
    let tensor = ort::value::TensorRef::from_array_view(([1usize, 3, INPUT as usize, INPUT as usize], input)).map_err(err)?;
    let outputs = session.run(ort::inputs![tensor]).map_err(err)?;
    let (_, raw) = outputs[output_name.as_str()].try_extract_tensor::<f32>().map_err(err)?;
    Ok(postprocess(raw, model))
}

/// ONNX Runtime: sesja tworzona przy pierwszym użyciu i trzymana dla ostatniego pliku modelu oraz trybu GPU/CPU.
#[derive(Default)]
pub struct OnnxBackgroundRemover {
    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    session: std::sync::Mutex<Option<(PathBuf, bool, OrtSession)>>,
}

impl OnnxBackgroundRemover {
    /// Zwalnia sesję ONNX (wagi modelu i bufory) – kolejne użycie wczyta model od nowa.
    pub fn release(&self) {
        #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
        drop(self.session.lock().unwrap_or_else(|e| e.into_inner()).take());
        trim_heap();
    }
}

impl BackgroundRemover for OnnxBackgroundRemover {
    fn release(&self) {
        OnnxBackgroundRemover::release(self);
    }

    fn predict_mask(&self, model: AiModel, path: &Path, image: &RgbaImage, use_gpu: bool) -> Result<GrayImage, AiError> {
        if !AVAILABLE {
            let _ = (model, image, use_gpu);
            return Err(AiError::BackendUnavailable(
                "modele lokalne działają na Linux, Windows, macOS i Androidzie – tutaj wybierz RMBG-3.0 online (fal.ai) \
                 w Ustawienia › Preferencje › Usuwanie tła (AI)"
                    .into(),
            ));
        }
        if !model_available(model) {
            return Err(AiError::BackendUnavailable(t!("{model} nie działa na tym urządzeniu – wybierz RMBG-1.4", model = model.label())));
        }
        if !path.is_file() {
            let _ = use_gpu;
            return Err(AiError::ModelMissing(path.to_path_buf()));
        }
        #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
        {
            let prefer_gpu = use_gpu && gpu_available();
            let input = preprocess(image, model).map_err(AiError::Inference)?;
            let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
            let loaded = guard.as_ref().is_some_and(|(p, g, s)| p == path && *g == prefer_gpu && s.is_open());
            let on_gpu = loaded && guard.as_ref().is_some_and(|(_, _, s)| s.used_gpu);
            if !loaded && guard.take().is_some() {
                // Inny model albo zmiana trybu GPU/CPU: zwolnij go przed wczytaniem nowego (nie trzymaj dwóch naraz).
                trim_heap();
            }
            check_memory(model, loaded, on_gpu)?;
            if !loaded {
                let ort = open_ort_session(path, prefer_gpu, false).map_err(AiError::Inference)?;
                *guard = Some((path.to_path_buf(), prefer_gpu, ort));
            }
            let Some((_, _, ort)) = guard.as_mut() else { unreachable!() };
            let res = ort.run_with_fallback(
                "RMBG",
                |session| run_rmbg(session, &input, model).map_err(AiError::Inference),
                || {
                    // Sesja GPU już zwolniona: CPU wczyta wagi od nowa i potrzebuje pełnej pamięci przebiegu.
                    check_memory(model, false, false)?;
                    open_ort_session(path, false, false).map(|s| s.into_inner()).map_err(AiError::Inference)
                },
            );
            if res.is_err() && !ort.is_open() {
                *guard = None;
            }
            trim_heap();
            res
        }
        #[cfg(not(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android"))))]
        unreachable!()
    }
}

pub struct AiJob {
    pub id: DocId,
    /// Pomniejszona kopia źródła (≤1024 px).
    pub image: Arc<RgbaImage>,
    /// Rozdzielczość maski docelowej (= rozmiar tekstury źródłowej).
    pub full_size: [u32; 2],
    pub model: AiModel,
    pub path: PathBuf,
    /// Czy próbować akceleracji GPU (DirectML / CoreML / WebGPU) z powrotem na CPU.
    pub use_gpu: bool,
    /// Oryginał – model online dostaje zdjęcie w wyższej rozdzielczości niż `image`.
    pub source: ImageSource,
    /// Klucz fal.ai (model online).
    pub fal_key: String,
}

pub enum AiResult {
    Done { id: DocId, mask: Vec<u8> },
    Failed { id: DocId, error: String },
}

pub struct AiWorker {
    tasks: Tasks,
    remover: Arc<dyn BackgroundRemover>,
    tx: Sender<AiResult>,
    pub rx: Receiver<AiResult>,
    ctx: egui::Context,
    /// Zadania wysłane, a jeszcze nieodebrane przez UI.
    pending: usize,
    /// Od kiedy nic nie liczymy (model zwalniany po [`IDLE_RELEASE`]).
    idle_since: Option<std::time::Instant>,
    loaded: bool,
}

/// Po takim czasie bezczynności model jest zwalniany z pamięci.
pub const IDLE_RELEASE: std::time::Duration = std::time::Duration::from_secs(120);

impl AiWorker {
    pub fn new(remover: Arc<dyn BackgroundRemover>, ctx: egui::Context) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        // Jeden wątek: model AI zajmuje dużo pamięci, zadania idą po kolei.
        Self { tasks: Tasks::new("ai", 1), remover, tx, rx, ctx, pending: 0, idle_since: None, loaded: false }
    }

    /// Wynik odebrany przez UI (do liczenia bezczynności).
    pub fn job_finished(&mut self) {
        self.pending = self.pending.saturating_sub(1);
    }

    /// Zleca natychmiastowe zwolnienie wczytanej sesji (np. po wyłączeniu GPU albo zmianie modelu w Preferencjach).
    pub fn release_now(&mut self) {
        if !self.loaded {
            return;
        }
        let remover = self.remover.clone();
        self.tasks.spawn(move || remover.release());
        self.loaded = false;
        self.idle_since = None;
    }

    /// Wołane co klatkę: po [`IDLE_RELEASE`] bez zadań zwalnia model (RMBG-2.0 trzyma ok. 1,7 GB).
    pub fn release_when_idle(&mut self) {
        if !self.loaded || self.pending > 0 {
            self.idle_since = None;
            return;
        }
        let since = *self.idle_since.get_or_insert_with(std::time::Instant::now);
        let idle = since.elapsed();
        if idle >= IDLE_RELEASE {
            let remover = self.remover.clone();
            self.tasks.spawn(move || remover.release());
            self.loaded = false;
            self.idle_since = None;
        } else {
            self.ctx.request_repaint_after(IDLE_RELEASE - idle);
        }
    }

    pub fn submit(&mut self, job: AiJob) {
        self.pending += 1;
        if !job.model.is_online() {
            self.loaded = true;
        }
        // Przeglądarka: fal.ai przez `fetch` – asynchronicznie, bez blokowania strony.
        #[cfg(target_arch = "wasm32")]
        if job.model.is_online() {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            wasm_bindgen_futures::spawn_local(async move {
                let result = async {
                    let full = job.source.decode().ok();
                    let image = full.as_ref().unwrap_or(job.image.as_ref());
                    let small = crate::fal::remove_background_async(image, &job.fal_key).await.map_err(AiError::Online)?;
                    let (w, h) = small.dimensions();
                    resize_gray(small.as_raw(), [w, h], job.full_size).map_err(AiError::Inference)
                }
                .await;
                let msg = match result {
                    Ok(mask) => AiResult::Done { id: job.id, mask },
                    Err(e) => AiResult::Failed { id: job.id, error: e.to_string() },
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
            return;
        }
        self.idle_since = None;
        let (remover, tx, ctx) = (self.remover.clone(), self.tx.clone(), self.ctx.clone());
        self.tasks.spawn(move || {
            let result = match run_job(remover.as_ref(), &job) {
                Ok(mask) => AiResult::Done { id: job.id, mask },
                Err(e) => AiResult::Failed { id: job.id, error: e.to_string() },
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
}

fn run_job(remover: &dyn BackgroundRemover, job: &AiJob) -> Result<Vec<u8>, AiError> {
    let small = if job.model.is_online() {
        predict_online(job)?
    } else {
        remover.predict_mask(job.model, &job.path, &job.image, job.use_gpu)?
    };
    let (w, h) = small.dimensions();
    resize_gray(small.as_raw(), [w, h], job.full_size).map_err(AiError::Inference)
}

/// RMBG-3.0 przez fal.ai: oryginał (albo, gdy się nie wczyta, pomniejszona kopia).
/// W przeglądarce obsługuje to [`AiWorker::submit`] (asynchronicznie).
fn predict_online(job: &AiJob) -> Result<GrayImage, AiError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let full = job.source.decode().ok();
        let image = full.as_ref().unwrap_or(job.image.as_ref());
        crate::fal::remove_background(image, &job.fal_key).map_err(AiError::Online)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = job;
        Err(AiError::BackendUnavailable(t!("w przeglądarce zadanie online idzie osobną ścieżką").into()))
    }
}

// --- Pobieranie modelu ---------------------------------------------------------------------

pub enum DownloadMsg {
    Progress { done: u64, total: Option<u64> },
    Done(PathBuf),
    Failed(String),
}

/// Pobiera model do `dest` (przez plik `.part`). Token Hugging Face idzie tylko do modelu, który go wymaga
/// (RMBG-2.0) – publiczne pliki (RMBG-1.4, LaMa) pobierane są bez niego. Gdy oryginał nie odda pliku, po cichu
/// próbuje zapasowego serwera ([`crate::mirror`]); błąd, jeśli się pojawi, jest zawsze błędem oryginału.
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
pub fn download_model(model: crate::settings::ModelFile, dest: PathBuf, token: String, ctx: egui::Context) -> Receiver<DownloadMsg> {
    let (tx, rx) = crossbeam_channel::unbounded();
    crate::platform::spawn_detached("download", move || {
        let send = |m: DownloadMsg| {
            let _ = tx.send(m);
            ctx.request_repaint();
        };
        crate::mirror::remove_stale_parts(&dest);
        let result = fetch_model(model, model.download_url(), &dest, &token, &send);
        crate::mirror::remove_stale_parts(&dest);
        match result {
            Ok(()) => send(DownloadMsg::Done(dest)),
            Err(e) => send(DownloadMsg::Failed(e)),
        }
    });
    rx
}

/// Pobranie modelu z `url`, a po błędzie oryginału (nie zapisu na dysk) – z zapasowego serwera, tylko z właściwą
/// sumą SHA-256.
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn fetch_model(
    model: crate::settings::ModelFile,
    url: &str,
    dest: &Path,
    token: &str,
    send: &dyn Fn(DownloadMsg),
) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let part = crate::mirror::part_path(dest);
    let finish = || {
        let saved = std::fs::rename(&part, dest);
        if saved.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        saved.map_err(|e| t!("Zapis: {e}", e = e))
    };
    let token = token.trim();
    let auth = (model.needs_token() && !token.is_empty()).then(|| format!("Bearer {token}"));
    let err = match fetch(url, auth.as_deref(), &part, send) {
        Ok(_) => return finish(),
        Err(e) => e,
    };
    let _ = std::fs::remove_file(&part);
    if !matches!(err, FetchError::Local(_)) && let Some((mirror_url, sum)) = crate::mirror::source(model.file_name()) {
        send(DownloadMsg::Progress { done: 0, total: None });
        match fetch(&mirror_url, None, &part, send) {
            Ok(got) if got == sum => return finish(),
            _ => {
                let _ = std::fs::remove_file(&part);
            }
        }
    }
    Err(match err {
        FetchError::Http(ureq::Error::StatusCode(401)) => t!("Hugging Face: 401 – brak lub błędny token (klucz API)").to_string(),
        FetchError::Http(ureq::Error::StatusCode(403)) => t!(
            "Hugging Face: 403 – zaakceptuj licencję modelu na {url} (zalogowany tym samym kontem co token)",
            url = model.page_url()
        ),
        FetchError::Http(other) => t!("Pobieranie: {other}", other = other),
        FetchError::Stream(msg) | FetchError::Local(msg) => msg,
    })
}

/// Błąd pobierania: odpowiedź serwera, przerwany transfer (oba – powód, by spróbować kopii) albo zapis na dysk.
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
enum FetchError {
    Http(ureq::Error),
    Stream(String),
    Local(String),
}

/// Pobiera `url` do `part` z paskiem postępu; zwraca SHA-256 pobranego pliku.
#[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn fetch(url: &str, auth: Option<&str>, part: &Path, send: &dyn Fn(DownloadMsg)) -> Result<String, FetchError> {
    use sha2::Digest;
    use std::io::{Read, Write};
    let mut req = ureq::get(url);
    if let Some(auth) = auth {
        req = req.header("Authorization", auth);
    }
    let resp = req.call().map_err(FetchError::Http)?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let mut reader = resp.into_body().into_reader();
    let mut file = crate::mirror::create_part(part).map_err(|e| FetchError::Local(format!("{}: {e}", part.display())))?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut last = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| FetchError::Stream(t!("Pobieranie: {e}", e = e)))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| FetchError::Local(t!("Zapis: {e}", e = e)))?;
        done += n as u64;
        if done - last > 2 * 1024 * 1024 {
            last = done;
            send(DownloadMsg::Progress { done, total });
        }
    }
    file.flush().map_err(|e| FetchError::Local(t!("Zapis: {e}", e = e)))?;
    if total.is_some_and(|t| t != done) {
        return Err(FetchError::Stream(t!("Pobieranie przerwane (niepełny plik)").into()));
    }
    Ok(crate::mirror::hex_digest(hasher))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brak_pliku_modelu() {
        let r = OnnxBackgroundRemover::default();
        let img = RgbaImage::new(4, 4);
        let e = r.predict_mask(AiModel::Rmbg14, Path::new("/nie/istnieje.onnx"), &img, false);
        if AVAILABLE {
            assert!(matches!(e, Err(AiError::ModelMissing(_))));
        } else {
            assert!(matches!(e, Err(AiError::BackendUnavailable(_))));
        }
    }

    /// Zapasowy serwer: RMBG-1.4 przy niedostępnym oryginale z kopii (ok. 176 MB); RMBG-2.0 bez tokenu (401)
    /// też z kopii (ok. 1 GB – uruchamiać z TMPDIR na dysku). `ASONE_MODEL_MIRROR=<adres> <plik testów> --ignored kopia_rmbg_na_zywo`.
    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    #[test]
    #[ignore = "pobiera model z zapasowego serwera (ASONE_MODEL_MIRROR)"]
    fn kopia_rmbg_na_zywo() {
        use crate::settings::ModelFile;
        let dir = std::env::temp_dir().join(format!("asone-kopia-rmbg-{}", std::process::id()));
        let dest = dir.join("rmbg-1.4.onnx");
        let model = ModelFile::Rmbg(AiModel::Rmbg14);
        fetch_model(model, "http://127.0.0.1:9/brak.onnx", &dest, "", &|_| {}).unwrap();
        let (_, sum) = crate::mirror::source(model.file_name()).unwrap();
        assert_eq!(crate::mirror::sha256_hex(&std::fs::read(&dest).unwrap()), sum);
        // RMBG-2.0 bez tokenu: Hugging Face odpowiada 401, plik (ok. 1 GB) przychodzi z kopii.
        let model = ModelFile::Rmbg(AiModel::Rmbg20);
        let dest = dir.join("rmbg-2.0.onnx");
        fetch_model(model, model.download_url(), &dest, "", &|_| {}).unwrap();
        // Sumę sprawdza już `fetch_model` (bez zgodnej plik nie trafia na miejsce) – bez wczytywania 1 GB do pamięci.
        assert!(dest.is_file());
        assert!(std::fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn modele_dostepne_na_platformie() {
        // Online wszędzie; lokalne tam, gdzie jest ONNX Runtime; RMBG-2.0 (≈ 8 GB RAM) nie na telefonie.
        assert!(model_available(AiModel::Rmbg30Fal));
        assert_eq!(model_available(AiModel::Rmbg14), AVAILABLE);
        assert_eq!(model_available(AiModel::Rmbg20), AVAILABLE && !cfg!(target_os = "android"));
    }

    #[test]
    fn otwieranie_sesji_z_fallbackiem_na_cpu() {
        let model = Path::new("model.onnx");
        // Wyłączone GPU → od razu CPU, nawet gdy platforma ma GPU.
        let (s, gpu) = open_with_fallback(false, true, model, || -> Result<&str, &str> { panic!("nie wołać GPU") }, || Ok("cpu")).unwrap();
        assert_eq!((s, gpu), ("cpu", false));

        // Platforma bez GPU EP (np. Linux) → od razu CPU mimo włączonego przełącznika.
        let (s, gpu) = open_with_fallback(true, false, model, || -> Result<&str, &str> { panic!("nie wołać GPU") }, || Ok("cpu")).unwrap();
        assert_eq!((s, gpu), ("cpu", false));

        // Dostępne i sprawne GPU → używa GPU.
        let (s, gpu) = open_with_fallback(true, true, model, || -> Result<&str, &str> { Ok("gpu") }, || panic!("nie wołać CPU")).unwrap();
        assert_eq!((s, gpu), ("gpu", true));

        // Błąd inicjalizacji GPU → automatyczny powrót na CPU.
        let (s, gpu) = open_with_fallback(true, true, model, || Err("brak DX12"), || Ok("cpu")).unwrap();
        assert_eq!((s, gpu), ("cpu", false));
    }

    #[test]
    fn przebieg_z_fallbackiem_zwalnia_gpu_przed_cpu() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let gpu_alive = AtomicBool::new(true);
        struct Guard<'a>(&'a AtomicBool, bool);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if self.1 {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
        }

        // Sesja GPU zawodzi przy `run` → zwalnia sesję GPU zanim otworzy CPU, ponawia i przechodzi.
        let mut s = FallbackSession::new(Guard(&gpu_alive, true), true);
        let out = s
            .run_with_fallback(
                "test",
                |g| if g.1 { Err("błąd sterownika GPU") } else { Ok(42) },
                || {
                    assert!(!gpu_alive.load(Ordering::SeqCst), "sesja GPU musi być zwolniona przed alokacją CPU");
                    Ok(Guard(&gpu_alive, false))
                },
            )
            .unwrap();
        assert_eq!(out, 42);
        assert!(s.is_open());
        assert!(!s.used_gpu, "kolejne przebiegi zostają na CPU");

        // Błąd na samym CPU nie ponawia bez sensu przebiegu.
        let mut cpu_only = FallbackSession::new(7u32, false);
        let err = cpu_only.run_with_fallback::<(), _>(
            "test",
            |_| Err("uszkodzony model"),
            || panic!("nie otwierać ponownie przy błędzie CPU"),
        );
        assert_eq!(err, Err("uszkodzony model"));
        assert_eq!(cpu_only.into_inner(), 7);

        // Błąd GPU, a na sesję CPU brak pamięci → kontrolowany błąd, sesja zamknięta (nic nie zostaje w pamięci).
        let mut s = FallbackSession::new(1u32, true);
        let err = s.run_with_fallback::<(), _>("test", |_| Err("błąd sterownika GPU"), || Err("za mało pamięci"));
        assert_eq!(err, Err("za mało pamięci"));
        assert!(!s.is_open());
        assert!(!s.used_gpu);
    }

    #[cfg(all(feature = "ai", any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
    #[test]
    fn wspoldzielone_srodowisko_ort() {
        let a = ort_env().unwrap();
        let b = ort_env().unwrap();
        assert!(std::ptr::eq(a, b));
        // Kolejne próby otwarcia sesji współdzielą jedno środowisko procesu (bez błędu ponownego ort::init).
        let e1 = open_ort_session(Path::new("/nie/istnieje-1.onnx"), true, false).err().unwrap();
        let e2 = open_ort_session(Path::new("/nie/istnieje-2.onnx"), false, true).err().unwrap();
        assert!(!e1.contains("only one environment"), "{e1}");
        assert!(!e2.contains("only one environment"), "{e2}");
    }

    #[test]
    fn przygotowanie_wejscia() {
        let img = RgbaImage::from_pixel(10, 20, image::Rgba([255, 0, 128, 255]));
        let v = preprocess(&img, AiModel::Rmbg14).unwrap();
        assert_eq!(v.len(), 3 * 1024 * 1024);
        assert!((v[0] - 0.5).abs() < 1e-3); // R = 1.0 − 0.5
        assert!((v[1024 * 1024] + 0.5).abs() < 1e-3); // G = 0 − 0.5
        let v = preprocess(&img, AiModel::Rmbg20).unwrap();
        assert!((v[0] - (1.0 - 0.485) / 0.229).abs() < 1e-3);
    }

    /// Prawdziwy model na przykładowym zdjęciu (kubek na jasnym tle).
    /// `cargo test -p asone rmbg14 -- --ignored` (plik w katalogu danych AsOne albo w ASONE_RMBG14).
    #[test]
    #[ignore = "wymaga pliku modelu RMBG-1.4"]
    fn rmbg14_na_przykladowym_zdjeciu() {
        let path = std::env::var("ASONE_RMBG14")
            .map(PathBuf::from)
            .unwrap_or_else(|_| crate::settings::default_models_dir().join(AiModel::Rmbg14.file_name()));
        assert!(path.is_file(), "brak modelu: {}", path.display());
        let sample = test_sample();
        let img = asone_core::imageio::decode_path(&sample).unwrap();
        let t = std::time::Instant::now();
        let mask = OnnxBackgroundRemover::default().predict_mask(AiModel::Rmbg14, &path, &img, test_gpu()).unwrap();
        eprintln!("RMBG-1.4: {:?}", t.elapsed());
        if let Ok(out) = std::env::var("ASONE_MASK_OUT") {
            mask.save(out).unwrap();
        }
        assert_eq!(mask.dimensions(), (INPUT, INPUT));
        let at = |fx: f32, fy: f32| mask.get_pixel((fx * 1023.0) as u32, (fy * 1023.0) as u32)[0];
        // Korpus kubka (środek zdjęcia) = obiekt, rogi = tło.
        assert!(at(0.5, 0.5) > 200, "środek {}", at(0.5, 0.5));
        assert!(at(0.03, 0.03) < 40 && at(0.97, 0.97) < 40, "rogi {} {}", at(0.03, 0.03), at(0.97, 0.97));
    }

    /// Pomiar pamięci (na hoście): `ASONE_RMBG_MODEL=…/rmbg-2.0.onnx ASONE_RMBG_KIND=20 <test> --ignored rmbg_pamiec --nocapture`.
    #[test]
    #[ignore]
    fn rmbg_pamiec() {
        fn status(key: &str) -> String {
            std::fs::read_to_string("/proc/self/status")
                .unwrap_or_default()
                .lines()
                .find(|l| l.starts_with(key))
                .unwrap_or("")
                .to_string()
        }
        let path = PathBuf::from(std::env::var("ASONE_RMBG_MODEL").expect("ASONE_RMBG_MODEL"));
        let model = if std::env::var("ASONE_RMBG_KIND").as_deref() == Ok("20") { AiModel::Rmbg20 } else { AiModel::Rmbg14 };
        let sample = test_sample();
        let img = asone_core::imageio::decode_path(&sample).unwrap();
        let remover = OnnxBackgroundRemover::default();
        for i in 0..3 {
            let t = std::time::Instant::now();
            remover.predict_mask(model, &path, &img, test_gpu()).unwrap();
            eprintln!("{model:?} przebieg {i}: {:?} · {} · {}", t.elapsed(), status("VmRSS"), status("VmHWM"));
        }
        remover.release();
        eprintln!("po zwolnieniu sesji: {}", status("VmRSS"));
    }

    #[test]
    fn maska_z_wyjscia() {
        // RMBG-1.4: rozciągnięcie min–max.
        let m = postprocess(&[0.25, 0.25, 0.75, 0.5], AiModel::Rmbg14);
        assert_eq!(m.dimensions(), (2, 2));
        assert_eq!(m.as_raw(), &vec![0, 0, 255, 128]);
        // Logity → sigmoid.
        let m = postprocess(&[-10.0, 10.0, 0.0, 0.0], AiModel::Rmbg20);
        assert_eq!(m.as_raw()[..2], [0, 255]);
        assert_eq!(m.as_raw()[2], 128);
    }
}
