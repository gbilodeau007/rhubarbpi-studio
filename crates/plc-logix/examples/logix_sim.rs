//! A simulated Allen-Bradley Logix controller, to try TPO_LogixClient without one:
//! `cargo run -p plc-logix --example logix_sim -- [port] [slot]`. It is on this computer
//! only. Counter counts up; Speed_Copy follows what is written to Speed_SP.

#[path = "../src/sim.rs"]
mod sim;

use sim::{Tag, Tags};

fn main() {
    let mut args = std::env::args().skip(1);
    let port = args.next().and_then(|a| a.parse().ok()).unwrap_or(44818);
    let slot = args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    let tags = Tags::default();
    {
        let mut t = tags.lock().unwrap();
        t.insert("counter".into(), Tag::new(0xC4, 4, 1));
        t.insert("speed_sp".into(), Tag::new(0xCA, 4, 1));
        t.insert("speed_copy".into(), Tag { read_only: true, ..Tag::new(0xCA, 4, 1) });
        t.insert("start".into(), Tag::new(0xC1, 1, 1));
        t.insert("levels".into(), Tag::new(0xC3, 2, 10));
        t.insert("lamps".into(), Tag { data: vec![0b1010_0101; 8], ..Tag::new(0xD3, 4, 2) });
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("cannot listen");
    println!("Logix simulator on 127.0.0.1:{port}, slot {slot}: {:?}", tags.lock().unwrap().keys().collect::<Vec<_>>());
    let t = tags.clone();
    std::thread::spawn(move || sim::serve(listener, slot, t, Default::default()));
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut t = tags.lock().unwrap();
        let n = u32::from_le_bytes(t["counter"].data[..4].try_into().unwrap()).wrapping_add(1);
        t.get_mut("counter").unwrap().data = n.to_le_bytes().to_vec();
        t.get_mut("speed_copy").unwrap().data = t["speed_sp"].data.clone();
    }
}
