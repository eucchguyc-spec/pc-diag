//! Header names are board-specific. Only name a header when both detected
//! chip and motherboard match a documented layout. See LibreHardwareMonitor
//! Hardware/Motherboard/SuperIOHardware.cs and Fred78290/nct6687d (MSI B660).
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Routing {
    #[default]
    Generic,
    Msi,
    MsiIntel,
    MsiB650,
    Gigabyte,
    Asus,
    AsusNct,
    AsusB760,
}
impl Routing {
    pub(super) fn from_board(id: u16) -> Self {
        let Some(board) = crate::smbios::read().ok().and_then(|info| info.baseboard) else {
            return Self::Generic;
        };
        Self::identify(id, &board.manufacturer, &board.product)
    }
    pub(super) fn identify(id: u16, maker: &str, name: &str) -> Self {
        let maker = maker.trim().to_ascii_uppercase();
        let name = name.trim().to_ascii_uppercase();
        let msi = maker.starts_with("MICRO-STAR") || maker == "MSI";
        let asus = maker.starts_with("ASUS");
        match (id, name.as_str()) {
            // NCT6687D monitor channels are routed differently on Intel and AM5.
            // Restrict voltage profiles to identified board + chip pairs.
            (
                0xd592,
                "PRO B660M-A WIFI DDR4 (MS-7D43)"
                | "PRO B660M-A WIFI DDR4"
                | "MAG B460M BAZOOKA (MS-7C83)"
                | "MEG Z790 GODLIKE MAX (MS-7D85)"
                | "MEG Z790 GODLIKE MAX",
            ) if msi => Self::MsiIntel,
            (0xd592, "B650M GAMING PLUS WIFI" | "B650M GAMING PLUS WIFI (MS-7E24)") if msi => {
                Self::MsiB650
            }
            (0xd592, product)
                if msi
                    && ["B660", "B650", "X670", "Z690", "Z790"]
                        .iter()
                        .any(|chipset| product.contains(chipset)) =>
            {
                Self::Msi
            }
            (
                0x8689,
                "B650 EAGLE AX"
                | "B650 AORUS ELITE"
                | "B650 AORUS ELITE AX"
                | "B650 AORUS ELITE V2"
                | "B650 AORUS ELITE AX V2"
                | "B650 AORUS ELITE AX ICE"
                | "B650 GAMING X AX"
                | "B650E AORUS ELITE AX ICE"
                | "B650M AORUS PRO"
                | "B650M AORUS PRO AX"
                | "B650M AORUS ELITE"
                | "B650M AORUS ELITE AX"
                | "B560M AORUS ELITE"
                | "B560M AORUS PRO"
                | "B560M AORUS PRO AX"
                | "B560I AORUS PRO AX",
            ) if maker.starts_with("GIGABYTE") => Self::Gigabyte,
            (0x8665, "PRIME X370-PRO") if asus => Self::Asus,
            (
                0xd42b,
                "TUF GAMING X570-PLUS (WI-FI)"
                | "ROG MAXIMUS Z690 HERO"
                | "ROG MAXIMUS XII FORMULA",
            ) if asus => Self::AsusNct,
            (0xd42b, "TUF GAMING B760M-PLUS WIFI D4") if asus => Self::AsusB760,
            _ => Self::Generic,
        }
    }

    pub(super) fn fan(self, n: usize) -> String {
        match (self, n) {
            (Self::Msi | Self::MsiIntel | Self::MsiB650 | Self::Gigabyte | Self::Asus, 0) => {
                "CPU_FAN".into()
            }
            (Self::Msi | Self::MsiIntel | Self::MsiB650, 1) => "PUMP_FAN".into(),
            (Self::Msi | Self::MsiIntel | Self::MsiB650, 2..=7) => format!("SYS_FAN{}", n - 1),
            (Self::Gigabyte, 1..=3) | (Self::Asus, 1..=2) => format!("SYS_FAN{n}"),
            (Self::Asus, 3) => "AIO_PUMP".into(),
            (Self::Asus, 4) => "CPU_OPT".into(),
            (Self::Asus, 5) => "W_PUMP".into(),
            _ => format!("Fan #{}", n + 1),
        }
    }
    pub(super) fn temperature(self, n: usize) -> String {
        let labels: &[&str] = match self {
            Self::Msi | Self::MsiIntel | Self::MsiB650 => &[
                "CPU",
                "Motherboard",
                "VRM MOS",
                "Chipset",
                "CPU Socket",
                "PCIe x1",
                "M.2 #1",
            ],
            Self::Gigabyte => &["Motherboard", "Chipset", "CPU", "PCIe x16", "VRM MOS"],
            Self::Asus => &["CPU", "Motherboard", "VRM MOS"],
            Self::Generic | Self::AsusNct | Self::AsusB760 => &[],
        };
        labels
            .get(n)
            .map_or_else(|| format!("TMPIN #{}", n + 1), |s| s.to_string())
    }
}
