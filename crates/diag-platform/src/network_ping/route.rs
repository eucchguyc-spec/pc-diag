//! Resolve once at session start and follow Windows' actual route to the
//! public IPv4 endpoint. Never infer wired/wireless from an adapter's name.
use super::{local, *};
use std::net::{SocketAddr, ToSocketAddrs};
use windows::Win32::{
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, SOCKADDR_INET},
};

fn unicast(ip: Ipv4Addr) -> bool {
    matches!(ip.octets()[0], 1..=223)
}

pub(super) fn address(text: &str) -> Result<Ipv4Addr, String> {
    text.parse::<Ipv4Addr>()
        .ok()
        .filter(|ip| unicast(*ip))
        .ok_or_else(|| format!("IPv4 單播位址無效 · {text}"))
}

fn resolve(name: &str) -> Result<Ipv4Addr, String> {
    if name.parse::<Ipv4Addr>().is_ok() {
        return address(name);
    }
    (name, 0)
        .to_socket_addrs()
        .map_err(|e| format!("DNS · {name} · {e}"))?
        .find_map(|s| match s {
            SocketAddr::V4(v) if unicast(*v.ip()) => Some(*v.ip()),
            _ => None,
        })
        .ok_or_else(|| format!("DNS · {name} · 無 IPv4 單播位址"))
}

fn sockaddr(ip: Ipv4Addr) -> SOCKADDR_INET {
    SOCKADDR_INET {
        Ipv4: SOCKADDR_IN {
            sin_family: AF_INET,
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(ip.octets()),
                },
            },
            ..Default::default()
        },
    }
}

fn next_hop(addr: &SOCKADDR_INET) -> Option<Ipv4Addr> {
    // SAFETY: the discriminant is the first field of either address format.
    if unsafe { addr.si_family } != AF_INET {
        return None;
    }
    // SAFETY: family confirmed IPv4. The address is in network byte order.
    let ip = Ipv4Addr::from(unsafe { addr.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
    unicast(ip).then_some(ip)
}

pub(super) fn interface(ip: Ipv4Addr) -> Option<u32> {
    let addr = sockaddr(ip);
    let mut index = 0;
    // SAFETY: the IPv4 socket address is initialized, aligned, and live.
    let result = unsafe { GetBestInterfaceEx((&raw const addr).cast(), &mut index) };
    (result == 0 && index != 0).then_some(index)
}

fn best(ip: Ipv4Addr) -> Result<MIB_IPFORWARD_ROW2, String> {
    let idx = interface(ip).ok_or_else(|| format!("IPv4 · {ip} · 找不到路由"))?;
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    // SAFETY: use the OS-selected interface with separate route/source
    // outputs. All pointers remain valid for this synchronous lookup.
    let rc = unsafe { GetBestRoute2(None, idx, None, &sockaddr(ip), 0, &mut row, &mut source) };
    if rc.0 != 0 || row.InterfaceIndex != idx {
        return Err(format!("GetBestRoute2 · {ip} · {}", rc.0));
    }
    if directed_broadcast(ip, row.DestinationPrefix.PrefixLength) {
        return Err(format!("IPv4 · {ip} · 不支援廣播位址"));
    }
    Ok(row)
}

fn directed_broadcast(ip: Ipv4Addr, prefix: u8) -> bool {
    if !(1..=30).contains(&prefix) {
        return false;
    }
    let host_mask = u32::MAX >> prefix;
    u32::from(ip) & host_mask == host_mask
}

// A tunnel can use two on-link /1 routes. The physical 0/0 still describes
// the local router. Do not infer it from the highest-priority /1 or a DNS IP.
fn choose_default(
    rows: &[MIB_IPFORWARD_ROW2],
    metric: impl Fn(&MIB_IPFORWARD_ROW2, Ipv4Addr) -> Option<u32>,
) -> Option<Ipv4Addr> {
    rows.iter()
        .filter(|row| {
            row.DestinationPrefix.PrefixLength == 0 && row.ValidLifetime != 0 && row.Loopback == 0
        })
        .filter_map(|row| {
            let gateway = next_hop(&row.NextHop)?;
            let cost = u64::from(row.Metric) + u64::from(metric(row, gateway)?);
            Some((cost, row.InterfaceIndex, gateway))
        })
        .min()
        .map(|v| v.2)
}

fn hardware_metric(path: &MIB_IPFORWARD_ROW2, gateway: Ipv4Addr) -> Option<u32> {
    // SAFETY: each OS route supplies the full LUID union value.
    let luid = unsafe { path.InterfaceLuid.Value };
    let row = local::row(luid, path.InterfaceIndex)?;
    if !local::active_hardware(&row) || interface(gateway) != Some(path.InterfaceIndex) {
        return None;
    }
    let mut info = MIB_IPINTERFACE_ROW {
        Family: AF_INET,
        InterfaceLuid: path.InterfaceLuid,
        ..Default::default()
    };
    // SAFETY: select this route's interface and family, read one owned row.
    if unsafe { GetIpInterfaceEntry(&mut info) }.0 != 0 {
        return None;
    }
    Some(info.Metric)
}

fn default_gateway() -> Option<Ipv4Addr> {
    struct Routes(*mut MIB_IPFORWARD_TABLE2);
    impl Drop for Routes {
        fn drop(&mut self) {
            // SAFETY: only constructed after the OS returned a valid table.
            unsafe { FreeMibTable(self.0.cast()) };
        }
    }
    let mut ptr = std::ptr::null_mut();
    // SAFETY: the API allocates the variable-length table on success.
    if unsafe { GetIpForwardTable2(AF_INET, &mut ptr) }.0 != 0 || ptr.is_null() {
        return None;
    }
    let table = Routes(ptr);
    // SAFETY: the kernel provides the count and initialized trailing
    // array. Use its raw field address, not the one-element array's extent.
    let rows = unsafe {
        std::slice::from_raw_parts(
            (&raw const (*table.0).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table.0).NumEntries as usize,
        )
    };
    choose_default(rows, hardware_metric)
}

fn route(config: &PingTestConfig, preview: bool) -> Result<PingRoute, String> {
    config.validate().map_err(|e| e.to_string())?;
    // Preview is a local route lookup only, never a DNS query or packet.
    let public = if preview && config.public_target.parse::<Ipv4Addr>().is_err() {
        Ipv4Addr::new(1, 1, 1, 1)
    } else {
        resolve(&config.public_target)?
    };
    let custom = if preview {
        None
    } else {
        config
            .custom_game_target
            .as_deref()
            .map(resolve)
            .transpose()?
    };
    let path = best(public)?;
    let mut warnings = Vec::new();
    // SAFETY: Value is the raw 64-bit LUID from the successful route query.
    let public_row = local::row(unsafe { path.InterfaceLuid.Value }, path.InterfaceIndex);
    let hardware = public_row.as_ref().is_some_and(local::active_hardware);
    let virtual_route = public_row.as_ref().is_some_and(|r| {
        matches!(r.Type, IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL)
            || (r.Type != IF_TYPE_SOFTWARE_LOOPBACK
                && r.InterfaceAndOperStatusFlags._bitfield & 1 == 0)
    });
    let gateway = if let Some(ip) = config.gateway_override.as_deref() {
        address(ip)?
    } else {
        let hop = next_hop(&path.NextHop);
        if hardware {
            hop.or_else(default_gateway)
        } else {
            default_gateway().or(hop)
        }
        .ok_or("未找到可用 IPv4 閘道，請指定 Gateway")?
    };
    let gateway_path = best(gateway)?;
    if let Some(ip) = custom
        && best(ip)?.InterfaceIndex != path.InterfaceIndex
    {
        warnings.push("遊戲目標與公網使用不同介面".into());
    }
    let split_route = path.InterfaceIndex != gateway_path.InterfaceIndex;
    if virtual_route {
        warnings.push(format!(
            "公網使用 VPN / 虛擬介面 #{}，公網延遲可能包含隧道開銷",
            path.InterfaceIndex
        ));
    }
    if split_route {
        warnings.push(format!(
            "Gateway #{} 與公網 #{} 路徑不同，網卡讀數只代表 Gateway 介面",
            gateway_path.InterfaceIndex, path.InterfaceIndex
        ));
    }
    // SAFETY: Value reads the documented full 64-bit LUID union member.
    let luid = unsafe { gateway_path.InterfaceLuid.Value };
    let row = local::row(luid, gateway_path.InterfaceIndex);
    let medium = if let Some(row) = row {
        local::initial(&row, preview)
    } else {
        ActiveNetworkMedium::Unknown
    };
    let lan_eee_enabled = if matches!(medium, ActiveNetworkMedium::WiredLan { .. }) && !preview {
        crate::wireless::lan_eee_enabled(luid)
    } else {
        None
    };
    Ok(PingRoute {
        gateway: gateway.to_string(),
        public_ip: if preview {
            config.public_target.clone()
        } else {
            public.to_string()
        },
        custom_ip: custom.map(|ip| ip.to_string()),
        interface_luid: luid,
        interface_index: gateway_path.InterfaceIndex,
        split_route,
        medium,
        lan_eee_enabled,
        warnings,
    })
}

pub fn detect(config: &PingTestConfig) -> Result<PingRoute, String> {
    route(config, false)
}

pub fn preview(config: &PingTestConfig) -> Result<PingRoute, String> {
    route(config, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_tunnel_keeps_the_active_physical_default_by_combined_cost() {
        fn entry(index: u32, metric: u32, prefix: u8, ip: Ipv4Addr) -> MIB_IPFORWARD_ROW2 {
            MIB_IPFORWARD_ROW2 {
                InterfaceIndex: index,
                Metric: metric,
                NextHop: sockaddr(ip),
                ValidLifetime: u32::MAX,
                DestinationPrefix: IP_ADDRESS_PREFIX {
                    PrefixLength: prefix,
                    ..Default::default()
                },
                ..Default::default()
            }
        }
        let router = Ipv4Addr::new(192, 0, 2, 1);
        let rows = [
            entry(4, 0, 1, Ipv4Addr::UNSPECIFIED),
            entry(4, 0, 1, Ipv4Addr::new(10, 0, 0, 2)),
            entry(7, 0, 0, Ipv4Addr::new(10, 0, 0, 1)),
            entry(22, 10, 0, router),
            entry(61, 0, 0, Ipv4Addr::new(203, 0, 113, 1)),
        ];
        // Interface 7 is down. 61 has the lowest route cost but a higher
        // interface metric. Neither /1 identifies a physical router.
        assert_eq!(
            choose_default(&rows, |r, _| match r.InterfaceIndex {
                7 => None,
                22 => Some(5),
                61 => Some(30),
                _ => Some(0),
            }),
            Some(router)
        );
        assert_eq!(choose_default(&rows[..2], |_, _| Some(0)), None);
        assert_eq!(choose_default(&rows, |_, _| None), None);
    }

    #[test]
    fn ipv4_network_order_and_unicast_filter() {
        let ip = Ipv4Addr::new(192, 168, 1, 254);
        assert_eq!(next_hop(&sockaddr(ip)), Some(ip));
        assert!(address("127.0.0.1").is_ok());
        for invalid in ["0.0.0.0", "0.0.0.3", "255.255.255.255", "239.1.2.3", "::1"] {
            assert!(address(invalid).is_err());
        }
        let end = Ipv4Addr::new(192, 168, 1, 255);
        assert!(directed_broadcast(end, 24));
        assert!(!directed_broadcast(end, 31));
        assert!(!directed_broadcast(end, 32));
        assert!(!directed_broadcast(end, 0));
    }
}
