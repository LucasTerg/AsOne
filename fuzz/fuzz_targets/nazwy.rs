//! Nazwy plików z dowolnego tekstu i dowolnych opcji: bez paniki, a wynik zawsze bezpieczny
//! jako nazwa pliku (bez ukośników, znaków sterujących, „..” i pustego członu przed rozszerzeniem).
#![no_main]

use asone_core::naming::{Date, DateFormat, DatePosition, NamingOptions, Separator, build_filename_with};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() < 6 {
        return;
    }
    let (ctl, rest) = data.split_at(6);
    let text = String::from_utf8_lossy(rest);
    // Tekst dzielony na nazwę, prefiks i sufiks znakiem NUL (dowolne kombinacje).
    let mut parts = text.split('\0');
    let (name, prefix, suffix) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let date = match ctl[3] % 4 {
        0 => None,
        k => Some((
            Date::from_unix_days(i64::from(i16::from_le_bytes([ctl[4], ctl[5]])) * 7),
            [DateFormat::YmdDash, DateFormat::YmdCompact, DateFormat::DmyDash][usize::from(k - 1)],
            [DatePosition::Prefix, DatePosition::BeforeNumber, DatePosition::Suffix][usize::from(ctl[4] % 3)],
        )),
    };
    let opts = NamingOptions {
        separator: if ctl[0] & 1 == 0 { Separator::Dash } else { Separator::Underscore },
        lowercase: ctl[0] & 2 != 0,
        zero_pad: ctl[1] % 4,
        prefix: prefix.to_string(),
        suffix: suffix.to_string(),
        date,
    };
    let version = (ctl[2] % 3 == 0).then_some(ctl[2] / 3 % 9 + 2);
    let index = usize::from(ctl[5]);
    let out = build_filename_with(name, index, version, "jpg", &opts);
    assert!(out.ends_with(".jpg"), "{out:?}");
    assert!(!out.contains(['/', '\\', '\0']), "niebezpieczny znak: {out:?}");
    assert!(!out.chars().any(char::is_control), "znak sterujący: {out:?}");
    assert!(!out.starts_with('.'), "plik ukryty: {out:?}");
    assert!(out.len() > ".jpg".len(), "pusta nazwa: {out:?}");
});
