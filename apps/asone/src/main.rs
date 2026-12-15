//! Binarka AsOne: desktop (Linux, BSD, Windows, macOS) albo wasm (budowana przez `trunk`).
//! Android używa `android_main` z biblioteki.

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    restore_library_path();
    // Mostek na stałe: odbiór zdjęć z dodatku przeglądarki bez okna (Preferencje › Dodatki przeglądarki).
    if std::env::args_os().nth(1).is_some_and(|arg| arg == asone_app::bridge::ARG) {
        if let Err(e) = asone_app::bridge::run() {
            eprintln!("asone: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let launch = asone_app::parse_launch_args(std::env::args_os().skip(1));
    // Jedno okno programu: gdy działające okno przejęło pliki/nazwę, nowe nie jest potrzebne.
    if asone_app::instance::forward(&launch) {
        return Ok(());
    }
    asone_app::run_native(asone_app::native_options(), launch)
}

/// AppImage: AppRun dopisuje do LD_LIBRARY_PATH katalog z dołączonymi bibliotekami X11. Loader
/// zapamiętuje ścieżki przy starcie procesu, więc biblioteki dalej się wczytują, a programy uruchamiane
/// przez AsOne (GIMP, przeglądarka, nowa wersja po aktualizacji) dostają pierwotną wartość.
#[cfg(not(target_arch = "wasm32"))]
fn restore_library_path() {
    let Some(orig) = std::env::var_os("ASONE_LD_ORIG") else { return };
    // SAFETY: na samym początku `main`, zanim powstaną inne wątki.
    unsafe {
        if orig == "__unset__" {
            std::env::remove_var("LD_LIBRARY_PATH");
        } else {
            std::env::set_var("LD_LIBRARY_PATH", orig);
        }
        std::env::remove_var("ASONE_LD_ORIG");
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    asone_app::start_web();
}

/// Zgodność ze starszym glibc (Ubuntu 22.04, Debian 12): gotowa biblioteka ONNX Runtime (ort, usuwanie
/// tła i retusz) jest skompilowana z nagłówkami glibc ≥ 2.38 i woła `__isoc23_strto*` – wersje
/// `strtol`/`strtoll`/`strtoull` z C23 (różnią się tylko przedrostkiem „0b”, którego ONNX Runtime
/// nie używa). Zamienniki przekazują wywołanie do zwykłych funkcji, więc program nie wymaga glibc 2.38.
#[cfg(all(feature = "ai", target_os = "linux", target_env = "gnu"))]
mod glibc_compat {
    use std::ffi::{c_char, c_int, c_long, c_longlong, c_ulonglong};

    unsafe extern "C" {
        fn strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_long;
        fn strtoll(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_longlong;
        fn strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_ulonglong;
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __isoc23_strtol(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_long {
        unsafe { strtol(s, end, base) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __isoc23_strtoll(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_longlong {
        unsafe { strtoll(s, end, base) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn __isoc23_strtoull(s: *const c_char, end: *mut *mut c_char, base: c_int) -> c_ulonglong {
        unsafe { strtoull(s, end, base) }
    }
}
