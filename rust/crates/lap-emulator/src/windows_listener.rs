//! Windows IP Helper listener evidence for local SDK interoperability.
//! No connection, credentials, host-global emulator discovery, or network scan.
//! GetExtendedTcpTable and MIB_TCP(6)ROW_OWNER_PID layouts:
//! https://learn.microsoft.com/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable
//! https://learn.microsoft.com/windows/win32/api/tcpmib/ns-tcpmib-mib_tcprow_owner_pid
//! https://learn.microsoft.com/windows/win32/api/tcpmib/ns-tcpmib-mib_tcp6row_owner_pid
use super::{err, ControlError};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ptr;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
const MIB_TCP_STATE_LISTEN: u32 = 2;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const MAX_TABLE_BYTES: u32 = 16 * 1024 * 1024;

#[link(name = "iphlpapi")]
unsafe extern "system" {
    // All scalar parameters/return are DWORD, BOOL or C int (32 bits).
    fn GetExtendedTcpTable(
        table: *mut std::ffi::c_void,
        size: *mut u32,
        ordered: i32,
        family: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(super) struct Binding {
    pub(super) addr: SocketAddr,
    pub(super) pid: u32,
}

/// A DWORD-aligned, bounded buffer is needed for either documented table.
/// On table growth retry only insufficient-buffer, not arbitrary API errors.
fn table(family: u32) -> Result<Vec<u32>, ControlError> {
    let mut needed = 0u32;
    let code = unsafe {
        GetExtendedTcpTable(
            ptr::null_mut(),
            &mut needed,
            0,
            family,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        )
    };
    if code != ERROR_INSUFFICIENT_BUFFER {
        return Err(err("Cannot size the Windows listener ownership table."));
    }
    for _ in 0..4 {
        if !(4..=MAX_TABLE_BYTES).contains(&needed) {
            return Err(err("Windows listener table size exceeds its bound."));
        }
        let mut words = vec![0u32; (needed as usize).div_ceil(4)];
        let mut actual = (words.len() * 4) as u32;
        // SAFETY: mutable DWORD-aligned initialized storage with actual byte
        // capacity; the DLL receives only that extent.
        let code = unsafe {
            GetExtendedTcpTable(
                words.as_mut_ptr().cast(),
                &mut actual,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if code == ERROR_INSUFFICIENT_BUFFER {
            needed = actual;
            continue;
        }
        if code != 0 || actual < 4 || actual as usize > words.len() * 4 || actual % 4 != 0 {
            return Err(err("Cannot read the Windows listener ownership table."));
        }
        words.truncate((actual / 4) as usize);
        return Ok(words);
    }
    Err(err("Windows listener table changed during verification."))
}

fn port(word: u32) -> u16 {
    // Microsoft documents the port in network byte order; only its low 16
    // bits are meaningful (upper bits may be uninitialized on returned rows).
    u16::from_be(word as u16)
}

fn add_rows(
    table: &[u32],
    family: u32,
    wanted: u16,
    result: &mut Option<Binding>,
) -> Result<(), ControlError> {
    // Header DWORD followed by arrays of 6 DWORDs (IPv4); 14 (IPv6)
    // including the two 16-byte UCHAR address fields. There is no padding
    // between these all-DWORD/byte-array fields on supported Windows ABIs.
    let count = *table.first().ok_or_else(|| err("Missing Windows listener table header."))? as usize;
    let width: usize = if family == AF_INET { 6 } else if family == AF_INET6 { 14 } else { return Err(err("Unsupported listener address family.")); };
    let extent = count.checked_mul(width).and_then(|n| n.checked_add(1))
        .filter(|n| *n <= table.len()).ok_or_else(|| err("Truncated Windows listener table."))?;
    for row in table[1..extent].chunks_exact(width) {
        let (state, local_port, pid) = if family == AF_INET {
            (row[0], row[2], row[5])
        } else {
            (row[12], row[5], row[13])
        };
        if state != MIB_TCP_STATE_LISTEN || port(local_port) != wanted {
            continue;
        }
        let ip = if family == AF_INET {
            IpAddr::V4(Ipv4Addr::from(row[1].to_ne_bytes()))
        } else {
            if row[4] != 0 {
                return Err(err("Registered Windows listener has a scoped address."));
            }
            let mut bytes = [0u8; 16];
            for (p, word) in bytes.chunks_exact_mut(4).zip(&row[..4]) {
                p.copy_from_slice(&word.to_ne_bytes());
            }
            let v6 = Ipv6Addr::from(bytes);
            v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6))
        };
        if ip != IpAddr::V4(Ipv4Addr::LOCALHOST) && ip != IpAddr::V6(Ipv6Addr::LOCALHOST) {
            return Err(err("Registered Windows port is not exclusively on loopback."));
        }
        if pid == 0 {
            return Err(err("Registered Windows listener lacks a process identity."));
        }
        if result.replace(Binding { addr: SocketAddr::new(ip, wanted), pid }).is_some() {
            return Err(err("Ambiguous listener at the registered Windows port."));
        }
    }
    Ok(())
}

fn snapshot(port: u16) -> Result<Option<Binding>, ControlError> {
    let mut result = None;
    for family in [AF_INET, AF_INET6] {
        add_rows(&table(family)?, family, port, &mut result)?;
    }
    Ok(result)
}

/// Resolve only the advertised port. A missing listener can be retried under
/// the caller's existing deadline. A broad, foreign, ambiguous or changed
/// listener is terminal. The closure must verify the live PID belongs to the
/// exact retained emulator Job Object, never just to any job.
pub(super) fn find(
    port: u16,
    mut owns_pid: impl FnMut(u32) -> Result<bool, ControlError>,
) -> Result<Option<Binding>, ControlError> {
    if port == 0 {
        return Err(err("Missing registered Windows emulator port."));
    }
    let Some(found) = snapshot(port)? else { return Ok(None); };
    if !owns_pid(found.pid)? {
        return Err(err("Registered Windows listener does not belong to the owned emulator."));
    }
    // A second snapshot detects table changes during membership verification.
    // Recheck the live member after it as well. Callers must still revalidate
    // the same binding before credential-bearing use; this is not a permanent
    // reservation of a port or evidence that a guest has booted.
    if snapshot(port)? != Some(found) || !owns_pid(found.pid)? {
        return Err(err("Registered Windows emulator listener changed."));
    }
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::windows_owned::WindowsOwnedChild;
    use std::{fs, net::TcpListener, path::PathBuf, process::Command, thread};
    use std::time::{Duration, Instant};

    fn test_v4_row(ip: Ipv4Addr, port_no: u16, pid: u32) -> [u32; 7] {
        [1, MIB_TCP_STATE_LISTEN, u32::from_ne_bytes(ip.octets()), u32::from(port_no.to_be()) | 0x1234_0000, 0, 0, pid]
    }
    fn test_v6_row(ip: Ipv6Addr, port_no: u16, pid: u32) -> [u32; 15] {
        let mut row = [0u32; 15];
        row[0] = 1;
        for (i, chunk) in ip.octets().chunks_exact(4).enumerate() {
            row[1 + i] = u32::from_ne_bytes(chunk.try_into().unwrap());
        }
        row[6] = u32::from(port_no.to_be());
        row[13] = MIB_TCP_STATE_LISTEN;
        row[14] = pid;
        row
    }
    #[test]
    fn exact_mapped_address_and_port_byte_order() {
        let mut result = None;
        add_rows(&test_v6_row(Ipv4Addr::LOCALHOST.to_ipv6_mapped(), 8554, 12), AF_INET6, 8554, &mut result).unwrap();
        assert_eq!(result, Some(Binding { addr: "127.0.0.1:8554".parse().unwrap(), pid: 12 }));
        assert!(add_rows(&test_v4_row(Ipv4Addr::LOCALHOST, 8554, 12), AF_INET, 8554, &mut result).is_err());
        let mut other = None;
        add_rows(&test_v4_row(Ipv4Addr::LOCALHOST, 8553, 21), AF_INET, 8554, &mut other).unwrap();
        assert_eq!(other, None);
    }
    #[test]
    fn rejects_nonloopback_wildcard_scope_missing_owner_and_truncation() {
        for ip in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(192,0,2,1), Ipv4Addr::new(127,0,0,2)] {
            assert!(add_rows(&test_v4_row(ip, 1, 21), AF_INET, 1, &mut None).is_err());
        }
        let mut scoped = test_v6_row(Ipv6Addr::LOCALHOST, 1, 21);
        scoped[5] = 4;
        assert!(add_rows(&scoped, AF_INET6, 1, &mut None).is_err());
        assert!(add_rows(&test_v6_row(Ipv6Addr::UNSPECIFIED, 1, 21), AF_INET6, 1, &mut None).is_err());
        assert!(add_rows(&test_v4_row(Ipv4Addr::LOCALHOST, 1, 0), AF_INET, 1, &mut None).is_err());
        assert!(add_rows(&[1,2], AF_INET, 1, &mut None).is_err());
    }
    #[test]
    fn native_ip_helper_finds_exact_current_process_listeners() {
        for bind in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(bind).unwrap();
            let addr = listener.local_addr().unwrap();
            let pid = std::process::id();
            assert_eq!(find(addr.port(), |candidate| Ok(candidate == pid)).unwrap(), Some(Binding { addr, pid }));
            assert!(find(addr.port(), |_| Ok(false)).is_err());
        }
        let wildcard = TcpListener::bind("0.0.0.0:0").unwrap();
        assert!(find(wildcard.local_addr().unwrap().port(), |_| Ok(true)).is_err());
    }
    #[test]
    #[ignore = "native fixture started by the private owned Job test only"]
    fn native_listener_fixture() {
        let Some(root) = std::env::var_os("ANDROID_EMULATOR_DISCOVERY_DIR").map(PathBuf::from) else { return; };
        if !root.join("lap-listener-fixture.marker").is_file() { return; }
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = (0..8).find_map(|_| {
            let socket = TcpListener::bind("[::1]:0").unwrap();
            (socket.local_addr().unwrap().port() != v4.local_addr().unwrap().port()).then_some(socket)
        }).unwrap();
        fs::write(root.join("ports.tmp"), format!("{} {}", v4.local_addr().unwrap().port(), v6.local_addr().unwrap().port())).unwrap();
        fs::rename(root.join("ports.tmp"), root.join("ports.ready")).unwrap();
        thread::sleep(Duration::from_secs(10));
        drop((v4, v6));
    }
    #[test]
    fn native_owned_job_accepts_only_its_live_process_listener() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::write(root.join("lap-listener-fixture.marker"), b"fixture only").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "windows_listener::tests::native_listener_fixture"])
            .current_dir(&root)
            .env_clear()
            .env("ANDROID_AVD_HOME", &root)
            .env("ANDROID_EMULATOR_DISCOVERY_DIR", &root);
        for name in ["SystemRoot","WINDIR","TEMP","TMP","PATH"] {
            if let Some(value) = std::env::var_os(name) { command.env(name, value); }
        }
        let child = WindowsOwnedChild::spawn(&command, true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let ports = loop {
            if let Ok(value) = fs::read_to_string(root.join("ports.ready")) { break value; }
            assert!(Instant::now() < deadline, "owned listener fixture not ready");
            thread::sleep(Duration::from_millis(50));
        };
        let ports: Vec<u16> = ports.split_whitespace().map(|p| p.parse().unwrap()).collect();
        assert_eq!(ports.len(), 2);
        for (p, ip) in ports.into_iter().zip([IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)]) {
            let found = find(p, |pid| child.contains_live_pid(pid)).unwrap().unwrap();
            assert_eq!(found.addr, SocketAddr::new(ip, p));
        }
        let foreign = TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(find(foreign.local_addr().unwrap().port(), |pid| child.contains_live_pid(pid)).is_err());
        child.terminate_and_wait(Duration::from_secs(5)).unwrap();
        assert!(child.is_exited().unwrap());
    }
}
