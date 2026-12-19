//! Where Windows keeps an endpoint's effects, and what its keys and values mean.
//!
//! The FX property store is not the endpoint's property store: it sits in the registry beside it, under
//! `MMDevices\Audio\<flow>\<endpoint>\FxProperties`, one value per property, named `{fmtid},pid`.

/// The audio endpoints' key under the machine's software key.
const MMDEVICES_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio";

/// The effects' property set (`PKEY_FX_*`, `PKEY_CompositeFX_*`).
const FX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";

/// The processing modes' property set (`PKEY_SFX_*`, `PKEY_MFX_*`, `PKEY_EFX_*`).
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b}";

/// The property keys named, by set and id.
const NAMED: [(&str, u32, &str); 25] = [
    (FX, 0, "association"),
    (FX, 1, "pre-mix effect"),
    (FX, 2, "post-mix effect"),
    (FX, 3, "user interface"),
    (FX, 4, "friendly name"),
    (FX, 5, "stream effect"),
    (FX, 6, "mode effect"),
    (FX, 7, "endpoint effect"),
    (FX, 8, "keyword detector stream effect"),
    (FX, 9, "keyword detector mode effect"),
    (FX, 10, "keyword detector endpoint effect"),
    (FX, 11, "offload stream effect"),
    (FX, 12, "offload mode effect"),
    (FX, 13, "composite stream effect"),
    (FX, 14, "composite mode effect"),
    (FX, 15, "composite endpoint effect"),
    (FX, 16, "composite keyword detector stream effect"),
    (FX, 17, "composite keyword detector mode effect"),
    (FX, 18, "composite keyword detector endpoint effect"),
    (FX, 19, "composite offload stream effect"),
    (FX, 20, "composite offload mode effect"),
    (MODES, 5, "stream modes"),
    (MODES, 6, "mode modes"),
    (MODES, 7, "endpoint modes"),
    ("{b725f130-47ef-101a-a5f1-02608c9eebac}", 10, "name"),
];

/// Processing modes named in values: `AUDIO_SIGNALPROCESSINGMODE_DEFAULT` and `_RAW`.
const MODE_NAMES: [(&str, &str); 2] = [
    ("{c18e2f7e-933d-4965-b7d1-1eef228d2af3}", "default"),
    ("{9e90ea20-b493-4fd1-a1a8-7e1361a956cf}", "raw"),
];

/// The registry key of endpoint `id`'s FX properties under `HKEY_LOCAL_MACHINE`: `{0.0.1.00000000}.{guid}` is a
/// capture endpoint, `{0.0.0.00000000}.{guid}` a render one.
pub(crate) fn fx_key(id: &str) -> Option<String> {
    let (flow, guid) = id.split_once("}.")?;
    let flow = match flow.strip_prefix("{0.0.")?.split('.').next()? {
        "0" => "Render",
        "1" => "Capture",
        _ => return None,
    };
    let guid_ok = guid.starts_with('{') && guid.ends_with('}') && guid.chars().all(|c| c.is_ascii_hexdigit() || "{}-".contains(c));
    guid_ok.then(|| format!(r"{MMDEVICES_KEY}\{flow}\{guid}\FxProperties"))
}

/// What a value named `name` (`{fmtid},pid`) holds, or the name itself when it is not one of [NAMED].
pub(crate) fn property(name: &str) -> String {
    let named = name.split_once(',').and_then(|(set, pid)| {
        let pid: u32 = pid.trim().parse().ok()?;
        NAMED
            .iter()
            .find(|(s, p, _)| s.eq_ignore_ascii_case(set.trim()) && *p == pid)
            .map(|(_, _, what)| *what)
    });
    named.map_or_else(|| name.to_owned(), str::to_owned)
}

/// A value with the processing modes in it named: `{C18E2F7E-...}` becomes `{C18E2F7E-...} (default)`.
pub(crate) fn value(text: &str) -> String {
    MODE_NAMES.iter().fold(text.to_owned(), |text, (guid, name)| {
        let lower = text.to_ascii_lowercase();
        match lower.find(guid) {
            Some(at) => {
                let end = at + guid.len();
                format!("{} ({name}){}", text.get(..end).unwrap_or(&text), text.get(end..).unwrap_or(""))
            }
            None => text,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fx_key_follows_the_endpoint_id() {
        assert_eq!(
            fx_key("{0.0.1.00000000}.{f778e063-f311-4e3d-8067-d1af436d02b9}").as_deref(),
            Some(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{f778e063-f311-4e3d-8067-d1af436d02b9}\FxProperties")
        );
        assert!(fx_key("{0.0.0.00000000}.{f778e063-f311-4e3d-8067-d1af436d02b9}").is_some_and(|k| k.contains(r"\Render\")));
        assert_eq!(fx_key("fake:umc202hd"), None);
        assert_eq!(fx_key(r"{0.0.1.00000000}.{f778e063}\..\x"), None);
    }

    #[test]
    fn keys_and_modes_are_named() {
        assert_eq!(property("{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},5"), "stream effect");
        assert_eq!(property("{d3993a3f-99c2-4402-b5ec-a92a0367664b},6"), "mode modes");
        assert_eq!(property("{b725f130-47ef-101a-a5f1-02608c9eebac},10"), "name");
        assert_eq!(property("{9e6136e0-57ab-4949-b57a-3627be142855},100"), "{9e6136e0-57ab-4949-b57a-3627be142855},100");
        assert_eq!(value("{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}"), "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3} (default)");
        assert_eq!(value("Microsoft Audio Home Theater Effects"), "Microsoft Audio Home Theater Effects");
    }
}
