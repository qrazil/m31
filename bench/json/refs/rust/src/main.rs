//! serde_json and sonic-rs reference driver, one binary for both.
//!
//!     rustjson serde|sonic --bench FILE ITERS
//!     rustjson serde|sonic --emit FILE
//!
//! Each parses into its own dynamic `Value` from bytes (UTF-8 validated),
//! walks it for the checksum and stringifies it. Protocol and checksum as in
//! ../common.h.
use std::time::Instant;

#[derive(Default)]
struct Check {
    nodes: u64,
    ints: u64,
    floatbits: u64,
    strbytes: u64,
}

fn walk_serde(v: &serde_json::Value, c: &mut Check) {
    use serde_json::Value::*;
    c.nodes += 1;
    match v {
        Number(n) => {
            if let Some(i) = n.as_i64() {
                c.ints = c.ints.wrapping_add(i as u64);
            } else if let Some(u) = n.as_u64() {
                c.ints = c.ints.wrapping_add(u);
            } else {
                c.floatbits = c.floatbits.wrapping_add(n.as_f64().unwrap().to_bits());
            }
        }
        String(s) => c.strbytes += s.len() as u64,
        Array(a) => a.iter().for_each(|x| walk_serde(x, c)),
        Object(o) => {
            for (k, x) in o {
                c.strbytes += k.len() as u64;
                walk_serde(x, c);
            }
        }
        _ => {}
    }
}

fn walk_sonic(v: &sonic_rs::Value, c: &mut Check) {
    use sonic_rs::{JsonContainerTrait, JsonValueTrait};
    c.nodes += 1;
    if let Some(a) = v.as_array() {
        a.iter().for_each(|x| walk_sonic(x, c));
    } else if let Some(o) = v.as_object() {
        for (k, x) in o.iter() {
            c.strbytes += k.len() as u64;
            walk_sonic(x, c);
        }
    } else if let Some(s) = v.as_str() {
        c.strbytes += s.len() as u64;
    } else if v.is_number() {
        if let Some(i) = v.as_i64() {
            c.ints = c.ints.wrapping_add(i as u64);
        } else if let Some(u) = v.as_u64() {
            c.ints = c.ints.wrapping_add(u);
        } else {
            c.floatbits = c.floatbits.wrapping_add(v.as_f64().unwrap().to_bits());
        }
    }
}

trait Lib {
    type V;
    fn parse(buf: &[u8]) -> Self::V;
    fn walk(v: &Self::V, c: &mut Check);
    fn write(v: &Self::V) -> String;
}

struct Serde;
impl Lib for Serde {
    type V = serde_json::Value;
    fn parse(buf: &[u8]) -> Self::V {
        serde_json::from_slice(buf).expect("serde_json parse")
    }
    fn walk(v: &Self::V, c: &mut Check) {
        walk_serde(v, c)
    }
    fn write(v: &Self::V) -> String {
        serde_json::to_string(v).unwrap()
    }
}

struct Sonic;
impl Lib for Sonic {
    type V = sonic_rs::Value;
    fn parse(buf: &[u8]) -> Self::V {
        sonic_rs::from_slice(buf).expect("sonic-rs parse")
    }
    fn walk(v: &Self::V, c: &mut Check) {
        walk_sonic(v, c)
    }
    fn write(v: &Self::V) -> String {
        sonic_rs::to_string(v).unwrap()
    }
}

fn result(op: &str, samples: &[i64]) {
    let mut s = samples.to_vec();
    s.sort();
    println!("RESULT {} {} {}", op, s[s.len() / 2], s[0]);
}

fn run<L: Lib>(mode: &str, buf: &[u8], iters: usize) {
    if mode == "--emit" {
        println!("{}", L::write(&L::parse(buf)));
        return;
    }
    let mut check = Check::default();
    L::walk(&L::parse(buf), &mut check);
    println!(
        "CHECK {} {} {} {}",
        check.nodes as i64, check.ints as i64, check.floatbits as i64, check.strbytes as i64
    );
    let (mut tp, mut tt, mut tpt, mut ts) = (vec![], vec![], vec![], vec![]);
    let mut sink = 0u64;
    for _ in 0..iters {
        let t0 = Instant::now();
        let v = L::parse(buf);
        let t1 = Instant::now();
        let mut c = Check::default();
        L::walk(&v, &mut c);
        let t2 = Instant::now();
        let out = L::write(&v);
        let t3 = Instant::now();
        sink = sink.wrapping_add(c.nodes + out.len() as u64);
        drop(out);
        drop(v);
        tp.push((t1 - t0).as_nanos() as i64);
        tt.push((t2 - t1).as_nanos() as i64);
        tpt.push((t2 - t0).as_nanos() as i64);
        ts.push((t3 - t2).as_nanos() as i64);
    }
    result("parse", &tp);
    result("traverse", &tt);
    result("parse_traverse", &tpt);
    result("stringify", &ts);
    println!("SINK {}", sink);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: rustjson serde|sonic --bench FILE ITERS | --emit FILE");
        std::process::exit(2);
    }
    let buf = std::fs::read(&args[3]).expect("read");
    let iters = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(1);
    match args[1].as_str() {
        "serde" => run::<Serde>(&args[2], &buf, iters),
        "sonic" => run::<Sonic>(&args[2], &buf, iters),
        other => {
            eprintln!("unknown lib {}", other);
            std::process::exit(2);
        }
    }
}
