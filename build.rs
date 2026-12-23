//! Nom, version et icône inscrits dans les programmes, tels que Windows les affiche
//! (gestionnaire des tâches, démarrage, propriétés du fichier).
//! Écrit directement l'objet COFF attendu par l'éditeur de liens : aucun outil de plus à installer.
use std::{env, fs, path::PathBuf};

const ICON: &str = "assets/icones/rec.ico";
const LANG: u32 = 0x040C; // français

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32le(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

fn pad(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(4), 0);
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Un bloc de VERSIONINFO : longueur, taille de la valeur, nature, clé, valeur, enfants.
fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let n = if text { value.len() / 2 } else { value.len() } as u16;
    let mut v = vec![0, 0];
    v.extend(n.to_le_bytes());
    v.extend((text as u16).to_le_bytes());
    v.extend(utf16(key));
    pad(&mut v);
    v.extend(value);
    for c in children {
        pad(&mut v);
        v.extend(c);
    }
    let len = v.len() as u16;
    v[..2].copy_from_slice(&len.to_le_bytes());
    v
}

fn version() -> Vec<u8> {
    let ver = env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = ver.split('.').map(|x| x.parse().unwrap_or(0)).collect();
    let (hi, lo) = (n[0] << 16 | n[1], n[2] << 16);
    let fixed: Vec<u8> = [0xFEEF04BD, 0x10000, hi, lo, hi, lo, 0x3F, 0, 0x40004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let strings = [("FileDescription", "rec"), ("ProductName", "rec"), ("InternalName", "rec"), ("CompanyName", "Manasjrr"), ("FileVersion", &ver), ("ProductVersion", &ver)]
        .map(|(k, v)| block(k, &utf16(v), true, &[]));
    let table = block("040C04B0", &[], true, &strings);
    let lang = [0x0C, 0x04, 0xB0, 0x04];
    block("VS_VERSION_INFO", &fixed, false, &[
        block("StringFileInfo", &[], true, &[table]),
        block("VarFileInfo", &[], true, &[block("Translation", &lang, false, &[])]),
    ])
}

/// Images de l'icône, puis le groupe qui les décrit.
fn icon(ico: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut group = ico[..6].to_vec();
    let images = (0..u16le(ico, 4) as usize)
        .map(|i| {
            let e = &ico[6 + i * 16..22 + i * 16];
            group.extend(&e[..12]);
            group.extend((i as u16 + 1).to_le_bytes());
            ico[u32le(e, 12)..u32le(e, 12) + u32le(e, 8)].to_vec()
        })
        .collect();
    (images, group)
}

fn object(types: &[(u32, Vec<Vec<u8>>)]) -> Vec<u8> {
    fn dir(v: &mut Vec<u8>, n: usize) {
        v.extend([0; 12]);
        v.extend(0u16.to_le_bytes());
        v.extend((n as u16).to_le_bytes());
    }
    fn entry(v: &mut Vec<u8>, id: u32, to: usize) {
        v.extend(id.to_le_bytes());
        v.extend((to as u32).to_le_bytes());
    }
    const SUB: usize = 0x8000_0000;
    let total: usize = types.iter().map(|t| t.1.len()).sum();
    // Trois étages (type, numéro, langue), puis les descriptions, puis les données.
    let names = 16 + types.len() * 8;
    let langs = names + types.len() * 16 + total * 8;
    let descs = langs + total * 24;
    let mut s = Vec::new();
    dir(&mut s, types.len());
    let mut at = names;
    for (id, items) in types {
        entry(&mut s, *id, at | SUB);
        at += 16 + items.len() * 8;
    }
    let mut k = 0;
    for (_, items) in types {
        dir(&mut s, items.len());
        for i in 0..items.len() {
            entry(&mut s, i as u32 + 1, (langs + k * 24) | SUB);
            k += 1;
        }
    }
    for i in 0..total {
        dir(&mut s, 1);
        entry(&mut s, LANG, descs + i * 16);
    }
    let mut data = descs + total * 16;
    for d in types.iter().flat_map(|t| &t.1) {
        for x in [data as u32, d.len() as u32, 0, 0] {
            s.extend(x.to_le_bytes());
        }
        data = (data + d.len()).next_multiple_of(4);
    }
    for d in types.iter().flat_map(|t| &t.1) {
        s.extend(d);
        pad(&mut s);
    }

    let relocs = 60 + s.len();
    let symbols = relocs + total * 10;
    let mut o = Vec::new();
    o.extend(0x8664u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    for x in [0, symbols as u32, 1, 0] {
        o.extend(x.to_le_bytes());
    }
    o.extend(b".rsrc\0\0\0");
    for x in [0, 0, s.len() as u32, 60, relocs as u32, 0, total as u32, 0x4030_0040] {
        o.extend(x.to_le_bytes());
    }
    o.extend(&s);
    for i in 0..total {
        o.extend(((descs + i * 16) as u32).to_le_bytes());
        o.extend(0u32.to_le_bytes());
        o.extend(3u16.to_le_bytes()); // adresse relative à l'image
    }
    o.extend(b".rsrc\0\0\0");
    o.extend([0, 0, 0, 0, 1, 0, 0, 0, 3, 0]);
    o.extend(4u32.to_le_bytes()); // table de noms vide
    o
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let (images, group) = icon(&fs::read(ICON).expect("icône"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ressources.o");
    fs::write(&out, object(&[(3, images), (14, vec![group]), (16, vec![version()])])).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
