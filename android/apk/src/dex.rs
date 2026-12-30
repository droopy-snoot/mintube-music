//! A minimal DEX 035 writer: just enough to emit classes whose methods are all `native`.

use std::collections::{BTreeMap, BTreeSet};

use sha1::{Digest, Sha1};

use crate::classes::Class;

const ACC_PUBLIC: u32 = 0x1;
const ACC_STATIC: u32 = 0x8;
const ACC_FINAL: u32 = 0x10;
const ACC_NATIVE: u32 = 0x100;
const ACC_CONSTRUCTOR: u32 = 0x10000;
const NO_INDEX: u32 = u32::MAX;

type Proto = (String, Vec<String>);
type Method = (String, Proto, String); // class, proto, name

fn desc(internal: &str) -> String {
    format!("L{internal};")
}

/// Split a JNI signature into (return type, parameter types).
fn parse_sig(sig: &str) -> Proto {
    let (params, ret) = sig[1..].split_once(')').expect("signature");
    let b = params.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let start = i;
        while b[i] == b'[' {
            i += 1;
        }
        if b[i] == b'L' {
            while b[i] != b';' {
                i += 1;
            }
        }
        i += 1;
        out.push(params[start..i].to_owned());
    }
    (ret.to_owned(), out)
}

fn shorty((ret, params): &Proto) -> String {
    std::iter::once(ret)
        .chain(params)
        .map(|t| if t.starts_with('[') { 'L' } else { t.as_bytes()[0] as char })
        .collect()
}

fn uleb(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn p16(out: &mut Vec<u8>, v: usize) {
    out.extend(u16::try_from(v).expect("index fits u16").to_le_bytes());
}

fn p32(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}

fn align4(out: &mut Vec<u8>) {
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    b << 16 | a
}

pub fn write(package: &str, classes: &[Class], library: &str) -> Vec<u8> {
    let void: Proto = ("V".into(), vec![]);
    let load: Method = (
        "Ljava/lang/System;".into(),
        ("V".into(), vec!["Ljava/lang/String;".into()]),
        "loadLibrary".into(),
    );

    // Collect every referenced item.
    let mut strings: BTreeSet<String> = [library.to_owned()].into();
    let mut types: BTreeSet<String> = BTreeSet::new();
    let mut protos: BTreeSet<Proto> = BTreeSet::new();
    let mut methods: BTreeSet<Method> = [load.clone()].into();
    let mut fields: BTreeSet<String> = BTreeSet::new(); // owning class; always `int i`
    for c in classes {
        let me = desc(&format!("{package}/{}", c.name));
        types.insert(me.clone());
        types.insert(desc(c.extends));
        types.extend(c.implements.iter().map(|i| desc(i)));
        methods.insert((desc(c.extends), void.clone(), "<init>".into()));
        methods.insert((me.clone(), void.clone(), "<init>".into()));
        if c.loads_library {
            methods.insert((me.clone(), void.clone(), "<clinit>".into()));
        }
        for (name, sig) in c.methods {
            methods.insert((me.clone(), parse_sig(sig), (*name).into()));
        }
        if c.has_id {
            fields.insert(me);
            types.insert("I".into());
            strings.insert("i".into());
        }
    }
    for (class, proto, name) in &methods {
        types.insert(class.clone());
        types.insert(proto.0.clone());
        types.extend(proto.1.iter().cloned());
        strings.insert(name.clone());
        strings.insert(shorty(proto));
        protos.insert(proto.clone());
    }
    strings.extend(types.iter().cloned());

    // Everything is ASCII, so byte order equals the UTF-16 order DEX requires. Because type order
    // follows string order, sorting by name also sorts by index.
    let index = |set: &BTreeSet<String>| -> BTreeMap<String, usize> {
        set.iter().enumerate().map(|(i, s)| (s.clone(), i)).collect()
    };
    let (sid, tid) = (index(&strings), index(&types));
    let pid: BTreeMap<&Proto, usize> = protos.iter().enumerate().map(|(i, p)| (p, i)).collect();
    let mut method_list: Vec<&Method> = methods.iter().collect();
    method_list.sort_by_key(|m| (tid[&m.0], sid[&m.2], pid[&m.1]));
    let mid: BTreeMap<&Method, usize> = method_list.iter().enumerate().map(|(i, m)| (*m, i)).collect();
    let fid = index(&fields);

    let header = 0x70usize;
    let string_ids = header;
    let type_ids = string_ids + strings.len() * 4;
    let proto_ids = type_ids + types.len() * 4;
    let field_ids = proto_ids + protos.len() * 12;
    let method_ids = field_ids + fields.len() * 8;
    let class_defs = method_ids + method_list.len() * 8;
    let data_off = class_defs + classes.len() * 32;

    let mut data: Vec<u8> = Vec::new();
    let at = |data: &Vec<u8>| (data_off + data.len()) as u32;

    // Type lists (parameters and interfaces), deduplicated.
    let mut lists: BTreeMap<Vec<String>, u32> = BTreeMap::new();
    let interfaces = |c: &Class| -> Vec<String> { c.implements.iter().map(|i| desc(i)).collect() };
    let type_list_off = at(&data);
    for list in protos.iter().map(|p| p.1.clone()).chain(classes.iter().map(interfaces)) {
        if list.is_empty() || lists.contains_key(&list) {
            continue;
        }
        align4(&mut data);
        lists.insert(list.clone(), at(&data));
        p32(&mut data, list.len() as u32);
        for t in &list {
            p16(&mut data, tid[t]);
        }
    }
    let list_off = |l: &Vec<String>| lists.get(l).copied().unwrap_or(0);

    // Code items: constructors, then static initialisers.
    align4(&mut data);
    let code_off = at(&data);
    let mut code_count = 0u32;
    let mut code = |data: &mut Vec<u8>, ins: usize, insns: &[usize]| -> u32 {
        align4(data);
        let off = at(data);
        for v in [1, ins, 1, 0] {
            p16(data, v); // registers, ins, outs, tries
        }
        p32(data, 0); // debug_info_off
        p32(data, insns.len() as u32);
        insns.iter().for_each(|&i| p16(data, i));
        code_count += 1;
        off
    };
    let mut class_code = Vec::new();
    for c in classes {
        let super_init = mid[&(desc(c.extends), void.clone(), "<init>".to_owned())];
        // invoke-direct {v0}, super.<init>; return-void
        let init = code(&mut data, 1, &[0x1070, super_init, 0, 0x000e]);
        // const-string v0, library; invoke-static {v0}, System.loadLibrary; return-void
        let clinit = c
            .loads_library
            .then(|| code(&mut data, 0, &[0x001a, sid[library], 0x1071, mid[&load], 0, 0x000e]));
        class_code.push((init, clinit));
    }

    // String data.
    let string_data_off = at(&data);
    let mut string_offs = Vec::new();
    for s in &strings {
        string_offs.push(at(&data));
        uleb(&mut data, s.len() as u32);
        data.extend(s.as_bytes());
        data.push(0);
    }

    // Class data.
    let class_data_off = at(&data);
    let mut class_data_offs = Vec::new();
    for (c, (init, clinit)) in classes.iter().zip(&class_code) {
        let me = desc(&format!("{package}/{}", c.name));
        class_data_offs.push(at(&data));
        let mut direct = vec![(
            mid[&(me.clone(), void.clone(), "<init>".to_owned())],
            ACC_PUBLIC | ACC_CONSTRUCTOR,
            *init,
        )];
        if let Some(off) = clinit {
            let m = mid[&(me.clone(), void.clone(), "<clinit>".to_owned())];
            direct.push((m, ACC_STATIC | ACC_CONSTRUCTOR, *off));
        }
        let mut virt: Vec<_> = c
            .methods
            .iter()
            .map(|(n, s)| (mid[&(me.clone(), parse_sig(s), (*n).to_owned())], ACC_PUBLIC | ACC_NATIVE, 0))
            .collect();
        for v in [0, c.has_id as u32, direct.len() as u32, virt.len() as u32] {
            uleb(&mut data, v);
        }
        if c.has_id {
            uleb(&mut data, fid[&me] as u32);
            uleb(&mut data, ACC_PUBLIC);
        }
        for list in [&mut direct, &mut virt] {
            list.sort();
            let mut prev = 0;
            for &mut (idx, flags, off) in list {
                uleb(&mut data, (idx - prev) as u32);
                uleb(&mut data, flags);
                uleb(&mut data, off);
                prev = idx;
            }
        }
    }

    // Map list.
    align4(&mut data);
    let map_off = at(&data);
    let map: Vec<(usize, usize, u32)> = [
        (0x0000, 1, 0),
        (0x0001, strings.len(), string_ids as u32),
        (0x0002, types.len(), type_ids as u32),
        (0x0003, protos.len(), proto_ids as u32),
        (0x0004, fields.len(), field_ids as u32),
        (0x0005, method_list.len(), method_ids as u32),
        (0x0006, classes.len(), class_defs as u32),
        (0x1001, lists.len(), type_list_off),
        (0x2001, code_count as usize, code_off),
        (0x2002, strings.len(), string_data_off),
        (0x2000, classes.len(), class_data_off),
        (0x1000, 1, map_off),
    ]
    .into_iter()
    .filter(|m| m.1 > 0)
    .collect();
    p32(&mut data, map.len() as u32);
    for (kind, count, off) in map {
        p16(&mut data, kind);
        p16(&mut data, 0);
        p32(&mut data, count as u32);
        p32(&mut data, off);
    }

    // Header and id tables.
    let mut out = Vec::with_capacity(data_off + data.len());
    out.extend(b"dex\n035\0");
    out.resize(32, 0); // checksum + signature, patched below
    p32(&mut out, (data_off + data.len()) as u32);
    p32(&mut out, header as u32);
    p32(&mut out, 0x1234_5678);
    p32(&mut out, 0);
    p32(&mut out, 0);
    p32(&mut out, map_off);
    for (n, off) in [
        (strings.len(), string_ids),
        (types.len(), type_ids),
        (protos.len(), proto_ids),
        (fields.len(), field_ids),
        (method_list.len(), method_ids),
        (classes.len(), class_defs),
        (data.len(), data_off),
    ] {
        p32(&mut out, n as u32);
        p32(&mut out, if n == 0 { 0 } else { off as u32 });
    }
    string_offs.iter().for_each(|&o| p32(&mut out, o));
    types.iter().for_each(|t| p32(&mut out, sid[t] as u32));
    for p in &protos {
        p32(&mut out, sid[&shorty(p)] as u32);
        p32(&mut out, tid[&p.0] as u32);
        p32(&mut out, list_off(&p.1));
    }
    for class in &fields {
        p16(&mut out, tid[class]);
        p16(&mut out, tid["I"]);
        p32(&mut out, sid["i"] as u32);
    }
    for (class, proto, name) in &method_list {
        p16(&mut out, tid[class]);
        p16(&mut out, pid[proto]);
        p32(&mut out, sid[name] as u32);
    }
    for (c, &data_off) in classes.iter().zip(&class_data_offs) {
        p32(&mut out, tid[&desc(&format!("{package}/{}", c.name))] as u32);
        p32(&mut out, ACC_PUBLIC | ACC_FINAL);
        p32(&mut out, tid[&desc(c.extends)] as u32);
        p32(&mut out, list_off(&interfaces(c)));
        p32(&mut out, NO_INDEX); // source file
        p32(&mut out, 0); // annotations
        p32(&mut out, data_off);
        p32(&mut out, 0); // static values
    }
    debug_assert_eq!(out.len(), data_off);
    out.extend(data);

    let sha = Sha1::digest(&out[32..]);
    out[12..32].copy_from_slice(&sha);
    let sum = adler32(&out[12..]);
    out[8..12].copy_from_slice(&sum.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_signatures() {
        let p = parse_sig("(J[BILjava/lang/String;)Z");
        assert_eq!(p, ("Z".into(), vec!["J".into(), "[B".into(), "I".into(), "Ljava/lang/String;".into()]));
        assert_eq!(shorty(&p), "ZJLIL");
    }

    #[test]
    fn output_is_well_formed_and_deterministic() {
        let make = || write(crate::classes::PACKAGE, crate::classes::CLASSES, "mintube");
        let d = make();
        assert_eq!(d, make());
        assert_eq!(u32::from_le_bytes(d[32..36].try_into().unwrap()) as usize, d.len());
        assert_eq!(u32::from_le_bytes(d[8..12].try_into().unwrap()), adler32(&d[12..]));
    }
}
