use super::cip::refused;
use super::*;
use plc_vm::enip::{Net, Received, Settings};
use plc_vm::layout::{DB_START, M_START};

const AT: u32 = M_START + 512;
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn identity() -> Identity {
    Identity { serial: 0x1234_5678, name: "RhubarbPi".into(), revision: (1, 16) }
}

/// A forward open for the adapter of these tests, with parts to change.
#[derive(Clone)]
struct Open {
    serial: u16,
    from_size: u16,
    to_size: u16,
    to_kind: u16,
    rpi: u32,
    trigger: u8,
    path: Vec<u8>,
    large: bool,
}

/// 8 bytes from the controller (with the Run/Idle word), 12 to it.
fn open() -> Open {
    Open { serial: 1, from_size: 14, to_size: 14, to_kind: 2, rpi: 10_000, trigger: 1, path: vec![0x20, 4, 0x24, 151, 0x2C, 150, 0x2C, 100], large: false }
}

const TO_ID: u32 = 0xAABB_0001;

impl Open {
    fn cip(&self) -> Vec<u8> {
        let mut m = vec![if self.large { 0x5B } else { 0x54 }, 2, 0x20, 6, 0x24, 1, 10, 5, 0, 0, 0, 0];
        m.extend(TO_ID.to_le_bytes());
        m.extend(self.serial.to_le_bytes());
        m.extend([1, 0, 9, 9, 9, 9, 0, 0, 0, 0]);
        for (size, kind) in [(self.from_size, 2), (self.to_size, self.to_kind)] {
            m.extend(self.rpi.to_le_bytes());
            // Fixed size, scheduled priority.
            if self.large {
                m.extend((size as u32 | 2 << 26 | (kind as u32) << 29).to_le_bytes());
            } else {
                m.extend((size | 2 << 10 | kind << 13).to_le_bytes());
            }
        }
        m.extend([self.trigger, self.path.len() as u8 / 2]);
        m.extend(&self.path);
        m
    }

    fn close(&self) -> Vec<u8> {
        let mut m = vec![0x4E, 2, 0x20, 6, 0x24, 1, 10, 5];
        m.extend(self.serial.to_le_bytes());
        m.extend([1, 0, 9, 9, 9, 9, 4, 0]);
        m.extend(&self.path);
        m
    }
}

fn message(command: u16, session: u32, data: &[u8]) -> Vec<u8> {
    let mut m = command.to_le_bytes().to_vec();
    m.extend((data.len() as u16).to_le_bytes());
    m.extend(session.to_le_bytes());
    m.extend([0; 4]);
    m.extend(*b"context!");
    m.extend([0; 4]);
    m.extend(data);
    m
}

/// An adapter without sockets, its PLC in RUN.
fn adapter() -> Adapter {
    let mut a = Adapter::new(identity(), 8, 2222);
    a.put(Some((Settings { send_inst: 100, recv_inst: 150, vendor: 0 }, (1..=12).collect())));
    a
}

const PEERS: Peers = Peers { controller: Ipv4Addr::new(10, 0, 0, 1), own: Ipv4Addr::new(10, 0, 0, 2) };

/// Sends a CIP request in a session: the CIP answer, and the items after it.
fn ask(a: &mut Adapter, cip: &[u8], now: Instant) -> (Vec<u8>, Vec<u8>) {
    let mut session = 0;
    a.message(&message(0x65, 0, &[1, 0, 0, 0]), &mut session, PEERS, now).unwrap().unwrap();
    let mut d = vec![0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
    d.extend((cip.len() as u16).to_le_bytes());
    d.extend(cip);
    let r = a.message(&message(0x6F, session, &d), &mut session, PEERS, now).unwrap().unwrap();
    assert_eq!(r[8..12], [0; 4], "encapsulation status");
    let n = u16::from_le_bytes([r[38], r[39]]) as usize;
    (r[40..40 + n].to_vec(), r[40 + n..].to_vec())
}

fn data(id: u32, count: u32, body: &[u8]) -> Vec<u8> {
    let mut p = vec![2, 0, 2, 0x80, 8, 0];
    p.extend(id.to_le_bytes());
    p.extend(count.to_le_bytes());
    p.extend([0xB1, 0]);
    p.extend((2 + body.len() as u16).to_le_bytes());
    p.extend((count as u16).to_le_bytes());
    p.extend(body);
    p
}

#[test]
fn a_connection_lives_and_dies() {
    let mut a = adapter();
    let t = Instant::now();
    let ms = Duration::from_millis;
    let (r, items) = ask(&mut a, &open().cip(), t);
    assert_eq!(r[..4], [0xD4, 0, 0, 0]);
    let from_id = u32::from_le_bytes(r[4..8].try_into().unwrap());
    assert_eq!(r[8..12], TO_ID.to_le_bytes(), "the controller names what it receives");
    assert_eq!(r[12..], [1, 0, 1, 0, 9, 9, 9, 9, 0x10, 0x27, 0, 0, 0x10, 0x27, 0, 0, 0, 0]);
    assert!(items.is_empty());
    // Our data, every 10 ms.
    let p = a.due(t);
    assert_eq!(p, vec![(SocketAddrV4::new(PEERS.controller, 2222), data(TO_ID, 1, &(1..=12).collect::<Vec<_>>()))]);
    assert!(a.due(t + ms(9)).is_empty());
    assert_eq!(a.due(t + ms(10)).len(), 1);
    assert_eq!(a.due(t + ms(500)).len(), 1, "late packets aren't made up for");
    // The controller's data, in Run mode.
    let body = |run: u8, v: u8| [&[run, 0, 0, 0][..], &[v; 8]].concat();
    assert_eq!(a.take().0, Net { up: true, connected: true, run: false, error: 0, peer: 0x0A00_0001, opened: 1 });
    a.packet(&data(from_id, 5, &body(1, 7)), PEERS.controller, t + ms(20)).unwrap();
    assert_eq!(a.take(), (Net { up: true, connected: true, run: true, error: 0, peer: 0x0A00_0001, opened: 1 }, Received::Data(vec![7; 8])));
    // Not taken: an old one, one from elsewhere, a wrong size, another connection.
    assert!(a.packet(&data(from_id, 4, &body(1, 8)), PEERS.controller, t).is_none());
    assert!(a.packet(&data(from_id, 6, &body(1, 8)), LOCAL, t).is_none());
    assert!(a.packet(&data(from_id, 6, &body(1, 8)[..11]), PEERS.controller, t).is_none());
    assert!(a.packet(&data(from_id + 1, 6, &body(1, 8)), PEERS.controller, t).is_none());
    assert_eq!(a.take().1, Received::Nothing);
    // Program mode: lost, once.
    a.packet(&data(from_id, 6, &body(0, 9)), PEERS.controller, t + ms(30)).unwrap();
    assert_eq!(a.take().1, Received::Lost);
    a.packet(&data(from_id, 7, &body(0, 9)), PEERS.controller, t + ms(40)).unwrap();
    assert_eq!(a.take().1, Received::Nothing);
    // Silent for 4 intervals.
    assert!(!a.expire(t + ms(79)));
    assert!(a.expire(t + ms(81)));
    let (net, r) = a.take();
    assert_eq!((net.connected, r), (false, Received::Lost));
    assert!(a.due(t + ms(900)).is_empty());
    // Opened again, then closed.
    assert_eq!(ask(&mut a, &open().cip(), t).0[2], 0);
    assert_eq!(ask(&mut a, &open().close(), t).0, [0xCE, 0, 0, 0, 1, 0, 1, 0, 9, 9, 9, 9, 0, 0]);
    assert!(a.connections.is_empty());
    assert_eq!(ask(&mut a, &open().close(), t).0[..6], [0xCE, 0, 1, 1, 7, 1]);
    // The PLC stops: the connection ends, and none is taken.
    assert_eq!(ask(&mut a, &open().cip(), t).0[2], 0);
    a.put(None);
    assert!(a.connections.is_empty());
    assert_eq!(ask(&mut a, &open().cip(), t).0[4..6], refused::NOT_READY.to_le_bytes());
}

#[test]
fn connections_are_checked() {
    let t = Instant::now();
    let refuse = |o: Open| {
        let mut a = adapter();
        let r = ask(&mut a, &o.cip(), t).0;
        assert_eq!((r[1], r[2], r[3], a.connections.len()), (0, 1, 1, 0), "{r:?}");
        let e = u16::from_le_bytes([r[4], r[5]]);
        assert_eq!(a.take().0.error, e as u32);
        e
    };
    let path = |p: &[u8]| Open { path: p.to_vec(), ..open() };
    assert_eq!(refuse(Open { from_size: 15, ..open() }), refused::FROM_SIZE);
    // 4 bytes less with the Run/Idle word, which is 8 bytes without it: not to be mixed up.
    assert_eq!(refuse(Open { from_size: 10, ..open() }), refused::FROM_SIZE);
    assert_eq!(refuse(Open { to_size: 12, ..open() }), refused::TO_SIZE);
    assert_eq!(refuse(Open { rpi: 1000, ..open() }), refused::RPI);
    assert_eq!(refuse(Open { trigger: 0xA3, ..open() }), refused::TRANSPORT_CLASS);
    assert_eq!(refuse(Open { to_kind: 0, ..open() }), refused::CONNECTION_TYPE);
    assert_eq!(refuse(path(&[0x20, 4, 0x24, 151, 0x2C, 151, 0x2C, 100])), refused::FROM_INSTANCE);
    assert_eq!(refuse(path(&[0x20, 4, 0x24, 151, 0x2C, 150, 0x2C, 101])), refused::TO_INSTANCE);
    assert_eq!(refuse(path(&[0x20, 4, 0x24, 151, 0x2C, 150])), refused::TO_INSTANCE);
    assert_eq!(refuse(path(&[0x20, 4, 0x24, 151, 0x2C, 150, 0x2C, 100, 0x80, 1, 5, 5])), refused::CONFIG_SIZE);
    let key = |k: [u8; 8]| path(&[&[0x34, 4][..], &k, &open().path].concat());
    assert_eq!(refuse(key([1, 0, 0, 0, 0, 0, 0, 0])), refused::VENDOR_OR_PRODUCT);
    assert_eq!(refuse(key([0, 0, 7, 0, 0, 0, 0, 0])), refused::DEVICE_TYPE);
    assert_eq!(refuse(key([0, 0, 12, 0, 1, 0, 2, 1])), refused::REVISION);
    // Taken: no key, a fitting one, 16-bit instances, the large kind.
    for o in [
        key([0; 8]),
        key([0, 0, 12, 0, 1, 0, 0x81, 3]),
        path(&[0x20, 4, 0x2D, 0, 150, 0, 0x2D, 0, 100, 0]),
        Open { large: true, ..open() },
    ] {
        assert_eq!(ask(&mut adapter(), &o.cip(), t).0[2], 0);
    }
    // One owner; others may listen.
    let mut a = adapter();
    assert_eq!(ask(&mut a, &open().cip(), t).0[2], 0);
    assert_eq!(ask(&mut a, &open().cip(), t).0[4..6], refused::DUPLICATE.to_le_bytes());
    assert_eq!(ask(&mut a, &Open { serial: 2, ..open() }.cip(), t).0[4..6], refused::OWNED.to_le_bytes());
    let listen = Open { serial: 3, from_size: 2, to_kind: 1, path: vec![0x20, 4, 0x24, 151, 0x2C, 198, 0x2C, 100], ..open() };
    let (r, items) = ask(&mut a, &listen.cip(), t);
    assert_eq!(r[2], 0);
    // Multicast: 239.192.1.0 + 32 × (host - 1), named by us.
    assert_eq!(items, [1, 0x80, 16, 0, 0, 2, 0x08, 0xAE, 239, 192, 1, 32, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(a.due(t)[1].0.to_string(), "239.192.1.32:2222");
    // The listener's leaving takes nothing from the owner.
    a.take();
    ask(&mut a, &listen.close(), t);
    assert_eq!(a.take().1, Received::Nothing);
}

#[test]
fn objects_and_bad_messages() {
    let mut a = adapter();
    let t = Instant::now();
    let all = ask(&mut a, &[1, 2, 0x20, 1, 0x24, 1], t).0;
    assert_eq!(all, [&[0x81, 0, 0, 0, 0, 0, 12, 0, 1, 0, 1, 16, 0x30, 0, 0x78, 0x56, 0x34, 0x12, 9][..], b"RhubarbPi"].concat());
    assert_eq!(ask(&mut a, &[0x0E, 3, 0x20, 1, 0x24, 1, 0x30, 7], t).0, [&[0x8E, 0, 0, 0, 9][..], b"RhubarbPi"].concat());
    assert_eq!(ask(&mut a, &[0x0E, 3, 0x20, 4, 0x24, 100, 0x30, 3], t).0[4..], (1..=12).collect::<Vec<u8>>());
    assert_eq!(ask(&mut a, &[0x0E, 3, 0x20, 4, 0x24, 150, 0x30, 4], t).0[4..], [8, 0]);
    // Writing the assembly beside the connection, another instance, service and class.
    assert_eq!(ask(&mut a, &[0x10, 3, 0x20, 4, 0x24, 150, 0x30, 3, 1, 1], t).0, [0x90, 0, 0x0E, 0]);
    assert_eq!(ask(&mut a, &[0x0E, 3, 0x20, 4, 0x24, 99, 0x30, 3], t).0[2], 5);
    assert_eq!(ask(&mut a, &[5, 2, 0x20, 1, 0x24, 1], t).0[2], 8, "no reset over the network");
    assert_eq!(ask(&mut a, &[0x4C, 2, 0x20, 0x6B, 0x24, 1], t).0[2], 5);
    // Who is there, without a session.
    let id = a.message(&message(0x63, 0, &[]), &mut 0, PEERS, t).unwrap().unwrap();
    assert_eq!(id[24..28], [1, 0, 0x0C, 0]);
    assert_eq!(id[32..40], [0, 2, 0xAF, 0x12, 10, 0, 0, 2]);
    assert_eq!(&id[id.len() - 10..id.len() - 1], b"RhubarbPi");
    // Requests cut short at any place are refused, not a crash.
    let mut session = 0;
    a.message(&message(0x65, 0, &[1, 0, 0, 0]), &mut session, PEERS, t).unwrap();
    let cip = open().cip();
    for n in 0..cip.len() {
        let mut d = vec![0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
        d.extend((n as u16).to_le_bytes());
        d.extend(&cip[..n]);
        a.message(&message(0x6F, session, &d), &mut session, PEERS, t).unwrap();
        a.message(&message(0x6F, session, &d[..n.min(d.len())]), &mut session, PEERS, t).unwrap();
        a.packet(&data(1, 1, &[0; 12])[..n.min(30)], PEERS.controller, t);
    }
    assert!(a.connections.is_empty());
    // Without a session nothing is done.
    let r = a.message(&message(0x6F, session + 1, &[]), &mut session, PEERS, t).unwrap().unwrap();
    assert_eq!(r[8], 0x64);
}

#[derive(Clone)]
struct TestPlc(Arc<Mutex<(Vec<u8>, bool)>>);

impl Plc for TestPlc {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
        let mut g = self.0.lock().ok()?;
        let (mem, running) = &mut *g;
        Some(f(mem, *running))
    }
}

#[test]
fn over_the_network() {
    let plc = TestPlc(Arc::new(Mutex::new((vec![0; (DB_START + 64) as usize], true))));
    let set = |at: u32, b: &[u8]| plc.0.lock().unwrap().0[at as usize..at as usize + b.len()].copy_from_slice(b);
    let get = |at: u32, n: usize| plc.0.lock().unwrap().0[at as usize..at as usize + n].to_vec();
    set(AT, &[1]);
    set(AT + 20, &[100, 0, 150, 0]);
    set(DB_START, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    // 10 bytes to the controller, sent as 12; 6 from it, sent as 8.
    let cfg = enip::Adapter { addr: 8 * AT, send: (DB_START, 10), recv: (DB_START + 16, 6) };
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = lines.clone();
    let log: Log = Arc::new(move |m: &str| l.lock().unwrap().push(m.into()));
    let server = Server::start(LOCAL, Ports { tcp: 0, io: 0 }, cfg, identity(), plc.clone(), log).unwrap();
    let wait = |what: &str, ok: &mut dyn FnMut() -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let io = UdpSocket::bind((LOCAL, 0)).unwrap();
    io.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut s = TcpStream::connect((LOCAL, server.ports().tcp)).unwrap();
    let mut call = |m: Vec<u8>| {
        s.write_all(&m).unwrap();
        let mut h = [0; 24];
        s.read_exact(&mut h).unwrap();
        let mut d = vec![0; u16::from_le_bytes([h[2], h[3]]) as usize];
        s.read_exact(&mut d).unwrap();
        (u32::from_le_bytes(h[4..8].try_into().unwrap()), d)
    };
    let session = call(message(0x65, 0, &[1, 0, 0, 0])).0;
    let mut rr = |cip: Vec<u8>| {
        let mut d = vec![0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0xB2, 0];
        d.extend((cip.len() as u16).to_le_bytes());
        d.extend(cip);
        // Our packets, please, to the port of this test.
        d.extend([1, 0x80, 16, 0, 0, 2]);
        d.extend(io.local_addr().unwrap().port().to_be_bytes());
        d.extend([0; 12]);
        call(message(0x6F, session, &d)).1
    };
    // The PLC side comes up a moment after the socket.
    let mut r = Vec::new();
    wait("the connection", &mut || {
        r = rr(open().cip());
        r[18] == 0
    });
    let from_id = u32::from_le_bytes(r[20..24].try_into().unwrap());
    assert_eq!(r[r.len() - 20..r.len() - 16], [0, 0x80, 16, 0], "where to send, as it is not port 2222");
    let mut buf = [0; 100];
    let (n, from) = io.recv_from(&mut buf).unwrap();
    assert_eq!(buf[n - 12..n], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 0]);
    let mut count = 0;
    let mut send = |run: u8, v: u8| {
        count += 1;
        io.send_to(&data(from_id, count, &[&[run, 0, 0, 0][..], &[v; 8]].concat()), from).unwrap();
    };
    wait("the controller's data", &mut || {
        send(1, 0x42);
        get(DB_START + 16, 8) == [0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0, 0]
    });
    wait("the block's view", &mut || {
        send(1, 0x42);
        get(AT + 32, 3) == [1, 1, 1]
    });
    // Silence: the data goes to zero.
    wait("the zeros", &mut || get(DB_START + 16, 6) == [0; 6] && get(AT + 33, 1) == [0]);
    // STOP: nothing more is sent, and no connection taken.
    assert_eq!(rr(Open { serial: 2, ..open() }.cip())[18], 0);
    plc.0.lock().unwrap().1 = false;
    wait("the refusal", &mut || rr(Open { serial: 3, ..open() }.cip())[20..22] == refused::NOT_READY.to_le_bytes());
    drop(server);
    let lines = lines.lock().unwrap();
    assert!(lines.iter().any(|l| l == "controller 127.0.0.1 connected") && lines.iter().any(|l| l == "controller 127.0.0.1 gone"), "{lines:?}");
}
