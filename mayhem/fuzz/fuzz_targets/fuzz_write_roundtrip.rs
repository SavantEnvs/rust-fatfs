#![no_main]
//! Formats a small, always-valid FAT volume in memory, then drives a bounded sequence of
//! create/write/read/rename/remove operations chosen from the fuzzer's bytes -- exercising the
//! WRITE path (cluster allocation, FAT chain updates, directory-entry writes, LFN allocation,
//! truncation, rename, deletion) that a raw-bytes-as-image harness almost never reaches, since an
//! arbitrary byte string is overwhelmingly unlikely to parse as a valid FAT image.
//!
//! Each write is immediately read back and compared byte-for-byte against what was written: a
//! mismatch is a real bug in the library (allocation/round-trip corruption), not a sanitizer
//! finding, so it is asserted directly in the harness. No filesystem I/O -- everything lives in an
//! in-memory `Cursor<Vec<u8>>` (SPEC §6.2 item 13 / netnew-worker-prompt.md §3).

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use arbitrary::Unstructured;
use fatfs::{FileSystem, FormatVolumeOptions, FsOptions, StdIoWrapper};
use libfuzzer_sys::fuzz_target;

const NAMES: &[&str] = &[
    "a.txt",
    "b.txt",
    "c.txt",
    "dir1",
    "dir2",
    "very-long-file-name-for-lfn-testing.txt",
];
const MAX_OPS: usize = 48;
const MAX_CHUNK: usize = 4096;

fuzz_target!(|data: &[u8]| {
    let mut u = Unstructured::new(data);

    // Small, bounded volume geometry (sectors of 512B => 4KiB..=204800B) so format + fuzzing a
    // full op sequence stays fast; format_volume rejects a size/FAT-type combination it can't
    // build, which we just treat as an uninteresting input.
    let sectors: u32 = match u.int_in_range(8u32..=400u32) {
        Ok(v) => v,
        Err(_) => return,
    };

    let mut storage = StdIoWrapper::from(Cursor::new(Vec::<u8>::new()));
    let opts = FormatVolumeOptions::new().total_sectors(sectors);
    if fatfs::format_volume(&mut storage, opts).is_err() {
        return;
    }
    // format_volume leaves the cursor wherever its last write landed; FileSystem::new requires
    // position 0 (debug_assert in the crate -- and cargo-fuzz builds with --debug-assertions).
    if fatfs::Seek::seek(&mut storage, fatfs::SeekFrom::Start(0)).is_err() {
        return;
    }

    let fs: FileSystem<StdIoWrapper<Cursor<Vec<u8>>>> = match FileSystem::new(storage, FsOptions::new()) {
        Ok(fs) => fs,
        Err(_) => return,
    };
    let root = fs.root_dir();

    let mut ops = 0usize;
    while ops < MAX_OPS && !u.is_empty() {
        ops += 1;
        let opsel: u8 = match u.arbitrary() {
            Ok(v) => v,
            Err(_) => break,
        };
        let name_idx: usize = match u.int_in_range(0..=(NAMES.len() - 1)) {
            Ok(v) => v,
            Err(_) => break,
        };
        let name = NAMES[name_idx];

        match opsel % 6 {
            0 => {
                let _ = root.create_dir(name);
            }
            1 => {
                if let Ok(mut file) = root.create_file(name) {
                    let len: usize = u.int_in_range(0usize..=MAX_CHUNK).unwrap_or(0);
                    let take = len.min(u.len());
                    let chunk = u.bytes(take).unwrap_or(&[]).to_vec();
                    if file.truncate().is_ok() && file.write_all(&chunk).is_ok() {
                        if file.seek(SeekFrom::Start(0)).is_ok() {
                            let mut back = Vec::new();
                            if file.read_to_end(&mut back).is_ok() {
                                assert_eq!(
                                    back, chunk,
                                    "round-trip mismatch: bytes read back from {name} differ from what was written"
                                );
                            }
                        }
                    }
                }
            }
            2 => {
                let _ = root.remove(name);
            }
            3 => {
                if let Ok(mut file) = root.open_file(name) {
                    let mut buf = Vec::new();
                    let _ = file.read_to_end(&mut buf);
                }
            }
            4 => {
                let other = NAMES[(name_idx + 1) % NAMES.len()];
                let _ = root.rename(name, &root, other);
            }
            _ => {
                if let Ok(dir) = root.open_dir(name) {
                    let _: Vec<_> = dir.iter().take(64).collect();
                }
            }
        }
    }

    let _ = fs.stats();
});
