//! JEDEC JC42.4 TSOD (big-endian at 18h..1fh) and DDR5 SPD5118
//! temperature-capable hubs (little-endian temperature at 50h..57h).
//! Register layouts and identities cross-checked against Linux hwmon's
//! jc42.c and spd5118.c. Never change hub page, mode or write protection.
use super::{IsabusMutexGuard, KernelSensorSnapshot, Transport, add_temperature};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Memory {
    identities: Vec<Device>,
    detected: Option<Instant>,
}

#[derive(Clone, Copy)]
enum Device {
    Tsod(u8),
    Hub(u8),
}

impl Memory {
    pub(super) fn sample(
        &mut self,
        io: &mut impl Transport,
        _isa: &IsabusMutexGuard,
        _smbus: &IsabusMutexGuard,
        out: &mut KernelSensorSnapshot,
    ) {
        let module = match out.cpu_vendor.as_str() {
            "Intel" => "SmbusI801.bin",
            "AMD" => "SmbusPIIX4.bin",
            _ => return,
        };
        let mut bus = Bus { io, module };
        // Do not repeatedly probe empty slots on every refresh. Identities
        // are private to this opt-in session and never survive a disconnect.
        if self
            .detected
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            self.identities.clear();
            for slot in 0..8 {
                if let Some(device) = bus.identify(slot) {
                    self.identities.push(device);
                }
            }
            self.detected = Some(Instant::now());
        }
        for &device in &self.identities {
            if let Some((slot, celsius)) = bus.read(device) {
                add_temperature(&mut out.dimm_temps, format!("DIMM #{}", slot + 1), celsius);
            }
        }
    }
}

struct Bus<'a, T> {
    io: &'a mut T,
    module: &'static str,
}
impl<T: Transport> Bus<'_, T> {
    fn word(&mut self, address: u8, register: u8) -> Option<u16> {
        u16::try_from(self.io.scalar(
            self.module,
            "ioctl_smbus_xfer",
            &[address.into(), 1, register.into(), 3],
        )?)
        .ok()
    }
    fn byte(&mut self, address: u8, register: u8) -> Option<u8> {
        u8::try_from(self.io.scalar(
            self.module,
            "ioctl_smbus_xfer",
            &[address.into(), 1, register.into(), 2],
        )?)
        .ok()
    }
    fn identify(&mut self, slot: u8) -> Option<Device> {
        let tsod = 0x18 + slot;
        if let Some(device) = self.word(tsod, 0x07)
            && let Some(maker) = self.word(tsod, 0x06)
            && known_tsod(maker.swap_bytes(), device.swap_bytes())
        {
            return Some(Device::Tsod(slot));
        }
        let hub = 0x50 + slot;
        if self.word(hub, 0)?.swap_bytes() != 0x5118 {
            return None;
        }
        let [bank, vendor] = self.word(hub, 3)?.to_le_bytes();
        if bank.count_ones() % 2 != 1
            || vendor.count_ones() % 2 != 1
            || matches!(vendor & 0x7f, 0 | 0x7f)
            || self.byte(hub, 5)? & 0xfe != 2
        {
            return None;
        }
        Some(Device::Hub(slot))
    }
    fn read(&mut self, device: Device) -> Option<(u8, f32)> {
        let (slot, raw, mask) = match device {
            Device::Tsod(slot) => (slot, self.word(0x18 + slot, 5)?.swap_bytes(), 0x1fff),
            Device::Hub(slot) => {
                let hub = 0x50 + slot;
                if self.byte(hub, 0x1a)? != 0 {
                    return None;
                }
                (slot, self.word(hub, 0x31)?, 0x1ffc)
            }
        };
        // Sign extend bit 12, discarding status bits. The two low bits
        // of the hub are reserved; TSOD has 1/16 C resolution.
        let units = ((raw & mask) << 3) as i16 >> 3;
        Some((slot, f32::from(units) / 16.))
    }
}

fn known_tsod(maker: u16, device: u16) -> bool {
    matches!(
        (maker, device >> 8),
        (
            0x1114 | 0x1c68 | 0x00b3 | 0x0054 | 0x1b09 | 0x1c85 | 0x104a,
            0x22
        ) | (0x00b3, 0x29 | 0x30)
            | (0x132d, 0x33)
    ) || matches!(
        (maker, device),
        (0x001f, 0x8201) | (0x104a, 0x0300 | 0x0200)
    ) || matches!(
        (maker, device & 0xfffc),
        (0x0054, 0x2000 | 0x2100) | (0x1131, 0xa200)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        data: Vec<(u8, u8, u8, i64)>,
    }
    impl Transport for Fake {
        fn request(
            &mut self,
            _: &'static str,
            function: &'static str,
            input: &[i64],
            output: &mut [i64],
        ) -> Option<()> {
            assert_eq!(function, "ioctl_smbus_xfer");
            assert_eq!(input.len(), 4);
            assert_eq!(input[1], 1);
            assert_eq!(output.len(), 1);
            output[0] = self
                .data
                .iter()
                .find(|&&(a, r, p, _)| input == [i64::from(a), 1, i64::from(r), i64::from(p)])?
                .3;
            Some(())
        }
    }

    #[test]
    fn tsod_requires_an_identity_and_ignores_alert_bits() {
        let mut io = Fake {
            data: vec![
                (0x19, 7, 3, 0x0122),
                (0x19, 6, 3, 0xb300),
                (0x19, 5, 3, 0x88e2),
                (0x1a, 7, 3, 0x0122),
                (0x1a, 6, 3, 0xffff),
            ],
        };
        let mut bus = Bus {
            io: &mut io,
            module: "SmbusI801.bin",
        };
        let slot = bus.identify(1).unwrap();
        assert_eq!(bus.read(slot), Some((1, 40.5)));
        assert!(bus.identify(2).is_none());
    }

    #[test]
    fn ddr5_must_be_a_temperature_capable_enabled_spd_hub() {
        let mut io = Fake {
            data: vec![
                (0x57, 0, 3, 0x1851),
                (0x57, 3, 3, 0x0180),
                (0x57, 5, 2, 2),
                (0x57, 0x1a, 2, 0),
                (0x57, 0x31, 3, 0x02c4),
            ],
        };
        let mut bus = Bus {
            io: &mut io,
            module: "SmbusPIIX4.bin",
        };
        let slot = bus.identify(7).unwrap();
        assert_eq!(bus.read(slot), Some((7, 44.25)));
        bus.io.data[3].3 = 1;
        assert!(bus.read(slot).is_none());
        bus.io.data[2].3 = 0;
        assert!(bus.identify(7).is_none());
    }
}
