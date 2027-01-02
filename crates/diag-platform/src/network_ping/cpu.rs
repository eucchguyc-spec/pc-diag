//! CPU timing deltas from one native snapshot of all logical processors.
//! KernelTime includes IdleTime. System load is weighted by elapsed ticks.
use windows::{
    Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessorPerformanceInformation,
    },
    Win32::System::{
        Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount},
        WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION as Times,
    },
};

fn read() -> Option<Vec<Times>> {
    // SAFETY: no pointers, querying the count across all processor groups.
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
    if !(1..=65_536).contains(&count) {
        return None;
    }
    let mut data = vec![Times::default(); count];
    let bytes = size_of_val(data.as_slice()) as u32;
    let mut actual = 0;
    // SAFETY: this information class fills a flat, aligned array of Times.
    // Reject truncation, topology changes or a different ABI.
    let status = unsafe {
        NtQuerySystemInformation(
            SystemProcessorPerformanceInformation,
            data.as_mut_ptr().cast(),
            bytes,
            &mut actual,
        )
    };
    (status.is_ok() && actual == bytes).then_some(data)
}

fn usage(before: &[Times], after: &[Times]) -> Option<(f64, f64)> {
    if before.is_empty() || before.len() != after.len() {
        return None;
    }
    let mut busiest = 0f64;
    let mut all_ticks = 0f64;
    let mut all_busy = 0f64;
    for (prev, now) in before.iter().zip(after) {
        let kernel = now.KernelTime.checked_sub(prev.KernelTime)?;
        let user = now.UserTime.checked_sub(prev.UserTime)?;
        let idle = now.IdleTime.checked_sub(prev.IdleTime)?;
        let ticks = kernel.checked_add(user)?;
        if idle < 0 || kernel < 0 || user < 0 || ticks == 0 || idle > ticks {
            return None;
        }
        let busy = (ticks - idle) as f64;
        busiest = busiest.max(100.0 * busy / ticks as f64);
        all_ticks += ticks as f64;
        all_busy += busy;
    }
    Some((all_busy * 100.0 / all_ticks, busiest))
}

pub(super) struct Cpu(Option<Vec<Times>>);
impl Cpu {
    pub fn new() -> Self {
        Self(read())
    }
    pub fn sample(&mut self) -> (Option<f64>, Option<f64>) {
        let next = read();
        let result = self
            .0
            .as_ref()
            .zip(next.as_ref())
            .and_then(|(a, b)| usage(a, b));
        self.0 = next;
        result.unzip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(kernel: i64, user: i64, idle: i64) -> Times {
        Times {
            KernelTime: kernel,
            UserTime: user,
            IdleTime: idle,
            ..Default::default()
        }
    }
    #[test]
    fn one_busy_core_can_hide_in_the_aggregate() {
        let old = [time(10, 20, 5); 2];
        let new = [time(100, 30, 85), time(20, 110, 5)];
        assert_eq!(usage(&old, &new), Some((60., 100.)));
        assert!(usage(&new, &old).is_none());
        assert!(usage(&old, &new[1..]).is_none());
        assert!(usage(&old, &old).is_none());
    }
}
