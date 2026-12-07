//! Minimal `https://host[:port]/path?query` splitter for the WinHTTP transport.

/// Returns `(secure, host, port, path_and_query)`.
pub fn split_url(url: &str) -> Option<(bool, String, u16, String)> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_owned()),
        Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
        None => (rest, "/".to_owned()),
    };
    if authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty() => {
            (h.to_owned(), p.parse().ok()?)
        }
        _ => (authority.to_owned(), if secure { 443 } else { 80 }),
    };
    Some((secure, host, port, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits() {
        assert_eq!(
            split_url("https://music.youtube.com/youtubei/v1/search?prettyPrint=false"),
            Some((true, "music.youtube.com".into(), 443, "/youtubei/v1/search?prettyPrint=false".into()))
        );
        assert_eq!(
            split_url("http://example.com:8080/a"),
            Some((false, "example.com".into(), 8080, "/a".into()))
        );
        assert_eq!(
            split_url("https://host?x=1"),
            Some((true, "host".into(), 443, "/?x=1".into()))
        );
        assert_eq!(split_url("https://host"), Some((true, "host".into(), 443, "/".into())));
        assert_eq!(split_url("ftp://x"), None);
        assert_eq!(split_url("https:///x"), None);
    }
}
