//! Reading which DLLs a Windows library needs, without loading it.
//!
//! When Windows cannot load `libmpv-2.dll` it says "the specified module could not be found" and does
//! not say *which* module: it may be libmpv itself, or any DLL libmpv imports. A user cannot act on
//! that. This reader walks the library's PE headers (the import table and the delay-load table) so
//! the player can name the missing file ("libmpv-2.dll needs avcodec-61.dll, which is not on this
//! computer").
//!
//! It reads from any `Read + Seek` (a file, or bytes in a test), and only the headers and the two
//! tables: a libmpv build is 100 MB and is not read as a whole. It never panics on a damaged or
//! hostile file: every offset is range-checked and every list is bounded.

use std::io::{Read, Seek, SeekFrom};

/// What a PE file says about itself and its imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeInfo {
    /// `Machine` of the COFF header (0x8664 is x86-64).
    pub machine: u16,
    /// True for a 64-bit (PE32+) image.
    pub is_64_bit: bool,
    /// True when the image is a DLL.
    pub is_dll: bool,
    /// DLLs loaded when the library is, in the order of the table.
    pub imports: Vec<String>,
    /// DLLs loaded the first time one of their functions is called.
    pub delay_imports: Vec<String>,
}

impl PeInfo {
    pub const MACHINE_X86: u16 = 0x014c;
    pub const MACHINE_X64: u16 = 0x8664;
    pub const MACHINE_ARM64: u16 = 0xaa64;

    /// A short name for the machine type.
    pub fn machine_name(&self) -> &'static str {
        match self.machine {
            Self::MACHINE_X86 => "32-bit x86",
            Self::MACHINE_X64 => "64-bit x86-64",
            Self::MACHINE_ARM64 => "ARM64",
            _ => "an unknown processor",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeError {
    /// The file could not be read (or ended early).
    Io(String),
    /// The file is not a PE image, or its headers are damaged.
    Invalid(&'static str),
}

impl std::fmt::Display for PeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PeError::Io(e) => write!(f, "the file could not be read: {e}"),
            PeError::Invalid(why) => write!(f, "not a valid Windows library: {why}"),
        }
    }
}

impl std::error::Error for PeError {}

impl From<std::io::Error> for PeError {
    fn from(e: std::io::Error) -> Self {
        PeError::Io(e.to_string())
    }
}

/// A library with more imports than this is damaged (libmpv has about 40).
const MAX_DESCRIPTORS: usize = 4096;
/// A DLL name longer than this is damaged (Windows paths stop at 260).
const MAX_NAME: usize = 260;
const MAX_SECTIONS: usize = 96;

#[derive(Debug, Clone, Copy)]
struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_pointer: u32,
    raw_size: u32,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, PeError> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(PeError::Invalid("a header is cut short"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, PeError> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(PeError::Invalid("a header is cut short"))
}

/// Maps a relative virtual address to a position in the file.
fn rva_to_offset(sections: &[Section], rva: u32) -> Option<u64> {
    sections.iter().find_map(|s| {
        // the part of the section that is in the file
        let span = s.virtual_size.max(s.raw_size);
        let end = s.virtual_address.checked_add(span)?;
        (rva >= s.virtual_address && rva < end)
            .then(|| u64::from(rva - s.virtual_address) + u64::from(s.raw_pointer))
    })
}

fn read_at<R: Read + Seek>(r: &mut R, at: u64, len: usize) -> Result<Vec<u8>, PeError> {
    r.seek(SeekFrom::Start(at))?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// A NUL-terminated ASCII name at `rva`.
fn name_at<R: Read + Seek>(r: &mut R, sections: &[Section], rva: u32) -> Result<String, PeError> {
    let at =
        rva_to_offset(sections, rva).ok_or(PeError::Invalid("a name lies outside the file"))?;
    r.seek(SeekFrom::Start(at))?;
    let mut name = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if r.read(&mut byte)? == 0 {
            break; // the file ends: take what there is
        }
        if byte[0] == 0 {
            break;
        }
        name.push(byte[0]);
        if name.len() > MAX_NAME {
            return Err(PeError::Invalid("a library name is too long"));
        }
    }
    if name.is_empty() {
        return Err(PeError::Invalid("a library name is empty"));
    }
    Ok(String::from_utf8_lossy(&name).into_owned())
}

/// Reads the headers and the import tables of a PE image.
pub fn read_info<R: Read + Seek>(r: &mut R) -> Result<PeInfo, PeError> {
    let dos = read_at(r, 0, 64)?;
    if dos.get(..2) != Some(b"MZ") {
        return Err(PeError::Invalid("it does not start with MZ"));
    }
    let pe_at = u64::from(u32_at(&dos, 0x3c)?);
    if !(64..=0x10_0000).contains(&pe_at) {
        return Err(PeError::Invalid("the PE header is not where it should be"));
    }
    // PE signature, COFF header (20 bytes) and as much of the optional header as is needed
    let head = read_at(r, pe_at, 4 + 20 + 240)?;
    if head.get(..4) != Some(b"PE\0\0") {
        return Err(PeError::Invalid("there is no PE signature"));
    }
    let machine = u16_at(&head, 4)?;
    let section_count = usize::from(u16_at(&head, 6)?);
    let optional_size = usize::from(u16_at(&head, 20)?);
    let characteristics = u16_at(&head, 22)?;
    let opt = 24;
    let is_64_bit = match u16_at(&head, opt)? {
        0x10b => false,
        0x20b => true,
        _ => {
            return Err(PeError::Invalid(
                "the optional header is neither PE32 nor PE32+",
            ))
        }
    };
    // the data directories start 96 bytes into a PE32 header and 112 into a PE32+ one
    let (count_at, dirs_at) = if is_64_bit {
        (opt + 108, opt + 112)
    } else {
        (opt + 92, opt + 96)
    };
    let dir_count = u32_at(&head, count_at)? as usize;
    let directory = |index: usize| -> Result<(u32, u32), PeError> {
        if index >= dir_count || dirs_at + (index + 1) * 8 > head.len() {
            return Ok((0, 0));
        }
        Ok((
            u32_at(&head, dirs_at + index * 8)?,
            u32_at(&head, dirs_at + index * 8 + 4)?,
        ))
    };
    let (import_rva, import_size) = directory(1)?;
    let (delay_rva, delay_size) = directory(13)?;

    if section_count == 0 || section_count > MAX_SECTIONS {
        return Err(PeError::Invalid("the section table is not plausible"));
    }
    let table = read_at(r, pe_at + 24 + optional_size as u64, section_count * 40)?;
    let sections = (0..section_count)
        .map(|i| {
            let at = i * 40;
            Ok(Section {
                virtual_size: u32_at(&table, at + 8)?,
                virtual_address: u32_at(&table, at + 12)?,
                raw_size: u32_at(&table, at + 16)?,
                raw_pointer: u32_at(&table, at + 20)?,
            })
        })
        .collect::<Result<Vec<_>, PeError>>()?;

    let mut imports = Vec::new();
    if import_rva != 0 && import_size != 0 {
        let at = rva_to_offset(&sections, import_rva)
            .ok_or(PeError::Invalid("the import table lies outside the file"))?;
        for i in 0..MAX_DESCRIPTORS {
            let d = read_at(r, at + (i as u64) * 20, 20)?;
            // an all-zero descriptor ends the table
            if d.iter().all(|b| *b == 0) {
                break;
            }
            imports.push(name_at(r, &sections, u32_at(&d, 12)?)?);
        }
    }

    let mut delay_imports = Vec::new();
    if delay_rva != 0 && delay_size != 0 {
        let at = rva_to_offset(&sections, delay_rva).ok_or(PeError::Invalid(
            "the delay-load table lies outside the file",
        ))?;
        for i in 0..MAX_DESCRIPTORS {
            let d = read_at(r, at + (i as u64) * 32, 32)?;
            if d.iter().all(|b| *b == 0) {
                break;
            }
            let attributes = u32_at(&d, 0)?;
            let name = u32_at(&d, 4)?;
            // old images store virtual addresses here, not relative ones
            let name_rva = if attributes & 1 == 0 {
                match u32::try_from(image_base(&head, is_64_bit, opt)).ok() {
                    Some(base) => name.wrapping_sub(base),
                    None => break,
                }
            } else {
                name
            };
            delay_imports.push(name_at(r, &sections, name_rva)?);
        }
    }

    Ok(PeInfo {
        machine,
        is_64_bit,
        is_dll: characteristics & 0x2000 != 0,
        imports,
        delay_imports,
    })
}

fn image_base(head: &[u8], is_64_bit: bool, opt: usize) -> u64 {
    if is_64_bit {
        head.get(opt + 24..opt + 32)
            .map(|s| u64::from_le_bytes(s.try_into().expect("eight bytes")))
            .unwrap_or(0)
    } else {
        u32_at(head, opt + 28).map(u64::from).unwrap_or(0)
    }
}

/// Reads a PE file's imports from disk.
pub fn read_file(path: &std::path::Path) -> Result<PeInfo, PeError> {
    let mut file = std::fs::File::open(path)?;
    read_info(&mut file)
}

/// True for the names Windows resolves itself (API sets such as `api-ms-win-crt-runtime-l1-1-0.dll`):
/// there is no file with that name to look for.
pub fn is_api_set(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("api-ms-") || lower.starts_with("ext-ms-")
}

/// The imports that are not on the computer.
///
/// `exists` says whether a DLL of that name can be found, given where Windows will look; the
/// caller (see [`crate::playback::loader`]) supplies the list of folders. API sets are never missing.
pub fn missing(info: &PeInfo, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut gone: Vec<String> = Vec::new();
    for name in info.imports.iter().chain(&info.delay_imports) {
        if is_api_set(name) || exists(name) {
            continue;
        }
        if !gone.iter().any(|g| g.eq_ignore_ascii_case(name)) {
            gone.push(name.clone());
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A tiny but valid PE image with the given imports (and delay imports), built by hand: one
    /// section, `.idata`, at virtual address 0x1000, 0x200 bytes into the file.
    fn image(is_64: bool, dll: bool, imports: &[&str], delay: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x1000];
        b[0..2].copy_from_slice(b"MZ");
        let pe = 0x80usize;
        b[0x3c..0x40].copy_from_slice(&(pe as u32).to_le_bytes());
        b[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let machine: u16 = if is_64 { 0x8664 } else { 0x014c };
        b[pe + 4..pe + 6].copy_from_slice(&machine.to_le_bytes());
        b[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // one section
        let optional_size: u16 = if is_64 { 240 } else { 224 };
        b[pe + 20..pe + 22].copy_from_slice(&optional_size.to_le_bytes());
        let characteristics: u16 = if dll { 0x2000 | 0x0002 } else { 0x0002 };
        b[pe + 22..pe + 24].copy_from_slice(&characteristics.to_le_bytes());
        let opt = pe + 24;
        b[opt..opt + 2].copy_from_slice(&(if is_64 { 0x20bu16 } else { 0x10bu16 }).to_le_bytes());
        let (count_at, dirs_at) = if is_64 {
            (opt + 108, opt + 112)
        } else {
            (opt + 92, opt + 96)
        };
        b[count_at..count_at + 4].copy_from_slice(&16u32.to_le_bytes());

        // layout inside the section: import descriptors, delay descriptors, then the names
        let sect_va = 0x1000u32;
        let sect_raw = 0x200usize;
        let mut cursor = 0usize; // offset inside the section
        let import_at = cursor;
        cursor += (imports.len() + 1) * 20;
        let delay_at = cursor;
        cursor += (delay.len() + 1) * 32;
        let mut names = Vec::new();
        for n in imports.iter().chain(delay) {
            names.push(cursor);
            b[sect_raw + cursor..sect_raw + cursor + n.len()].copy_from_slice(n.as_bytes());
            cursor += n.len() + 1; // NUL already zero
        }
        for (i, _) in imports.iter().enumerate() {
            let d = sect_raw + import_at + i * 20;
            b[d + 12..d + 16].copy_from_slice(&(sect_va + names[i] as u32).to_le_bytes());
            b[d + 16..d + 20].copy_from_slice(&0x2000u32.to_le_bytes()); // FirstThunk: not zero
        }
        for (i, _) in delay.iter().enumerate() {
            let d = sect_raw + delay_at + i * 32;
            b[d..d + 4].copy_from_slice(&1u32.to_le_bytes()); // RVAs
            b[d + 4..d + 8]
                .copy_from_slice(&(sect_va + names[imports.len() + i] as u32).to_le_bytes());
        }
        if !imports.is_empty() {
            let at = dirs_at + 8;
            b[at..at + 4].copy_from_slice(&(sect_va + import_at as u32).to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&((imports.len() as u32 + 1) * 20).to_le_bytes());
        }
        if !delay.is_empty() {
            let at = dirs_at + 13 * 8;
            b[at..at + 4].copy_from_slice(&(sect_va + delay_at as u32).to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&((delay.len() as u32 + 1) * 32).to_le_bytes());
        }
        // the section header
        let s = opt + optional_size as usize;
        b[s..s + 6].copy_from_slice(b".idata");
        b[s + 8..s + 12].copy_from_slice(&0x400u32.to_le_bytes()); // virtual size
        b[s + 12..s + 16].copy_from_slice(&sect_va.to_le_bytes());
        b[s + 16..s + 20].copy_from_slice(&0x400u32.to_le_bytes()); // raw size
        b[s + 20..s + 24].copy_from_slice(&(sect_raw as u32).to_le_bytes());
        b
    }

    #[test]
    fn reads_the_imports_of_a_64_bit_dll() {
        let bytes = image(
            true,
            true,
            &["KERNEL32.dll", "vulkan-1.dll", "avcodec-61.dll"],
            &[],
        );
        let info = read_info(&mut Cursor::new(bytes)).unwrap();
        assert!(info.is_64_bit && info.is_dll);
        assert_eq!(info.machine, PeInfo::MACHINE_X64);
        assert_eq!(info.machine_name(), "64-bit x86-64");
        assert_eq!(
            info.imports,
            ["KERNEL32.dll", "vulkan-1.dll", "avcodec-61.dll"]
        );
        assert!(info.delay_imports.is_empty());
    }

    #[test]
    fn reads_a_32_bit_image_and_the_delay_load_table() {
        let bytes = image(false, false, &["USER32.dll"], &["d3d11.dll", "dxgi.dll"]);
        let info = read_info(&mut Cursor::new(bytes)).unwrap();
        assert!(!info.is_64_bit && !info.is_dll);
        assert_eq!(info.machine_name(), "32-bit x86");
        assert_eq!(info.imports, ["USER32.dll"]);
        assert_eq!(info.delay_imports, ["d3d11.dll", "dxgi.dll"]);
    }

    #[test]
    fn a_library_without_imports_is_fine() {
        let bytes = image(true, true, &[], &[]);
        let info = read_info(&mut Cursor::new(bytes)).unwrap();
        assert!(info.imports.is_empty() && info.delay_imports.is_empty());
    }

    #[test]
    fn names_what_is_missing_and_skips_api_sets() {
        let bytes = image(
            true,
            true,
            &[
                "KERNEL32.dll",
                "api-ms-win-crt-runtime-l1-1-0.dll",
                "vulkan-1.dll",
                "AVCODEC-61.dll",
                "avcodec-61.dll", // listed twice, in another case
            ],
            &["EXT-MS-WIN-something-l1-1-0.dll", "dxgi.dll"],
        );
        let info = read_info(&mut Cursor::new(bytes)).unwrap();
        let present = ["kernel32.dll", "dxgi.dll"];
        let gone = missing(&info, |n| {
            present.contains(&n.to_ascii_lowercase().as_str())
        });
        assert_eq!(gone, ["vulkan-1.dll", "AVCODEC-61.dll"]);
    }

    #[test]
    fn refuses_what_is_not_a_pe_image_without_panicking() {
        assert!(matches!(
            read_info(&mut Cursor::new(Vec::new())),
            Err(PeError::Io(_))
        ));
        assert!(matches!(
            read_info(&mut Cursor::new(b"\x7fELF".repeat(100))),
            Err(PeError::Invalid(_))
        ));
        let mut bad = image(true, true, &["a.dll"], &[]);
        bad[0x80..0x84].copy_from_slice(b"NE\0\0");
        assert!(matches!(
            read_info(&mut Cursor::new(bad)),
            Err(PeError::Invalid(_))
        ));
    }

    #[test]
    fn damaged_images_are_errors_not_panics() {
        let good = image(true, true, &["KERNEL32.dll", "vulkan-1.dll"], &["dxgi.dll"]);
        // cut the file at every length, and flip every byte of the headers: never a panic
        for len in (0..good.len()).step_by(7) {
            let _ = read_info(&mut Cursor::new(good[..len].to_vec()));
        }
        for at in 0..0x300 {
            for value in [0u8, 0xff, 0x7f] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = read_info(&mut Cursor::new(bad));
            }
        }
    }

    #[test]
    fn a_name_that_never_ends_is_refused() {
        let mut bytes = image(true, true, &["x.dll"], &[]);
        // overwrite the name and the rest of the section with letters, no NUL
        for b in bytes.iter_mut().skip(0x200 + 40).take(0x300) {
            *b = b'a';
        }
        assert!(read_info(&mut Cursor::new(bytes)).is_err());
    }

    #[test]
    fn api_sets_are_recognised_in_any_case() {
        assert!(is_api_set("api-ms-win-core-path-l1-1-0.dll"));
        assert!(is_api_set("API-MS-WIN-CRT-STDIO-L1-1-0.dll"));
        assert!(is_api_set("ext-ms-win-gdi-dc-l1-2-0.dll"));
        assert!(!is_api_set("vulkan-1.dll"));
    }

    /// With a real library at hand (`NOIR_TEST_PE=path/to/libmpv-2.dll`) the reader is checked against it.
    #[test]
    fn reads_a_real_library_when_given_one() {
        let Some(path) = std::env::var_os("NOIR_TEST_PE") else {
            eprintln!("skipped: NOIR_TEST_PE is not set");
            return;
        };
        let info = read_file(std::path::Path::new(&path)).expect("a real PE file");
        assert!(
            info.imports
                .iter()
                .any(|n| n.eq_ignore_ascii_case("KERNEL32.dll")),
            "{info:?}"
        );
        eprintln!(
            "{} imports, {} delay-load: {:?}",
            info.imports.len(),
            info.delay_imports.len(),
            info.imports
        );
    }
}
