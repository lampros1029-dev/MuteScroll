//! Links that open a public video link at a given second.
//!
//! Port of the website's `apps/web/src/lib/seek-url.ts`: the host check stays in code and stays
//! limited. Hosts without a known start-time form return `None`; callers then keep the plain
//! source link or no link at all. Only `https`/`http` links are ever returned.

use url::Url;

/// Source link at `seconds`, or `None` when the host has no known start-time form.
pub fn seek_url(source: Option<&str>, seconds: f64) -> Option<String> {
    let source = source?;
    if !seconds.is_finite() {
        return None;
    }
    let mut url = Url::parse(source).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    let at = seconds.max(0.0).floor() as u64;
    let host = url.host_str()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();

    if host == "youtu.be" {
        let id = url.path().trim_start_matches('/').split('/').next()?;
        return non_empty(id).map(|id| watch_url(id, at));
    }
    if host == "youtube.com" || host == "m.youtube.com" || host == "music.youtube.com" {
        if url.path() == "/watch" {
            let id = url
                .query_pairs()
                .find(|(key, _)| key == "v")
                .map(|(_, value)| value.into_owned())?;
            return non_empty(&id).map(|id| watch_url(id, at));
        }
        let mut parts = url.path().trim_start_matches('/').splitn(3, '/');
        let kind = parts.next()?;
        let id = parts.next()?;
        if matches!(kind, "shorts" | "live" | "embed") {
            return non_empty(id).map(|id| watch_url(id, at));
        }
        return None;
    }
    if host == "vimeo.com" || host == "player.vimeo.com" {
        url.set_fragment(Some(&format!("t={at}s")));
        return Some(url.to_string());
    }
    None
}

/// True when `source` is a link whose host has a known start-time form.
pub fn has_seek_form(source: &str) -> bool {
    seek_url(Some(source), 0.0).is_some()
}

fn non_empty(id: &str) -> Option<&str> {
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

fn watch_url(id: &str, at: u64) -> String {
    let mut url = Url::parse("https://www.youtube.com/watch").expect("static url");
    url.query_pairs_mut()
        .append_pair("v", id)
        .append_pair("t", &format!("{at}s"));
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Same cases as apps/web/src/lib/seek-url.test.ts.
    #[test]
    fn matches_the_website_rules() {
        assert_eq!(
            seek_url(Some("https://www.youtube.com/watch?v=abc123&list=x"), 47.9).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=47s")
        );
        assert_eq!(
            seek_url(Some("https://youtu.be/abc123?si=x"), 3.0).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=3s")
        );
        assert_eq!(
            seek_url(Some("https://www.youtube.com/shorts/abc123"), 12.0).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=12s")
        );
        assert_eq!(
            seek_url(Some("https://m.youtube.com/live/abc123"), 0.0).as_deref(),
            Some("https://www.youtube.com/watch?v=abc123&t=0s")
        );
        assert_eq!(
            seek_url(Some("https://vimeo.com/76979871"), 65.2).as_deref(),
            Some("https://vimeo.com/76979871#t=65s")
        );
    }

    #[test]
    fn refuses_unknown_and_unsafe_links() {
        assert_eq!(
            seek_url(Some("https://www.example.com/video/1"), 10.0),
            None
        );
        assert_eq!(seek_url(None, 10.0), None);
        assert_eq!(seek_url(Some("javascript:alert(1)"), 10.0), None);
        assert_eq!(seek_url(Some("not a link"), 10.0), None);
        assert_eq!(seek_url(Some("https://www.youtube.com/watch"), 10.0), None);
        assert_eq!(
            seek_url(Some("https://www.youtube.com/watch?v=abc"), f64::NAN),
            None
        );
        assert_eq!(seek_url(Some("file:///C:/Windows/notepad.exe"), 1.0), None);
        assert!(has_seek_form("https://youtu.be/abc"));
        assert!(!has_seek_form("https://mutescroll.xyz/"));
    }
}
