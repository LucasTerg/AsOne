//! # AsOne – edytor zdjęć produktowych do internetu
//!
//! Aplikacja okienkowa (`eframe` + `wgpu` + `egui_dock`) na desktop (Linux, BSD, Windows, macOS),
//! Androida i przeglądarkę (wasm). Logika bez GUI – nazwy, kompozycja, JPEG – jest w `asone-core`,
//! z którego korzysta też `asone-cli` (CLI + serwer MCP).

// Najpierw: makro `t!` (tłumaczenia) dostępne w pozostałych modułach.
#[macro_use]
pub mod i18n;
pub mod addon_store;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod addons;
pub mod ai;
#[cfg(target_os = "android")]
pub mod android;
pub mod app;
/// Mostek na stałe: AsOne bez okna (`--mostek`) odbiera zdjęcia z dodatku przeglądarki przy zamkniętym oknie.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod bridge;
pub mod canvas;
pub mod document;
pub mod export;
pub mod fal;
pub mod history;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod instance;
pub mod lama;
pub mod loader;
/// Zapasowy serwer modeli AI (adres z czasu budowania, pliki sprawdzane SHA-256).
#[cfg(not(target_arch = "wasm32"))]
pub mod mirror;
/// Węzły grafu ONNX bez wczytywania wag (wtyczka WebGPU na Linuksie).
#[cfg(any(test, all(feature = "ai", target_os = "linux")))]
pub mod onnx_graph;
pub mod platform;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod plugins;
pub mod prefs;
pub mod renderer;
#[cfg(not(target_arch = "wasm32"))]
pub mod replicate;
pub mod settings;
pub mod tabs;
pub mod theme;
pub mod titlebar;
#[cfg(not(target_arch = "wasm32"))]
pub mod update;
pub mod waifu2x;
#[cfg(target_arch = "wasm32")]
pub mod web;
/// Linux: akceleracja GPU modeli ONNX przez wtyczkę WebGPU ONNX Runtime.
#[cfg(all(feature = "ai", target_os = "linux"))]
pub mod webgpu_ep;

pub const APP_TITLE: &str = "AsOne – zdjęcia produktowe do internetu";
/// Identyfikator aplikacji (desktop, Flatpak, AppStream).
pub const APP_ID: &str = "io.github.lucasterg.AsOne";

/// Opcje okna natywnego (desktop i Android).
#[cfg(not(target_arch = "wasm32"))]
pub fn native_options() -> eframe::NativeOptions {
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            // = nazwa pliku .desktop (Wayland dopasowuje po niej ikonę w doku/pasku zadań).
            .with_app_id(APP_ID)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true)
            // Własny pasek tytułu (Linux/BSD/Windows); macOS – systemowy.
            // Preferencje › Interfejs › Systemowy pasek tytułu przywraca dekoracje.
            .with_decorations(cfg!(any(target_os = "macos", target_os = "android"))),
        wgpu_options: renderer::wgpu_configuration(),
        ..Default::default()
    };
    // Linux/BSD pod Waylandem: okno przez XWayland (X11), bo winit 0.30 nie obsługuje na Waylandzie
    // upuszczania plików z menedżera plików. `ASONE_WAYLAND=1` – czysty Wayland (bez przeciągania).
    #[cfg(all(unix, not(any(target_os = "android", target_os = "macos"))))]
    {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        if set("WAYLAND_DISPLAY") && set("DISPLAY") && !set("ASONE_WAYLAND") {
            options.event_loop_builder = Some(Box::new(|builder| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                builder.with_x11();
            }));
        }
    }
    options
}

/// Argumenty uruchomienia desktop/Android: pliki do otwarcia i opcjonalna nazwa produktu (`--name`).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub paths: Vec<std::path::PathBuf>,
    pub name: Option<String>,
}

/// Parsuje argumenty wiersza poleceń: `--name <nazwa>` / `-n <nazwa>` / `--name=<nazwa>` oraz `--`.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut out = LaunchArgs::default();
    let mut iter = args.into_iter().map(Into::into);
    let mut stop_flags = false;
    let mut set_name = |raw: &str| {
        let clean = app::normalize_clipboard_name(raw);
        if !clean.is_empty() {
            out.name = Some(clean);
        }
    };
    while let Some(arg) = iter.next() {
        if !stop_flags {
            if arg == "--" {
                stop_flags = true;
                continue;
            }
            if arg == "--name" || arg == "-n" {
                if let Some(val) = iter.next() {
                    set_name(&val.to_string_lossy());
                }
                continue;
            }
            if let Some(s) = arg.to_str()
                && let Some(val) = s.strip_prefix("--name=")
            {
                set_name(val);
                continue;
            }
        }
        out.paths.push(std::path::PathBuf::from(arg));
    }
    out
}

/// Uruchamia aplikację natywną; `launch` przekazuje pliki do otwarcia i opcjonalną nazwę produktu.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_native(options: eframe::NativeOptions, launch: LaunchArgs) -> eframe::Result {
    eframe::run_native("asone", options, Box::new(|cc| Ok(Box::new(app::AsOneApp::new(cc).with_launch(launch)))))
}

/// Aktywność Androida (do odczytu marginesów pasków systemowych przez JNI).
#[cfg(target_os = "android")]
pub static ANDROID_APP: std::sync::OnceLock<winit::platform::android::activity::AndroidApp> = std::sync::OnceLock::new();

/// Punkt wejścia Androida (`cargo apk` / `xbuild` budują bibliotekę `cdylib`).
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(android_app: winit::platform::android::activity::AndroidApp) {
    let _ = ANDROID_APP.set(android_app.clone());
    let mut options = native_options();
    // eframe nie zna katalogu danych na Androidzie – bez tego ustawienia (motyw, klucze API…)
    // ginęłyby po zamknięciu aplikacji. Plik w prywatnym katalogu aplikacji.
    options.persistence_path = android_app.internal_data_path().map(|dir| dir.join("app.ron"));
    options.android_app = Some(android_app);
    if let Err(e) = run_native(options, LaunchArgs::default()) {
        eprintln!("asone: {e}");
    }
}

/// Uruchamia aplikację w przeglądarce na `<canvas id="asone_canvas">`.
#[cfg(target_arch = "wasm32")]
pub fn start_web() {
    web::start();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::path::PathBuf;

    use super::{LaunchArgs, parse_launch_args};

    #[test]
    fn argumenty_uruchomienia_i_nazwa() {
        assert_eq!(
            parse_launch_args(["/a.jpg", "/b.png"]),
            LaunchArgs { paths: vec![PathBuf::from("/a.jpg"), PathBuf::from("/b.png")], name: None }
        );
        assert_eq!(
            parse_launch_args(["--name", "  Kubek\nASONE  ", "/a.jpg"]),
            LaunchArgs { paths: vec![PathBuf::from("/a.jpg")], name: Some("Kubek ASONE".into()) }
        );
        assert_eq!(
            parse_launch_args(["-n", "Produkt", "/a.jpg"]),
            LaunchArgs { paths: vec![PathBuf::from("/a.jpg")], name: Some("Produkt".into()) }
        );
        assert_eq!(
            parse_launch_args(["--name=Pralka-Samsung", "/a.jpg"]),
            LaunchArgs { paths: vec![PathBuf::from("/a.jpg")], name: Some("Pralka-Samsung".into()) }
        );
        // Pusta nazwa ani brakująca wartość na końcu nie ustawiają nazwy; wygrywa ostatnia niepusta.
        assert_eq!(
            parse_launch_args(["--name", "Pierwsza", "--name", "   ", "--name", "Druga", "--name"]),
            LaunchArgs { paths: Vec::new(), name: Some("Druga".into()) }
        );
        // Po `--` nawet `--name` lub `-1.jpg` są traktowane jako nazwy plików.
        assert_eq!(
            parse_launch_args(["--", "--name", "-n", "-1.jpg"]),
            LaunchArgs { paths: vec![PathBuf::from("--name"), PathBuf::from("-n"), PathBuf::from("-1.jpg")], name: None }
        );
    }
}
