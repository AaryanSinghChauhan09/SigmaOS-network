// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! sigmaos-network — network manager for SigmaOS.
//! Debian equivalent: network-manager / ifupdown / systemd-networkd

use std::collections::HashMap;
use std::env;
use std::fmt;
use std::process::ExitCode;

// ── Types ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum LinkState {
    Up,
    Down,
    Unknown,
}

impl fmt::Display for LinkState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Up => write!(f, "UP"),
            Self::Down => write!(f, "DOWN"),
            Self::Unknown => write!(f, "UNKNOWN"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AddressMode {
    Dhcp,
    Static {
        cidr: String,
        gateway: Option<String>,
    },
}

impl fmt::Display for AddressMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dhcp => write!(f, "dhcp"),
            Self::Static { cidr, .. } => write!(f, "static/{cidr}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Interface {
    pub name: String,
    pub state: LinkState,
    pub mode: AddressMode,
    pub address: Option<String>,
    pub dns: Vec<String>,
    pub ssid: Option<String>,
    pub mtu: u16,
}

impl Interface {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            state: LinkState::Down,
            mode: AddressMode::Dhcp,
            address: None,
            dns: Vec::new(),
            ssid: None,
            mtu: 1500,
        }
    }
}

// ── Validation ────────────────────────────────────────────────────────────────

pub fn validate_cidr(cidr: &str) -> Result<(), String> {
    let parts: Vec<&str> = cidr.split('/').collect();
    if parts.len() != 2 {
        return Err(format!("invalid CIDR '{cidr}': expected address/prefix"));
    }
    let prefix: u8 = parts[1]
        .parse()
        .map_err(|_| format!("invalid prefix in '{cidr}'"))?;
    if prefix > 128 {
        return Err(format!("prefix {prefix} out of range (0–128)"));
    }
    Ok(())
}

pub fn validate_interface_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("interface name cannot be empty".into());
    }
    if name.len() > 15 {
        return Err(format!("interface name too long: '{name}' (max 15)"));
    }
    if name.contains(['/', ' ', ':']) {
        return Err(format!("invalid character in interface name '{name}'"));
    }
    Ok(())
}

// ── NetworkManager ────────────────────────────────────────────────────────────

#[derive(Debug, Default)]
pub struct NetworkManager {
    interfaces: HashMap<String, Interface>,
}

impl NetworkManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_interface(&mut self, iface: Interface) -> Result<(), String> {
        validate_interface_name(&iface.name)?;
        self.interfaces.insert(iface.name.clone(), iface);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Interface> {
        self.interfaces.get(name)
    }
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Interface> {
        self.interfaces.get_mut(name)
    }

    pub fn up(&mut self, name: &str) -> Result<(), String> {
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        iface.state = LinkState::Up;
        Ok(())
    }

    pub fn down(&mut self, name: &str) -> Result<(), String> {
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        iface.state = LinkState::Down;
        iface.ssid = None;
        Ok(())
    }

    pub fn set_static(
        &mut self,
        name: &str,
        cidr: &str,
        gateway: Option<&str>,
        dns: &[String],
    ) -> Result<(), String> {
        validate_cidr(cidr)?;
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        iface.mode = AddressMode::Static {
            cidr: cidr.into(),
            gateway: gateway.map(Into::into),
        };
        iface.address = Some(cidr.split('/').next().unwrap_or(cidr).into());
        iface.dns = dns.to_vec();
        Ok(())
    }

    pub fn set_dhcp(&mut self, name: &str) -> Result<(), String> {
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        iface.mode = AddressMode::Dhcp;
        iface.address = Some("dhcp-pending".into());
        Ok(())
    }

    pub fn connect_wifi(
        &mut self,
        name: &str,
        ssid: &str,
        _password: Option<&str>,
    ) -> Result<(), String> {
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        if iface.state != LinkState::Up {
            return Err(format!("interface '{name}' is down — bring it up first"));
        }
        iface.ssid = Some(ssid.into());
        Ok(())
    }

    pub fn disconnect(&mut self, name: &str) -> Result<(), String> {
        let iface = self
            .interfaces
            .get_mut(name)
            .ok_or_else(|| format!("unknown interface: '{name}'"))?;
        iface.ssid = None;
        Ok(())
    }

    pub fn list(&self) -> Vec<&Interface> {
        let mut v: Vec<_> = self.interfaces.values().collect();
        v.sort_by_key(|i| &i.name);
        v
    }

    pub fn online(&self) -> bool {
        self.interfaces
            .values()
            .any(|i| i.state == LinkState::Up && i.address.is_some())
    }
}

// ── ifupdown (/etc/network/interfaces) ────────────────────────────────────────

/// One stanza from an interfaces(5) file.
#[derive(Debug, Clone, PartialEq)]
pub struct IfaceStanza {
    pub iface: String,
    pub family: String,
    pub auto: bool,
    pub options: HashMap<String, String>,
}

/// Parse an interfaces(5) file: `iface`, `auto`/`allow-*`, and `key value`
/// option lines. `#` comments and blank lines are ignored.
pub fn parse_interfaces(text: &str) -> Result<Vec<IfaceStanza>, String> {
    let mut stanzas: Vec<IfaceStanza> = Vec::new();
    let mut auto_names: Vec<String> = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("iface") => {
                let name = parts
                    .next()
                    .ok_or_else(|| format!("line {}: 'iface' missing name", lineno + 1))?;
                let family = parts
                    .next()
                    .ok_or_else(|| format!("line {}: 'iface' missing family", lineno + 1))?;
                // ifupdown: `iface <name> <family> <method>` — method is
                // optional (e.g. `iface eth0 inet manual` may omit it).
                let method = parts.next();
                let mut options = HashMap::new();
                if let Some(m) = method {
                    options.insert("inet".into(), m.into());
                }
                stanzas.push(IfaceStanza {
                    iface: name.into(),
                    family: family.into(),
                    auto: false,
                    options,
                });
            }
            Some("auto") | Some("allow-auto") | Some("allow-hotplug") => {
                // `auto` lines usually precede their stanza — defer marking.
                auto_names.extend(parts.map(str::to_string));
            }
            Some(key) => {
                let value = parts.collect::<Vec<_>>().join(" ");
                if value.is_empty() {
                    return Err(format!("line {}: option '{key}' missing value", lineno + 1));
                }
                let s = stanzas.last_mut().ok_or_else(|| {
                    format!(
                        "line {}: option '{key}' before any iface stanza",
                        lineno + 1
                    )
                })?;
                s.options.insert(key.into(), value);
            }
            None => {}
        }
    }
    for name in &auto_names {
        if let Some(s) = stanzas.iter_mut().find(|s| s.iface == *name) {
            s.auto = true;
        }
    }
    Ok(stanzas)
}

/// Convert a dotted-quad IPv4 netmask to a prefix length.
pub fn netmask_to_prefix(mask: &str) -> Result<u8, String> {
    let octets: Vec<u8> = mask
        .split('.')
        .map(|o| o.parse::<u8>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid netmask '{mask}'"))?;
    if octets.len() != 4 {
        return Err(format!("invalid netmask '{mask}': expected 4 octets"));
    }
    let bits: u32 = octets
        .iter()
        .fold(0u32, |acc, o| (acc << 8) | u32::from(*o));
    let inv = !bits;
    if inv != 0 && inv & (inv + 1) != 0 {
        return Err(format!("non-contiguous netmask '{mask}'"));
    }
    Ok(bits.count_ones() as u8)
}

/// Apply parsed stanzas to a NetworkManager: inet stanzas become interfaces
/// with static (address+netmask+gateway) or dhcp configuration.
pub fn apply_interfaces(m: &mut NetworkManager, text: &str) -> Result<Vec<String>, String> {
    let stanzas = parse_interfaces(text)?;
    let mut applied = Vec::new();
    for s in stanzas {
        if s.family != "inet" {
            continue;
        }
        validate_interface_name(&s.iface)?;
        if m.get(&s.iface).is_none() {
            m.add_interface(Interface::new(&s.iface))?;
        }
        if let Some(method) = s.options.get("inet") {
            match method.as_str() {
                "dhcp" | "dhcp6" | "auto" => {
                    m.set_dhcp(&s.iface)?;
                }
                "loopback" => {
                    m.set_static(&s.iface, "127.0.0.1/8", None, &[])?;
                }
                "static" | "manual" => {
                    match (s.options.get("address"), s.options.get("netmask")) {
                        (Some(address), Some(netmask)) => {
                            let prefix = netmask_to_prefix(netmask)?;
                            let cidr = format!("{address}/{prefix}");
                            let gw = s.options.get("gateway").map(String::as_str);
                            let dns: Vec<String> = s
                                .options
                                .get("dns-nameservers")
                                .map(|d| d.split_whitespace().map(str::to_string).collect())
                                .unwrap_or_default();
                            m.set_static(&s.iface, &cidr, gw, &dns)?;
                        }
                        // `manual` stanzas may omit addressing; register only.
                        _ if method == "manual" => {}
                        _ => {
                            return Err(format!(
                                "{}: static stanza missing 'address'/'netmask'",
                                s.iface
                            ));
                        }
                    }
                }
                other => return Err(format!("{}: unknown inet method '{other}'", s.iface)),
            }
        }
        if s.auto {
            m.up(&s.iface)?;
        }
        applied.push(s.iface);
    }
    Ok(applied)
}

fn default_manager() -> NetworkManager {
    let mut m = NetworkManager::new();
    m.add_interface(Interface::new("eth0")).ok();
    m.add_interface(Interface::new("wlan0")).ok();
    let mut lo = Interface::new("lo");
    lo.state = LinkState::Up;
    lo.address = Some("127.0.0.1".into());
    m.add_interface(lo).ok();
    m
}

fn opt(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

const USAGE: &str = "sigmaos-network — network manager\n\n\
     Usage:\n  \
       sigmaos-network status\n  \
       sigmaos-network up <iface>\n  \
       sigmaos-network down <iface>\n  \
       sigmaos-network dhcp <iface>\n  \
       sigmaos-network set <iface> --ip <CIDR> [--gateway <gw>] [--dns <d>]\n  \
       sigmaos-network connect <iface> <ssid> [--password <pw>]\n  \
       sigmaos-network disconnect <iface>\n  \
       sigmaos-network load <interfaces-file>\n  \
       sigmaos-network online";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("sigmaos-network: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        help();
    }

    let mut m = default_manager();

    let result: Result<(), String> = (|| -> Result<(), String> {
        match args[0].as_str() {
            "status" => {
                println!(
                    "{:<12} {:<8} {:<22} {:<8} SSID",
                    "INTERFACE", "STATE", "ADDRESS", "MODE"
                );
                for i in m.list() {
                    println!(
                        "{:<12} {:<8} {:<22} {:<8} {}",
                        i.name,
                        i.state,
                        i.address.as_deref().unwrap_or("-"),
                        i.mode,
                        i.ssid.as_deref().unwrap_or("-")
                    );
                }
                Ok(())
            }
            "online" => {
                println!("{}", if m.online() { "online" } else { "offline" });
                Ok(())
            }
            "up" => {
                let n = args.get(1).ok_or("up requires <iface>")?;
                m.up(n)
            }
            "down" => {
                let n = args.get(1).ok_or("down requires <iface>")?;
                m.down(n)
            }
            "dhcp" => {
                let n = args.get(1).ok_or("dhcp requires <iface>")?;
                m.set_dhcp(n)
            }
            "disconnect" => {
                let n = args.get(1).ok_or("disconnect requires <iface>")?;
                m.disconnect(n)
            }
            "set" => {
                let n = args.get(1).ok_or("set requires <iface>")?;
                let cidr = opt(&args, "--ip").ok_or("set requires --ip")?;
                let gw = opt(&args, "--gateway");
                let dns_s = opt(&args, "--dns").unwrap_or_default();
                let dns: Vec<String> = if dns_s.is_empty() {
                    vec![]
                } else {
                    dns_s.split(',').map(str::to_string).collect()
                };
                m.set_static(n, &cidr, gw.as_deref(), &dns)
            }
            "connect" => {
                let n = args.get(1).ok_or("connect requires <iface>")?;
                let ssid = args.get(2).ok_or("connect requires <ssid>")?;
                m.up(n).ok();
                m.connect_wifi(n, ssid, opt(&args, "--password").as_deref())
            }
            "load" => {
                let path = args.get(1).ok_or("load requires <interfaces-file>")?;
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read '{path}': {e}"))?;
                let names = apply_interfaces(&mut m, &text)?;
                for n in names {
                    println!("loaded {n}");
                }
                Ok(())
            }
            other => Err(format!("unknown command: '{other}'")),
        }
    })();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr() -> NetworkManager {
        let mut m = NetworkManager::new();
        m.add_interface(Interface::new("eth0")).unwrap();
        m.add_interface(Interface::new("wlan0")).unwrap();
        m
    }

    // ── validate_cidr ─────────────────────────────────────────────────────────

    #[test]
    fn cidr_valid_ipv4() {
        assert!(validate_cidr("192.168.1.0/24").is_ok());
    }
    #[test]
    fn cidr_valid_ipv6() {
        assert!(validate_cidr("::1/128").is_ok());
    }
    #[test]
    fn cidr_missing_prefix_fails() {
        assert!(validate_cidr("10.0.0.1").is_err());
    }
    #[test]
    fn cidr_prefix_too_large() {
        assert!(validate_cidr("10.0.0.1/129").is_err());
    }

    // ── validate_interface_name ───────────────────────────────────────────────

    #[test]
    fn iface_name_valid() {
        assert!(validate_interface_name("eth0").is_ok());
    }
    #[test]
    fn iface_name_empty_fails() {
        assert!(validate_interface_name("").is_err());
    }
    #[test]
    fn iface_name_too_long() {
        assert!(validate_interface_name("thisnameiswaytolong").is_err());
    }
    #[test]
    fn iface_name_slash_fails() {
        assert!(validate_interface_name("eth/0").is_err());
    }

    // ── up / down ─────────────────────────────────────────────────────────────

    #[test]
    fn up_transitions_to_up() {
        let mut m = mgr();
        assert!(m.up("eth0").is_ok());
        assert_eq!(m.get("eth0").unwrap().state, LinkState::Up);
    }

    #[test]
    fn down_transitions_to_down() {
        let mut m = mgr();
        m.up("eth0").unwrap();
        m.down("eth0").unwrap();
        assert_eq!(m.get("eth0").unwrap().state, LinkState::Down);
    }

    #[test]
    fn up_unknown_interface_fails() {
        let mut m = mgr();
        assert!(m.up("eth99").is_err());
    }

    // ── set_static ────────────────────────────────────────────────────────────

    #[test]
    fn set_static_stores_address() {
        let mut m = mgr();
        m.set_static("eth0", "192.168.1.10/24", Some("192.168.1.1"), &[])
            .unwrap();
        assert_eq!(
            m.get("eth0").unwrap().address.as_deref(),
            Some("192.168.1.10")
        );
        assert!(matches!(
            m.get("eth0").unwrap().mode,
            AddressMode::Static { .. }
        ));
    }

    #[test]
    fn set_static_invalid_cidr_fails() {
        let mut m = mgr();
        assert!(m.set_static("eth0", "bad", None, &[]).is_err());
    }

    // ── dhcp ─────────────────────────────────────────────────────────────────

    #[test]
    fn set_dhcp_sets_mode() {
        let mut m = mgr();
        m.set_dhcp("eth0").unwrap();
        assert_eq!(m.get("eth0").unwrap().mode, AddressMode::Dhcp);
    }

    // ── wifi ─────────────────────────────────────────────────────────────────

    #[test]
    fn connect_wifi_requires_up() {
        let mut m = mgr();
        assert!(m.connect_wifi("wlan0", "Net", None).is_err());
        assert!(m
            .connect_wifi("wlan0", "Net", None)
            .unwrap_err()
            .contains("down"));
    }

    #[test]
    fn connect_wifi_sets_ssid() {
        let mut m = mgr();
        m.up("wlan0").unwrap();
        m.connect_wifi("wlan0", "MyNet", None).unwrap();
        assert_eq!(m.get("wlan0").unwrap().ssid.as_deref(), Some("MyNet"));
    }

    #[test]
    fn disconnect_clears_ssid() {
        let mut m = mgr();
        m.up("wlan0").unwrap();
        m.connect_wifi("wlan0", "Net", None).unwrap();
        m.disconnect("wlan0").unwrap();
        assert!(m.get("wlan0").unwrap().ssid.is_none());
    }

    // ── online ────────────────────────────────────────────────────────────────

    #[test]
    fn online_false_when_no_address() {
        let m = mgr();
        assert!(!m.online());
    }

    #[test]
    fn online_true_after_dhcp_on_up_interface() {
        let mut m = mgr();
        m.up("eth0").unwrap();
        m.set_dhcp("eth0").unwrap();
        assert!(m.online());
    }

    // ── down clears ssid ──────────────────────────────────────────────────────

    #[test]
    fn down_clears_ssid() {
        let mut m = mgr();
        m.up("wlan0").unwrap();
        m.connect_wifi("wlan0", "Net", None).unwrap();
        m.down("wlan0").unwrap();
        assert!(m.get("wlan0").unwrap().ssid.is_none());
    }

    // ── ifupdown interfaces(5) ────────────────────────────────────────────────

    const IFACE_SAMPLE: &str = "\
# SigmaOS sample
auto lo eth0
iface lo inet loopback
iface eth0 inet static
    address 192.168.1.10
    netmask 255.255.255.0
    gateway 192.168.1.1
    dns-nameservers 1.1.1.1 8.8.8.8
iface wlan0 inet dhcp
";

    #[test]
    fn parse_interfaces_stanzas_aaa() {
        // Arrange / Act
        let stanzas = parse_interfaces(IFACE_SAMPLE).unwrap();

        // Assert
        assert_eq!(stanzas.len(), 3);
        assert_eq!(stanzas[0].iface, "lo");
        assert!(stanzas[0].auto);
        assert_eq!(stanzas[1].options["inet"], "static");
        assert_eq!(stanzas[1].options["address"], "192.168.1.10");
        assert_eq!(stanzas[2].options["inet"], "dhcp");
    }

    #[test]
    fn apply_interfaces_static_and_dhcp_aaa() {
        // Arrange
        let mut m = NetworkManager::new();

        // Act
        let applied = apply_interfaces(&mut m, IFACE_SAMPLE).unwrap();

        // Assert
        assert_eq!(applied, vec!["lo", "eth0", "wlan0"]);
        let eth0 = m.get("eth0").unwrap();
        assert_eq!(eth0.address.as_deref(), Some("192.168.1.10"));
        assert_eq!(eth0.dns, vec!["1.1.1.1", "8.8.8.8"]);
        assert!(matches!(
            eth0.mode,
            AddressMode::Static { ref cidr, .. } if cidr == "192.168.1.10/24"
        ));
        assert_eq!(eth0.state, LinkState::Up); // auto eth0
        assert_eq!(m.get("wlan0").unwrap().mode, AddressMode::Dhcp);
    }

    #[test]
    fn apply_interfaces_missing_netmask_fails_aaa() {
        // Arrange
        let mut m = NetworkManager::new();
        let bad = "iface eth9 inet static\n    address 10.0.0.5\n";

        // Act
        let res = apply_interfaces(&mut m, bad);

        // Assert
        assert!(res.unwrap_err().contains("netmask"));
    }

    #[test]
    fn netmask_to_prefix_valid_aaa() {
        assert_eq!(netmask_to_prefix("255.255.255.0").unwrap(), 24);
        assert_eq!(netmask_to_prefix("255.0.0.0").unwrap(), 8);
        assert_eq!(netmask_to_prefix("255.255.255.255").unwrap(), 32);
    }

    #[test]
    fn netmask_to_prefix_noncontiguous_fails_aaa() {
        assert!(netmask_to_prefix("255.0.255.0").is_err());
        assert!(netmask_to_prefix("not-a-mask").is_err());
    }

    #[test]
    fn parse_interfaces_option_before_iface_fails_aaa() {
        assert!(parse_interfaces("address 1.2.3.4\n").is_err());
    }
}
