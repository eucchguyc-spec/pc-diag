//! Parse variable-length Windows records by SDK offsets. Never cast a short
//! union prefix to a reference to the full SYSTEM_LOGICAL_... record.
use super::{affinity, invalid};
use diag_model::{CpuTopologyMap, PhysicalCoreInfo};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    mem::offset_of,
};
use windows::Win32::System::SystemInformation::{
    CpuSetInformation, GROUP_AFFINITY, GetLogicalProcessorInformationEx,
    GetSystemCpuSetInformation, PROCESSOR_RELATIONSHIP as Relation, RelationProcessorCore,
    SYSTEM_CPU_SET_INFORMATION as SetRecord, SYSTEM_CPU_SET_INFORMATION_0_0 as Set,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX as CoreRecord,
};

const LIMIT: u32 = 4 * 1024 * 1024;
type Scheduling = BTreeMap<(u16, u32), u8>;

fn query(mut read: impl FnMut(Option<*mut u64>, u32, &mut u32) -> bool) -> io::Result<Vec<u8>> {
    let mut bytes = 0;
    let _ = read(None, 0, &mut bytes);
    for _ in 0..3 {
        if !(1..=LIMIT).contains(&bytes) {
            return Err(invalid("CPU:TopologySize"));
        }
        let capacity = bytes;
        let mut data = vec![0u64; (bytes as usize).div_ceil(8)];
        if read(Some(data.as_mut_ptr()), capacity, &mut bytes) {
            if bytes == 0 || bytes > capacity {
                return Err(invalid("CPU:TopologyLength"));
            }
            return Ok(data
                .into_iter()
                .flat_map(u64::to_ne_bytes)
                .take(bytes as usize)
                .collect());
        }
        if bytes <= capacity {
            return Err(io::Error::last_os_error());
        }
    }
    Err(invalid("CPU:TopologyChanged"))
}

/// The optional current-process handle asks Windows to mark CPU sets
/// allocated to this process. Older topology consumers need only the classes.
pub(crate) fn cpu_set_bytes(for_current_process: bool) -> io::Result<Vec<u8>> {
    // SAFETY: borrowed pseudo handle for the current process.
    let process = for_current_process
        .then(|| unsafe { windows::Win32::System::Threading::GetCurrentProcess() });
    query(|ptr, n, size| {
        // SAFETY: query() supplies an aligned, bounded allocation or a null
        // probe, plus a live length field. The handle is not retained.
        unsafe { GetSystemCpuSetInformation(ptr.map(|p| p.cast()), n, size, process, None) }
            .as_bool()
    })
}

pub(super) fn enumerate() -> io::Result<CpuTopologyMap> {
    const _: () = assert!(
        align_of::<u64>() >= align_of::<SetRecord>()
            && align_of::<u64>() >= align_of::<CoreRecord>()
    );
    let cores = query(|ptr, _, size| {
        // SAFETY: a null probe or aligned caller storage for at least *size
        // writable bytes; returned count is separately checked by query().
        unsafe {
            GetLogicalProcessorInformationEx(RelationProcessorCore, ptr.map(|p| p.cast()), size)
        }
        .is_ok()
    })?;
    let classes = cpu_set_bytes(false)
        .ok()
        .and_then(|buf| scheduling(&buf))
        .unwrap_or_default();
    build(&cores, &classes, affinity::apic)
}

fn field<const N: usize>(data: &[u8], offset: usize) -> Option<[u8; N]> {
    data.get(offset..)?.first_chunk().copied()
}

fn next<'a>(data: &mut &'a [u8], size_offset: usize) -> Option<&'a [u8]> {
    let n = u32::from_ne_bytes(field(data, size_offset)?) as usize;
    if n < 8 {
        return None;
    }
    let (entry, rest) = data.split_at_checked(n)?;
    *data = rest;
    Some(entry)
}

const SET: usize = offset_of!(SetRecord, Anonymous);
const SCHEDULE: usize = SET + offset_of!(Set, Anonymous2);
fn scheduling(mut bytes: &[u8]) -> Option<Scheduling> {
    let mut result = Scheduling::new();
    while !bytes.is_empty() {
        let entry = next(&mut bytes, offset_of!(SetRecord, Size))?;
        if i32::from_ne_bytes(field(entry, offset_of!(SetRecord, Type))?) != CpuSetInformation.0 {
            continue;
        }
        let group = u16::from_ne_bytes(field(entry, SET + offset_of!(Set, Group))?);
        let number = u32::from(*entry.get(SET + offset_of!(Set, LogicalProcessorIndex))?);
        if number >= usize::BITS
            || result
                .insert((group, number), *entry.get(SCHEDULE)?)
                .is_some()
        {
            return None;
        }
    }
    Some(result)
}

const PROCESSOR: usize = offset_of!(CoreRecord, Anonymous);
const MASK: usize = PROCESSOR + offset_of!(Relation, GroupMask);
const GROUP: usize = MASK + offset_of!(GROUP_AFFINITY, Group);
const COUNT: usize = PROCESSOR + offset_of!(Relation, GroupCount);
const EFFICIENCY: usize = PROCESSOR + offset_of!(Relation, EfficiencyClass);

fn read_core(data: &[u8]) -> Option<PhysicalCoreInfo> {
    if i32::from_ne_bytes(field(data, offset_of!(CoreRecord, Relationship))?)
        != RelationProcessorCore.0
        || u16::from_ne_bytes(field(data, COUNT)?) != 1
    {
        return None;
    }
    let affinity_mask = usize::from_ne_bytes(field(data, MASK)?);
    if affinity_mask == 0 {
        return None;
    }
    Some(PhysicalCoreInfo {
        affinity_mask,
        group: u16::from_ne_bytes(field(data, GROUP)?),
        efficiency_class: *data.get(EFFICIENCY)?,
        logical_processor_ids: (0..usize::BITS)
            .filter(|&n| affinity_mask & (1usize << n) != 0)
            .collect(),
        ..Default::default()
    })
}

fn build(
    mut bytes: &[u8],
    classes: &Scheduling,
    mut apic: impl FnMut(u16, u32) -> Option<u32>,
) -> io::Result<CpuTopologyMap> {
    let mut cores = Vec::new();
    let mut processors = BTreeSet::new();
    while !bytes.is_empty() {
        let core = next(&mut bytes, offset_of!(CoreRecord, Size))
            .and_then(read_core)
            .ok_or_else(|| invalid("CPU:MalformedCore"))?;
        if core
            .logical_processor_ids
            .iter()
            .any(|&lp| !processors.insert((core.group, lp)))
        {
            return Err(invalid("CPU:OverlappingAffinity"));
        }
        cores.push(core);
    }
    cores.sort_by_key(|c| (c.group, c.affinity_mask.trailing_zeros()));
    let fastest = cores
        .iter()
        .map(|c| c.efficiency_class)
        .max()
        .ok_or_else(|| invalid("CPU:EmptyTopology"))?;
    let mut complete = true;
    let mut p_classes = BTreeSet::new();
    let mut seen = BTreeMap::new();
    let mut p_core_count = 0;
    for (i, core) in cores.iter_mut().enumerate() {
        core.core_index = i;
        core.is_p_core = core.efficiency_class == fastest;
        for &lp in &core.logical_processor_ids {
            match classes.get(&(core.group, lp)) {
                Some(&tier) => core.scheduling_class = core.scheduling_class.max(tier),
                None if core.is_p_core => complete = false,
                None => {}
            }
            let id = apic(core.group, lp).unwrap_or(u32::MAX);
            *seen.entry(id).or_insert(0usize) += 1;
            core.apic_ids.push(id);
        }
        if core.is_p_core {
            p_core_count += 1;
            p_classes.insert(core.scheduling_class);
        }
    }
    // Uniform scheduling classes, including all zero, are not evidence of a
    // preferred subset. Never infer favored cores from order, SMT or clock.
    let favored = if complete && p_classes.len() > 1 {
        p_classes.last().copied()
    } else {
        None
    };
    for core in &mut cores {
        core.is_favored = core.is_p_core && favored == Some(core.scheduling_class);
        for id in &mut core.apic_ids {
            if seen.get(id) != Some(&1) {
                *id = u32::MAX;
            }
        }
    }
    Ok(CpuTopologyMap {
        p_core_count,
        e_core_count: cores.len() - p_core_count,
        logical_count: processors.len(),
        cores,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn physical(group: u16, mask: usize, eff: u8) -> Vec<u8> {
        let mut buf = vec![0; MASK + size_of::<GROUP_AFFINITY>()];
        let size = buf.len() as u32;
        buf[..4].copy_from_slice(&RelationProcessorCore.0.to_ne_bytes());
        buf[4..8].copy_from_slice(&size.to_ne_bytes());
        buf[GROUP..GROUP + 2].copy_from_slice(&group.to_ne_bytes());
        buf[MASK..GROUP].copy_from_slice(&mask.to_ne_bytes());
        buf[COUNT..COUNT + 2].copy_from_slice(&1u16.to_ne_bytes());
        buf[EFFICIENCY] = eff;
        buf
    }

    #[test]
    fn two_favored_eight_p_and_sixteen_e_from_variable_cpu_set_records() {
        let mut sets = Vec::new();
        for lp in 0..32 {
            let len = size_of::<SetRecord>() + 8;
            let mut buf = vec![0; len];
            buf[..4].copy_from_slice(&(len as u32).to_ne_bytes());
            buf[4..8].copy_from_slice(&CpuSetInformation.0.to_ne_bytes());
            buf[SET + offset_of!(Set, LogicalProcessorIndex)] = lp;
            buf[SCHEDULE] = match lp {
                2..=3 | 10..=11 => 14,
                0..=15 => 10,
                _ => 3,
            };
            sets.extend(buf);
        }
        let mut bytes = Vec::new();
        for n in (0..8).rev() {
            bytes.extend(physical(0, 3 << (n * 2), 1));
        }
        for n in 16..32 {
            bytes.extend(physical(0, 1 << n, 0));
        }
        let result = build(&bytes, &scheduling(&sets).unwrap(), |_, lp| Some(lp + 128)).unwrap();
        assert_eq!(
            (
                result.p_core_count,
                result.e_core_count,
                result.logical_count
            ),
            (8, 16, 32)
        );
        assert_eq!(
            result
                .cores
                .iter()
                .filter(|c| c.is_favored)
                .map(|c| c.core_index)
                .collect::<Vec<_>>(),
            [1, 5]
        );
        assert_eq!(result.cores[1].apic_ids, [130, 131]);
        assert!(scheduling(&sets[1..]).is_none());
    }

    #[test]
    fn missing_classes_or_duplicate_apic_never_invent_a_target() {
        let bytes = [physical(1, 1, 0), physical(0, 1, 0)].concat();
        let result = build(&bytes, &Scheduling::new(), |_, _| Some(12)).unwrap();
        assert_eq!(result.p_core_count, 2);
        assert_eq!(result.cores[0].group, 0);
        assert!(
            result
                .cores
                .iter()
                .all(|c| !c.is_favored && c.apic_ids == [u32::MAX])
        );
        let classes = Scheduling::from([((0, 0), 7), ((1, 0), 7)]);
        let result = build(&bytes, &classes, |g, _| Some(u32::from(g))).unwrap();
        assert!(result.cores.iter().all(|c| !c.is_favored));
        for buf in [
            physical(0, 0, 0),
            [physical(0, 1, 0), physical(0, 3, 1)].concat(),
            vec![0; 8],
            bytes[..11].to_vec(),
        ] {
            assert!(build(&buf, &classes, |_, _| None).is_err());
        }
    }
}
