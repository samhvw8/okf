use std::fs;
use std::path::Path;

const P1: u64 = 0x9E37_79B1_85EB_CA87;
const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const P3: u64 = 0x1656_67B1_9E37_79F9;
const P4: u64 = 0x85EB_CA77_C2B2_AE63;
const P5: u64 = 0x27D4_EB2F_1656_67C5;

fn xxh64_round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2))
        .rotate_left(31)
        .wrapping_mul(P1)
}

fn xxh64_merge(acc: u64, val: u64) -> u64 {
    let v = xxh64_round(0, val);
    (acc ^ v).wrapping_mul(P1).wrapping_add(P4)
}

fn read_u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

fn xxh64(data: &[u8], seed: u64) -> u64 {
    let len = data.len();
    let mut i = 0usize;
    let mut h: u64 = if len >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while i + 32 <= len {
            v1 = xxh64_round(v1, read_u64_le(&data[i..]));
            v2 = xxh64_round(v2, read_u64_le(&data[i + 8..]));
            v3 = xxh64_round(v3, read_u64_le(&data[i + 16..]));
            v4 = xxh64_round(v4, read_u64_le(&data[i + 24..]));
            i += 32;
        }
        let mut h = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        h = xxh64_merge(h, v1);
        h = xxh64_merge(h, v2);
        h = xxh64_merge(h, v3);
        h = xxh64_merge(h, v4);
        h
    } else {
        seed.wrapping_add(P5)
    };
    h = h.wrapping_add(len as u64);
    while i + 8 <= len {
        let k1 = xxh64_round(0, read_u64_le(&data[i..]));
        h ^= k1;
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        i += 8;
    }
    if i + 4 <= len {
        h ^= (read_u32_le(&data[i..]) as u64).wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        i += 4;
    }
    while i < len {
        h ^= (data[i] as u64).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
        i += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^= h >> 32;
    h
}

fn extract_stemmer_version(lock_text: &str) -> String {
    let mut in_pkg = false;
    for line in lock_text.lines() {
        let t = line.trim();
        if t == "[[package]]" {
            in_pkg = false;
        } else if t == r#"name = "rust-stemmers""# {
            in_pkg = true;
        } else if in_pkg && t.starts_with("version = ") {
            return t.to_string();
        }
    }
    "unknown".to_string()
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/search.rs");
    println!("cargo:rerun-if-changed=src/bundle.rs");
    println!("cargo:rerun-if-changed=src/yaml11.rs");
    println!("cargo:rerun-if-changed=src/graph.rs");
    println!("cargo:rerun-if-changed=Cargo.lock");

    let mut material = Vec::new();
    for path in ["src/search.rs", "src/bundle.rs", "src/yaml11.rs", "src/graph.rs"] {
        if let Ok(bytes) = fs::read(Path::new(path)) {
            material.extend_from_slice(path.as_bytes());
            material.push(0);
            material.extend_from_slice(&bytes);
            material.push(0);
        }
    }
    let lock = fs::read_to_string("Cargo.lock").unwrap_or_default();
    let stemmer_ver = extract_stemmer_version(&lock);
    material.extend_from_slice(b"rust-stemmers:");
    material.extend_from_slice(stemmer_ver.as_bytes());

    let hash = xxh64(&material, 0x4F4B_4653_4348_454D);
    println!("cargo:rustc-env=OKF_BUILD_SCHEMA_KEY={hash:016x}");
}
