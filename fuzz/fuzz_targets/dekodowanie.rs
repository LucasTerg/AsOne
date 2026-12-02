//! Dekodowanie dowolnych bajtów (JPEG, PNG, WebP, TIFF, BMP… – dekodery w Ruście): bez paniki
//! i bez rezerwowania ogromnej pamięci (limit 64 MB na obraz), wynik zgodny z deklarowanym rozmiarem.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(img) = asone_core::imageio::decode_bytes_limited(data, 64 << 20) {
        assert_eq!(img.as_raw().len(), img.width() as usize * img.height() as usize * 4);
    }
});
