# SigmaOS-network

Network manager for SigmaOS — link state, connection profiles, and
address configuration across interfaces. Debian-track counterpart to
NetworkManager/ifupdown/systemd-networkd.

- **Category:** System
- **Language:** Rust

## Model

`NetworkManager` holds `Interface` records keyed by name. Each interface
has a `LinkState` (up/down), an `AddressMode` (`Dhcp` or `Static` with
CIDR/gateway/DNS), an optional address, and an optional Wi-Fi `ssid`.
`validate_cidr` and `validate_interface_name` guard the inputs.

The manager seeds `eth0`, `wlan0`, and a pre-up `lo` (127.0.0.1) in the
CLI binary. `online()` reports whether any interface is up with an
address.

## CLI

```
sigmaos-network status                              # interface table
sigmaos-network online                              # online|offline
sigmaos-network up <iface> / down <iface>
sigmaos-network dhcp <iface>                        # DHCPv4 mode
sigmaos-network set <iface> --ip <CIDR> [--gateway <gw>] [--dns <d1,d2>]
sigmaos-network connect <iface> <ssid> [--password <pw>]
sigmaos-network disconnect <iface>
```

`connect` brings the interface up before associating. DNS accepts a
comma-separated list.

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

Part of the SigmaOS multi-repository component ecosystem.

## What's next

- Harden edge cases, extend differential tests against the reference behavior, and wire the component into the ISO image / dependent suites.
- Agent entry points: `AGENTS.md` (rules), `STATUS.md` (current state + fleet connections), `COMPONENT.toml` (contract), `wiki/` (full docs).

## See Also

- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet connector & registry
- [SigmaOS-meta](https://github.com/AaryanSinghChauhan09/SigmaOS-meta) — fleet status & agent guide
- [SigmaOS-ISO](https://github.com/AaryanSinghChauhan09/SigmaOS-ISO) — bootable images + installers

## Depends on

- [SigmaOS-kernel](https://github.com/AaryanSinghChauhan09/SigmaOS-kernel) — Kernel interface for SigmaOS userspace — read-only inspection: release/version, boot cmdline, loaded modules, sysctl params, feature probes (namespaces, cgroups, eBPF, io_uring, LSM)
