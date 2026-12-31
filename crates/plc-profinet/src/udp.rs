//! One UDP socket for the controller and the device.
//!
//! PROFINET has one UDP port for the connection setup (34964), which both a controller
//! and a device listen on, and both would read the other's packets. Here one thread
//! reads the socket and hands each packet to the side it is for.

use fieldlink_core::net::DatagramSocket;
use fieldlink_core::rpc::{ptype, RpcHeader};
use fieldlink_core::uuid;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

type Datagram = (Vec<u8>, SocketAddrV4);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// FieldLink's controller, for the devices the program has.
    Controller,
    /// The PLC as a device.
    Device,
}

/// The side a packet is for. Requests say which interface they want. A response echoes
/// the request's header, so one with the controller interface answers a device's request.
pub fn role_of(packet: &[u8]) -> Option<Role> {
    let (h, _) = RpcHeader::decode(packet).ok()?;
    let request = matches!(h.ptype, ptype::REQUEST | ptype::PING);
    Some(match (request, h.interface) {
        (true, i) if i == uuid::CONTROLLER_INTERFACE => Role::Controller,
        // Also what nobody knows: the device refuses it.
        (true, _) => Role::Device,
        (false, i) if i == uuid::CONTROLLER_INTERFACE => Role::Device,
        (false, _) => Role::Controller,
    })
}

/// Who gets a role's packets.
type Taker = Option<(u64, Sender<Datagram>)>;

struct Shared {
    sock: Box<dyn DatagramSocket>,
    /// Where the packets of each role go, while somebody has it.
    to: Mutex<[Taker; 2]>,
}

/// One side's view of the socket.
pub struct Part {
    shared: Arc<Shared>,
    role: Role,
    /// Tells it from an earlier part of the same role that isn't quite gone.
    id: u64,
    rx: Mutex<Receiver<Datagram>>,
}

impl DatagramSocket for Part {
    fn local_addr(&self) -> SocketAddrV4 {
        self.shared.sock.local_addr()
    }

    fn send_to(&self, data: &[u8], dst: SocketAddrV4) -> io::Result<()> {
        self.shared.sock.send_to(data, dst)
    }

    fn recv_from(&self, timeout: Duration) -> io::Result<Option<Datagram>> {
        match self.rx.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(timeout) {
            Ok(d) => Ok(Some(d)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let mut to = self.shared.to.lock().unwrap_or_else(|e| e.into_inner());
        if to[self.role as usize].as_ref().is_some_and(|t| t.0 == self.id) {
            to[self.role as usize] = None;
        }
    }
}

/// The sockets in use, by address.
#[derive(Default)]
pub struct Ports(Mutex<Vec<(Ipv4Addr, Weak<Shared>)>>);

impl Ports {
    pub const fn new() -> Ports {
        Ports(Mutex::new(Vec::new()))
    }

    /// This role's part of the socket on `ip`, opened with `open` if the other role
    /// doesn't have it open. It closes when both are done with it.
    pub fn part(&self, ip: Ipv4Addr, role: Role, open: impl FnOnce() -> io::Result<Box<dyn DatagramSocket>>) -> io::Result<Part> {
        let mut list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|(_, s)| s.strong_count() > 0);
        let shared = match list.iter().find(|(a, _)| *a == ip).and_then(|(_, s)| s.upgrade()) {
            Some(s) => s,
            None => {
                let s = Arc::new(Shared { sock: open()?, to: Mutex::new([None, None]) });
                list.push((ip, Arc::downgrade(&s)));
                let weak = Arc::downgrade(&s);
                std::thread::Builder::new().name("pn-udp".into()).spawn(move || read(&weak))?;
                s
            }
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        shared.to.lock().unwrap_or_else(|e| e.into_inner())[role as usize] = Some((id, tx));
        Ok(Part { shared, role, id, rx: Mutex::new(rx) })
    }
}

/// Hands out the packets until both sides are gone.
fn read(shared: &Weak<Shared>) {
    while let Some(s) = shared.upgrade() {
        match s.sock.recv_from(Duration::from_millis(50)) {
            Ok(Some(d)) => {
                if let Some(role) = role_of(&d.0)
                    && let Some((_, tx)) = &s.to.lock().unwrap_or_else(|e| e.into_inner())[role as usize]
                {
                    let _ = tx.send(d);
                }
            }
            Ok(None) => {}
            // An ICMP "port unreachable" for something sent earlier comes up here, too.
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fieldlink_core::rpc::opnum;
    use fieldlink_core::uuid::Uuid;

    #[test]
    fn packets_find_their_side() {
        let h = |interface, ptype| {
            let r = RpcHeader::request(Uuid::NIL, interface, Uuid::random(), 0, opnum::CONTROL);
            RpcHeader { ptype, ..r }.encode(&[])
        };
        assert_eq!(role_of(&h(uuid::DEVICE_INTERFACE, ptype::REQUEST)), Some(Role::Device));
        assert_eq!(role_of(&h(uuid::DEVICE_INTERFACE, ptype::RESPONSE)), Some(Role::Controller));
        assert_eq!(role_of(&h(uuid::CONTROLLER_INTERFACE, ptype::REQUEST)), Some(Role::Controller));
        assert_eq!(role_of(&h(uuid::CONTROLLER_INTERFACE, ptype::RESPONSE)), Some(Role::Device));
        assert_eq!(role_of(&h(Uuid::NIL, ptype::REQUEST)), Some(Role::Device));
        assert_eq!(role_of(&[4, 0, 1]), None);
    }

    #[test]
    fn the_socket_closes_when_both_are_done() {
        use fieldlink_core::net::OsUdpSocket;
        let ip = Ipv4Addr::LOCALHOST;
        let ports = Ports::new();
        let open = || OsUdpSocket::bind(ip, 0).map(|s| Box::new(s) as Box<dyn DatagramSocket>);
        let a = ports.part(ip, Role::Controller, open).unwrap();
        let b = ports.part(ip, Role::Device, || panic!("opened twice")).unwrap();
        let addr = a.local_addr();
        let peer = OsUdpSocket::bind(ip, 0).unwrap();
        let pkt = RpcHeader::request(Uuid::NIL, uuid::DEVICE_INTERFACE, Uuid::random(), 0, 0).encode(&[]);
        peer.send_to(&pkt, addr).unwrap();
        assert_eq!(b.recv_from(Duration::from_secs(3)).unwrap().unwrap().0, pkt);
        assert!(a.recv_from(Duration::from_millis(10)).unwrap().is_none());
        // A new part of a role takes over, also when the old one goes later.
        let new = ports.part(ip, Role::Device, || panic!("opened twice")).unwrap();
        drop(b);
        let b = new;
        peer.send_to(&pkt, addr).unwrap();
        assert_eq!(b.recv_from(Duration::from_secs(3)).unwrap().unwrap().0, pkt);
        drop(a);
        assert!(OsUdpSocket::bind(ip, addr.port()).is_err());
        drop(b);
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while OsUdpSocket::bind(ip, addr.port()).is_err() {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
