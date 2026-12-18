//! Windows CPU-set group and logical indexes. Resolve global NUMA nodes
//! explicitly: CpuSet.NumaNodeIndex is only relative to its processor group.
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    mem::offset_of,
};
use windows::Win32::System::{
    Kernel::PROCESSOR_NUMBER,
    SystemInformation::{
        CpuSetInformation, GROUP_AFFINITY, SYSTEM_CPU_SET_INFORMATION as Record,
        SYSTEM_CPU_SET_INFORMATION_0_0 as Set, SYSTEM_CPU_SET_INFORMATION_ALLOCATED as ALLOCATED,
        SYSTEM_CPU_SET_INFORMATION_ALLOCATED_TO_TARGET_PROCESS as OURS,
        SYSTEM_CPU_SET_INFORMATION_REALTIME as REALTIME,
    },
    Threading::{
        GetCurrentProcessorNumberEx, GetCurrentThread, GetNumaHighestNodeNumber,
        GetNumaProcessorNodeEx, SetThreadGroupAffinity, SetThreadPriority,
        THREAD_PRIORITY_BELOW_NORMAL,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpu {
    pub group: u16,
    pub index: u8,
    pub efficiency: u8,
    pub numa_node: Option<u32>,
}

const DATA: usize = offset_of!(Record, Anonymous);
const GROUP: usize = DATA + offset_of!(Set, Group);
const LOGICAL: usize = DATA + offset_of!(Set, LogicalProcessorIndex);
const CORE: usize = DATA + offset_of!(Set, CoreIndex);
const EFFICIENCY: usize = DATA + offset_of!(Set, EfficiencyClass);
const FLAGS: usize = DATA + offset_of!(Set, Anonymous1);

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "RAM:CpuSet")
}

fn parse(mut bytes: &[u8]) -> io::Result<Vec<Cpu>> {
    const HEADER: usize = offset_of!(Record, Type) + size_of::<i32>();
    let mut records = Vec::new();
    let mut seen = BTreeSet::new();
    let mut by_core = BTreeMap::new();
    while !bytes.is_empty() {
        let n = u32::from_ne_bytes(*bytes.first_chunk().ok_or_else(invalid)?) as usize;
        if n < HEADER {
            return Err(invalid());
        }
        let (row, tail) = bytes.split_at_checked(n).ok_or_else(invalid)?;
        bytes = tail;
        let kind = i32::from_ne_bytes(
            *row[offset_of!(Record, Type)..]
                .first_chunk()
                .ok_or_else(invalid)?,
        );
        if kind != CpuSetInformation.0 {
            continue;
        }
        let flags = u32::from(*row.get(FLAGS).ok_or_else(invalid)?);
        let cpu = Cpu {
            group: u16::from_ne_bytes([row[GROUP], row[GROUP + 1]]),
            index: row[LOGICAL],
            efficiency: row[EFFICIENCY],
            numa_node: None,
        };
        if u32::from(cpu.index) >= usize::BITS || !seen.insert((cpu.group, cpu.index)) {
            return Err(invalid());
        }
        if flags & REALTIME != 0 || (flags & ALLOCATED != 0 && flags & OURS == 0) {
            continue;
        }
        let core = row[CORE];
        let sibling = by_core.entry((cpu.group, core)).or_insert(0usize);
        records.push((*sibling, core, cpu));
        *sibling += 1;
    }
    if records.is_empty() {
        return Err(invalid());
    }
    // Use one logical processor per physical core before SMT siblings.
    // Interleave equivalent positions across groups for smaller selections.
    records.sort_unstable_by_key(|(n, core, c)| (*n, *core, c.group, c.index));
    Ok(records.into_iter().map(|(_, _, c)| c).collect())
}

/// Enumerate once per diagnostic. Includes parked CPUs but excludes CPU sets
/// unavailable to this process and those assigned to real-time workloads.
pub fn cpus() -> io::Result<Vec<Cpu>> {
    let mut list = parse(&crate::cpu_topology::cpu_set_bytes(true)?)?;
    let mut highest = 0;
    // SAFETY: a live writable DWORD; no handle or pointer is retained.
    if unsafe { GetNumaHighestNodeNumber(&mut highest) }.is_ok() && highest > 0 {
        for cpu in &mut list {
            let number = PROCESSOR_NUMBER {
                Group: cpu.group,
                Number: cpu.index,
                Reserved: 0,
            };
            let mut node = u16::MAX;
            // SAFETY: group and CPU number were bounded during enumeration.
            // Both the read-only number and writable node live through the call.
            if unsafe { GetNumaProcessorNodeEx(&number, &mut node) }.is_ok()
                && node != u16::MAX
                && u32::from(node) <= highest
            {
                cpu.numa_node = Some(u32::from(node));
            }
        }
    }
    Ok(list)
}

pub fn current_cpu() -> (u16, u32) {
    // SAFETY: the binding supplies its own writable PROCESSOR_NUMBER.
    let at = unsafe { GetCurrentProcessorNumberEx() };
    (at.Group, u32::from(at.Number))
}

/// For dedicated short-lived workers only. Thread termination discards the
/// affinity and priority. Neither setting is made at the process level.
pub fn bind_current(cpu: Cpu) -> io::Result<()> {
    let target = GROUP_AFFINITY {
        Group: cpu.group,
        Mask: 1usize
            .checked_shl(u32::from(cpu.index))
            .ok_or_else(invalid)?,
        ..Default::default()
    };
    // SAFETY: non-owning pseudo handle, used only by the current worker.
    let worker = unsafe { GetCurrentThread() };
    // SAFETY: live current-thread handle and a documented priority constant.
    unsafe { SetThreadPriority(worker, THREAD_PRIORITY_BELOW_NORMAL) }?;
    // SAFETY: one nonzero checked bit and an aligned SDK object. There is
    // no output to retain, and this function only alters the calling worker.
    if !unsafe { SetThreadGroupAffinity(worker, &target, None) }.as_bool() {
        return Err(io::Error::last_os_error());
    }
    if current_cpu() != (cpu.group, u32::from(cpu.index)) {
        return Err(io::Error::other("RAM:AffinityMismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(group: u16, index: u8, core: u8, efficiency: u8, flags: u8) -> Vec<u8> {
        let mut row = vec![0; size_of::<Record>()];
        row[0..4].copy_from_slice(&(size_of::<Record>() as u32).to_ne_bytes());
        row[4..8].copy_from_slice(&CpuSetInformation.0.to_ne_bytes());
        row[GROUP..GROUP + 2].copy_from_slice(&group.to_ne_bytes());
        row[LOGICAL] = index;
        row[CORE] = core;
        row[EFFICIENCY] = efficiency;
        row[FLAGS] = flags;
        row
    }
    #[test]
    fn multiple_groups_use_physical_cores_first_and_preserve_efficiency() {
        let mut entries = Vec::new();
        for group in 0..2 {
            for n in 0..48 {
                entries.extend(record(group, n, n / 2, if n < 32 { 8 } else { 0 }, 0));
            }
        }
        let all = parse(&entries).unwrap();
        assert_eq!(all.len(), 96);
        assert_eq!(
            all[1],
            Cpu {
                group: 1,
                index: 0,
                efficiency: 8,
                numa_node: None
            }
        );
        assert!(all[..48].iter().all(|c| c.index % 2 == 0));
        assert!(all[48..].iter().all(|c| c.index % 2 == 1));
        assert_eq!(all.iter().filter(|c| c.efficiency == 8).count(), 64);
    }
    #[test]
    fn reserved_sets_and_malformed_cpu_identifiers_are_excluded() {
        let entries = [
            record(0, 0, 0, 0, ALLOCATED as u8),
            record(0, 1, 1, 2, (ALLOCATED | OURS) as u8),
            record(0, 2, 2, 0, REALTIME as u8),
        ]
        .concat();
        let all = parse(&entries).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].index, 1);
        let valid = record(2, 1, 0, 0, 0);
        for len in 0..valid.len() {
            assert!(parse(&valid[..len]).is_err())
        }
        assert!(parse(&[valid.clone(), valid].concat()).is_err());
        assert!(parse(&[0; 64]).is_err());
        assert!(parse(&record(2, 64, 0, 0, 0)).is_err());
        assert!(
            bind_current(Cpu {
                index: 64,
                ..Default::default()
            })
            .is_err()
        );
    }
}
