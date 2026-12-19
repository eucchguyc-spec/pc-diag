//! JEDEC JC42.4 TSOD (big-endian at 18h..1fh) and DDR5 SPD5118
//! temperature-capable hubs (little-endian temperature at 50h..57h).
//! Register layouts and identities cross-checked against Linux hwmon's
//! jc42.c and spd5118.c. Never change hub page, mode or write protection.
use super::{IsabusMutexGuard, KernelSensorSnapshot, Transport, temperature};
use diag_model::{DimmThermalProbe, DimmThermalStatus as Status, TempReading};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Memory {
    identities: Vec<(DimmThermalProbe, Option<Device>)>,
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
        self.sample_bus(&mut bus, out);
    }

    fn sample_bus(&mut self, bus: &mut Bus<'_, impl Transport>, out: &mut KernelSensorSnapshot) {
        // Do not repeatedly probe empty slots on every refresh. Identities
        // are private to this opt-in session and never survive a disconnect.
        if self
            .detected
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            self.identities.clear();
            for slot in 0..8 {
                let mut probe = DimmThermalProbe {
                    index: slot + 1,
                    ..Default::default()
                };
                let device = bus.identify(slot, &mut probe);
                // Keep failed attempts for diagnosis. They are not evidence
                // of populated slots and must never create extra sensor rows.
                self.identities.push((probe, device));
            }
            self.detected = Some(Instant::now());
        }
        for &(mut probe, device) in &self.identities {
            // Cache identity only. A failed read must not reuse a previous
            // observation, even if the probe is still present.
            if let Some(device) = device {
                probe.status = match bus.read(device) {
                    Ok(celsius) => {
                        out.dimm_temps.push(TempReading {
                            label: format!("DIMM #{}", probe.index),
                            celsius,
                        });
                        Status::Valid
                    }
                    Err(status) => status,
                };
            }
            out.dimm_probes.push(probe);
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
    fn identify(&mut self, slot: u8, probe: &mut DimmThermalProbe) -> Option<Device> {
        let tsod = 0x18 + slot;
        let hub = 0x50 + slot;
        let header = self.word(hub, 0);
        probe.spd_header = header;
        if header != Some(0x1851) {
            probe.ddr4_spd_thermal = self.ddr4_thermal_flag(hub, probe);
            probe.status = match probe.ddr4_spd_thermal {
                Some(true) => Status::Advertised,
                Some(false) => Status::NotAdvertised,
                None => Status::Unknown,
            };
        }
        // The sensor has its own address. Real telemetry takes precedence
        // even when the EEPROM is inaccessible or its declaration is wrong.
        if let Some(device) = self.word(tsod, 7).map(u16::swap_bytes)
            && device != 0xffff
            && let Some(maker) = self.word(tsod, 6).map(u16::swap_bytes)
            && !matches!(maker, 0 | 0xffff)
        {
            probe.tsod_device = Some(device);
            probe.tsod_manufacturer = Some(maker);
            if known_tsod(maker, device) {
                return Some(Device::Tsod(slot));
            }
            probe.status = Status::Unrecognized;
        }
        if header?.swap_bytes() != 0x5118 {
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

    // JEDEC 21-C Annex L, bytes 0, 1, 2 and 14. Never switch EEPROM
    // pages. Require a coherent DDR4 base header before interpreting bit 7.
    fn ddr4_thermal_flag(&mut self, address: u8, probe: &mut DimmThermalProbe) -> Option<bool> {
        probe.spd_memory_type = self.byte(address, 2);
        if probe.spd_memory_type != Some(0x0c) {
            return None;
        }
        let valid = |word: u16| {
            let [size, revision] = word.to_le_bytes();
            matches!(size, 0x11..=0x12 | 0x21..=0x24) && revision >> 4 == 1
        };
        // Some SMBus paths support EEPROM byte reads only.
        if !probe.spd_header.is_some_and(valid) {
            let header = u16::from_le_bytes([self.byte(address, 0)?, self.byte(address, 1)?]);
            probe.spd_header = Some(header);
            if !valid(header) {
                return None;
            }
        }
        match self.byte(address, 14)? {
            0 => Some(false),
            0x80 => Some(true),
            _ => None,
        }
    }

    fn read(&mut self, device: Device) -> Result<f32, Status> {
        let (raw, mask) = match device {
            Device::Tsod(slot) => (
                self.word(0x18 + slot, 5)
                    .ok_or(Status::ReadFailed)?
                    .swap_bytes(),
                0x1fff,
            ),
            Device::Hub(slot) => {
                let hub = 0x50 + slot;
                match self.byte(hub, 0x1a).ok_or(Status::ReadFailed)? {
                    0 => {}
                    1 => return Err(Status::Disabled),
                    _ => return Err(Status::InvalidValue),
                }
                (self.word(hub, 0x31).ok_or(Status::ReadFailed)?, 0x1ffc)
            }
        };
        // Sign extend bit 12, discarding status bits. The two low bits
        // of the hub are reserved; TSOD has 1/16 C resolution.
        let units = ((raw & mask) << 3) as i16 >> 3;
        temperature(f32::from(units) / 16.).ok_or(Status::InvalidValue)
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
    fn ddr4_sensor_flags_do_not_override_telemetry_or_infer_an_empty_slot() {
        let mut io = Fake {
            data: vec![
                // Address 0x50 has no sensor according to SPD.
                (0x50, 0, 3, 0x1123),
                (0x50, 2, 2, 0x0c),
                (0x50, 14, 2, 0),
                // Address 0x51 advertises a sensor, but it doesn't answer.
                (0x51, 0, 3, 0x1023),
                (0x51, 2, 2, 0x0c),
                (0x51, 14, 2, 0x80),
                // Address 0x52 has a working sensor despite its SPD claim.
                (0x52, 0, 3, 0x1223),
                (0x52, 2, 2, 0x0c),
                (0x52, 14, 2, 0),
                (0x1a, 7, 3, 0x0122),
                (0x1a, 6, 3, 0xb300),
                (0x1a, 5, 3, 0x88e2),
                // Unknown manufacturer must not result in a temperature.
                (0x1b, 7, 3, 0x0122),
                (0x1b, 6, 3, 0x2143),
                (0x1b, 5, 3, 0x88e2),
            ],
        };
        let mut memory = Memory::default();
        let sample = |memory: &mut Memory, io: &mut Fake| {
            let mut out = KernelSensorSnapshot::default();
            memory.sample_bus(
                &mut Bus {
                    io,
                    module: "SmbusI801.bin",
                },
                &mut out,
            );
            out
        };
        let first = sample(&mut memory, &mut io);
        use diag_model::DimmThermalStatus::*;
        assert_eq!(
            first
                .dimm_probes
                .iter()
                .filter(|p| p.status != Unknown)
                .map(|p| (p.index, p.status))
                .collect::<Vec<_>>(),
            [
                (1, NotAdvertised),
                (2, Advertised),
                (3, Valid),
                (4, Unrecognized)
            ]
        );
        assert_eq!(first.dimm_temps.len(), 1);
        assert_eq!(first.dimm_temps[0].label, "DIMM #3");
        assert_eq!(first.dimm_temps[0].celsius, 40.5);
        assert_eq!(first.dimm_probes[2].tsod_manufacturer, Some(0x00b3));
        assert_eq!(first.dimm_probes[3].tsod_device, Some(0x2201));
        io.data.clear();
        let second = sample(&mut memory, &mut io);
        assert_eq!(second.dimm_probes[2].status, ReadFailed);
        assert!(second.dimm_temps.is_empty());
        io.data.push((0x1a, 5, 3, 0));
        assert_eq!(
            sample(&mut memory, &mut io).dimm_probes[2].status,
            InvalidValue
        );
    }

    #[test]
    fn eeprom_byte_reads_work_when_the_controller_cannot_read_a_word() {
        let mut io = Fake {
            data: vec![
                (0x50, 0, 2, 0x23),
                (0x50, 1, 2, 0x11),
                (0x50, 2, 2, 0x0c),
                (0x50, 14, 2, 0),
            ],
        };
        let mut bus = Bus {
            io: &mut io,
            module: "SmbusI801.bin",
        };
        let mut probe = DimmThermalProbe::default();
        assert!(bus.identify(0, &mut probe).is_none());
        assert_eq!(probe.status, Status::NotAdvertised);
    }

    #[test]
    fn invalid_or_partial_spd_is_not_proof_of_a_missing_thermal_sensor() {
        for (header, memory_type, flag) in [
            (0x0000, 0x0c, 0),
            (0x11ff, 0x0c, 0),
            (0x1023, 0x0b, 0),
            (0x1123, 0x0c, 0xff),
            (0x1123, 0x0c, -1),
        ] {
            let mut io = Fake {
                data: vec![
                    (0x50, 0, 3, header),
                    (0x50, 2, 2, memory_type),
                    (0x50, 14, 2, flag),
                ],
            };
            let mut out = KernelSensorSnapshot::default();
            Memory::default().sample_bus(
                &mut Bus {
                    io: &mut io,
                    module: "SmbusPIIX4.bin",
                },
                &mut out,
            );
            assert!(out.dimm_probes.iter().all(|p| p.ddr4_spd_thermal.is_none()));
            assert!(out.dimm_temps.is_empty());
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
        let slot = bus.identify(1, &mut DimmThermalProbe::default()).unwrap();
        assert_eq!(bus.read(slot), Ok(40.5));
        assert!(bus.identify(2, &mut DimmThermalProbe::default()).is_none());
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
        let slot = bus.identify(7, &mut DimmThermalProbe::default()).unwrap();
        assert_eq!(bus.read(slot), Ok(44.25));
        bus.io.data[3].3 = 1;
        assert_eq!(bus.read(slot), Err(Status::Disabled));
        bus.io.data[2].3 = 0;
        assert!(bus.identify(7, &mut DimmThermalProbe::default()).is_none());
    }
}
