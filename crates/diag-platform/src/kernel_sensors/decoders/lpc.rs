//! Paging, register layouts and identities cross-checked against Linux
//! hwmon (it87, nct6775, nct6687d) and LibreHardwareMonitor's Lpc classes.
//! Config traffic is limited to entering/exiting the index window and
//! selecting logical devices. No enable, unlock or fan-control writes.
mod channels;
mod labels;
#[cfg(test)]
mod tests;

use super::{IsabusMutexGuard, KernelSensorSnapshot, Transport};
use labels::Routing;

const LPC: &str = "LpcIO.bin";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layout {
    Nct,
    Ite,
    Esio,
}

#[derive(Clone, Copy, Debug)]
struct Chip {
    id: u16,
    name: &'static str,
    layout: Layout,
    fans: usize,
    temps: usize,
}

fn identify(id: u16) -> Option<Chip> {
    use Layout::*;
    let (name, layout, fans, temps) = match id {
        0xc803 => ("Nuvoton NCT6791D", Nct, 6, 6),
        0xc911 => ("Nuvoton NCT6792D", Nct, 6, 6),
        0xc913 => ("Nuvoton NCT6792D-A", Nct, 6, 6),
        0xd121 => ("Nuvoton NCT6793D", Nct, 6, 6),
        0xd352 => ("Nuvoton NCT6795D", Nct, 6, 6),
        0xd423 => ("Nuvoton NCT6796D", Nct, 6, 6),
        0xd451 => ("Nuvoton NCT6797D", Nct, 7, 6),
        0xd42b => ("Nuvoton NCT6798D", Nct, 7, 6),
        // Reused silicon IDs: preserve ambiguity unless the board is known.
        0xd802 => ("Nuvoton NCT6799D / NCT6796D-S", Nct, 7, 6),
        0xd592 => ("Nuvoton NCT6687D / NCT6687D-R", Esio, 8, 7),
        0x8613 => ("ITE IT8613E", Ite, 5, 4),
        0x8620 => ("ITE IT8620E", Ite, 5, 3),
        0x8625 => ("ITE IT8625E", Ite, 6, 3),
        0x8628 => ("ITE IT8628E", Ite, 6, 6),
        0x8655 => ("ITE IT8655E", Ite, 3, 6),
        0x8665 => ("ITE IT8665E", Ite, 6, 6),
        0x8686 => ("ITE IT8686E", Ite, 6, 7),
        0x8688 => ("ITE IT8688E", Ite, 6, 6),
        0x8689 => ("ITE IT8689E", Ite, 6, 6),
        0x8728 => ("ITE IT8728F", Ite, 5, 3),
        0x8733 => ("ITE IT8791E / IT8792E / IT8795E", Ite, 3, 3),
        _ => return None,
    };
    Some(Chip {
        id,
        name,
        layout,
        fans,
        temps,
    })
}

#[derive(Clone, Copy)]
struct Device {
    chip: Chip,
    base: u16,
}

#[derive(Default)]
pub(super) struct Monitor {
    device: Option<Device>,
    routing: Routing,
    probed: bool,
}

impl Monitor {
    pub(super) fn sample(
        &mut self,
        io: &mut impl Transport,
        _isa: &IsabusMutexGuard,
        out: &mut KernelSensorSnapshot,
    ) {
        // The LpcIO executor retains its active slot and authorized BAR list.
        // Do not re-enter configuration mode on every 1 s poll.
        if !self.probed {
            self.probed = true;
            self.device = discover(io);
            if let Some(device) = self.device {
                self.routing = Routing::from_board(device.chip.id);
            }
        }
        if let Some(device) = self.device {
            out.superio_chip = Some(device.chip.name.to_string());
            channels::sample(io, device, self.routing, out);
        }
    }
}

// Low-level helpers are private and only called with the selected chip's
// configuration ports or its verified bank, index and data port offsets.
fn index(io: &mut impl Transport, port: u16, value: u8) -> Option<()> {
    io.request(LPC, "ioctl_pio_outb", &[port.into(), value.into()], &mut [])
}
fn byte(io: &mut impl Transport, port: u16) -> Option<u8> {
    u8::try_from(io.scalar(LPC, "ioctl_pio_inb", &[port.into()])?).ok()
}
fn config_word(io: &mut impl Transport, reg: u8) -> Option<u16> {
    u16::try_from(io.scalar(LPC, "ioctl_superio_inw", &[reg.into()])?).ok()
}
fn config_byte(io: &mut impl Transport, reg: u8) -> Option<u8> {
    u8::try_from(io.scalar(LPC, "ioctl_superio_inb", &[reg.into()])?).ok()
}
fn select_device(io: &mut impl Transport, ldn: u8) -> Option<()> {
    io.request(LPC, "ioctl_superio_outb", &[7, ldn.into()], &mut [])
}

#[derive(Clone, Copy)]
enum Mode {
    Nct,
    Ite,
    AlreadyOpen,
}

struct Config<'a, T: Transport> {
    io: &'a mut T,
    port: u16,
    mode: Mode,
    previous: Option<u8>,
    empty: bool,
}

impl<T: Transport> Drop for Config<'_, T> {
    fn drop(&mut self) {
        if let Some(ldn) = self.previous {
            let _ = select_device(self.io, ldn);
        }
        match self.mode {
            Mode::Nct => {
                let _ = index(self.io, self.port, 0xaa);
            }
            Mode::Ite => {
                let _ = self.io.request(LPC, "ioctl_superio_outb", &[2, 2], &mut []);
            }
            Mode::AlreadyOpen => {}
        }
    }
}

impl<T: Transport> Config<'_, T> {
    fn probe(&mut self) -> Option<Device> {
        let keys: &[u8] = match self.mode {
            Mode::Nct => &[0x87, 0x87],
            Mode::Ite if self.port == 0x4e => &[0x87, 1, 0x55, 0xaa],
            Mode::Ite => &[0x87, 1, 0x55, 0x55],
            Mode::AlreadyOpen => &[],
        };
        for &key in keys {
            index(self.io, self.port, key)?;
        }
        let id = config_word(self.io, 0x20)?;
        self.empty = matches!(id, 0 | 0xffff);
        let chip = identify(id)?;
        if (chip.layout == Layout::Ite) == matches!(self.mode, Mode::Nct) {
            return None;
        }
        let ldn = if chip.layout == Layout::Ite { 4 } else { 11 };
        self.previous = Some(config_byte(self.io, 7)?);
        // Required by the signed module. This internally enumerates LDNs;
        // restore the original selection on every exit, including errors.
        self.io.request(LPC, "ioctl_find_bars", &[], &mut [])?;
        select_device(self.io, ldn)?;
        if config_byte(self.io, 7)? != ldn || config_byte(self.io, 0x30)? & 1 == 0 {
            return None;
        }
        let value = config_word(self.io, 0x60)?;
        if value != config_word(self.io, 0x60)? {
            return None;
        }
        let base = value & !7;
        if !(0x100..=0xff8).contains(&base)
            || base == 0xcf8
            // The signed v0.2.12 LpcIO BAR list only strips low bits 0x5.
            || (value != base && (chip.layout == Layout::Ite || value & 7 != 5))
        {
            return None;
        }
        Some(Device { chip, base })
    }
}

fn discover(io: &mut impl Transport) -> Option<Device> {
    for (slot, port) in [(0, 0x2e), (1, 0x4e)] {
        io.request(LPC, "ioctl_select_slot", &[slot], &mut [])?;
        // Some secondary ITEs are already in config mode. Do not enter a
        // second time and do not close a window we did not open.
        if port == 0x4e
            && config_word(io, 0x20)
                .and_then(identify)
                .is_some_and(|c| c.layout == Layout::Ite)
        {
            return Config {
                io,
                port,
                mode: Mode::AlreadyOpen,
                previous: None,
                empty: false,
            }
            .probe();
        }
        for mode in [Mode::Nct, Mode::Ite] {
            let mut guard = Config {
                io,
                port,
                mode,
                previous: None,
                empty: false,
            };
            if let Some(device) = guard.probe() {
                return Some(device);
            }
            // Never try another vendor's configuration sequence if a
            // different device answered, or an I/O transaction failed.
            if !guard.empty {
                break;
            }
        }
    }
    None
}
