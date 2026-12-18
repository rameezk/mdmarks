use std::fmt::Write as _;

use url::{form_urlencoded, Url};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedUrl(String);

impl NormalizedUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug)]
pub struct NormalizeError(url::ParseError);

impl std::fmt::Display for NormalizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "could not parse url: {}", self.0)
    }
}

impl std::error::Error for NormalizeError {}

pub fn normalize(input: &str) -> Result<NormalizedUrl, NormalizeError> {
    let parsed = Url::parse(input).map_err(NormalizeError)?;

    let host = parsed.host_str().map(|h| {
        let lower = h.to_ascii_lowercase();
        lower
            .strip_prefix("www.")
            .map(str::to_string)
            .unwrap_or(lower)
    });

    let trimmed = parsed.path().trim_end_matches('/');
    let path = if trimmed.is_empty() { "/" } else { trimmed };

    let mut pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| !is_tracker(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    pairs.sort();

    let mut out = String::from("https://");
    if let Some(host) = &host {
        out.push_str(host);
    }
    if let Some(port) = parsed.port() {
        let _ = write!(out, ":{port}");
    }
    out.push_str(path);
    if !pairs.is_empty() {
        let query = form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&pairs)
            .finish();
        out.push('?');
        out.push_str(&query);
    }
    if let Some(fragment) = parsed.fragment().filter(|f| !f.is_empty()) {
        out.push('#');
        out.push_str(fragment);
    }

    Ok(NormalizedUrl(out))
}

pub fn normalize_page(input: &str) -> Result<NormalizedUrl, NormalizeError> {
    let mut parsed = Url::parse(input).map_err(NormalizeError)?;
    parsed.set_fragment(None);
    normalize(parsed.as_str())
}

impl NormalizedUrl {
    pub fn is_within(&self, prefix: &NormalizedUrl) -> bool {
        let (page, prefix) = (self.as_str(), prefix.as_str());
        match page.strip_prefix(prefix) {
            None => false,
            Some(rest) => {
                rest.is_empty()
                    || prefix.ends_with('/')
                    || rest.starts_with('/')
                    || rest.starts_with('?')
            }
        }
    }
}

fn is_tracker(key: &str) -> bool {
    key.starts_with("utm_") || matches!(key, "fbclid" | "gclid" | "mc_eid" | "ref")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merges(a: &str, b: &str) {
        assert_eq!(
            normalize(a).unwrap(),
            normalize(b).unwrap(),
            "expected {a} and {b} to normalize equal"
        );
    }

    fn distinct(a: &str, b: &str) {
        assert_ne!(
            normalize(a).unwrap(),
            normalize(b).unwrap(),
            "expected {a} and {b} to normalize distinct"
        );
    }

    fn within(page: &str, prefix: &str) -> bool {
        normalize_page(page)
            .unwrap()
            .is_within(&normalize_page(prefix).unwrap())
    }

    #[test]
    fn normalize_page_drops_the_fragment() {
        assert_eq!(
            normalize_page("https://example.com/a#section").unwrap(),
            normalize("https://example.com/a").unwrap()
        );
    }

    #[test]
    fn is_within_covers_the_prefix_and_pages_below_it() {
        let prefix = "https://github.com/orgs/acme/projects/17";
        assert!(within(prefix, prefix));
        assert!(within("https://github.com/orgs/acme/projects/17/", prefix));
        assert!(within(
            "http://www.github.com/orgs/acme/projects/17/views/4?pane=issue&itemId=3#x",
            prefix
        ));
        assert!(within(
            "https://github.com/orgs/acme/projects/17?query=open",
            prefix
        ));
    }

    #[test]
    fn is_within_respects_path_segment_boundaries() {
        let prefix = "https://github.com/orgs/acme/projects/17";
        assert!(!within("https://github.com/orgs/acme/projects/170", prefix));
        assert!(!within("https://github.com/orgs/acme/projects", prefix));
        assert!(!within("https://gitlab.com/orgs/acme/projects/17", prefix));
    }

    #[test]
    fn is_within_root_prefix_covers_the_whole_site() {
        assert!(within("https://example.com/a/b", "https://example.com/"));
        assert!(within("https://example.com/a/b", "https://example.com"));
        assert!(!within(
            "https://example.community/a",
            "https://example.com"
        ));
    }

    #[test]
    fn scheme_http_and_https_merge() {
        merges("http://example.com/a", "https://example.com/a");
    }

    #[test]
    fn host_case_merges() {
        merges("https://Example.COM/a", "https://example.com/a");
    }

    #[test]
    fn www_prefix_merges() {
        merges("https://www.example.com/a", "https://example.com/a");
    }

    #[test]
    fn trailing_slash_merges_except_root() {
        merges("https://example.com/a/", "https://example.com/a");
    }

    #[test]
    fn root_slash_is_kept_consistent() {
        merges("https://example.com", "https://example.com/");
    }

    #[test]
    fn non_empty_fragment_is_part_of_identity() {
        distinct("https://example.com/a#section", "https://example.com/a");
    }

    #[test]
    fn different_fragments_are_distinct() {
        distinct("https://example.com/a#one", "https://example.com/a#two");
    }

    #[test]
    fn empty_fragment_merges_with_no_fragment() {
        merges("https://example.com/a#", "https://example.com/a");
    }

    #[test]
    fn tracker_params_stripped() {
        merges(
            "https://example.com/a?utm_source=x&fbclid=y&gclid=z&mc_eid=w&ref=q",
            "https://example.com/a",
        );
    }

    #[test]
    fn tracker_strip_keeps_real_params() {
        merges(
            "https://example.com/a?id=7&utm_source=x",
            "https://example.com/a?id=7",
        );
    }

    #[test]
    fn param_order_insensitive() {
        merges(
            "https://example.com/a?b=2&a=1",
            "https://example.com/a?a=1&b=2",
        );
    }

    #[test]
    fn combined_cosmetic_differences_merge() {
        merges(
            "http://WWW.Example.com/path/?b=2&a=1&utm_medium=email",
            "https://example.com/path?a=1&b=2",
        );
    }

    #[test]
    fn path_case_is_distinct() {
        distinct("https://example.com/Path", "https://example.com/path");
    }

    #[test]
    fn different_path_is_distinct() {
        distinct("https://example.com/a", "https://example.com/b");
    }

    #[test]
    fn different_param_value_is_distinct() {
        distinct("https://example.com/a?id=7", "https://example.com/a?id=8");
    }

    #[test]
    fn userinfo_dropped_from_identity() {
        merges("https://user:pass@example.com/a", "https://example.com/a");
    }

    #[test]
    fn non_default_port_is_distinct() {
        distinct("https://example.com:8443/a", "https://example.com/a");
    }

    #[test]
    fn query_percent_encoding_merges() {
        merges(
            "https://example.com/a?q=hello%20world",
            "https://example.com/a?q=hello+world",
        );
    }

    #[test]
    fn encoded_delimiter_in_value_stays_distinct() {
        distinct(
            "https://example.com/a?x=1%26y%3D2",
            "https://example.com/a?x=1&y=2",
        );
    }
}
