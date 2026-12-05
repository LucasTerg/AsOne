//! Zapasowy serwer modeli AI. Gdy oryginał (Hugging Face, unlimited.waifu2x.net) nie odda pliku, program po
//! cichu sięga po kopię – i przyjmuje ją tylko z sumą SHA-256 przypiętą niżej (taką jak oryginał), więc
//! podmieniony plik nie przejdzie. Gdy kopia też zawiedzie albo nie ma na niej pliku, użytkownik widzi zwykły
//! błąd oryginału.
//!
//! Adres kopii jest podawany przy budowaniu w zmiennej `ASONE_MODEL_MIRROR` (w wydaniach z GitHub Actions –
//! sekret repozytorium). Bez niej (kompilacje lokalne, forki, testy w PR) program pobiera tylko z oryginału.

use sha2::{Digest, Sha256};

/// Pliki na kopii (ścieżka względem adresu bazowego) i ich SHA-256 – takie same jak oryginały
/// (RMBG-1.4 i LaMa zgodne z sumami podawanymi przez Hugging Face).
const FILES: &[(&str, &str)] = &[
    ("rmbg-1.4.onnx", "8cafcf770b06757c4eaced21b1a88e57fd2b66de01b8045f35f01535ba742e0f"),
    ("rmbg-2.0.onnx", "5b486f08200f513f460da46dd701db5fbb47d79b4be4b708a19444bcd4e79958"),
    ("lama-fp32.onnx", "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6"),
    ("waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx", "ac5d366c5ca73c58c40a0ecd7199298521867c9d374a27d57a4bd67a241c4885"),
    ("waifu2x/waifu2x-swin_unet-photo-noise1_scale2x.onnx", "f8c818809730d47b5ffd41211071342f0f8985792c617188890cb46900644f95"),
    ("waifu2x/waifu2x-swin_unet-photo-noise2_scale4x.onnx", "40d09d32385ca3c8ed486b0e74bab5b2d7c3eaf7e1772404695731140d6d2672"),
];

/// Adres bazowy kopii z czasu budowania (w testach także ze zmiennej środowiskowej – testy na żywo).
fn base() -> Option<String> {
    #[cfg(test)]
    if let Ok(b) = std::env::var("ASONE_MODEL_MIRROR") {
        return Some(b);
    }
    option_env!("ASONE_MODEL_MIRROR").map(String::from)
}

/// Adres kopii pliku `rel` (np. `rmbg-1.4.onnx`, `waifu2x/…`) i oczekiwana suma SHA-256 – `None`, gdy kopii
/// nie ma albo nie ma na niej tego pliku.
pub fn source(rel: &str) -> Option<(String, &'static str)> {
    source_in(base().as_deref(), rel)
}

fn source_in(base: Option<&str>, rel: &str) -> Option<(String, &'static str)> {
    let base = base.map(|b| b.trim().trim_end_matches('/')).filter(|b| !b.is_empty())?;
    let &(name, sum) = FILES.iter().find(|(name, _)| *name == rel)?;
    Some((format!("{base}/{name}"), sum))
}

/// Czy po tym błędzie oryginału wolno sięgnąć po kopię. Pliki publiczne – zawsze. Model za bramką licencji
/// (`gated`: RMBG-2.0 – token i akceptacja licencji BRIA na Hugging Face) – tylko przy awarii serwisu (brak
/// połączenia, przekroczony czas, błąd serwera 5xx, 429), nigdy przy 401 / 403 / 404: kopia nie omija bramki.
pub fn may_fall_back(gated: bool, err: &ureq::Error) -> bool {
    !gated || !matches!(err, ureq::Error::StatusCode(code) if *code < 500 && *code != 429)
}

/// Suma SHA-256 szesnastkowo (małe litery), jak w [`FILES`].
pub fn hex_digest(hasher: Sha256) -> String {
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 bufora w pamięci.
pub fn sha256_hex(data: &[u8]) -> String {
    hex_digest(Sha256::new_with_prefix(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adres_kopii() {
        assert_eq!(source_in(None, "rmbg-1.4.onnx"), None);
        assert_eq!(source_in(Some(""), "rmbg-1.4.onnx"), None, "pusty sekret (fork, PR) = bez kopii");
        assert_eq!(source_in(Some("https://kopia.example/m"), "nieznany.onnx"), None);
        let (url, sum) = source_in(Some(" https://kopia.example/m/ "), "waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx").unwrap();
        assert_eq!(url, "https://kopia.example/m/waifu2x/waifu2x-swin_unet-art-noise1_scale2x.onnx");
        assert!(sum.starts_with("ac5d366c"));
    }

    #[test]
    fn sumy_i_nazwy_plikow() {
        for (i, (name, sum)) in FILES.iter().enumerate() {
            assert!(sum.len() == 64 && sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{name}");
            assert!(FILES[i + 1..].iter().all(|(other, _)| other != name), "powtórzony {name}");
        }
        // Nazwy takie, jakich szukają pobierające moduły.
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::AiModel::Rmbg14.file_name()));
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::AiModel::Rmbg20.file_name()));
        assert!(FILES.iter().any(|(n, _)| *n == crate::settings::LAMA_FILE));
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn kopia_nie_omija_bramki_licencji() {
        use ureq::Error::{ConnectionFailed, HostNotFound, StatusCode};
        // Model publiczny: każdy błąd oryginału (także przeniesiony plik – 404).
        for e in [StatusCode(404), StatusCode(401), StatusCode(503), ConnectionFailed] {
            assert!(may_fall_back(false, &e), "{e}");
        }
        // RMBG-2.0: tylko awaria serwisu.
        for e in [StatusCode(500), StatusCode(503), StatusCode(429), ConnectionFailed, HostNotFound] {
            assert!(may_fall_back(true, &e), "{e}");
        }
        for e in [StatusCode(401), StatusCode(403), StatusCode(404)] {
            assert!(!may_fall_back(true, &e), "{e}");
        }
    }
}
