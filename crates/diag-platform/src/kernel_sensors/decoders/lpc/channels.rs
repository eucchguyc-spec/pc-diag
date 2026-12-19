use super::{Device, Layout, Routing, byte, index};
use crate::kernel_sensors::decoders::{
    KernelSensorSnapshot, Transport, add_temperature, rpm, voltage::Rail,
};
use diag_model::FanReading;

pub(super) fn sample(
    io: &mut impl Transport,
    device: Device,
    routing: Routing,
    out: &mut KernelSensorSnapshot,
) {
    let mut access = Access {
        io,
        device,
        restore: None,
    };
    match device.chip.layout {
        Layout::Nct => access.nuvoton(routing, out),
        Layout::Ite => access.ite(routing, out),
        Layout::Esio if matches!(routing, Routing::Msi | Routing::MsiIntel | Routing::MsiB650) => {
            access.esio(routing, out)
        }
        Layout::Esio => {}
    }
}

struct Access<'a, T: Transport> {
    io: &'a mut T,
    device: Device,
    restore: Option<u8>,
}

impl<T: Transport> Drop for Access<'_, T> {
    fn drop(&mut self) {
        if let Some(bank) = self.restore {
            let _ = self.select_bank(bank);
        }
    }
}

fn fan(out: &mut KernelSensorSnapshot, label: String, speed: u32) {
    if let Some(rpm) = rpm(speed) {
        out.fans.push(FanReading { label, rpm });
    }
}

pub(super) fn counter(layout: Layout, high: u8, low: u8) -> Option<u32> {
    let (clock, ticks) = match layout {
        Layout::Nct => {
            let ticks = (u32::from(high) << 5) | u32::from(low & 0x1f);
            if ticks == 0x1fff {
                return None;
            }
            (1_350_000, ticks)
        }
        Layout::Ite => (675_000, u32::from(u16::from_be_bytes([high, low]))),
        Layout::Esio => return rpm(u16::from_be_bytes([high, low]).into()),
    };
    if ticks == 0 {
        return None;
    }
    rpm((clock + ticks / 2) / ticks)
}

impl<T: Transport> Access<'_, T> {
    fn read(&mut self, register: u8) -> Option<u8> {
        let base = self.device.base;
        index(self.io, base + 5, register)?;
        let value = byte(self.io, base + 6)?;
        if self.device.chip.layout == Layout::Ite
            && self.device.chip.id != 0x8688
            && byte(self.io, base + 5)? != register
        {
            return None;
        }
        Some(value)
    }

    fn select_bank(&mut self, bank: u8) -> Option<()> {
        let base = self.device.base;
        index(self.io, base + 5, 0x4e)?;
        index(self.io, base + 6, bank)
    }

    fn adc(&mut self, out: &mut KernelSensorSnapshot, rail: Rail, register: u8, mv_per_step: f64) {
        if let Some(code) = self.read(register).filter(|&x| x != 0 && x != 0xff) {
            rail.record(out, (f64::from(code) * mv_per_step / 1000.) as f32);
        }
    }

    fn nuvoton(&mut self, routing: Routing, out: &mut KernelSensorSnapshot) {
        let Some(initial) = self.read(0x4e).filter(|n| *n != 0xff) else {
            return;
        };
        self.restore = Some(initial);
        // Bank 80h and 00h expose the high/low vendor ID. A locked monitor
        // stays locked. Never disable the firmware's I/O-space lock.
        if self.select_bank(0x80).and_then(|_| self.read(0x4f)) != Some(0x5c)
            || self.select_bank(0).and_then(|_| self.read(0x4f)) != Some(0xa3)
            || self.select_bank(4).is_none()
        {
            return;
        }
        // Linux drivers/hwmon/nct6775-core.c NCT6779_REG_IN and scale_in:
        // the internal 3VCC monitor is 0x483 at 16 mV/step on these chips.
        // External VINs require a positive board match. Divider conversion
        // uses ADC mV/step × (1 + Ri/Rf) from SuperIOHardware.cs.
        self.adc(out, Rail::V3, 0x83, 16.);
        if matches!(routing, Routing::AsusNct | Routing::AsusB760) {
            let core_scale = if routing == Routing::AsusB760 {
                8. * (1. + 15. / 136.)
            } else {
                8.
            };
            self.adc(out, Rail::Core, 0x80, core_scale);
            self.adc(out, Rail::V5, 0x81, 8. * 5.);
            self.adc(out, Rail::V12, 0x84, 8. * 12.);
        }
        for (n, &reg) in [0xb0, 0xb2, 0xb4, 0xb6, 0xb8, 0xba, 0xcc]
            .iter()
            .take(self.device.chip.fans)
            .enumerate()
        {
            if let (Some(hi), Some(lo)) = (self.read(reg), self.read(reg + 1))
                && let Some(speed) = counter(Layout::Nct, hi, lo)
            {
                fan(out, format!("Fan #{}", n + 1), speed);
            }
        }
        for (n, name) in [
            "Motherboard (SYSTIN)",
            "CPUTIN",
            "AUXTIN0",
            "AUXTIN1",
            "AUXTIN2",
            "AUXTIN3",
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(t) = self.read(0x90 + n as u8) {
                add_temperature(&mut out.board_temps, name.into(), (t as i8).into());
            }
        }
    }

    fn ite(&mut self, routing: Routing, out: &mut KernelSensorSnapshot) {
        let chip = self.device.chip;
        if !matches!(self.read(0x58), Some(0x90 | 0x7f))
            || (!matches!(chip.id, 0x8655 | 0x8665) && !self.read(0).is_some_and(|c| c & 0x10 != 0))
        {
            return;
        }
        // Calibrated ITE ADC scales and VIN indices from IT87XX.cs and
        // SuperIOHardware.cs. Unrecognized boards have no rail assignments.
        match routing {
            Routing::Gigabyte => {
                self.adc(out, Rail::Core, 0x20, 12.);
                self.adc(out, Rail::V3, 0x21, 12. * (1. + 29.4 / 45.3));
                self.adc(out, Rail::V12, 0x22, 12. * 6.);
                self.adc(out, Rail::V5, 0x23, 12. * 2.5);
            }
            Routing::Asus => {
                self.adc(out, Rail::Core, 0x20, 10.9);
                self.adc(out, Rail::V3, 0x27, 10.9 * 2.);
                self.adc(out, Rail::V12, 0x22, 10.9 * 6.);
                self.adc(out, Rail::V5, 0x23, 10.9 * 2.5);
            }
            _ => {}
        }
        if let Some(mode) = self.read(0x0c) {
            let mut regs = [
                (0x0d, 0x18),
                (0x0e, 0x19),
                (0x0f, 0x1a),
                (0x80, 0x81),
                (0x82, 0x83),
                (0x4c, 0x4d),
            ];
            if matches!(chip.id, 0x8625 | 0x8665) {
                regs[5] = (0x93, 0x94);
            }
            for (n, &(lsb, msb)) in regs.iter().take(chip.fans).enumerate() {
                let enabled = match n {
                    3 => mode & 0x10 != 0,
                    4 => mode & 0x20 != 0,
                    5 if chip.id == 0x8665 => self.read(0x0b).is_some_and(|b| b & 8 != 0),
                    5 => mode & 4 != 0,
                    _ => true,
                };
                if enabled
                    && let (Some(lo), Some(hi)) = (self.read(lsb), self.read(msb))
                    && let Some(speed) = counter(Layout::Ite, hi, lo)
                {
                    fan(out, routing.fan(n), speed);
                }
            }
        }
        for n in 0..chip.temps {
            if let Some(t) = self.read(0x29 + n as u8) {
                add_temperature(
                    &mut out.board_temps,
                    routing.temperature(n),
                    (t as i8).into(),
                );
            }
        }
    }

    fn ec_pair(&mut self, register: u8) -> Option<[u8; 2]> {
        let base = self.device.base;
        // Only page one, and only if free. Do not forcibly evict another
        // monitor's page. Return the page on every failed read as well.
        if byte(self.io, base + 4)? != 0xff {
            return None;
        }
        index(self.io, base + 4, 1)?;
        let pair = self.read(register).zip(self.read(register + 1));
        index(self.io, base + 4, 0xff)?;
        pair.map(|(a, b)| [a, b])
    }

    fn esio(&mut self, routing: Routing, out: &mut KernelSensorSnapshot) {
        // MSI NCT6687D. Page 1 ADC pairs contain 12-bit left-justified
        // millivolts. The Intel Vcore is VIN2, AM5 Gaming Plus uses VIN4.
        // VIN8 is the 3VCC input. Never enable a disabled ADC or unlock EC.
        // References: nct6687d README "Voltage manual configuration",
        // LibreHardwareMonitor Nct677X.cs and SuperIOHardware.cs.
        if matches!(routing, Routing::MsiIntel | Routing::MsiB650) {
            let core = if routing == Routing::MsiIntel {
                0x24
            } else {
                0x28
            };
            for (rail, register, scale) in [
                (Rail::V12, 0x20, 12),
                (Rail::V5, 0x22, 5),
                (Rail::V3, 0x30, 1),
                (Rail::Core, core, 1),
            ] {
                let Some(pair) = self.ec_pair(register) else {
                    return;
                };
                let millivolts = (u16::from_be_bytes(pair) >> 4) * scale;
                rail.record(out, f32::from(millivolts) / 1000.);
            }
        }
        for n in 0..self.device.chip.temps {
            let Some([hi, lo]) = self.ec_pair(n as u8 * 2) else {
                return;
            };
            if (1..127).contains(&hi) {
                add_temperature(
                    &mut out.board_temps,
                    routing.temperature(n),
                    f32::from(hi) + f32::from(lo >> 7) * 0.5,
                );
            }
        }
        for n in 0..self.device.chip.fans {
            let Some([hi, lo]) = self.ec_pair(0x40 + n as u8 * 2) else {
                return;
            };
            if let Some(speed) = counter(Layout::Esio, hi, lo) {
                fan(out, routing.fan(n), speed);
            } else {
                // These registers are direct tachometer words. Keep invalid
                // values separate from live RPMs, including 0 and 0xffff.
                out.rejected_fans.push(FanReading {
                    label: routing.fan(n),
                    rpm: u16::from_be_bytes([hi, lo]).into(),
                });
            }
        }
    }
}
