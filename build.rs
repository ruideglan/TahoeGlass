// Windows only treats us as a modern app (Windows 10+, comctl32 v6, per-monitor DPI v2) with a manifest.
// Without one, the shell hands back a generic icon for packaged apps (Outlook, Terminal, Settings…).
//
// On the GNU target (what releases use) we write the resource object ourselves, so the exe also carries a
// VERSIONINFO block (name, publisher, version, copyright) without needing windres or rc.exe. An exe with no
// identity at all is one of the things antivirus heuristics weigh against it (issue #8: Defender's
// Trojan:Win32/Bearfoos.A!ml false positive).
use embed_manifest::manifest::DpiAwareness;
use embed_manifest::new_manifest;
use std::{env, fs, path::PathBuf};

const PRODUCT: &str = "Golden Glass";
const DESCRIPTION: &str = "Golden Glass";
const COMPANY: &str = "Golden Glass";
const COPYRIGHT: &str = "Golden Glass (baseado em TahoeGlass / MacDock, MIT License).";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/TahoeGlass.ico");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let manifest = new_manifest(PRODUCT).dpi_awareness(DpiAwareness::PerMonitorV2);
    let target = env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let ico = fs::read("assets/TahoeGlass.ico").expect("missing assets/TahoeGlass.ico");
    let obj = rsrc_object(&ico, &version_info(&version), manifest.to_string().as_bytes());
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("tahoeglass-rsrc.obj");
    fs::write(&path, obj).expect("unable to write resource object");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn pad4(b: &mut Vec<u8>) {
    while b.len() % 4 != 0 {
        b.push(0);
    }
}

/// One node of the VERSIONINFO tree: wLength, wValueLength, wType, key, padding, value, padding, children.
fn node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend(value_len.to_le_bytes());
    b.extend((text as u16).to_le_bytes());
    b.extend(utf16z(key));
    pad4(&mut b);
    b.extend(value);
    for c in children {
        pad4(&mut b);
        b.extend(c);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn string(key: &str, val: &str) -> Vec<u8> {
    let v = utf16z(val);
    node(key, &v, (v.len() / 2) as u16, true, &[])
}

fn version_info(version: &str) -> Vec<u8> {
    let mut parts = version.split(['.', '-', '+']).map(|p| p.parse::<u16>().unwrap_or(0));
    let (ma, mi, pa) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let ms = ((ma as u32) << 16) | mi as u32;
    let ls = (pa as u32) << 16;
    let fixed: Vec<u8> = [
        0xFEEF04BD, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, /* VOS_NT_WINDOWS32 */ 1, /* VFT_APP */ 0, 0, 0,
    ]
    .iter()
    .flat_map(|d: &u32| d.to_le_bytes())
    .collect();
    let v4 = format!("{ma}.{mi}.{pa}.0");
    let table = node(
        "040904B0",
        &[],
        0,
        true,
        &[
            string("CompanyName", COMPANY),
            string("FileDescription", DESCRIPTION),
            string("FileVersion", &v4),
            string("InternalName", "TahoeGlass"),
            string("LegalCopyright", COPYRIGHT),
            string("OriginalFilename", "TahoeGlass.exe"),
            string("ProductName", PRODUCT),
            string("ProductVersion", version),
            string("Comments", "https://github.com/ruideglan/TahoeGlass"),
        ],
    );
    let strings = node("StringFileInfo", &[], 0, true, &[table]);
    let translation = node("Translation", &[0x09, 0x04, 0xB0, 0x04], 4, false, &[]);
    let vars = node("VarFileInfo", &[], 0, true, &[translation]);
    node("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[strings, vars])
}

/// Parse an ICO file into (GRPICONDIR bytes, Vec<RT_ICON raw image payloads>).
fn parse_ico(ico: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    assert!(ico.len() >= 6, "invalid ICO: too short");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(reserved == 0 && ico_type == 1 && count > 0, "invalid ICO header");
    assert!(ico.len() >= 6 + count * 16, "invalid ICO directory");

    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend(0u16.to_le_bytes()); // reserved
    group.extend(1u16.to_le_bytes()); // type = icon
    group.extend((count as u16).to_le_bytes());

    let mut images = Vec::with_capacity(count);
    for i in 0..count {
        let base = 6 + i * 16;
        let width = ico[base];
        let height = ico[base + 1];
        let color_count = ico[base + 2];
        let res = ico[base + 3];
        let planes = u16::from_le_bytes([ico[base + 4], ico[base + 5]]);
        let bit_count = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let bytes_in_res = u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]]) as usize;
        let img_offset = u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]]) as usize;
        assert!(img_offset + bytes_in_res <= ico.len(), "invalid ICO image bounds");

        group.push(width);
        group.push(height);
        group.push(color_count);
        group.push(res);
        group.extend(planes.to_le_bytes());
        group.extend(bit_count.to_le_bytes());
        group.extend((bytes_in_res as u32).to_le_bytes());
        group.extend(((i + 1) as u16).to_le_bytes()); // 1-based RT_ICON ID

        images.push(ico[img_offset..img_offset + bytes_in_res].to_vec());
    }
    (group, images)
}

/// A COFF object with one .rsrc section holding RT_ICON (3), RT_GROUP_ICON (14), RT_VERSION (16), and
/// RT_MANIFEST (24) (language 1033), the same layout windres/rc.exe writes.
fn rsrc_object(ico: &[u8], version: &[u8], manifest: &[u8]) -> Vec<u8> {
    fn table(n: u16) -> Vec<u8> {
        let mut t = vec![0; 16];
        t[14..16].copy_from_slice(&n.to_le_bytes());
        t
    }
    fn entry(id: u32, offset: u32, dir: bool) -> Vec<u8> {
        let mut e = id.to_le_bytes().to_vec();
        e.extend((offset | if dir { 0x8000_0000 } else { 0 }).to_le_bytes());
        e
    }

    let (group_icon, icons) = parse_ico(ico);
    let n_icons = icons.len();

    // Types in ascending numeric ID order: RT_ICON (3), RT_GROUP_ICON (14), RT_VERSION (16), RT_MANIFEST (24).
    let type_ids: [u32; 4] = [3, 14, 16, 24];
    let counts: [usize; 4] = [n_icons, 1, 1, 1];
    let total_res = n_icons + 3;

    // Directory layout offsets:
    let root_sz = 16 + type_ids.len() * 8;
    let mut type_dir_at = [0u32; 4];
    let mut cur = root_sz as u32;
    for i in 0..4 {
        type_dir_at[i] = cur;
        cur += (16 + counts[i] * 8) as u32;
    }
    let lang_dirs_at = cur;
    cur += (total_res * 24) as u32; // each lang dir: 16-byte header + 1×8-byte entry
    let data_entries_at = cur;
    cur += (total_res * 16) as u32; // each IMAGE_RESOURCE_DATA_ENTRY is 16 bytes
    let data_start = (cur + 7) & !7;

    let mut s = Vec::new();
    // Root directory
    s.extend(table(type_ids.len() as u16));
    for i in 0..4 {
        s.extend(entry(type_ids[i], type_dir_at[i], true));
    }
    // Type directories (pointing to language dirs)
    let mut lang_idx = 0u32;
    for i in 0..4 {
        s.extend(table(counts[i] as u16));
        for j in 0..counts[i] {
            let res_id = (j + 1) as u32; // 1..=n_icons for RT_ICON; 1 for the others
            s.extend(entry(res_id, lang_dirs_at + lang_idx * 24, true));
            lang_idx += 1;
        }
    }
    // Language directories (language 1033 -> data entry)
    let mut relocs = Vec::with_capacity(total_res);
    for idx in 0..total_res {
        s.extend(table(1));
        s.extend(entry(1033, data_entries_at + (idx as u32) * 16, false));
    }

    // Collect payloads in exact resource index order
    let mut payloads: Vec<&[u8]> = Vec::with_capacity(total_res);
    for img in &icons {
        payloads.push(img.as_slice());
    }
    payloads.push(&group_icon);
    payloads.push(version);
    payloads.push(manifest);

    // Data entries + compute offsets
    let mut write_at = data_start;
    let mut payload_offsets = Vec::with_capacity(total_res);
    for (idx, p) in payloads.iter().enumerate() {
        let entry_off = data_entries_at + (idx as u32) * 16;
        assert_eq!(s.len() as u32, entry_off);
        relocs.push(entry_off);
        s.extend(write_at.to_le_bytes());
        s.extend((p.len() as u32).to_le_bytes());
        s.extend([0; 8]);
        payload_offsets.push(write_at);
        write_at = (write_at + p.len() as u32 + 7) & !7;
    }

    // Pad to data_start and write payloads
    s.resize(data_start as usize, 0);
    for (p, off) in payloads.iter().zip(payload_offsets.iter()) {
        s.resize(*off as usize, 0);
        s.extend_from_slice(p);
    }
    while s.len() % 8 != 0 {
        s.push(0);
    }

    let raw_at = 20 + 40;
    let reloc_at = raw_at + s.len();
    let sym_at = reloc_at + relocs.len() * 10;
    let mut o = Vec::new();
    o.extend(0x8664u16.to_le_bytes()); // x86-64
    o.extend(1u16.to_le_bytes()); // one section
    o.extend(0u32.to_le_bytes()); // timestamp 0: reproducible builds
    o.extend((sym_at as u32).to_le_bytes());
    o.extend(2u32.to_le_bytes()); // section symbol + its aux record
    o.extend([0; 4]);
    o.extend(b".rsrc\0\0\0");
    o.extend([0; 8]);
    o.extend((s.len() as u32).to_le_bytes());
    o.extend((raw_at as u32).to_le_bytes());
    o.extend((reloc_at as u32).to_le_bytes());
    o.extend([0; 4]);
    o.extend((relocs.len() as u16).to_le_bytes());
    o.extend([0; 2]);
    o.extend([0x40, 0, 0x30, 0xc0]); // initialised data, align 4, read, write
    o.extend(&s);
    for r in &relocs {
        o.extend(r.to_le_bytes());
        o.extend(0u32.to_le_bytes()); // symbol 0: the section
        o.extend(3u16.to_le_bytes()); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend(b".rsrc\0\0\0");
    o.extend([0; 4]);
    o.extend(1u16.to_le_bytes());
    o.extend([0, 0, 3, 1]); // static, one aux record
    o.extend((s.len() as u32).to_le_bytes());
    o.extend((relocs.len() as u16).to_le_bytes());
    o.extend([0; 12]);
    o.extend([4, 0, 0, 0]); // empty string table
    o
}
