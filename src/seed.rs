// Minimal ISO9660 + Joliet NoCloud seed. No runtime image-builder dependency.
use anyhow::{bail, Result};
const S: usize = 2048;
fn both16(b: &mut [u8], n: u16) {
    b[..2].copy_from_slice(&n.to_le_bytes());
    b[2..4].copy_from_slice(&n.to_be_bytes());
}
fn both32(b: &mut [u8], n: u32) {
    b[..4].copy_from_slice(&n.to_le_bytes());
    b[4..8].copy_from_slice(&n.to_be_bytes());
}
fn ucs2(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}
fn record(lba: u32, len: u32, dir: bool, name: &[u8]) -> Vec<u8> {
    let size = 33 + name.len() + usize::from(name.len() % 2 == 0);
    let mut r = vec![0; size];
    r[0] = size as u8;
    both32(&mut r[2..10], lba);
    both32(&mut r[10..18], len);
    r[18..25].copy_from_slice(&[126, 1, 1, 0, 0, 0, 0]);
    r[25] = if dir { 2 } else { 0 };
    both16(&mut r[28..32], 1);
    r[32] = name.len() as u8;
    r[33..33 + name.len()].copy_from_slice(name);
    r
}
fn descriptor(b: &mut [u8], joliet: bool, blocks: u32, root: u32, le: u32, be: u32) {
    b[0] = if joliet { 2 } else { 1 };
    b[1..6].copy_from_slice(b"CD001");
    b[6] = 1;
    if joliet {
        b[88..91].copy_from_slice(b"%/E");
        for i in (8..72).step_by(2) {
            b[i + 1] = b' ';
        }
        b[40..52].copy_from_slice(&ucs2("cidata"));
    } else {
        b[8..72].fill(b' ');
        b[40..46].copy_from_slice(b"CIDATA");
    }
    both32(&mut b[80..88], blocks);
    both16(&mut b[120..124], 1);
    both16(&mut b[124..128], 1);
    both16(&mut b[128..132], S as u16);
    both32(&mut b[132..140], 10);
    b[140..144].copy_from_slice(&le.to_le_bytes());
    b[148..152].copy_from_slice(&be.to_be_bytes());
    b[156..190].copy_from_slice(&record(root, S as u32, true, &[0]));
    for p in [813, 830, 847, 864] {
        b[p..p + 16].copy_from_slice(b"2026010100000000");
    }
    b[881] = 1;
}
fn path_table(b: &mut [u8], root: u32, big: bool) {
    b[0] = 1;
    b[2..6].copy_from_slice(&if big {
        root.to_be_bytes()
    } else {
        root.to_le_bytes()
    });
    b[6..8].copy_from_slice(&if big {
        1u16.to_be_bytes()
    } else {
        1u16.to_le_bytes()
    });
}
pub fn build(user: &str, meta: &str, net: &str) -> Result<Vec<u8>> {
    let files = [
        ("USER_DAT.;1", "user-data", user),
        ("META_DAT.;1", "meta-data", meta),
        ("NET_CONF.;1", "network-config", net),
    ];
    let mut next = 25usize;
    let mut extents = Vec::new();
    for (_, _, data) in files {
        if data.len() > 1024 * 1024 {
            bail!("seed file exceeds 1 MiB");
        }
        extents.push(next);
        next += data.len().max(1).div_ceil(S);
    }
    let mut iso = vec![0; next * S];
    descriptor(&mut iso[16 * S..17 * S], false, next as u32, 23, 19, 20);
    descriptor(&mut iso[17 * S..18 * S], true, next as u32, 24, 21, 22);
    iso[18 * S..18 * S + 7].copy_from_slice(b"\xffCD001\x01");
    for (sector, root, big) in [
        (19, 23, false),
        (20, 23, true),
        (21, 24, false),
        (22, 24, true),
    ] {
        path_table(&mut iso[sector * S..(sector + 1) * S], root, big);
    }
    for (root, joliet) in [(23, false), (24, true)] {
        let mut dir = record(root, S as u32, true, &[0]);
        dir.extend(record(root, S as u32, true, &[1]));
        for (i, (primary, long, data)) in files.iter().enumerate() {
            let name = if joliet {
                ucs2(long)
            } else {
                primary.as_bytes().to_vec()
            };
            dir.extend(record(extents[i] as u32, data.len() as u32, false, &name));
        }
        iso[root as usize * S..root as usize * S + dir.len()].copy_from_slice(&dir);
    }
    for (i, (_, _, data)) in files.iter().enumerate() {
        iso[extents[i] * S..extents[i] * S + data.len()].copy_from_slice(data.as_bytes());
    }
    Ok(iso)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_descriptors_and_contents() {
        let iso = build("hello", "meta", "network").unwrap();
        assert_eq!(&iso[16 * S + 1..16 * S + 6], b"CD001");
        assert_eq!(&iso[17 * S + 88..17 * S + 91], b"%/E");
        assert_eq!(&iso[25 * S..25 * S + 5], b"hello");
        assert!(iso[24 * S..25 * S]
            .windows(18)
            .any(|w| w == ucs2("user-data")));
    }
}
