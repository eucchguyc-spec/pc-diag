//! Enumerate actual CPU sets (including parked sets) once per monitoring
//! session. CPU-set IDs and core indices need not be dense on hybrid CPUs.
use std::{collections::BTreeMap, mem::offset_of};
use windows::Win32::System::{
    Kernel::PROCESSOR_NUMBER,
    Power::{CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation},
    SystemInformation::{
        CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION as Record,
        SYSTEM_CPU_SET_INFORMATION_0_0 as Set,
    },
    Threading::GetNumaProcessorNodeEx,
};

pub(super) struct Logical {
    pub number: u8,
    pub core: (u16, u8),
    pub mhz: Option<f64>,
    pub instance: Option<String>,
}

#[cfg(target_arch = "x86_64")]
pub(super) fn brand() -> String {
    use std::arch::x86_64::__cpuid;
    if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002..=0x8000_0004 {
            let r = __cpuid(leaf);
            bytes.extend(
                [r.eax, r.ebx, r.ecx, r.edx]
                    .into_iter()
                    .flat_map(u32::to_le_bytes),
            );
        }
        let s = String::from_utf8_lossy(&bytes);
        let name = s.split('\0').next().unwrap_or_default().trim();
        if !name.is_empty() && !name.chars().any(char::is_control) {
            return name.into();
        }
    }
    "CPU".into()
}

#[cfg(not(target_arch = "x86_64"))]
pub(super) fn brand() -> String {
    "CPU".into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Address {
    group: u16,
    number: u8,
    core: u8,
}

fn addresses() -> Option<Vec<Address>> {
    let mut len = 0;
    // SAFETY: null requests the buffer size, returned into the live length field.
    let _ = unsafe { GetSystemCpuSetInformation(None, 0, &mut len, None, None) };
    if !(1..=1_048_576).contains(&len) {
        return None;
    }
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    const _: () = assert!(align_of::<u64>() >= align_of::<Record>());
    // SAFETY: storage is aligned for the SDK structure and holds at least len bytes.
    if !unsafe {
        GetSystemCpuSetInformation(Some(words.as_mut_ptr().cast()), len, &mut len, None, None)
    }
    .as_bool()
    {
        return None;
    }
    let bytes = words
        .into_iter()
        .flat_map(u64::to_ne_bytes)
        .collect::<Vec<_>>();
    parse(bytes.get(..len as usize)?)
}

fn parse(mut bytes: &[u8]) -> Option<Vec<Address>> {
    const PAYLOAD: usize = offset_of!(Record, Anonymous);
    const GROUP: usize = PAYLOAD + offset_of!(Set, Group);
    const LOGICAL: usize = PAYLOAD + offset_of!(Set, LogicalProcessorIndex);
    const CORE: usize = PAYLOAD + offset_of!(Set, CoreIndex);
    let mut list = Vec::new();
    while !bytes.is_empty() {
        let size = u32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let (record, tail) = bytes.split_at_checked(size)?;
        let kind = i32::from_ne_bytes(record.get(4..8)?.try_into().ok()?);
        if kind == CpuSetInformation.0 {
            let group = u16::from_ne_bytes(record.get(GROUP..GROUP + 2)?.try_into().ok()?);
            let number = *record.get(LOGICAL)?;
            let core = *record.get(CORE)?;
            if number >= 64 || core >= 64 {
                return None;
            }
            list.push(Address {
                group,
                number,
                core,
            });
        }
        bytes = tail;
    }
    list.sort_unstable();
    if list
        .windows(2)
        .any(|v| v[0].group == v[1].group && v[0].number == v[1].number)
    {
        return None;
    }
    Some(list)
}

fn references(count: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; count];
    if count == 0 {
        return out;
    }
    let mut data = vec![PROCESSOR_POWER_INFORMATION::default(); count];
    let bytes = std::mem::size_of_val(data.as_slice()) as u32;
    // SAFETY: ProcessorInformation has no input. Output is a typed, initialized
    // array, one entry per logical processor in this topology snapshot.
    let result = unsafe {
        CallNtPowerInformation(
            ProcessorInformation,
            None,
            0,
            Some(data.as_mut_ptr().cast()),
            bytes,
        )
    };
    if result.is_ok() {
        for row in data {
            if let Some(slot) = out.get_mut(row.Number as usize)
                && row.MaxMhz > 0
            {
                // Duplicate indices on group-limited APIs cannot reliably identify a processor.
                if slot.is_some() {
                    return vec![None; count];
                }
                *slot = Some(f64::from(row.MaxMhz));
            }
        }
    }
    out
}

fn resolve(
    list: &[Address],
    mhz: &[Option<f64>],
    mut node: impl FnMut(Address) -> Option<u16>,
) -> Vec<Logical> {
    let mut ordinals = BTreeMap::<u16, usize>::new();
    let mut cpus = Vec::new();
    let mut reliable_ordinals = true;
    for (index, &address) in list.iter().enumerate() {
        // A missing node makes subsequent per-node ordinals ambiguous. Do
        // not quietly attribute the preceding processor's counters to a core.
        let identity = node(address);
        reliable_ordinals &= identity.is_some();
        let instance = identity.filter(|_| reliable_ordinals).map(|numa| {
            let ordinal = ordinals.entry(numa).or_default();
            let id = format!("{numa},{ordinal}");
            *ordinal += 1;
            id
        });
        cpus.push(Logical {
            number: address.number,
            core: (address.group, address.core),
            instance,
            mhz: mhz.get(index).copied().flatten(),
        });
    }
    cpus.sort_by_key(|cpu| cpu.core);
    cpus
}

pub(super) fn logical_processors() -> Vec<Logical> {
    let list = addresses().unwrap_or_default();
    let refs = references(list.len());
    resolve(&list, &refs, |address| {
        let p = PROCESSOR_NUMBER {
            Group: address.group,
            Number: address.number,
            Reserved: 0,
        };
        let mut numa = 0;
        // SAFETY: input processor identity and output node are distinct and live.
        unsafe { GetNumaProcessorNodeEx(&p, &mut numa) }.ok()?;
        (numa != u16::MAX).then_some(numa)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smt_siblings_are_grouped_but_efficiency_cores_and_other_nodes_are_distinct() {
        let list = [
            Address {
                group: 0,
                number: 0,
                core: 0,
            },
            Address {
                group: 0,
                number: 1,
                core: 0,
            },
            Address {
                group: 0,
                number: 2,
                core: 2,
            },
            Address {
                group: 0,
                number: 3,
                core: 3,
            },
            Address {
                group: 1,
                number: 0,
                core: 0,
            },
        ];
        let records = resolve(
            &list,
            &[Some(3600.), Some(3600.), Some(2700.), Some(2700.), None],
            |lp| Some(lp.group),
        );
        assert_eq!(records[0].core, records[1].core);
        assert_ne!(records[2].core, records[3].core);
        assert_ne!(records[0].core, records[4].core);
        assert_eq!(records[1].instance.as_deref(), Some("0,1"));
        assert_eq!(records[4].instance.as_deref(), Some("1,0"));
        assert_eq!(records[2].mhz, Some(2700.));
        assert_eq!(records[4].mhz, None);
        let partial = resolve(&list, &[], |lp| (lp.number != 1).then_some(lp.group));
        assert_eq!(partial[0].instance.as_deref(), Some("0,0"));
        assert!(partial[1..].iter().all(|p| p.instance.is_none()));
    }

    #[test]
    fn variable_records_validate_bounds_and_duplicate_membership() {
        let mut row = vec![0; size_of::<Record>()];
        row[..4].copy_from_slice(&(size_of::<Record>() as u32).to_ne_bytes());
        assert_eq!(parse(&row).unwrap().len(), 1);
        assert!(parse(&row[..12]).is_none());
        assert!(parse(&[row.clone(), row].concat()).is_none());
        assert!(parse(&[0; 32]).is_none());
    }
}
