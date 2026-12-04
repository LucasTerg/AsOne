//! Linux: akceleracja GPU lokalnych modeli ONNX (RMBG, LaMa, waifu2x) przez wtyczkę WebGPU
//! ONNX Runtime – `libonnxruntime_providers_webgpu.so` z pakietu `onnxruntime-ep-webgpu`
//! (Microsoft, MIT; Dawn → Vulkan wbudowany, glibc ≥ 2.28).
//!
//! Sam program od wtyczki nie zależy: leży ona obok programu (tar.gz) albo w `../lib` (AppImage,
//! Flatpak) i jest ładowana dopiero przy pierwszej sesji na GPU. Gdy jej brak, nie da się jej
//! załadować albo nie ma karty z Vulkanem – modele liczą się na procesorze.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Nazwa pliku wtyczki (`packaging/linux/webgpu-ep.sh`).
pub const LIBRARY: &str = "libonnxruntime_providers_webgpu.so";
/// Nazwa dostawcy obliczeń (EP) zgłaszana przez wtyczkę.
const EP_NAME: &str = "WebGpuExecutionProvider";

/// Ścieżka wtyczki: `ASONE_WEBGPU_EP` (budowanie ze źródeł, testy), obok programu albo w `../lib`.
pub fn plugin_path() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        let dir = exe.as_deref().and_then(Path::parent);
        find_plugin(std::env::var_os("ASONE_WEBGPU_EP").map(PathBuf::from), dir)
    })
    .as_deref()
}

fn find_plugin(env: Option<PathBuf>, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = env.filter(|p| !p.as_os_str().is_empty()) {
        return p.is_file().then_some(p);
    }
    let dir = exe_dir?;
    [dir.join(LIBRARY), dir.join("../lib").join(LIBRARY)].into_iter().find(|p| p.is_file())
}

/// Rejestruje wtyczkę w środowisku ONNX Runtime – raz na proces (wynik zapamiętany).
fn register(env: &ort::environment::Environment) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            let path = plugin_path().ok_or_else(|| format!("brak wtyczki {LIBRARY}"))?;
            env.register_ep_library("webgpu", path).map_err(|e| format!("wtyczka {}: {e}", path.display()))
        })
        .clone()
}

/// Sesja na GPU (WebGPU) z CPU dla węzłów, których GPU nie liczy. `builder` – wspólne ustawienia sesji.
pub fn build_session(
    env: &ort::environment::Environment,
    builder: ort::session::builder::SessionBuilder,
    model: &Path,
) -> Result<ort::session::Session, String> {
    register(env)?;
    // Wtyczka przyjmuje jedno urządzenie; kartę wybiera Dawn (preferowana wydajniejsza).
    let device = env
        .devices()
        .find(|d| d.ep().is_ok_and(|name| name == EP_NAME))
        .ok_or_else(|| "WebGPU: brak karty graficznej z Vulkanem".to_string())?;
    let mut options = Vec::new();
    match crate::onnx_graph::webgpu_cpu_nodes(model) {
        Ok(names) if !names.is_empty() => options.push((format!("{EP_NAME}.forceCpuNodeNames"), names.join("\n"))),
        Ok(_) => {}
        // Bez listy model też ruszy – najwyżej przebieg na GPU się nie uda i wróci na CPU.
        Err(e) => eprintln!("asone: {} – {e}", model.display()),
    }
    let e2 = |e: ort::Error<ort::session::builder::SessionBuilder>| e.to_string();
    let cpu = ort::ep::CPU::default().with_arena_allocator(false).build();
    builder
        .with_devices([device], Some(&options))
        .map_err(e2)?
        .with_execution_providers([cpu])
        .map_err(e2)?
        .commit_from_file(model)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wtyczka_obok_programu_albo_w_lib() {
        let root = std::env::temp_dir().join(format!("asone-webgpu-ep-{}", std::process::id()));
        let bin = root.join("bin");
        let lib = root.join("lib");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&lib).unwrap();

        // Brak pliku – modele na CPU.
        assert_eq!(find_plugin(None, Some(&bin)), None);
        assert_eq!(find_plugin(None, None), None);

        // AppImage / Flatpak: usr/bin/asone + usr/lib/<wtyczka>.
        std::fs::write(lib.join(LIBRARY), b"").unwrap();
        assert_eq!(find_plugin(None, Some(&bin)), Some(bin.join("../lib").join(LIBRARY)));

        // tar.gz: obok programu – ma pierwszeństwo.
        std::fs::write(bin.join(LIBRARY), b"").unwrap();
        assert_eq!(find_plugin(None, Some(&bin)), Some(bin.join(LIBRARY)));

        // ASONE_WEBGPU_EP wskazuje plik wprost; nieistniejący = brak wtyczki (bez szukania dalej).
        let custom = root.join("inna.so");
        std::fs::write(&custom, b"").unwrap();
        assert_eq!(find_plugin(Some(custom.clone()), Some(&bin)), Some(custom));
        assert_eq!(find_plugin(Some(root.join("brak.so")), Some(&bin)), None);
        // Pusta zmienna – jakby jej nie było.
        assert_eq!(find_plugin(Some(PathBuf::new()), Some(&bin)), Some(bin.join(LIBRARY)));

        std::fs::remove_dir_all(root).unwrap();
    }
}
