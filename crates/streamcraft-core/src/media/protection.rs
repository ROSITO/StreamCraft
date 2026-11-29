//! Single DRM gate. StreamCraft only downloads unprotected streams: this module
//! *detects and refuses*. Nothing in the crate decrypts anything.

use super::models::MediaProtection;

pub const REFUSAL_MESSAGE: &str =
    "Protected stream (DRM) — StreamCraft only downloads unprotected streams";

fn attr<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let i = line.find(&format!("{name}="))? + name.len() + 1;
    let rest = &line[i..];
    Some(match rest.strip_prefix('"') {
        Some(q) => q.split('"').next().unwrap_or(""),
        None => rest.split(',').next().unwrap_or(""),
    })
}

/// HLS: `#EXT-X-KEY` / `#EXT-X-SESSION-KEY` with METHOD other than NONE
/// (AES-128 and SAMPLE-AES included). Works on master and media playlists.
pub fn hls_protection(text: &str) -> MediaProtection {
    for line in text.lines().map(str::trim) {
        let tag = if line.starts_with("#EXT-X-SESSION-KEY:") {
            "#EXT-X-SESSION-KEY"
        } else if line.starts_with("#EXT-X-KEY:") {
            "#EXT-X-KEY"
        } else {
            continue;
        };
        let method = attr(line, "METHOD").unwrap_or("");
        if !method.eq_ignore_ascii_case("NONE") {
            return MediaProtection::Drm {
                reason: format!("{tag} METHOD={method}"),
            };
        }
    }
    MediaProtection::None
}

/// DASH: `ContentProtection`, `cenc:` attributes, `mp4protection` scheme.
pub fn dash_protection(xml: &str) -> MediaProtection {
    let lower = xml.to_lowercase();
    for (needle, reason) in [
        ("contentprotection", "ContentProtection"),
        ("cenc:", "cenc"),
        ("urn:mpeg:cenc", "cenc"),
        ("mp4protection", "mp4protection"),
    ] {
        if lower.contains(needle) {
            return MediaProtection::Drm { reason: reason.into() };
        }
    }
    MediaProtection::None
}

pub fn drm_reason(p: &MediaProtection) -> Option<&str> {
    match p {
        MediaProtection::Drm { reason } => Some(reason),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::dash::DASHParser;
    use url::Url;

    fn fx(p: &str) -> String {
        std::fs::read_to_string(format!("{}/../../Fixtures/{p}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn protected_fixtures_refused() {
        for f in ["hls/protected_aes128.m3u8", "hls/protected_sample_aes.m3u8", "hls/protected_session_key_master.m3u8"] {
            assert!(matches!(hls_protection(&fx(f)), MediaProtection::Drm { .. }), "{f}");
        }
        let mpd = fx("dash/protected_cenc.mpd");
        assert!(matches!(dash_protection(&mpd), MediaProtection::Drm { .. }));
        let m = DASHParser::parse(&mpd, &Url::parse("https://e.com/a.mpd").unwrap()).unwrap();
        assert!(m.has_content_protection);
    }

    #[test]
    fn clear_fixtures_pass() {
        for f in ["hls/master.m3u8", "hls/media_vod.m3u8", "hls/media_fmp4.m3u8", "hls/master_with_media.m3u8"] {
            assert_eq!(hls_protection(&fx(f)), MediaProtection::None, "{f}");
        }
        for f in ["dash/template.mpd", "dash/segmentlist.mpd"] {
            assert_eq!(dash_protection(&fx(f)), MediaProtection::None, "{f}");
        }
        assert_eq!(hls_protection("#EXT-X-KEY:METHOD=NONE\n"), MediaProtection::None);
    }
}
