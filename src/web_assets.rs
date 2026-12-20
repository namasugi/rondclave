//! Precompressed static asset negotiation and conditional caching for native HTTP.
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

const BR_MANIFEST_JSON: &str = include_str!("../web/br/manifest.json");
const EMPTY_BODY: &[u8] = &[];

struct AssetInfo {
    etag: String,
    br: Option<&'static [u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub cache_control: &'static str,
    pub etag: Option<&'static str>,
    pub br: bool,
    pub representation_length: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Prepared<'a> {
    pub status: u16,
    pub body: &'a [u8],
    pub meta: Meta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Br,
    Identity,
    NotAcceptable,
}

pub fn prepare<'a>(
    url: &str,
    raw: &'a [u8],
    accept_encoding: &str,
    if_none_match: &str,
) -> Option<Prepared<'a>> {
    macro_rules! asset {
        ($name:literal, $cacheable:expr) => {{
            static INFO: OnceLock<AssetInfo> = OnceLock::new();
            let br = include_bytes!(concat!("../web/br/", $name, ".br"));
            let info = INFO.get_or_init(|| init_asset($name, raw, br));
            Some(evaluate(
                $cacheable,
                raw,
                info,
                accept_encoding,
                if_none_match,
            ))
        }};
    }
    match url {
        "/" | "/ui" | "/setup" | "/invite" => asset!("index.html", false),
        "/client.wasm" => asset!("client.wasm", true),
        "/locales/en.json" => asset!("locale-en.json", true),
        "/locales/ja.json" => asset!("locale-ja.json", true),
        "/locales/zh-Hans.json" => asset!("locale-zh-Hans.json", true),
        "/locales/zh-Hant.json" => asset!("locale-zh-Hant.json", true),
        "/locales/es.json" => asset!("locale-es.json", true),
        "/locales/pt-BR.json" => asset!("locale-pt-BR.json", true),
        "/app.js" => asset!("app.js", false),
        "/access.js" => asset!("access.js", false),
        "/markdown.js" => asset!("markdown.js", false),
        "/emoji.js" => asset!("emoji.js", false),
        "/theme.js" => asset!("theme.js", false),
        "/style.css" => asset!("style.css", false),
        "/media.css" => asset!("media.css", false),
        "/select.css" => asset!("select.css", false),
        "/ink-icons.svg" => asset!("ink-icons.svg", false),
        "/logo.svg" => asset!("logo.svg", false),
        "/emoji-search-18.v2.json" => asset!("emoji-search-18.v2.json", false),
        _ => None,
    }
}

fn manifest() -> &'static serde_json::Map<String, serde_json::Value> {
    static MANIFEST: OnceLock<serde_json::Map<String, serde_json::Value>> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        serde_json::from_str::<serde_json::Value>(BR_MANIFEST_JSON)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    })
}

fn init_asset(name: &str, raw: &[u8], br_bytes: &'static [u8]) -> AssetInfo {
    let sha256 = rondclave::hex(&Sha256::digest(raw));
    let expected = manifest().get(name).and_then(|v| v.as_str());
    let br = (!br_bytes.is_empty() && expected == Some(sha256.as_str())).then_some(br_bytes);
    AssetInfo {
        etag: format!("W/\"{sha256}\""),
        br,
    }
}

fn evaluate<'a>(
    cacheable: bool,
    raw: &'a [u8],
    info: &'static AssetInfo,
    accept_encoding: &str,
    if_none_match: &str,
) -> Prepared<'a> {
    let enc = negotiate(accept_encoding, info.br.is_some());
    if enc == Encoding::NotAcceptable {
        return Prepared {
            status: 406,
            body: EMPTY_BODY,
            meta: Meta {
                cache_control: "no-store",
                etag: None,
                br: false,
                representation_length: 0,
            },
        };
    }
    let (body, br) = match (enc, info.br) {
        (Encoding::Br, Some(compressed)) => (compressed, true),
        _ => (raw, false),
    };
    let representation_length = body.len();
    let (cache_control, etag) = if cacheable {
        ("private, no-cache", Some(info.etag.as_str()))
    } else {
        ("no-store", None)
    };
    if cacheable && matches_etag(if_none_match, info.etag.as_str()) {
        return Prepared {
            status: 304,
            body: EMPTY_BODY,
            meta: Meta {
                cache_control,
                etag,
                br: false,
                representation_length,
            },
        };
    }
    Prepared {
        status: 200,
        body,
        meta: Meta {
            cache_control,
            etag,
            br,
            representation_length,
        },
    }
}

fn parse_q(raw: &str) -> Option<u16> {
    let s = raw.trim();
    if s == "1" {
        return Some(1000);
    }
    if let Some(f) = s.strip_prefix("1.") {
        return (f.len() <= 3 && f.bytes().all(|b| b == b'0')).then_some(1000);
    }
    if s == "0" {
        return Some(0);
    }
    let f = s.strip_prefix("0.")?;
    if f.len() > 3 || !f.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(
        f.bytes()
            .zip([100u16, 10, 1])
            .map(|(b, w)| u16::from(b - b'0') * w)
            .sum(),
    )
}

fn parse_item(item: &str) -> Option<(&str, Option<u16>)> {
    let mut parts = item.split(';');
    let name = parts.next()?.trim();
    if name.is_empty() {
        return None;
    }
    let (mut q, mut seen_q) = (Some(1000), false);
    for p in parts.map(str::trim).filter(|p| !p.is_empty()) {
        let Some((k, v)) = p.split_once('=') else {
            if p.eq_ignore_ascii_case("q") {
                q = None;
                break;
            }
            continue;
        };
        if k.trim().eq_ignore_ascii_case("q") {
            if seen_q {
                q = None;
                break;
            }
            seen_q = true;
            q = parse_q(v);
            if q.is_none() {
                break;
            }
        }
    }
    Some((name, q))
}

fn update_min(slot: &mut Option<u16>, v: u16) {
    *slot = Some(slot.map_or(v, |prev| prev.min(v)));
}

fn negotiate(header: &str, br_available: bool) -> Encoding {
    let (mut br, mut identity, mut wildcard) = (None, None, None);
    for item in header.split(',') {
        let Some((name, q)) = parse_item(item) else {
            continue;
        };
        if name.eq_ignore_ascii_case("br") {
            update_min(&mut br, q.unwrap_or(0));
        } else if name.eq_ignore_ascii_case("identity") {
            if let Some(v) = q {
                update_min(&mut identity, v);
            }
        } else if name == "*" {
            if let Some(v) = q {
                update_min(&mut wildcard, v);
            }
        }
    }
    let br_q = br.or(wildcard).unwrap_or(0);
    let can_br = br_available && br_q > 0;
    let id_rejected = identity == Some(0) || (identity.is_none() && wildcard == Some(0));
    if can_br && !matches!(identity, Some(id_q) if id_q > br_q) {
        Encoding::Br
    } else if id_rejected {
        Encoding::NotAcceptable
    } else {
        Encoding::Identity
    }
}

fn matches_etag(header: &str, weak: &str) -> bool {
    if header.trim() == "*" {
        return true;
    }
    let strong = weak.strip_prefix("W/").unwrap_or(weak);
    header
        .split(',')
        .map(str::trim)
        .any(|t| t == weak || t == strong)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const ETAG: &str = "W/\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"";
    const RAW: &[u8] = b"raw";
    const BR: &[u8] = b"br";

    #[test]
    fn qvalue_table() {
        for (s, exp) in [
            ("0", Some(0)),
            ("0.", Some(0)),
            ("0.0", Some(0)),
            ("0.005", Some(5)),
            ("0.05", Some(50)),
            ("0.5", Some(500)),
            ("0.123", Some(123)),
            ("1", Some(1000)),
            ("1.", Some(1000)),
            ("1.000", Some(1000)),
            (" 0.75 ", Some(750)),
            ("", None),
            ("0.1234", None),
            ("1.0000", None),
            ("1.001", None),
            ("-0.5", None),
            ("+0.5", None),
            (".5", None),
            ("01", None),
            ("abc", None),
        ] {
            assert_eq!(parse_q(s), exp, "q={s:?}");
        }
    }

    #[test]
    fn negotiate_table() {
        use Encoding::{Br, Identity, NotAcceptable};
        for (hdr, avail, exp) in [
            ("", true, Identity),
            ("gzip, deflate", true, Identity),
            ("br", true, Br),
            ("  BR ; Q=0.5  ", true, Br),
            ("br;foo=bar;q=0.5", true, Br),
            ("br;q=1.", true, Br),
            ("br;q=0", true, Identity),
            ("br;q=0.", true, Identity),
            ("br;q", true, Identity),
            ("br;q=", true, Identity),
            ("br;q=0.1234", true, Identity),
            ("br;q=0.8;q=0.2", true, Identity),
            ("*", true, Br),
            ("*;q=0.5", true, Br),
            ("*;q=0", true, NotAcceptable),
            ("*, br;q=0", true, Identity),
            ("br;q=0, *", true, Identity),
            ("*, br;q=bad", true, Identity),
            ("*;q=0, br;q=0.1", true, Br),
            ("*;q=0, br;q=0.1", false, NotAcceptable),
            ("*;q=0, br;q=bad", true, NotAcceptable),
            ("*;q=0, identity;q=0.5", true, Identity),
            ("br;q=0.5, identity;q=0.8", true, Identity),
            ("br;q=0.5, identity", true, Identity),
            ("br;q=0.5, identity;q=0.5", true, Br),
            ("br;q=0.5, identity;q=0", true, Br),
            ("br;q=0.5, identity;q=0", false, NotAcceptable),
            ("gzip, identity;q=0", true, NotAcceptable),
            ("br;q=0, identity;q=0", true, NotAcceptable),
            ("br;q=0.8, br;q=0.2, identity;q=0.5", true, Identity),
            ("br;q=0.8, br;q=bad", true, Identity),
            ("br;q=bad, br;q=0.8", true, Identity),
            ("br;q=0.5, identity;q=0.8, identity;q=0.2", true, Br),
            ("*;q=0.8, *;q=0", true, NotAcceptable),
            ("br;q=0, identity;q=0.9, identity;q=0", true, NotAcceptable),
            ("identity;q=bad", true, Identity),
        ] {
            assert_eq!(negotiate(hdr, avail), exp, "hdr={hdr:?} avail={avail}");
        }
    }

    #[test]
    fn etag_matching() {
        for (hdr, exp) in [
            (ETAG, true),
            (&format!("\"{SHA}\""), true),
            ("*", true),
            ("  *  ", true),
            (&format!("\"other\", W/\"{SHA}\""), true),
            (&format!("\"a,b\", \"{SHA}\""), true),
            ("\"other\", *", false),
            ("*, \"other\"", false),
            ("", false),
            ("\"other\"", false),
            (&format!("w/\"{SHA}\""), false),
            (&format!("W/ \"{SHA}\""), false),
            (SHA, false),
            (&format!("\"{SHA}\"x"), false),
            (&format!("*\"{SHA}\""), false),
            (&format!("W/\"{}\"", SHA.to_ascii_uppercase()), false),
        ] {
            assert_eq!(matches_etag(hdr, ETAG), exp, "inm={hdr:?}");
        }
    }

    #[test]
    fn evaluate_responses() {
        use std::sync::LazyLock;

        fn assert_prepared(
            p: Prepared<'_>,
            status: u16,
            body: &[u8],
            cache_control: &'static str,
            etag: Option<&'static str>,
            br: bool,
            representation_length: usize,
        ) {
            assert_eq!(p.status, status);
            assert_eq!(p.body, body);
            assert_eq!(
                p.meta,
                Meta {
                    cache_control,
                    etag,
                    br,
                    representation_length,
                }
            );
        }

        static FRESH: LazyLock<AssetInfo> = LazyLock::new(|| AssetInfo {
            etag: ETAG.into(),
            br: Some(BR),
        });
        static STALE: LazyLock<AssetInfo> = LazyLock::new(|| AssetInfo {
            etag: ETAG.into(),
            br: None,
        });
        let fresh: &'static AssetInfo = &FRESH;
        let stale: &'static AssetInfo = &STALE;

        let ok_br = evaluate(true, RAW, fresh, "br", "");
        assert_prepared(
            ok_br,
            200,
            BR,
            "private, no-cache",
            Some(ETAG),
            true,
            BR.len(),
        );

        let ok_id = evaluate(true, RAW, fresh, "gzip", "");
        assert_prepared(
            ok_id,
            200,
            RAW,
            "private, no-cache",
            Some(ETAG),
            false,
            RAW.len(),
        );

        let ok_br_no_id = evaluate(true, RAW, fresh, "br, identity;q=0", "");
        assert_prepared(
            ok_br_no_id,
            200,
            BR,
            "private, no-cache",
            Some(ETAG),
            true,
            BR.len(),
        );

        let ok_stale = evaluate(true, RAW, stale, "br", "");
        assert_prepared(
            ok_stale,
            200,
            RAW,
            "private, no-cache",
            Some(ETAG),
            false,
            RAW.len(),
        );

        let not_mod_br = evaluate(true, RAW, fresh, "br", ETAG);
        assert_prepared(
            not_mod_br,
            304,
            EMPTY_BODY,
            "private, no-cache",
            Some(ETAG),
            false,
            BR.len(),
        );
        let not_mod_br_repeat = evaluate(true, RAW, fresh, "br", ETAG);
        assert_prepared(
            not_mod_br_repeat,
            304,
            EMPTY_BODY,
            "private, no-cache",
            Some(ETAG),
            false,
            BR.len(),
        );

        let not_mod_id = evaluate(true, RAW, fresh, "gzip", ETAG);
        assert_prepared(
            not_mod_id,
            304,
            EMPTY_BODY,
            "private, no-cache",
            Some(ETAG),
            false,
            RAW.len(),
        );
        let not_mod_id_repeat = evaluate(true, RAW, fresh, "gzip", ETAG);
        assert_prepared(
            not_mod_id_repeat,
            304,
            EMPTY_BODY,
            "private, no-cache",
            Some(ETAG),
            false,
            RAW.len(),
        );

        let not_mod_stale = evaluate(true, RAW, stale, "br", ETAG);
        assert_prepared(
            not_mod_stale,
            304,
            EMPTY_BODY,
            "private, no-cache",
            Some(ETAG),
            false,
            RAW.len(),
        );

        let not_acc = evaluate(true, RAW, fresh, "identity;q=0", ETAG);
        assert_prepared(not_acc, 406, EMPTY_BODY, "no-store", None, false, 0);

        let not_acc_stale = evaluate(true, RAW, stale, "br, identity;q=0", ETAG);
        assert_prepared(not_acc_stale, 406, EMPTY_BODY, "no-store", None, false, 0);

        let uncacheable_br = evaluate(false, RAW, fresh, "br", "*");
        assert_prepared(uncacheable_br, 200, BR, "no-store", None, true, BR.len());

        let uncacheable_406 = evaluate(false, RAW, fresh, "*;q=0", "");
        assert_prepared(uncacheable_406, 406, EMPTY_BODY, "no-store", None, false, 0);

        assert!(prepare("/br/manifest.json", RAW, "br", "").is_none());
        assert!(prepare("/media.js", RAW, "br", "").is_none());
        assert!(prepare("/api/chat_whoami", RAW, "br", "").is_none());
    }
}
