//! A raw Ethernet link that passes every frame type the network scan needs (ARP, IP,
//! LLDP, Profinet). FieldLink's own link hands over Profinet frames only.
//! AF_PACKET on Linux, Npcap on Windows; not available elsewhere.

use fieldlink_core::net::{AdapterInfo, FrameLink};
use std::io;
use std::sync::Arc;

pub fn open(a: &AdapterInfo) -> io::Result<Arc<dyn FrameLink>> {
    if a.mac == [0; 6] {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "it is not an Ethernet adapter (no MAC address)"));
    }
    #[cfg(target_os = "linux")]
    return Ok(Arc::new(linux::Link::open(a)?));
    #[cfg(windows)]
    return Ok(Arc::new(windows::Link::open(a)?));
    #[cfg(not(any(windows, target_os = "linux")))]
    Err(io::Error::new(io::ErrorKind::Unsupported, "raw Ethernet is not supported on this system"))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use fieldlink_core::net::Mac;
    use std::ffi::CString;
    use std::mem::{size_of, zeroed};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::time::Duration;

    const ALL: u16 = (libc::ETH_P_ALL as u16).to_be();

    pub struct Link {
        fd: OwnedFd,
        mac: Mac,
    }

    impl Link {
        pub fn open(a: &AdapterInfo) -> io::Result<Self> {
            let name = CString::new(a.name.as_str()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            // SAFETY: plain socket calls on structures that live across each call.
            unsafe {
                let index = libc::if_nametoindex(name.as_ptr());
                if index == 0 {
                    return Err(io::Error::last_os_error());
                }
                // Protocol 0: nothing is received until the socket is bound to the adapter.
                let raw = libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 0);
                if raw < 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(raw);
                let mut sll: libc::sockaddr_ll = zeroed();
                sll.sll_family = libc::AF_PACKET as u16;
                sll.sll_protocol = ALL;
                sll.sll_ifindex = index as i32;
                if libc::bind(raw, (&raw const sll).cast(), size_of::<libc::sockaddr_ll>() as u32) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // Multicast from others (LLDP, mDNS); the scan still works without it.
                let mut m: libc::packet_mreq = zeroed();
                m.mr_ifindex = index as i32;
                m.mr_type = libc::PACKET_MR_ALLMULTI as u16;
                libc::setsockopt(raw, libc::SOL_PACKET, libc::PACKET_ADD_MEMBERSHIP, (&raw const m).cast(), size_of::<libc::packet_mreq>() as u32);
                Ok(Link { fd, mac: a.mac })
            }
        }
    }

    impl FrameLink for Link {
        fn mac(&self) -> Mac {
            self.mac
        }

        fn send(&self, frame: &[u8]) -> io::Result<()> {
            // SAFETY: the pointer and length are of `frame`.
            let n = unsafe { libc::send(self.fd.as_raw_fd(), frame.as_ptr().cast(), frame.len(), 0) };
            if n < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }

        fn recv(&self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            let mut p = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let mut buf = vec![0u8; 2048];
            // SAFETY: one pollfd; the buffer's own pointer and length.
            let n = unsafe {
                match libc::poll(&mut p, 1, timeout.as_millis() as i32) {
                    0 => return Ok(None),
                    r if r < 0 => -1,
                    _ => libc::recv(p.fd, buf.as_mut_ptr().cast(), buf.len(), 0),
                }
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted { Ok(None) } else { Err(e) };
            }
            buf.truncate(n as usize);
            Ok(Some(buf))
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use fieldlink_core::net::{Mac, format_mac};
    use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library as WinLib};
    use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_void};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    type Pcap = *mut c_void;

    #[repr(C)]
    struct Header {
        tv_sec: c_long,
        tv_usec: c_long,
        caplen: c_uint,
        len: c_uint,
    }

    #[repr(C)]
    struct Program {
        len: c_uint,
        insns: *mut c_void,
    }

    /// The functions of Npcap's wpcap.dll the scan uses.
    struct Api {
        open_live: unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> Pcap,
        next_ex: unsafe extern "C" fn(Pcap, *mut *mut Header, *mut *const u8) -> c_int,
        sendpacket: unsafe extern "C" fn(Pcap, *const u8, c_int) -> c_int,
        close: unsafe extern "C" fn(Pcap),
        geterr: unsafe extern "C" fn(Pcap) -> *mut c_char,
        compile: unsafe extern "C" fn(Pcap, *mut Program, *const c_char, c_int, c_uint) -> c_int,
        setfilter: unsafe extern "C" fn(Pcap, *mut Program) -> c_int,
        freecode: unsafe extern "C" fn(*mut Program),
        /// Keeps the functions above loaded.
        _lib: WinLib,
    }

    impl Api {
        fn load() -> io::Result<Api> {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            // SAFETY: wpcap.dll is Npcap's; the types are those of its pcap.h.
            unsafe {
                let lib = WinLib::load_with_flags(format!(r"{root}\System32\Npcap\wpcap.dll"), LOAD_WITH_ALTERED_SEARCH_PATH)
                    .or_else(|_| WinLib::load_with_flags("wpcap.dll", LOAD_WITH_ALTERED_SEARCH_PATH))
                    .map_err(|_| io::Error::new(io::ErrorKind::NotFound, "Npcap is not installed: get it from https://npcap.com"))?;
                macro_rules! sym {
                    ($name:literal) => {
                        *lib.get(concat!($name, "\0").as_bytes()).map_err(io::Error::other)?
                    };
                }
                Ok(Api {
                    open_live: sym!("pcap_open_live"),
                    next_ex: sym!("pcap_next_ex"),
                    sendpacket: sym!("pcap_sendpacket"),
                    close: sym!("pcap_close"),
                    geterr: sym!("pcap_geterr"),
                    compile: sym!("pcap_compile"),
                    setfilter: sym!("pcap_setfilter"),
                    freecode: sym!("pcap_freecode"),
                    _lib: lib,
                })
            }
        }
    }

    struct Handle(Pcap);
    // SAFETY: the handle is only used under the link's mutex.
    unsafe impl Send for Handle {}

    pub struct Link {
        api: Api,
        handle: Mutex<Handle>,
        mac: Mac,
    }

    impl Link {
        pub fn open(a: &AdapterInfo) -> io::Result<Self> {
            let api = Api::load()?;
            let name = CString::new(a.name.as_str()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let mut err = [0 as c_char; 512];
            // SAFETY: strings are NUL-terminated and the error buffer is larger than pcap's 256.
            let p = unsafe { (api.open_live)(name.as_ptr(), 2048, 1, 1, err.as_mut_ptr()) };
            if p.is_null() {
                let text = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned();
                return Err(io::Error::other(text));
            }
            let link = Link { api, handle: Mutex::new(Handle(p)), mac: a.mac };
            // "vlan" moves the offsets of what follows it, so it comes last.
            let filter = format!("not ether src {} and (arp or ip6 or ether proto 0x8892 or ether proto 0x88cc or (ip and ether multicast) or udp port 137 or udp port 5353 or vlan)", format_mac(&a.mac).to_lowercase());
            let filter = CString::new(filter).unwrap_or_default();
            let mut prog = Program { len: 0, insns: std::ptr::null_mut() };
            // SAFETY: the handle is open. Without the filter the scan only has more to skip.
            unsafe {
                if (link.api.compile)(p, &mut prog, filter.as_ptr(), 1, u32::MAX) == 0 {
                    (link.api.setfilter)(p, &mut prog);
                    (link.api.freecode)(&mut prog);
                }
            }
            Ok(link)
        }

        fn error(&self, p: Pcap) -> io::Error {
            // SAFETY: the handle is open; pcap returns a NUL-terminated string.
            io::Error::other(unsafe { CStr::from_ptr((self.api.geterr)(p)) }.to_string_lossy().into_owned())
        }
    }

    impl Drop for Link {
        fn drop(&mut self) {
            let p = self.handle.get_mut().unwrap_or_else(|e| e.into_inner()).0;
            // SAFETY: opened in `open`, closed only here.
            unsafe { (self.api.close)(p) }
        }
    }

    impl FrameLink for Link {
        fn mac(&self) -> Mac {
            self.mac
        }

        fn send(&self, frame: &[u8]) -> io::Result<()> {
            let h = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: the pointer and length are of `frame`.
            if unsafe { (self.api.sendpacket)(h.0, frame.as_ptr(), frame.len() as c_int) } != 0 {
                return Err(self.error(h.0));
            }
            Ok(())
        }

        fn recv(&self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            let h = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            let end = Instant::now() + timeout;
            loop {
                let (mut hdr, mut data) = (std::ptr::null_mut(), std::ptr::null());
                // SAFETY: on 1, pcap points at a packet valid until the next call.
                match unsafe { (self.api.next_ex)(h.0, &mut hdr, &mut data) } {
                    1 => return Ok(Some(unsafe { std::slice::from_raw_parts(data, (*hdr).caplen as usize) }.to_vec())),
                    0 if Instant::now() >= end => return Ok(None),
                    0 => {}
                    _ => return Err(self.error(h.0)),
                }
            }
        }
    }
}
