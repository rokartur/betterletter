//! A folder as one `.zip` file: mail only carries files, and on a Mac some documents are folders too.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};

/// The names in the archive are UTF-8.
const UTF8: u16 = 1 << 11;
const DEFLATED: u16 = 8;
/// Made on a Unix, so that the marks of a file are its permissions.
const UNIX: u16 = 3 << 8 | 20;
const FOLDER: u32 = 0o040_755;
#[cfg(not(unix))]
const FILE: u32 = 0o100_644;

/// Packs the folder `from` with everything in it, under its own name.
pub fn pack(from: &Path, to: &Path) -> io::Result<()> {
    let name = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut archive = Archive { file: BufWriter::new(File::create(to)?), written: 0, entries: Vec::new() };
    archive.put(from, &name)?;
    archive.close()
}

struct Entry {
    name: String,
    method: u16,
    /// The time and the day, as DOS wrote them.
    changed: [u16; 2],
    crc: u32,
    packed: u32,
    size: u32,
    mode: u32,
    at: u32,
}

struct Archive {
    file: BufWriter<File>,
    written: u64,
    entries: Vec<Entry>,
}

impl Archive {
    fn put(&mut self, path: &Path, name: &str) -> io::Result<()> {
        let details = fs::symlink_metadata(path)?;
        let changed = details.modified().map(dos).unwrap_or([0, 0x21]);
        if details.is_dir() {
            self.add(format!("{name}/"), &[], changed, FOLDER)?;
            let mut inside: Vec<_> = fs::read_dir(path)?.collect::<io::Result<_>>()?;
            inside.sort_by_key(fs::DirEntry::file_name);
            for entry in inside {
                let own = entry.file_name();
                // The Finder's notes on how a folder looks are nobody else's business.
                if own != ".DS_Store" {
                    self.put(&entry.path(), &format!("{name}/{}", own.to_string_lossy()))?;
                }
            }
            return Ok(());
        }
        // A link goes as one: what it points to may be anywhere, and is in here itself if it belongs here.
        if details.is_symlink() {
            let target = fs::read_link(path)?;
            return self.add(name.into(), target.to_string_lossy().as_bytes(), changed, 0o120_777);
        }
        // Pipes and sockets have nothing to pack.
        if !details.is_file() {
            return Ok(());
        }
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&details.permissions());
        #[cfg(not(unix))]
        let mode = FILE;
        self.add(name.into(), &fs::read(path)?, changed, mode)
    }

    fn add(&mut self, name: String, bytes: &[u8], changed: [u16; 2], mode: u32) -> io::Result<()> {
        let large = || io::Error::new(io::ErrorKind::FileTooLarge, "too large for one archive");
        let mut crc = Crc::new();
        crc.update(bytes);
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes)?;
        let packed = encoder.finish()?;
        // Pictures and archives do not get smaller.
        let (method, packed) = if packed.len() < bytes.len() { (DEFLATED, packed.as_slice()) } else { (0, bytes) };
        let short = |length: usize| u32::try_from(length).map_err(|_| large());
        let entry = Entry { method, changed, crc: crc.sum(), packed: short(packed.len())?, size: short(bytes.len())?, mode, at: u32::try_from(self.written).map_err(|_| large())?, name };
        self.write(&0x0403_4b50_u32.to_le_bytes())?;
        self.write(&20_u16.to_le_bytes())?;
        self.describe(&entry)?;
        self.write(entry.name.as_bytes())?;
        self.write(packed)?;
        self.entries.push(entry);
        Ok(())
    }

    /// What stands about a file both before it and in the list at the end.
    fn describe(&mut self, entry: &Entry) -> io::Result<()> {
        for word in [UTF8, entry.method, entry.changed[0], entry.changed[1]] {
            self.write(&word.to_le_bytes())?;
        }
        for long in [entry.crc, entry.packed, entry.size] {
            self.write(&long.to_le_bytes())?;
        }
        let name = u16::try_from(entry.name.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidFilename, "a path too long for an archive"))?;
        self.write(&name.to_le_bytes())?;
        self.write(&[0; 2])
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written += bytes.len() as u64;
        self.file.write_all(bytes)
    }

    fn close(mut self) -> io::Result<()> {
        let start = self.written;
        let entries = std::mem::take(&mut self.entries);
        for entry in &entries {
            self.write(&0x0201_4b50_u32.to_le_bytes())?;
            self.write(&UNIX.to_le_bytes())?;
            self.write(&20_u16.to_le_bytes())?;
            self.describe(entry)?;
            // No comment, on the first disk, no marks of its own kind.
            self.write(&[0; 6])?;
            self.write(&(entry.mode << 16 | u32::from(entry.name.ends_with('/')) << 4).to_le_bytes())?;
            self.write(&entry.at.to_le_bytes())?;
            self.write(entry.name.as_bytes())?;
        }
        let large = |_| io::Error::new(io::ErrorKind::FileTooLarge, "too much for one archive");
        let (start, length) = (u32::try_from(start).map_err(large)?, u32::try_from(self.written - start).map_err(large)?);
        let count = u16::try_from(entries.len()).map_err(large)?;
        self.write(&0x0605_4b50_u32.to_le_bytes())?;
        self.write(&[0; 4])?;
        self.write(&count.to_le_bytes())?;
        self.write(&count.to_le_bytes())?;
        self.write(&length.to_le_bytes())?;
        self.write(&start.to_le_bytes())?;
        self.write(&[0; 2])?;
        self.file.flush()
    }
}

/// A moment as DOS wrote it: local time in steps of two seconds, from 1980 on.
fn dos(at: std::time::SystemTime) -> [u16; 2] {
    let Ok(at) = jiff::Timestamp::try_from(at) else { return [0, 0x21] };
    let at = at.to_zoned_datetime(jiff::tz::TimeZone::system());
    if !(1980..2108).contains(&at.year()) {
        return [0, 0x21];
    }
    let time = (at.hour() as u16) << 11 | (at.minute() as u16) << 5 | (at.second() as u16 / 2);
    [time, (at.year() as u16 - 1980) << 9 | (at.month() as u16) << 5 | at.day() as u16]
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn word(bytes: &[u8], at: usize) -> usize {
        u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize
    }

    fn long(bytes: &[u8], at: usize) -> usize {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
    }

    /// Reads an archive the way programs do, from its end: the names, the permissions and what is in the files.
    fn unpack(bytes: &[u8]) -> Vec<(String, u32, Vec<u8>)> {
        let end = bytes.len() - 22;
        assert_eq!(long(bytes, end), 0x0605_4b50);
        let (count, mut at) = (word(bytes, end + 10), long(bytes, end + 16));
        assert_eq!(at + long(bytes, end + 12), end);
        let mut files = Vec::new();
        for _ in 0..count {
            assert_eq!(long(bytes, at), 0x0201_4b50);
            let (method, crc, packed, size, named, start) = (word(bytes, at + 10), long(bytes, at + 16), long(bytes, at + 20), long(bytes, at + 24), word(bytes, at + 28), long(bytes, at + 42));
            let name = String::from_utf8(bytes[at + 46..at + 46 + named].to_vec()).unwrap();
            // Both descriptions of the file agree.
            assert_eq!(long(bytes, start), 0x0403_4b50);
            assert_eq!(bytes[start + 6..start + 28], bytes[at + 8..at + 30]);
            let data = &bytes[start + 30 + named..start + 30 + named + packed];
            let mut content = Vec::new();
            if method == 0 {
                content = data.to_vec();
            } else {
                flate2::read::DeflateDecoder::new(data).read_to_end(&mut content).unwrap();
            }
            let mut sum = Crc::new();
            sum.update(&content);
            assert_eq!((content.len(), sum.sum() as usize), (size, crc), "{name}");
            files.push((name, (long(bytes, at + 38) >> 16) as u32, content));
            at += 46 + named;
        }
        files
    }

    #[test]
    fn a_folder_comes_out_of_the_archive_as_it_went_in() {
        let place = std::env::temp_dir().join(format!("betterletter-zip-{}", std::process::id()));
        let folder = place.join("Zdjęcia z gór");
        fs::create_dir_all(folder.join("puste")).unwrap();
        fs::create_dir_all(folder.join("dzień 1")).unwrap();
        let text = "Szliśmy cały dzień. ".repeat(400);
        fs::write(folder.join("dzień 1/opis.txt"), &text).unwrap();
        // Nothing here can be made smaller.
        let noise: Vec<u8> = (0..997_u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        fs::write(folder.join("szum.bin"), &noise).unwrap();
        fs::write(folder.join(".DS_Store"), "looks").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("dzień 1/opis.txt", folder.join("skrót")).unwrap();
            fs::set_permissions(folder.join("szum.bin"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        pack(&folder, &place.join("out.zip")).unwrap();
        let bytes = fs::read(place.join("out.zip")).unwrap();
        assert!(bytes.len() < text.len() / 2);
        let files = unpack(&bytes);
        let names: Vec<&str> = files.iter().map(|(name, ..)| name.as_str()).collect();
        let of = |name: &str| files.iter().find(|(own, ..)| own.ends_with(name)).unwrap();
        assert!(names.starts_with(&["Zdjęcia z gór/", "Zdjęcia z gór/dzień 1/", "Zdjęcia z gór/dzień 1/opis.txt", "Zdjęcia z gór/puste/"]), "{names:?}");
        assert!(!names.iter().any(|name| name.contains("DS_Store")));
        assert_eq!(of("opis.txt").2, text.as_bytes());
        assert_eq!(of("szum.bin").2, noise);
        #[cfg(unix)]
        {
            assert_eq!(of("szum.bin").1 & 0o777, 0o755);
            assert_eq!((of("skrót").1, of("skrót").2.as_slice()), (0o120_777, "dzień 1/opis.txt".as_bytes()));
        }
        fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn days_are_written_as_dos_did() {
        let at = |text: &str| {
            let local = text.parse::<jiff::civil::DateTime>().unwrap().to_zoned_datetime(jiff::tz::TimeZone::system()).unwrap();
            dos(std::time::UNIX_EPOCH + std::time::Duration::from_secs(local.timestamp().as_second() as u64))
        };
        assert_eq!(at("2026-12-29T13:45:58"), [13 << 11 | 45 << 5 | 29, 46 << 9 | 12 << 5 | 29]);
        assert_eq!(at("1975-01-01T00:00:00"), [0, 0x21]);
    }
}
