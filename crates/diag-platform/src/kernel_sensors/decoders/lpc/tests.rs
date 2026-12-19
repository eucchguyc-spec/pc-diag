use super::*;
use channels::counter;

#[test]
fn chip_identity_controls_counts_and_saturating_counter_decoding() {
    for id in [
        0xc803, 0xc911, 0xd121, 0xd352, 0xd423, 0xd451, 0xd42b, 0xd802,
    ] {
        assert_eq!(identify(id).unwrap().layout, Layout::Nct);
    }
    for id in [
        0x8613, 0x8620, 0x8625, 0x8628, 0x8655, 0x8665, 0x8686, 0x8688, 0x8689, 0x8728, 0x8733,
    ] {
        assert_eq!(identify(id).unwrap().layout, Layout::Ite);
    }
    for id in [0, 0xffff, 0xd42c, 0x8792] {
        assert!(identify(id).is_none());
    }
    assert_eq!(counter(Layout::Nct, 42, 6), Some(1000));
    assert_eq!(counter(Layout::Ite, 2, 163), Some(1000));
    assert_eq!(counter(Layout::Esio, 3, 232), Some(1000));
    for layout in [Layout::Nct, Layout::Ite, Layout::Esio] {
        assert_eq!(counter(layout, 0, 0), None);
        assert_eq!(counter(layout, 255, 255), None);
    }
}

#[derive(Default)]
struct Fake {
    id: u16,
    ldn: i64,
    slot: i64,
    register: i64,
    bank: i64,
    selects: Vec<i64>,
    exits: usize,
    fail_bars: bool,
    fail_read: bool,
}

impl Transport for Fake {
    fn request(
        &mut self,
        module: &'static str,
        function: &'static str,
        input: &[i64],
        output: &mut [i64],
    ) -> Option<()> {
        assert_eq!(module, LPC);
        let value = match (function, input) {
            ("ioctl_select_slot", [s]) => {
                self.slot = *s;
                self.selects.push(*s);
                return Some(());
            }
            ("ioctl_find_bars", []) => {
                self.ldn = 255;
                return (!self.fail_bars).then_some(());
            }
            ("ioctl_superio_inb", [7]) => self.ldn,
            ("ioctl_superio_inb", [0x30]) => 1,
            ("ioctl_superio_inw", [0x20]) if self.slot == 1 => self.id.into(),
            ("ioctl_superio_inw", [0x20]) => 0xffff,
            ("ioctl_superio_inw", [0x60]) => 0x290,
            ("ioctl_superio_outb", [7, n]) => {
                self.ldn = *n;
                return Some(());
            }
            ("ioctl_superio_outb", [2, 2]) => {
                self.exits += 1;
                return Some(());
            }
            ("ioctl_pio_outb", [0x2e | 0x4e, 0xaa]) => {
                self.exits += 1;
                return Some(());
            }
            ("ioctl_pio_outb", [0x2e | 0x4e, 0x87 | 1 | 0x55]) => return Some(()),
            ("ioctl_pio_outb", [0x295, r]) => {
                self.register = *r;
                return Some(());
            }
            ("ioctl_pio_outb", [0x296, n]) if self.register == 0x4e => {
                self.bank = *n;
                return Some(());
            }
            ("ioctl_pio_outb", [0x294, n]) if self.id == 0xd592 => {
                self.bank = *n;
                return Some(());
            }
            ("ioctl_pio_inb", [0x294]) => self.bank,
            ("ioctl_pio_inb", [0x295]) => self.register,
            ("ioctl_pio_inb", [0x296]) if matches!(self.id, 0x8689 | 0x8665) => match self.register
            {
                0x58 => 0x90,
                0 => 0x10,
                0x0c => 0x00,
                0x0d => 163,
                0x18 => 2,
                0x20 => 100,
                0x21 => 167,
                0x22 | 0x23 if self.id == 0x8665 => 183,
                0x22 | 0x23 => 167,
                0x27 => 151,
                0x2d => 51,
                _ => 0xff,
            },
            ("ioctl_pio_inb", [0x296]) => match (self.bank, self.register) {
                (_, _) if self.fail_read => return None,
                (_, 0x4e) if self.id != 0xd592 => self.bank,
                (0x80, 0x4f) => 0x5c,
                (0, 0x4f) => 0xa3,
                (4, 0xb0) => 42,
                (4, 0xb1) => 6,
                (4, 0x90) => 37,
                (4, 0x80) => 150,
                (4, 0x81 | 0x84) => 125,
                (4, 0x83) => 206,
                (1, 4) => 47,
                (1, 5) => 128,
                (1, 0x20 | 0x22) => 62,
                (1, 0x21 | 0x23) => 0x80,
                (1, 0x24) => 75,
                (1, 0x25) => 0,
                (1, 0x28) => 70,
                (1, 0x29) => 0,
                (1, 0x30) => 206,
                (1, 0x31) => 0x40,
                (1, 0x40) => 3,
                (1, 0x41) => 232,
                (1, 0x44..=0x46) => 0,
                (1, 0x47) => 30,
                _ => 0xff,
            },
            _ => panic!("unexpected monitor operation {function} {input:?}"),
        };
        output[0] = value;
        Some(())
    }
}

#[test]
fn it8689_uses_checked_tacho_pairs_and_verified_board_routing() {
    let mut io = Fake {
        id: 0x8689,
        ldn: 6,
        ..Default::default()
    };
    let device = discover(&mut io).unwrap();
    // Secondary controller was already selected. Preserve its configuration.
    assert_eq!((io.ldn, io.exits), (6, 2));
    let routing = Routing::identify(
        io.id,
        "Gigabyte Technology Co., Ltd.",
        "B650 AORUS ELITE AX",
    );
    let mut out = KernelSensorSnapshot::default();
    channels::sample(&mut io, device, routing, &mut out);
    assert_eq!(out.fans.len(), 1);
    assert_eq!((&*out.fans[0].label, out.fans[0].rpm), ("CPU_FAN", 1000));
    assert_eq!(out.board_temps.len(), 1);
    assert_eq!(
        (&*out.board_temps[0].label, out.board_temps[0].celsius),
        ("VRM MOS", 51.)
    );
}

#[test]
fn unsupported_device_does_not_receive_another_vendor_configuration() {
    let mut io = Fake {
        id: 0xabcd,
        ldn: 6,
        ..Default::default()
    };
    assert!(discover(&mut io).is_none());
    assert_eq!((io.ldn, io.exits), (6, 3));
}

#[test]
fn nct_restores_selectors_and_never_writes_fan_data() {
    let mut io = Fake {
        id: 0xd42b,
        bank: 3,
        ldn: 5,
        ..Default::default()
    };
    let device = discover(&mut io).unwrap();
    assert_eq!(io.selects, [0, 1]);
    assert_eq!((io.ldn, io.exits), (5, 3));
    let mut out = KernelSensorSnapshot::default();
    channels::sample(&mut io, device, Routing::Generic, &mut out);
    assert_eq!(io.bank, 3);
    assert_eq!(out.fans.len(), 1);
    assert_eq!((&*out.fans[0].label, out.fans[0].rpm), ("Fan #1", 1000));
    assert_eq!(out.board_temps.len(), 1);
    assert_eq!(out.board_temps[0].celsius, 37.);
}

#[test]
fn failed_bar_discovery_restores_selection_and_exits_configuration() {
    let mut io = Fake {
        id: 0xd42b,
        ldn: 5,
        slot: 1,
        fail_bars: true,
        ..Default::default()
    };
    let result = Config {
        io: &mut io,
        port: 0x4e,
        mode: Mode::Nct,
        previous: None,
        empty: false,
    }
    .probe();
    assert!(result.is_none());
    assert_eq!((io.ldn, io.exits), (5, 1));
}

#[test]
fn esio_validates_board_never_forces_page_and_releases_after_error() {
    let mut io = Fake {
        id: 0xd592,
        bank: 0xff,
        ..Default::default()
    };
    let device = discover(&mut io).unwrap();
    let routing = Routing::identify(
        io.id,
        "Micro-Star International Co., Ltd.",
        "PRO B660M-A WIFI DDR4 (MS-7D43)",
    );
    assert_eq!(routing, Routing::MsiIntel);
    assert_eq!(Routing::identify(0xd42b, "MSI", "Z690"), Routing::Generic);
    assert_eq!(Routing::identify(io.id, "MSI", "Z890"), Routing::Generic);
    let mut out = KernelSensorSnapshot::default();
    channels::sample(&mut io, device, routing, &mut out);
    assert_eq!(out.cpu_vcore_v, Some(1.2));
    check_rails(&out);
    assert_eq!(out.fans.len(), 1);
    assert_eq!((&*out.fans[0].label, out.fans[0].rpm), ("CPU_FAN", 1000));
    assert_eq!(
        out.rejected_fans
            .iter()
            .take(3)
            .map(|f| (f.label.as_str(), f.rpm))
            .collect::<Vec<_>>(),
        [("PUMP_FAN", 0xffff), ("SYS_FAN1", 0), ("SYS_FAN2", 30)]
    );
    assert_eq!(
        (&*out.board_temps[0].label, out.board_temps[0].celsius),
        ("VRM MOS", 47.5)
    );
    assert_eq!(io.bank, 0xff);
    io.fail_read = true;
    channels::sample(&mut io, device, routing, &mut out);
    assert_eq!(io.bank, 0xff);
    io.bank = 3;
    channels::sample(&mut io, device, routing, &mut out);
    assert_eq!(io.bank, 3);
}

fn check_rails(out: &KernelSensorSnapshot) {
    assert_eq!(out.voltages.len(), 4);
    for (label, expected) in [("+3.3V", 3.3), ("+5V", 5.), ("+12V", 12.)] {
        let value = out
            .voltages
            .iter()
            .find(|v| v.label == label)
            .unwrap()
            .volts;
        assert!((value - expected).abs() < 0.05, "{label} = {value}");
    }
}

#[test]
fn board_specific_dividers_are_applied_only_after_chip_and_board_match() {
    for (chip, maker, product, expected) in [
        (
            0x8689,
            "Gigabyte Technology Co., Ltd.",
            "B650 AORUS ELITE AX",
            1.2,
        ),
        (0x8665, "ASUSTeK COMPUTER INC.", "PRIME X370-PRO", 1.09),
        (
            0xd42b,
            "ASUSTeK COMPUTER INC.",
            "ROG MAXIMUS Z690 HERO",
            1.2,
        ),
        (
            0xd42b,
            "ASUSTeK COMPUTER INC.",
            "TUF GAMING B760M-PLUS WIFI D4",
            1.33235,
        ),
        (0xd592, "MSI", "B650M GAMING PLUS WIFI", 1.12),
    ] {
        let mut io = Fake {
            id: chip,
            bank: 0xff,
            ..Default::default()
        };
        if chip == 0xd42b {
            io.bank = 2;
        }
        let device = discover(&mut io).unwrap();
        let mut out = KernelSensorSnapshot::default();
        channels::sample(
            &mut io,
            device,
            Routing::identify(chip, maker, product),
            &mut out,
        );
        check_rails(&out);
        assert!((out.cpu_vcore_v.unwrap() - expected).abs() < 0.0001);
        let mut unknown = KernelSensorSnapshot::default();
        channels::sample(
            &mut io,
            device,
            Routing::identify(chip, "Unknown", product),
            &mut unknown,
        );
        assert!(unknown.cpu_vcore_v.is_none());
        assert!(
            unknown
                .voltages
                .iter()
                .all(|v| chip == 0xd42b && v.label == "+3.3V")
        );
    }
}

#[test]
fn msi_family_name_alone_never_selects_a_voltage_divider() {
    let mut io = Fake {
        id: 0xd592,
        bank: 0xff,
        ..Default::default()
    };
    let device = discover(&mut io).unwrap();
    let mut out = KernelSensorSnapshot::default();
    channels::sample(
        &mut io,
        device,
        Routing::identify(0xd592, "MSI", "Generic B660"),
        &mut out,
    );
    assert!(out.voltages.is_empty());
}
