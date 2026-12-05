#[derive(Debug, Clone, PartialEq)]
pub struct DashboardUrl {
    text: String,
    secure: bool,
    host: String,
    port: Option<u16>,
}

impl DashboardUrl {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.bytes().any(|byte| byte <= b' ' || byte == 0x7f || byte == b'\\') {
            return Err("contains spaces, control characters or a backslash".into());
        }
        let (secure, rest) = if let Some(rest) = text.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = text.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("is not an http:// or https:// URL".into());
        };
        let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
        if authority.contains('@') {
            return Err("carries user information".into());
        }
        let (host, port) = split_port(authority)?;
        let host = host.to_ascii_lowercase();
        if !valid_host(&host) {
            return Err("has no valid host".into());
        }
        if !canonical_address(&host) {
            return Err("writes its IP address in a form Chromium rewrites".into());
        }
        let default = if secure { 443 } else { 80 };
        Ok(Self { text: text.to_string(), secure, host, port: port.filter(|port| *port != default) })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn is_http(&self) -> bool {
        !self.secure
    }

    pub fn accepts(&self, target: &str) -> bool {
        let Ok(parsed) = Self::parse(target) else { return false };
        if parsed.origin() != self.origin() {
            return false;
        }
        let (path, query, fragment) = parts(target);
        if path == PAIR_PATH {
            return query.is_none();
        }
        let (own_path, _, _) = parts(&self.text);
        if fragment.is_some() || trim(path) != trim(own_path) {
            return false;
        }
        match query {
            None => true,
            Some(query) => under_wallview(path) && valid_panel_query(query),
        }
    }

    pub fn origin(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        match self.port {
            Some(port) => format!("{scheme}://{}:{port}", self.host),
            None => format!("{scheme}://{}", self.host),
        }
    }
}

const PAIR_PATH: &str = "/api/wallview/pair";
const WALLVIEW_PATH: &str = "/wallview";

fn parts(text: &str) -> (&str, Option<&str>, Option<&str>) {
    let rest = text.split_once("://").map_or("", |(_, rest)| rest);
    let rest = &rest[rest.find(['/', '?', '#']).unwrap_or(rest.len())..];
    let (rest, fragment) = match rest.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (rest, None),
    };
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    (if path.is_empty() { "/" } else { path }, query, fragment)
}

fn trim(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

fn under_wallview(path: &str) -> bool {
    let path = trim(path);
    path == WALLVIEW_PATH || path.strip_prefix(WALLVIEW_PATH).is_some_and(|rest| rest.starts_with('/'))
}

fn valid_panel_query(query: &str) -> bool {
    query.strip_prefix("panel=").is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()))
}

fn split_port(authority: &str) -> Result<(&str, Option<u16>), String> {
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or("has an unclosed IPv6 address")? + 1;
        match &authority[end..] {
            "" => (&authority[..end], None),
            rest => (&authority[..end], Some(rest.strip_prefix(':').ok_or("has text after the IPv6 address")?)),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        None => None,
        Some(port) if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) => {
            Some(port.parse::<u16>().ok().filter(|port| *port != 0).ok_or("has an invalid port")?)
        }
        Some(_) => return Err("has an invalid port".into()),
    };
    Ok((host, port))
}

fn valid_host(host: &str) -> bool {
    if let Some(address) = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
        return address.parse::<std::net::Ipv6Addr>().is_ok();
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
}

fn canonical_address(host: &str) -> bool {
    if let Some(address) = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
        let written = address.parse::<std::net::Ipv6Addr>().map(|address| address.to_string());
        return written.is_ok_and(|written| written == address && !written.contains('.'));
    }
    let last = host.rsplit('.').next().unwrap_or(host);
    let numeric = last.bytes().all(|byte| byte.is_ascii_digit()) || last.starts_with("0x");
    !numeric || host.parse::<std::net::Ipv4Addr>().is_ok_and(|address| address.to_string() == host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_origin_and_host_from_a_dashboard_url() {
        let url = DashboardUrl::parse("https://HA.example.com:8123/wallview/0?panel=1#frag").unwrap();
        assert_eq!(url.origin(), "https://ha.example.com:8123");
        assert_eq!(url.host(), "ha.example.com");
        assert!(!url.is_http());
        assert_eq!(url.as_str(), "https://HA.example.com:8123/wallview/0?panel=1#frag");
        assert_eq!(DashboardUrl::parse("http://homeassistant.local:80/lovelace").unwrap().origin(), "http://homeassistant.local");
        assert_eq!(DashboardUrl::parse("https://[fd00::1]:8443").unwrap().origin(), "https://[fd00::1]:8443");
        assert!(DashboardUrl::parse("http://192.0.2.10:8123").unwrap().is_http());
    }

    #[test]
    fn accepts_only_the_dashboard_path_and_the_pair_page_of_its_origin() {
        let id = "0123456789abcdef0123456789abcdef";
        let url = DashboardUrl::parse(&format!("https://ha.example:8123/wallview/0?panel={id}")).unwrap();
        assert!(url.accepts(&format!("https://ha.example:8123/wallview/0?panel={id}")));
        assert!(url.accepts("https://HA.example:8123/wallview/0/"));
        assert!(url.accepts("https://ha.example:8123/api/wallview/pair#tokens=x&next=%2Fwallview%2F0"));
        for target in [
            "https://ha.example:8123/wallview/1".to_string(),
            "https://ha.example/wallview/0".to_string(),
            "http://ha.example:8123/wallview/0".to_string(),
            "https://evil.example:8123/wallview/0".to_string(),
            "https://ha.example:8123/wallview/0#x".to_string(),
            "https://ha.example:8123/wallview/0?panel=1".to_string(),
            format!("https://ha.example:8123/wallview/0?panel={id}&x=1"),
            "https://ha.example:8123/api/wallview/pair?x=1".to_string(),
            "https://ha.example:8123/auth/authorize".to_string(),
            "file:///etc/passwd".to_string(),
        ] {
            assert!(!url.accepts(&target), "{target}");
        }
        let lovelace = DashboardUrl::parse("http://ha.example:8123/lovelace/0").unwrap();
        assert!(lovelace.accepts("http://ha.example:8123/lovelace/0"));
        assert!(!lovelace.accepts(&format!("http://ha.example:8123/lovelace/0?panel={id}")));
        let root = DashboardUrl::parse("http://ha.example:8123").unwrap();
        assert!(root.accepts("http://ha.example:8123/"));
        assert!(!root.accepts("http://ha.example:8123/config"));
    }

    #[test]
    fn refuses_what_is_not_a_plain_web_origin() {
        for text in [
            "file:///etc/passwd",
            "chrome://settings",
            "https://user:pass@ha.example",
            "https://ha.example:0/",
            "https://ha.example:99999/",
            "https://ha.example:80a/",
            "https://ha..example/",
            "https:///lovelace",
            "https://ha example/",
            "https://ha.example/\nx",
            "https://[fd00::1/",
            "https://[nothost]/",
            "https://ha.example\\@evil/",
            "https://ha.example:/",
            "http://3221225985/",
            "http://192.0.2/",
            "http://192.0.002.1/",
            "http://ha.0x1/",
            "https://[fd00:0::1]/",
            "https://[::ffff:192.0.2.1]/",
        ] {
            assert!(DashboardUrl::parse(text).is_err(), "{text}");
        }
    }
}
