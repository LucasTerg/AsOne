//! # asone-core
//!
//! Rdzeń AsOne bez zależności od GUI – wspólny dla aplikacji okienkowej (desktop, Android, wasm),
//! `asone-cli` i serwera MCP:
//!
//! * [`naming`] – nazwy plików przyjazne dla URL (`Kubek ASONE Classic` → `Kubek-ASONE-Classic-1.jpg`),
//! * [`edits`] – niedestrukcyjne parametry (kadr, marginesy, tło, maska) i edycja maski,
//! * [`imageio`] – dekodowanie z orientacją EXIF, skalowanie Lanczos3 (`fast_image_resize`),
//! * [`compose`] – kompozycja wyniku na CPU (ta sama semantyka co shader GPU),
//! * [`jpeg`] – Progressive JPEG bez metadanych (MozJPEG albo `jpeg-encoder`),
//! * [`finish`] – limity „na sztywno” (3000×3600, 3 MB) i kompresja do rozmiaru,
//! * [`format`] – formaty wynikowe: JPEG oraz bezstratne z przezroczystością (PNG, WebP…),
//! * [`autocrop`] – kadr do obiektu na jasnym tle,
//! * [`archive`] – ZIP i PDF,
//! * [`batch`] – eksport wsadowy z ochroną oryginałów,
//! * [`plugin`] – zewnętrzne dodatki: opis `asone-addon.json`, paczka `.asone` i jej podpis (poza wasm).

pub mod archive;
pub mod autocrop;
pub mod batch;
pub mod compose;
pub mod edits;
pub mod finish;
pub mod format;
pub mod imageio;
pub mod jpeg;
pub mod metadata;
pub mod naming;
#[cfg(not(target_arch = "wasm32"))]
pub mod plugin;
pub mod rename;
