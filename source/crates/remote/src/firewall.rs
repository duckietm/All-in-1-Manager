//! Tools → Firewall rules: the ufw rules as `ufw show added` lists them (one line per rule, in the order ufw checks
//! them, whether ufw is on or off), removing rules and adding new ones. A rule is removed by its own parts without the
//! comment (ufw matches the rule without it), rebuilt here, so nothing the server printed goes back into a shell
//! unchecked. Deny and reject rules are prepended, so they come before the allow rules (ufw takes the first match).
//! Every change is checked against SSH first: no removal or deny rule may lock this session out.

use std::net::IpAddr;

use crate::fail2ban::entry_problem;
use crate::harden::MARKER;
use crate::script::{self, fill};
use crate::server::{Log, Result, Server};

/// One rule of `ufw show added`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The line without "ufw ", as ufw prints it.
    pub text: String,
    /// allow, deny, reject or limit.
    pub action: String,
    /// False for an outgoing rule ("out").
    pub incoming: bool,
    pub interface: Option<String>,
    /// The address or network the rule is for; None: anywhere.
    pub from: Option<String>,
    /// The ports ("22", "80,443", "27000:27015"); None with an application profile or for every port.
    pub port: Option<String>,
    pub protocol: Option<String>,
    /// An application profile such as "Nginx Full".
    pub app: Option<String>,
    pub comment: Option<String>,
    /// The arguments of `ufw delete` (the rule without its comment); None when the rule has characters this tool does
    /// not pass to a shell, so it is left for the terminal.
    pub delete: Option<String>,
}

/// What a rule is for, from the comments the installer gives its rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Ssh,
    Cloudflare,
    Traefik,
    WebsocketProxy,
}

impl Rule {
    pub fn owner(&self) -> Option<Owner> {
        match self.comment.as_deref()? {
            "Rate limit for openssh server" => Some(Owner::Ssh),
            "Cloudflare" => Some(Owner::Cloudflare),
            "HTTP (Traefik)" | "HTTPS (Traefik)" => Some(Owner::Traefik),
            c if c == crate::ws_proxy::RULE_COMMENT => Some(Owner::WebsocketProxy),
            _ => None,
        }
    }

    fn lets_in(&self) -> bool {
        self.incoming && (self.action == "allow" || self.action == "limit")
    }

    /// The rule covers TCP port `port` (an application profile is not resolved: it is not counted).
    pub fn covers_port(&self, port: i32) -> bool {
        if self.app.is_some() || self.protocol.as_deref() == Some("udp") {
            return false;
        }
        match &self.port {
            None => true,
            Some(ports) => ports_contain(ports, port),
        }
    }

    /// The rule applies to connections from `client` (None: an unknown address, so only "anywhere" counts).
    pub fn covers_client(&self, client: Option<&str>) -> bool {
        match (&self.from, client) {
            (None, _) => true,
            (Some(from), Some(client)) => network_contains(from, client),
            (Some(_), None) => false,
        }
    }

    /// The rule lets this session's SSH connection in on `port`.
    pub fn lets_ssh_in(&self, port: i32, client: Option<&str>) -> bool {
        self.lets_in() && self.interface.is_none() && self.covers_port(port) && self.covers_client(client)
    }
}

/// "22", "80,443", "27000:27015" or a list of those.
fn ports_contain(ports: &str, port: i32) -> bool {
    ports.split(',').any(|part| match part.split_once(':') {
        Some((low, high)) => matches!((low.parse::<i32>(), high.parse::<i32>()), (Ok(l), Ok(h)) if (l..=h).contains(&port)),
        None => part.parse::<i32>() == Ok(port),
    })
}

/// `network` (an address or a CIDR network) holds `address`.
pub fn network_contains(network: &str, address: &str) -> bool {
    let (base, prefix) = match network.split_once('/') {
        Some((base, prefix)) => (base, prefix.parse::<u32>().ok()),
        None => (network, None),
    };
    let (Ok(base), Ok(address)) = (base.parse::<IpAddr>(), address.parse::<IpAddr>()) else { return false };
    match (base, address) {
        (IpAddr::V4(b), IpAddr::V4(a)) => {
            let bits = prefix.unwrap_or(32).min(32);
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            u32::from(b) & mask == u32::from(a) & mask
        }
        (IpAddr::V6(b), IpAddr::V6(a)) => {
            let bits = prefix.unwrap_or(128).min(128);
            let mask = if bits == 0 { 0 } else { u128::MAX << (128 - bits) };
            u128::from(b) & mask == u128::from(a) & mask
        }
        _ => false,
    }
}

/// One line of `ufw show added` without "ufw "; None for a line that is not a rule.
pub fn parse_rule(text: &str) -> Option<Rule> {
    let text = text.trim();
    // The comment is last: comment '...'.
    let (spec, comment) = match text.rfind(" comment '") {
        Some(at) if text.ends_with('\'') => (&text[..at], Some(text[at + 10..text.len() - 1].to_string())),
        _ => (text, None),
    };
    let tokens = tokenize(spec)?;
    let mut words = tokens.iter().map(String::as_str).peekable();
    let action = words.next()?.to_string();
    if !["allow", "deny", "reject", "limit"].contains(&action.as_str()) {
        return None;
    }
    let mut rule = Rule {
        text: text.to_string(),
        action,
        incoming: true,
        interface: None,
        from: None,
        port: None,
        protocol: None,
        app: None,
        comment,
        delete: None,
    };
    let mut to_port = false;
    while let Some(word) = words.next() {
        match word {
            "in" => rule.incoming = true,
            "out" => rule.incoming = false,
            "on" => rule.interface = words.next().map(str::to_string),
            "from" => rule.from = words.next().filter(|w| *w != "any").map(str::to_string),
            "to" => {
                // Only "to any" is read; a rule for one destination address is listed but its target is not split up.
                words.next();
                to_port = true;
            }
            "port" => rule.port = words.next().map(str::to_string),
            "proto" => rule.protocol = words.next().map(str::to_string),
            "app" => rule.app = words.next().map(str::to_string),
            "log" | "log-all" => {}
            simple if !to_port && rule.port.is_none() && rule.app.is_none() => {
                // "22/tcp", "8080", "27000:27015/udp" or an application profile ('Nginx Full').
                match simple.split_once('/') {
                    Some((port, protocol)) if port_problem(port).is_none() => {
                        rule.port = Some(port.to_string());
                        rule.protocol = Some(protocol.to_string());
                    }
                    None if port_problem(simple).is_none() => rule.port = Some(simple.to_string()),
                    _ => rule.app = Some(simple.to_string()),
                }
            }
            _ => {}
        }
    }
    rule.delete = safe_for_shell(spec).then(|| spec.to_string());
    Some(rule)
}

// Words, with a quoted application profile as one word (without its quotes).
fn tokenize(spec: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut rest = spec.trim();
    while !rest.is_empty() {
        if let Some(quoted) = rest.strip_prefix('\'') {
            let end = quoted.find('\'')?;
            tokens.push(quoted[..end].to_string());
            rest = quoted[end + 1..].trim_start();
        } else {
            let end = rest.find(' ').unwrap_or(rest.len());
            tokens.push(rest[..end].to_string());
            rest = rest[end..].trim_start();
        }
    }
    Some(tokens)
}

// Letters, digits and . : / , _ - and spaces, plus at most one quoted application profile.
fn safe_for_shell(spec: &str) -> bool {
    let plain = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || " .:/,_-".contains(c));
    let parts: Vec<&str> = spec.split('\'').collect();
    match parts.len() {
        1 => plain(spec),
        3 => plain(parts[0]) && plain(parts[2]) && !parts[1].is_empty() && parts[1].chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c)),
        _ => false,
    }
}

/// The problem with a port field ("22", "80,443", "27000:27015"), or None.
pub fn port_problem(ports: &str) -> Option<String> {
    if ports.is_empty() {
        return Some("Fill in a port.".into());
    }
    for part in ports.split(',') {
        let numbers: Vec<&str> = part.split(':').collect();
        let valid = numbers.len() <= 2
            && numbers.iter().all(|n| !n.is_empty() && n.len() <= 5 && n.chars().all(|c| c.is_ascii_digit()) && (1..=65535).contains(&n.parse::<u32>().unwrap_or(0)));
        if !valid || (numbers.len() == 2 && numbers[0].parse::<u32>().ok() > numbers[1].parse::<u32>().ok()) {
            return Some(format!("\"{part}\" is not a port, a list such as 80,443 or a range such as 27000:27015."));
        }
    }
    None
}

/// A rule to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRule {
    /// allow, limit, deny or reject.
    pub action: String,
    /// Empty: every port (only for a deny or reject rule, or an allow from one address).
    pub port: String,
    /// tcp, udp, or empty for both.
    pub protocol: String,
    /// Empty: anywhere.
    pub from: String,
    pub comment: String,
}

impl NewRule {
    /// The problem with the rule, or None. `ssh_ports` and `client` keep a deny rule from locking this session out.
    pub fn problem(&self, ssh_ports: &[i32], client: Option<&str>) -> Option<String> {
        if !["allow", "limit", "deny", "reject"].contains(&self.action.as_str()) {
            return Some("Choose allow, limit, deny or reject.".into());
        }
        if !["", "tcp", "udp"].contains(&self.protocol.as_str()) {
            return Some("Choose TCP, UDP or both.".into());
        }
        if !self.port.is_empty() {
            if let Some(problem) = port_problem(&self.port) {
                return Some(problem);
            }
            if (self.port.contains(':') || self.port.contains(',')) && self.protocol.is_empty() {
                return Some("A port range or list needs TCP or UDP (ufw cannot take both for it).".into());
            }
        }
        if !self.from.is_empty() {
            if let Some(problem) = entry_problem(&self.from) {
                return Some(problem);
            }
        }
        if self.action == "limit" && (self.protocol != "tcp" || self.port.is_empty()) {
            return Some("Limit is for a TCP port (such as SSH): choose TCP and fill in the port.".into());
        }
        let lets_in = self.action == "allow" || self.action == "limit";
        if lets_in && self.port.is_empty() && self.from.is_empty() {
            return Some("Allowing every port from anywhere switches the firewall off in effect: fill in a port or an address.".into());
        }
        if self.comment.chars().count() > 60 || !self.comment.chars().all(|c| c.is_alphanumeric() || " .,:;()+/_-".contains(c)) {
            return Some("The comment: at most 60 letters, digits, spaces and . , : ; ( ) + / _ -".into());
        }
        if !lets_in {
            let rule = self.as_rule();
            let client_matches = rule.covers_client(client) || self.from.is_empty();
            if let Some(port) = ssh_ports.iter().find(|&&p| rule.covers_port(p)) {
                if client_matches {
                    return Some(format!("This rule would block SSH (port {port}) for this computer too, and lock you out."));
                }
            }
        }
        None
    }

    fn as_rule(&self) -> Rule {
        Rule {
            text: String::new(),
            action: self.action.clone(),
            incoming: true,
            interface: None,
            from: (!self.from.is_empty()).then(|| self.from.clone()),
            port: (!self.port.is_empty()).then(|| self.port.clone()),
            protocol: (!self.protocol.is_empty()).then(|| self.protocol.clone()),
            app: None,
            comment: None,
            delete: None,
        }
    }

    /// The ufw command; deny and reject are prepended so they come before the allow rules. Only call it for a rule
    /// without a [`NewRule::problem`]: everything in it is checked, so it is safe in a shell.
    pub fn command(&self) -> String {
        let verb = if self.action == "deny" || self.action == "reject" { format!("prepend {}", self.action) } else { self.action.clone() };
        let mut command = format!("ufw {verb}");
        if !self.protocol.is_empty() {
            command += &format!(" proto {}", self.protocol);
        }
        command += &format!(" from {}", if self.from.is_empty() { "any" } else { &self.from });
        if !self.port.is_empty() {
            command += &format!(" to any port {}", self.port);
        }
        if !self.comment.trim().is_empty() {
            command += &format!(" comment '{}'", self.comment.trim());
        }
        command
    }
}

/// The firewall as the manager shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirewallState {
    pub installed: bool,
    pub active: bool,
    /// The Harden step set it up (its marker file).
    pub managed: bool,
    pub rules: Vec<Rule>,
    /// Every port sshd listens on or is configured for, plus this session's.
    pub ssh_ports: Vec<i32>,
    pub client_ip: Option<String>,
}

impl FirewallState {
    /// The problem with removing `remove` (indexes into `rules`) while adding `add`, or None: every SSH port that lets
    /// this session in now must still let it in afterwards.
    pub fn removal_problem(&self, remove: &[usize], add: &[NewRule]) -> Option<String> {
        let client = self.client_ip.as_deref();
        let added: Vec<Rule> = add.iter().map(NewRule::as_rule).collect();
        for &port in &self.ssh_ports {
            let now = self.rules.iter().any(|r| r.lets_ssh_in(port, client));
            let after = self.rules.iter().enumerate().any(|(i, r)| !remove.contains(&i) && r.lets_ssh_in(port, client))
                || added.iter().any(|r| r.lets_ssh_in(port, client));
            if now && !after {
                return Some(format!(
                    "Removing these rules would close SSH (port {port}) for this computer and lock you out. Add another rule for port {port} first, or keep one."
                ));
            }
        }
        None
    }
}

const INSPECT: &str = r#"command -v ufw >/dev/null 2>&1 || exit 0
echo "installed=yes"
echo "active=$(ufw status 2>/dev/null | grep -q '^Status: active' && echo yes)"
echo "managed=$([ -f {{Marker}} ] && echo yes)"
echo "ssh=$( (ss -Hltnp 2>/dev/null | grep -E '"sshd"|ssh.socket' | awk '{print $4}' | sed 's/.*://'; sshd -T 2>/dev/null | awk '$1=="port" {print $2}') | sort -un | tr '\n' ' ')"
ufw show added 2>/dev/null | sed -n 's/^ufw /rule=/p'"#;

/// The command [`inspect`] runs (as root).
pub fn inspect_script() -> String {
    fill(INSPECT, &[("Marker", MARKER)])
}

pub async fn inspect(server: &dyn Server) -> Result<FirewallState> {
    let output = server.run_as_root(&inspect_script()).await?.output;
    let mut state = parse_state(&output);
    let session = i32::from(server.login().port);
    if !state.ssh_ports.contains(&session) {
        state.ssh_ports.push(session);
    }
    state.client_ip = crate::fail2ban::client_ip(server).await;
    Ok(state)
}

pub fn parse_state(output: &str) -> FirewallState {
    let mut state = FirewallState::default();
    for line in output.lines().map(|l| l.trim_end_matches('\r')) {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "installed" => state.installed = value == "yes",
            "active" => state.active = value == "yes",
            "managed" => state.managed = value == "yes",
            "ssh" => state.ssh_ports = crate::harden::ports_from(Some(value)),
            "rule" => state.rules.extend(parse_rule(value)),
            _ => {}
        }
    }
    state
}

const SYNC_CLOUDFLARE: &str = r#"command -v ufw >/dev/null 2>&1 || fail "ufw is not installed."
ufw show added | grep -q " port 80,443 proto tcp comment 'Cloudflare'$" || fail "The firewall has no Cloudflare rules: it does not let only Cloudflare reach 80 and 443 (Web access → behind Cloudflare sets that up)."
load_cloudflare_ranges "the firewall was not changed"
{{sync}}"#;

/// Tools → Firewall rules → Sync Cloudflare IPs: the firewall's Cloudflare rules made equal to Cloudflare's published
/// ranges, as the weekly refresh does. Fails when the firewall has no Cloudflare rules.
pub async fn sync_cloudflare(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(SYNC_CLOUDFLARE, &[("sync", crate::web_access::UFW_CLOUDFLARE_SYNC)]);
    script::run(server, &script::with_prelude(&body), log, "Syncing Cloudflare's ranges in the firewall failed", None).await
}

impl FirewallState {
    /// The rules that let one of Cloudflare's ranges reach 80/443 (what Sync Cloudflare IPs keeps current).
    pub fn cloudflare_rules(&self) -> usize {
        self.rules.iter().filter(|r| r.owner() == Some(Owner::Cloudflare)).count()
    }
}

const APPLY: &str = r#"command -v ufw >/dev/null 2>&1 || fail "ufw is not installed: the Harden step or Tools → Enable firewall sets it up."
{{adds}}
{{deletes}}
echo "> The rules now"
ufw show added | sed -n 's/^ufw /  /p'
ufw status | grep -q '^Status: active' || echo "  ufw is off: the rules take effect when it is switched on (Tools → Enable firewall)""#;

/// The script that adds `add` first and then removes `remove` (so SSH stays reachable in between). Only rules without a
/// problem and with a delete command may be passed.
pub fn apply_script(remove: &[&Rule], add: &[NewRule]) -> String {
    let adds: Vec<String> = add.iter().map(|r| format!("echo \"> {0}\"\n{0}", r.command())).collect();
    let deletes: Vec<String> = remove
        .iter()
        .filter_map(|r| r.delete.as_ref())
        .map(|spec| format!("echo \"> ufw delete {0}\"\nufw --force delete {0}", spec.replace('"', "")))
        .collect();
    fill(APPLY, &[("adds", &adds.join("\n")), ("deletes", &deletes.join("\n"))])
}

pub async fn apply(server: &dyn Server, remove: &[&Rule], add: &[NewRule], log: Log<'_>) -> Result<()> {
    script::run(server, &script::with_prelude(&apply_script(remove, add)), log, "Changing the firewall rules failed", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(text: &str) -> Rule {
        parse_rule(text).unwrap()
    }

    #[test]
    fn parses_the_forms_ufw_prints() {
        let ssh = rule("limit 22/tcp comment 'Rate limit for openssh server'");
        assert_eq!((ssh.action.as_str(), ssh.port.as_deref(), ssh.protocol.as_deref()), ("limit", Some("22"), Some("tcp")));
        assert_eq!(ssh.owner(), Some(Owner::Ssh));
        assert_eq!(ssh.delete.as_deref(), Some("limit 22/tcp"));
        let cf = rule("allow from 173.245.48.0/20 to any port 80,443 proto tcp comment 'Cloudflare'");
        assert_eq!((cf.from.as_deref(), cf.port.as_deref(), cf.protocol.as_deref()), (Some("173.245.48.0/20"), Some("80,443"), Some("tcp")));
        assert_eq!(cf.owner(), Some(Owner::Cloudflare));
        let app = rule("allow 'Nginx Full'");
        assert_eq!((app.app.as_deref(), app.port.as_deref()), (Some("Nginx Full"), None));
        assert_eq!(app.delete.as_deref(), Some("allow 'Nginx Full'"));
        let all = rule("deny from 198.51.100.7");
        assert_eq!((all.from.as_deref(), all.port.as_deref()), (Some("198.51.100.7"), None));
        let range = rule("allow 27000:27015/udp comment 'game'");
        assert_eq!((range.port.as_deref(), range.protocol.as_deref(), range.comment.as_deref()), (Some("27000:27015"), Some("udp"), Some("game")));
        let iface = rule("allow in on eth0 to any port 9000");
        assert_eq!((iface.interface.as_deref(), iface.port.as_deref()), (Some("eth0"), Some("9000")));
        assert!(!rule("allow out 53").incoming);
        assert_eq!(parse_rule("route allow 80"), None);
        // Something this tool does not pass to a shell is listed, but left for the terminal.
        assert_eq!(rule("allow from 1.2.3.4 to any port 22 $(reboot)").delete, None);
        assert_eq!(rule("allow 80 comment 'it''s'").delete.as_deref(), Some("allow 80"));
    }

    #[test]
    fn networks_and_ports() {
        assert!(network_contains("203.0.113.0/24", "203.0.113.9"));
        assert!(!network_contains("203.0.113.0/24", "203.0.114.9"));
        assert!(network_contains("0.0.0.0/0", "8.8.8.8"));
        assert!(network_contains("2001:db8::/32", "2001:db8:1::5"));
        assert!(!network_contains("2001:db8::/32", "203.0.113.9"));
        assert!(ports_contain("80,443", 443) && ports_contain("2000:2300", 2222) && !ports_contain("80,443", 22));
        assert_eq!(port_problem("22"), None);
        assert_eq!(port_problem("27000:27015"), None);
        assert!(port_problem("0").is_some() && port_problem("70000").is_some() && port_problem("30:20").is_some() && port_problem("22;rm").is_some());
    }

    fn new(action: &str, port: &str, protocol: &str, from: &str) -> NewRule {
        NewRule { action: action.into(), port: port.into(), protocol: protocol.into(), from: from.into(), comment: String::new() }
    }

    #[test]
    fn new_rules_are_checked() {
        let client = Some("203.0.113.9");
        assert_eq!(new("allow", "8080", "tcp", "").problem(&[22], client), None);
        assert_eq!(new("allow", "8080", "tcp", "").command(), "ufw allow proto tcp from any to any port 8080");
        assert_eq!(new("allow", "", "", "198.51.100.0/24").problem(&[22], client), None);
        assert!(new("allow", "", "", "").problem(&[22], client).is_some(), "every port from anywhere");
        assert!(new("allow", "27000:27015", "", "").problem(&[22], client).is_some(), "a range needs a protocol");
        assert!(new("limit", "2222", "udp", "").problem(&[22], client).is_some());
        assert!(new("allow", "80", "tcp", "not-an-ip").problem(&[22], client).is_some());
        let mut commented = new("allow", "3000", "tcp", "");
        commented.comment = "x'; reboot".into();
        assert!(commented.problem(&[22], client).is_some());
        commented.comment = "Game (staff)".into();
        assert_eq!(commented.command(), "ufw allow proto tcp from any to any port 3000 comment 'Game (staff)'");
        // A deny rule comes first, and may not block this computer's SSH.
        assert_eq!(new("deny", "", "", "198.51.100.7").command(), "ufw prepend deny from 198.51.100.7");
        assert_eq!(new("deny", "", "", "198.51.100.7").problem(&[22], client), None);
        assert!(new("deny", "", "", "203.0.113.0/24").problem(&[22], client).is_some());
        assert!(new("reject", "22", "tcp", "").problem(&[22], client).is_some());
        assert_eq!(new("deny", "3306", "tcp", "").problem(&[22], client), None);
    }

    #[test]
    fn ssh_stays_open() {
        let state = parse_state(
            "installed=yes\nactive=yes\nssh=22 \nrule=limit 22/tcp comment 'Rate limit for openssh server'\n\
             rule=allow from 173.245.48.0/20 to any port 80,443 proto tcp comment 'Cloudflare'\nrule=allow 2222/udp\n",
        );
        let state = FirewallState { client_ip: Some("203.0.113.9".into()), ..state };
        assert_eq!(state.rules.len(), 3);
        assert!(state.removal_problem(&[0], &[]).is_some());
        assert_eq!(state.removal_problem(&[1, 2], &[]), None);
        // Another rule for 22 first: then the old one may go.
        assert_eq!(state.removal_problem(&[0], &[new("allow", "22", "tcp", "203.0.113.0/24")]), None);
        assert!(state.removal_problem(&[0], &[new("allow", "22", "tcp", "198.51.100.0/24")]).is_some());
    }

    #[test]
    fn the_apply_script_adds_first() {
        let state = parse_state("rule=allow 8080\nrule=allow 'Nginx Full'\n");
        let removed: Vec<&Rule> = state.rules.iter().collect();
        let script = apply_script(&removed, &[new("allow", "8443", "tcp", "")]);
        let add = script.find("ufw allow proto tcp from any to any port 8443").unwrap();
        let delete = script.find("ufw --force delete allow 8080").unwrap();
        assert!(add < delete);
        assert!(script.contains("ufw --force delete allow 'Nginx Full'"));
    }
}
