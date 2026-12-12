//! Addons → Websocket proxy: the game connection (and Polaris' API) through a proxy of the owner's own instead of
//! Traefik. The proxy answers on its own name (ws.example.com), does the TLS, and passes the connection to Polaris on
//! this server's port 2096 over plain http. The website and gamedata stay where they are (Traefik). The firewall lets
//! only the proxy's addresses reach port 2096, and Polaris reads the visitor's address past them (X-Forwarded-For).

use std::net::IpAddr;

use crate::script::{self, fill};
use crate::server::{Log, Result, Server};
use crate::web_access::{WebAccessSettings, POLARIS_PORT};

/// The comment of the firewall rules this addon (and the Harden step) adds, so they can be found again.
pub const RULE_COMMENT: &str = "Websocket proxy";

/// What is wrong with the proxy's name: a host name (not an address with a scheme or path), not the site itself.
pub fn host_problem(host: &str, site: &WebAccessSettings) -> Option<&'static str> {
    let host = host.trim();
    if host.is_empty() {
        return Some("Fill in the name the proxy answers on, such as ws.example.com.");
    }
    if host.contains("://") || host.contains('/') || host.contains(':') {
        return Some("Only the name, such as ws.example.com: no https://, port or path.");
    }
    let valid = host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if !valid {
        return Some("That is not a valid host name.");
    }
    if host.eq_ignore_ascii_case(&site.address) || site.www_alias().is_some_and(|a| a.eq_ignore_ascii_case(host)) {
        return Some("Use a name of its own (such as ws.example.com), not the hotel's address: that one stays with Traefik.");
    }
    None
}

/// The proxy's addresses from what was typed (separated by commas, spaces or lines): each an IPv4/IPv6 address or a
/// range (203.0.113.0/24). Err names the first one that is not.
pub fn parse_proxies(text: &str) -> std::result::Result<Vec<String>, String> {
    let mut list = Vec::new();
    for item in text.split([',', ' ', '\n', '\r', '\t', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let (address, prefix) = match item.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (item, None),
        };
        let ip: IpAddr = address.parse().map_err(|_| item.to_string())?;
        if let Some(prefix) = prefix {
            let bits: u8 = prefix.parse().map_err(|_| item.to_string())?;
            if bits > if ip.is_ipv4() { 32 } else { 128 } {
                return Err(item.to_string());
            }
        }
        if !list.iter().any(|l: &String| l == item) {
            list.push(item.to_string());
        }
    }
    Ok(list)
}

/// The ufw rules that let the proxy (and only the proxy) reach Polaris' port; empty without proxies. The Harden step
/// puts these after its reset too.
pub fn firewall_lines(proxies: &[String]) -> String {
    if proxies.is_empty() {
        return String::new();
    }
    format!(
        "echo \"> Port {port} (Polaris) only from the websocket proxy: {list}\"\nfor p in {list}; do ufw allow proto tcp from \"$p\" to any port {port} comment '{RULE_COMMENT}' >/dev/null; done",
        port = POLARIS_PORT,
        list = proxies.join(" ")
    )
}

const FIREWALL: &str = r#"if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q 'Status: active'; then
  # The addon's earlier rules out first (highest number first, so the numbers of the others stay right).
  for n in $(ufw status numbered | grep -F '# {{Comment}}' | sed -E 's/^\[ *([0-9]+)\].*/\1/' | sort -rn); do
    ufw --force delete "$n" >/dev/null
  done
{{lines}}
  ufw status | grep -F '{{Comment}}' | sed 's/^/  /' || echo "  No websocket proxy rules: port {{Port}} is closed again"
else
  echo "> The firewall (ufw) is not on: port {{Port}} can be reached by everyone. The Harden step turns it on and keeps the proxy's rule."
fi"#;

/// Sets the firewall rules for `proxies` (none: removes the addon's rules, so the port is closed again).
pub async fn configure_firewall(server: &dyn Server, proxies: &[String], log: Log<'_>) -> Result<()> {
    let body = fill(FIREWALL, &[("Comment", RULE_COMMENT), ("lines", &firewall_lines(proxies)), ("Port", POLARIS_PORT)]);
    script::run(server, &script::with_prelude(&body), log, "Setting the firewall for the websocket proxy failed", None).await
}

const TEST: &str = r#"key='SGVsbG8sIGhvdGVsIHRlc3Qh'
upgrade() { curl -s --noproxy "$1" --http1.1 -o /dev/null -w '%{http_code}' --max-time 8 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H "Sec-WebSocket-Key: $key" -H 'Origin: {{origin}}' "$2" || true; }
echo "> Polaris on 127.0.0.1:{{Port}} (websocket upgrade, Origin {{origin}})"
status=$(upgrade '*' "http://127.0.0.1:{{Port}}/")
echo "  HTTP $status"
[ "$status" = 101 ] && echo "LOCAL=yes"
echo "> wss://{{Host}} through your proxy"
if getent ahosts {{Host}} >/dev/null 2>&1; then
  status=$(upgrade '' "https://{{Host}}/")
  echo "  HTTP $status"
  if [ "$status" = 101 ]; then echo "PROXY=yes"; else echo "  Not yet: the proxy must pass wss://{{Host}} (with the Upgrade and X-Forwarded-For headers) to http://<this server>:{{Port}}"; fi
else
  echo "  {{Host}} has no DNS record yet: point it at your proxy"
fi
true"#;

/// What [`test`] found: Polaris answers a websocket upgrade locally, and through the proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyTest {
    pub local: bool,
    pub through_proxy: bool,
}

/// Checks Polaris on its port (as the proxy reaches it) and, best effort, wss://<host> through the owner's proxy.
pub async fn test(server: &dyn Server, site: &WebAccessSettings, host: &str, log: Log<'_>) -> Result<ProxyTest> {
    let body = fill(TEST, &[("Port", POLARIS_PORT), ("origin", &site.url()), ("Host", host)]);
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Testing the websocket proxy failed", &["LOCAL", "PROXY"], None).await?;
    Ok(ProxyTest { local: values.yes("LOCAL"), through_proxy: values.yes("PROXY") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxies_are_addresses_or_ranges() {
        assert_eq!(parse_proxies("203.0.113.5, 198.51.100.0/24\n2001:db8::1  203.0.113.5").unwrap(), vec!["203.0.113.5", "198.51.100.0/24", "2001:db8::1"]);
        assert_eq!(parse_proxies("").unwrap(), Vec::<String>::new());
        assert_eq!(parse_proxies("proxy.example.com").unwrap_err(), "proxy.example.com");
        assert_eq!(parse_proxies("10.0.0.0/33").unwrap_err(), "10.0.0.0/33");
        assert!(parse_proxies("2001:db8::/48").is_ok());
    }

    #[test]
    fn the_host_is_a_name_of_its_own() {
        let site = WebAccessSettings::new("example.com", true, false);
        assert_eq!(host_problem("ws.example.com", &site), None);
        assert!(host_problem("example.com", &site).is_some());
        assert!(host_problem("www.example.com", &site).is_some());
        assert!(host_problem("https://ws.example.com", &site).is_some());
        assert!(host_problem("ws.example.com:443", &site).is_some());
        assert!(host_problem("ws_example", &site).is_some());
    }

    #[test]
    fn the_client_goes_to_the_proxy() {
        let mut site = WebAccessSettings::new("example.com", true, false);
        assert_eq!(crate::octane::socket_url(&site), "wss://example.com/ws");
        assert_eq!(crate::octane::api_url(&site), "https://example.com");
        site.ws_host = Some("ws.example.com".into());
        assert_eq!(crate::octane::socket_url(&site), "wss://ws.example.com");
        assert_eq!(crate::octane::api_url(&site), "https://ws.example.com");
        assert!(firewall_lines(&["203.0.113.5".into()]).contains("from \"$p\" to any port 2096 comment 'Websocket proxy'"));
        assert_eq!(firewall_lines(&[]), "");
    }
}
