//! One private ICMP endpoint and event per live probe. Windows signals the
//! manual-reset event when the reply buffer is safe to parse or release.
use std::net::Ipv4Addr;
use windows::Win32::{
    Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_TIMEOUT, GetLastError, HANDLE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    NetworkManagement::IpHelper::*,
    System::Threading::{CreateEventW, INFINITE, ResetEvent, WaitForSingleObject},
};

fn status(code: u32) -> Result<Option<f64>, String> {
    match code {
        IP_REQ_TIMED_OUT
        | IP_DEST_NET_UNREACHABLE
        | IP_DEST_HOST_UNREACHABLE
        | IP_DEST_PROT_UNREACHABLE
        | IP_DEST_PORT_UNREACHABLE
        | IP_TTL_EXPIRED_TRANSIT
        | IP_TTL_EXPIRED_REASSEM
        | IP_DEST_UNREACHABLE
        | IP_PACKET_TOO_BIG
        | IP_TIME_EXCEEDED => Ok(None),
        n if n == ERROR_TIMEOUT.0 => Ok(None),
        n => Err(format!("ICMP · Win32 {n}")),
    }
}

fn parse_header(expected: u32, header: u64, time: u32) -> Result<Option<f64>, String> {
    // Both ICMP_ECHO_REPLY and ICMP_ECHO_REPLY32 begin with three
    // native u32 fields. Windows is little endian. Never follow a pointer
    // in the platform-specific tail or count a reply from a third party.
    let address = header as u32;
    let code = (header >> 32) as u32;
    if code != IP_SUCCESS {
        status(code)
    } else {
        Ok((address == expected).then_some(f64::from(time)))
    }
}

pub(super) struct Echo {
    endpoint: HANDLE,
    event: HANDLE,
    address: u32,
    // Neither allocation is resized or accessed during a pending call.
    // Moving an Echo in the bounded scheduler does not move its payloads.
    request: Vec<u64>,
    reply: Vec<u64>,
    pending: bool,
    pub rtt: Option<f64>,
}

impl Echo {
    pub fn open(ip: Ipv4Addr) -> Result<Self, String> {
        // Allocate before acquiring native resources. Reply storage is
        // aligned for ICMP_ECHO_REPLY32, payload, options and IO_STATUS_BLOCK.
        let request = vec![0x7063_6469_6167_0001; 4];
        let reply = vec![0; 64];
        // SAFETY: this function has no input. windows-rs rejects invalid handles.
        let endpoint = unsafe { IcmpCreateFile() }.map_err(|e| format!("IcmpCreateFile · {e}"))?;
        // SAFETY: unnamed manual-reset event, initially unsignalled.
        let event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(event) => event,
            Err(e) => {
                // SAFETY: sole owner of this handle. No probes started.
                let _ = unsafe { IcmpCloseHandle(endpoint) };
                return Err(format!("ICMP event · {e}"));
            }
        };
        Ok(Self {
            endpoint,
            event,
            address: u32::from_ne_bytes(ip.octets()),
            request,
            reply,
            pending: false,
            rtt: None,
        })
    }

    pub fn start(&mut self, seq: u64, timeout_ms: u32) -> Result<(), String> {
        if self.pending {
            return Err("ICMP · busy endpoint".into());
        }
        self.rtt = None;
        self.request[1] = seq;
        self.reply.fill(0);
        // SAFETY: we exclusively own the completed probe's event.
        unsafe { ResetEvent(self.event) }.map_err(|e| format!("ICMP event · {e}"))?;
        let request_size = size_of_val(self.request.as_slice()) as u16;
        let reply_size = size_of_val(self.reply.as_slice()) as u32;
        // SAFETY: each buffer is a stable disjoint heap allocation, held
        // until the event signals (including Drop on early return). There
        // are no callbacks. Lengths are fixed and expressed in bytes.
        let count = unsafe {
            IcmpSendEcho2(
                self.endpoint,
                Some(self.event),
                None,
                None,
                self.address,
                self.request.as_ptr().cast(),
                request_size,
                None,
                self.reply.as_mut_ptr().cast(),
                reply_size,
                timeout_ms,
            )
        };
        if count > 0 {
            self.read_reply()?;
        } else {
            // SAFETY: immediately read the calling thread's status.
            let error = unsafe { GetLastError() };
            if error == ERROR_IO_PENDING {
                self.pending = true;
            } else {
                self.rtt = status(error.0)?;
            }
        }
        Ok(())
    }

    /// Return false only while this request is still in flight.
    pub fn poll(&mut self, wait_ms: u32) -> Result<bool, String> {
        if !self.pending {
            return Ok(true);
        }
        // SAFETY: the private event stays open for the duration of this wait.
        match unsafe { WaitForSingleObject(self.event, wait_ms) } {
            WAIT_TIMEOUT => return Ok(false),
            WAIT_OBJECT_0 => self.pending = false,
            _ => return Err("ICMP · event wait failed".into()),
        }
        let reply_size = size_of_val(self.reply.as_slice()) as u32;
        // SAFETY: completion signals exclusive ownership of the same reply
        // buffer and size supplied to IcmpSendEcho2. Parse it once.
        let count = unsafe { IcmpParseReplies(self.reply.as_mut_ptr().cast(), reply_size) };
        if count == 0 {
            // SAFETY: immediately read the calling thread's status.
            self.rtt = status(unsafe { GetLastError() }.0)?;
        } else {
            self.read_reply()?;
        }
        Ok(true)
    }

    fn read_reply(&mut self) -> Result<(), String> {
        self.rtt = parse_header(self.address, self.reply[0], self.reply[1] as u32)?;
        Ok(())
    }
}

impl Drop for Echo {
    fn drop(&mut self) {
        if self.pending {
            // Even on cancellation, drain and parse before releasing the
            // buffers. Outstanding requests have overlapping OS timeouts.
            let _ = self.poll(INFINITE);
        }
        // SAFETY: each live handle was created by the matching API and
        // this owner closes it exactly once after outstanding I/O.
        let _ = unsafe { IcmpCloseHandle(self.endpoint) };
        // SAFETY: no pending call uses this private event.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icmp_timeout_is_loss_but_a_local_api_failure_is_not() {
        assert_eq!(status(IP_REQ_TIMED_OUT), Ok(None));
        assert_eq!(status(IP_DEST_HOST_UNREACHABLE), Ok(None));
        assert!(status(IP_BUF_TOO_SMALL).is_err());
        assert!(status(5).is_err());
        assert!(status(87).is_err());
    }

    #[test]
    fn zero_ms_is_a_real_reply_and_an_unreachable_router_is_not() {
        let ip = u32::from_ne_bytes([192, 168, 1, 1]);
        assert_eq!(parse_header(ip, u64::from(ip), 0), Ok(Some(0.)));
        assert_eq!(parse_header(ip, u64::from(ip), 23), Ok(Some(23.)));
        assert_eq!(parse_header(ip, u64::from(ip + 1), 1), Ok(None));
        let unreachable = u64::from(ip) | (u64::from(IP_DEST_HOST_UNREACHABLE) << 32);
        assert_eq!(parse_header(ip, unreachable, 99), Ok(None));
    }
}
