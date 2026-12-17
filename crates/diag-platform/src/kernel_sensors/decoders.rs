//! Internal, fixed-purpose sensor requests only. No transaction, port or MSR
//! can be supplied by a snapshot, user preference or command-line argument.
//! ABI reference: https://github.com/namazso/PawnIO.Modules/tree/0.2.12
mod amd;
mod cpu;
mod dimm;
mod lpc;
mod voltage;

use super::manager::{IsabusMutexGuard, Modules};
use diag_model::{KernelSensorSnapshot, TempReading};

#[derive(Default)]
pub(super) struct Decoders {
    processor: Option<cpu::Processor>,
    energy: cpu::Energy,
    monitor: lpc::Monitor,
    memory: dimm::Memory,
}

impl Decoders {
    pub(super) fn diagnostic(
        &mut self,
        modules: &mut Modules,
        topology: &diag_model::CpuTopologyMap,
    ) -> diag_model::CpuDiagTelemetry {
        self.processor
            .get_or_insert_with(cpu::Processor::identify)
            .diagnostic(modules, topology)
    }
    pub(super) fn sample(&mut self, modules: &mut Modules, sample: &mut KernelSensorSnapshot) {
        let cpu = self.processor.get_or_insert_with(cpu::Processor::identify);
        cpu.sample(modules, &mut self.energy, sample);
        // Acquire before the first call (which also opens the module). No
        // waits on PCI or polling intervals while the ISA mutex is held.
        let Ok(isa) = IsabusMutexGuard::acquire() else {
            return;
        };
        self.monitor.sample(modules, &isa, sample);
        if let Ok(smbus) = IsabusMutexGuard::smbus() {
            self.memory.sample(modules, &isa, &smbus, sample);
        }
    }
}

// A successful short reply must never be interpreted as a zero-filled reading.
trait Transport {
    fn request(
        &mut self,
        module: &'static str,
        function: &'static str,
        input: &[i64],
        output: &mut [i64],
    ) -> Option<()>;

    fn scalar(
        &mut self,
        module: &'static str,
        function: &'static str,
        input: &[i64],
    ) -> Option<i64> {
        let mut value = [0];
        self.request(module, function, input, &mut value)?;
        Some(value[0])
    }
}

impl Transport for Modules {
    fn request(
        &mut self,
        module: &'static str,
        function: &'static str,
        input: &[i64],
        output: &mut [i64],
    ) -> Option<()> {
        (self.execute(module, function, input, output)? == output.len()).then_some(())
    }
}

fn temperature(celsius: f32) -> Option<f32> {
    ((1.0..=135.0).contains(&celsius) && celsius != 127.0).then_some(celsius)
}
fn rpm(speed: u32) -> Option<u32> {
    (100..=15_000).contains(&speed).then_some(speed)
}
fn add_temperature(readings: &mut Vec<TempReading>, label: String, celsius: f32) {
    if let Some(celsius) = temperature(celsius) {
        readings.push(TempReading { label, celsius });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_sensor_values_never_turn_into_measurements() {
        for t in [-1., 0., 0.5, 127., 136., 255., f32::NAN, f32::INFINITY] {
            assert!(temperature(t).is_none());
        }
        for t in [1., 24.5, 126., 135.] {
            assert_eq!(temperature(t), Some(t));
        }
        for n in [0, 1, 99, 15_001, 65_535] {
            assert!(rpm(n).is_none());
        }
        for n in [100, 1_100, 15_000] {
            assert_eq!(rpm(n), Some(n));
        }
    }
}
