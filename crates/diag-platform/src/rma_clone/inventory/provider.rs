//! The same local Storage Management provider as Get-Disk and Get-Partition.
//! Queries are compile-time literals and all COM objects die within a query.
use super::{Disk, Disks, bus_name};
use windows::{
    Win32::{
        Foundation::{ERROR_INVALID_DATA, RPC_E_CHANGED_MODE},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_EMPTY, VT_NULL},
            Wmi::{
                IWbemClassObject, IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT,
                WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_FALSE,
                WBEM_S_NO_ERROR, WbemLocator,
            },
        },
    },
    core::{BSTR, PCWSTR, Result, w},
};

const STORAGE: &str = r"ROOT\Microsoft\Windows\Storage";

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: balanced with one successful initialization on the querying thread.
        unsafe { CoUninitialize() };
    }
}

struct Row(IWbemClassObject);
impl Row {
    fn value(&self, key: PCWSTR) -> Option<VARIANT> {
        let mut v = VARIANT::default();
        // SAFETY: fixed terminated property name and an initialized VARIANT owned
        // by the caller. Its strings and arrays are released on every exit.
        unsafe { self.0.Get(key, 0, &mut v, None, None) }.ok()?;
        (!matches!(v.vt(), VT_EMPTY | VT_NULL)).then_some(v)
    }
    fn string(&self, key: PCWSTR) -> Option<String> {
        let v = self.value(key)?;
        if v.vt() != VT_BSTR {
            return None;
        }
        // SAFETY: VT_BSTR excludes by-reference and array variants. The BSTR is
        // borrowed and copied while v is alive, never freed independently.
        let raw = unsafe { &v.Anonymous.Anonymous.Anonymous.bstrVal };
        let value = String::from_utf16(raw).ok()?;
        (!value.contains('\0')).then(|| value.trim().to_owned())
    }
    fn flag(&self, key: PCWSTR) -> Option<bool> {
        let v = self.value(key)?;
        if v.vt() != VT_BOOL {
            return None;
        }
        bool::try_from(&v).ok()
    }
    fn number(&self, key: PCWSTR) -> Option<u32> {
        u32::try_from(&self.value(key)?).ok()
    }
    fn size(&self) -> Option<u64> {
        let v = self.value(w!("Size"))?;
        // WMI typically marshals a CIM_UINT64 as a decimal BSTR.
        u64::try_from(&v)
            .ok()
            .or_else(|| self.string(w!("Size"))?.parse().ok())
    }
}

fn query(
    namespace: &'static str,
    request: &'static str,
    mut process: impl FnMut(Row) -> Result<()>,
) -> Result<()> {
    // SAFETY: caller owns initialization only when successful, including S_FALSE.
    let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = if result == RPC_E_CHANGED_MODE {
        None
    } else {
        result.ok()?;
        Some(Com)
    };
    // SAFETY: no aggregation, requested interface is IWbemLocator.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)? };
    let empty = BSTR::new();
    // SAFETY: only local namespaces, caller credentials, bounded connection.
    let service = unsafe {
        locator.ConnectServer(
            &BSTR::from(namespace),
            &empty,
            &empty,
            &empty,
            WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
            &empty,
            None,
        )?
    };
    // SAFETY: apply the current caller's impersonation level to this local proxy only.
    unsafe {
        CoSetProxyBlanket(
            &service,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?
    };
    // SAFETY: both BSTRs live through the synchronous query submission.
    let rows = unsafe {
        service.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(request),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?
    };
    loop {
        let mut slot = [None];
        let mut count = 0;
        // SAFETY: one writable object slot and a separate count output.
        let result = unsafe { rows.Next(5000, &mut slot, &mut count) };
        if result.0 == WBEM_S_FALSE.0 && count == 0 {
            return Ok(());
        }
        // A timeout HRESULT is non-negative. Never treat it as a complete list.
        if result.0 != WBEM_S_NO_ERROR.0 || count != 1 {
            return Err(ERROR_INVALID_DATA.into());
        }
        process(Row(slot[0].take().ok_or(ERROR_INVALID_DATA)?))?;
    }
}

pub(super) fn disks() -> Result<Disks> {
    let mut disks = Disks::new();
    query(STORAGE, "SELECT * FROM MSFT_Disk", |row| {
        let number = row.number(w!("Number")).ok_or(ERROR_INVALID_DATA)?;
        let system = row.flag(w!("IsSystem"));
        let boot = row.flag(w!("IsBoot"));
        let readonly = row.flag(w!("IsReadOnly"));
        let offline = row.flag(w!("IsOffline"));
        let mut disk = Disk {
            disk_number: number,
            model: row.string(w!("FriendlyName")).unwrap_or_default(),
            serial: row.string(w!("SerialNumber")).unwrap_or_default(),
            unique_id: row.string(w!("UniqueId")).unwrap_or_default(),
            bus_type: bus_name(row.number(w!("BusType")).unwrap_or_default()).into(),
            size_bytes: row.size().unwrap_or_default(),
            is_boot_disk: boot.unwrap_or_default(),
            is_system_disk: system.unwrap_or_default(),
            is_read_only: readonly.unwrap_or_default(),
            is_offline: offline.unwrap_or_default(),
            protection_unknown: system.is_none()
                || boot.is_none()
                || readonly.is_none()
                || offline.is_none()
                || row.flag(w!("IsClustered")) == Some(true),
            ..Default::default()
        };
        if disk.protection_unknown {
            super::block(&mut disk, "MSFT_Disk flags missing or clustered");
        }
        if disks.insert(number, disk).is_some() {
            return Err(ERROR_INVALID_DATA.into());
        }
        Ok(())
    })?;
    let partitions = query(
        STORAGE,
        "SELECT DiskNumber,IsSystem,IsBoot FROM MSFT_Partition",
        |row| {
            let n = row.number(w!("DiskNumber")).ok_or(ERROR_INVALID_DATA)?;
            let disk = disks.get_mut(&n).ok_or(ERROR_INVALID_DATA)?;
            // IsSystem identifies the running host's ESP. An inactive boot image
            // on a removable disk can also contain a partition of ESP type.
            disk.is_system_disk |= row.flag(w!("IsSystem")).ok_or(ERROR_INVALID_DATA)?;
            disk.is_boot_disk |= row.flag(w!("IsBoot")).ok_or(ERROR_INVALID_DATA)?;
            Ok(())
        },
    );
    if let Err(e) = partitions {
        super::block_all(
            &mut disks,
            &format!("MSFT_Partition · 0x{:08X}", e.code().0),
        );
    }
    Ok(disks)
}

pub(super) fn pagefiles() -> Result<Vec<String>> {
    let mut names = Vec::new();
    query(
        r"ROOT\CIMV2",
        "SELECT Name FROM Win32_PageFileUsage",
        |row| {
            names.push(
                row.string(w!("Name"))
                    .filter(|s| !s.is_empty())
                    .ok_or(ERROR_INVALID_DATA)?,
            );
            Ok(())
        },
    )?;
    Ok(names)
}
