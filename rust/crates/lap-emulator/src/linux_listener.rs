//! Resolve only a kernel-observed loopback listener held by the retained Linux
//! emulator process. The private SDK record contains a port, not an address.
use super::{err, ControlError};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

fn address(hex: &str) -> Option<IpAddr> {
    // /proc prints each native-endian 32-bit word as a hexadecimal integer.
    let word = |x: &str| u32::from_str_radix(x, 16).ok().map(u32::to_ne_bytes);
    if !hex.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
    match hex.len() {
        8 => Some(Ipv4Addr::from(word(hex)?).into()),
        32 => {
            let mut octets = [0; 16];
            for i in 0..4 { octets[4*i..4*i+4].copy_from_slice(&word(&hex[8*i..8*i+8])?); }
            let v6 = Ipv6Addr::from(octets);
            Some(v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)))
        }
        _ => None,
    }
}

fn table(r: impl BufRead, wanted: u16, result: &mut Option<(IpAddr,u64)>) -> Result<(), ControlError> {
    for (n,line) in r.lines().enumerate() {
        if n>65_536 { return Err(err("Emulator listener table exceeds its bound.")); }
        let line = line.map_err(|_| err("Cannot read the emulator listener table."))?;
        let mut f = line.split_ascii_whitespace();
        let Some(local) = f.nth(1) else { continue; };
        if f.nth(1)!=Some("0A") { continue; } // LISTEN, not a connected client
        let Some((a,p))=local.split_once(':') else { continue; };
        if u16::from_str_radix(p,16).ok()!=Some(wanted) { continue; }
        let ip = address(a).ok_or_else(||err("Invalid emulator listener address."))?;
        if ip!=IpAddr::V4(Ipv4Addr::LOCALHOST) && ip!=IpAddr::V6(Ipv6Addr::LOCALHOST) {
            return Err(err("Registered emulator port is not exclusively on loopback."));
        }
        let ino = f.nth(5).and_then(|v|v.parse::<u64>().ok()).filter(|v|*v!=0)
            .ok_or_else(||err("Invalid emulator listener identity."))?;
        if result.replace((ip,ino)).is_some(){ return Err(err("Ambiguous listener at the registered emulator port.")); }
    }
    Ok(())
}

pub(super) fn find(pid:u32,port:u16) -> Result<Option<SocketAddr>,ControlError> {
    if pid==0 || port==0 { return Err(err("Missing retained emulator listener identity.")); }
    let base=std::path::PathBuf::from(format!("/proc/{pid}"));
    let mut result=None;
    for name in ["net/tcp","net/tcp6"] {
        let f=match fs::File::open(base.join(name)) {
            Ok(f)=>f,
            Err(e) if name=="net/tcp6" && e.kind()==std::io::ErrorKind::NotFound=>continue,
            Err(_)=>return Err(err("Cannot verify the retained emulator listener.")),
        };
        table(BufReader::new(f),port,&mut result)?;
    }
    let Some((ip,ino))=result else { return Ok(None); };
    let wanted=format!("socket:[{ino}]");
    let fds=fs::read_dir(base.join("fd")).map_err(|_|err("Cannot verify the retained emulator's sockets."))?;
    for (n,entry) in fds.enumerate(){
        if n>16_384 { return Err(err("Emulator descriptor table exceeds its bound.")); }
        let entry=entry.map_err(|_|err("Cannot verify the retained emulator's sockets."))?;
        if fs::read_link(entry.path()).is_ok_and(|s|s==Path::new(&wanted)){
            return Ok(Some(SocketAddr::new(ip,port)));
        }
    }
    Err(err("The registered loopback listener is not held by the retained emulator."))
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn actual_owned_v4_socket(){
        let listener=std::net::TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
        let addr=listener.local_addr().unwrap();
        assert_eq!(find(std::process::id(),addr.port()).unwrap(),Some(addr));
    }
    #[test] fn kernel_mapped_loopback_resolves_to_literal_v4(){
        let listener=std::net::TcpListener::bind((Ipv4Addr::LOCALHOST.to_ipv6_mapped(),0)).unwrap();
        let port=listener.local_addr().unwrap().port();
        assert_eq!(find(std::process::id(),port).unwrap(),Some(SocketAddr::new(Ipv4Addr::LOCALHOST.into(),port)));
    }
    #[test] fn another_ordinary_process_is_not_accepted_as_socket_owner(){
        let listener=std::net::TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
        let mut other=std::process::Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let result=find(other.id(),listener.local_addr().unwrap().port());
        let _=other.kill(); let _=other.wait();
        assert!(result.is_err());
    }
    #[test] fn wildcard_and_ambiguous_are_not_credentials_destinations(){
        let row=|ip:&str| format!("0: {ip}:216A 00000000:0000 0A 0 0 0 0 0 1828 0\n");
        assert!(table(row("00000000").as_bytes(),8554,&mut None).is_err());
        let ip=format!("{:08X}",u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets()));
        let mut one=None;
        table(row(&ip).as_bytes(),8554,&mut one).unwrap();
        assert_eq!(one,Some((IpAddr::V4(Ipv4Addr::LOCALHOST),1828)));
        assert!(table(row(&ip).as_bytes(),8554,&mut one).is_err());
    }
}
