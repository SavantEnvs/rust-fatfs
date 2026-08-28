#![no_main]
//! Treats the raw fuzz input directly as a FAT12/16/32 disk image and exercises the READ path:
//! boot-sector/BPB parsing, FAT table walking, short+long (LFN) directory-entry parsing, and file
//! content reads over the whole tree. Most inputs will fail `FileSystem::new`'s validation (that's
//! fine and expected -- it still exercises the boot-sector/BPB parser on every input); libFuzzer's
//! mutation of the seeded real FAT images (mayhem/fuzz_parse_image/testsuite/) is what gets it past
//! validation into the FAT-table/dir-entry/LFN code.
//!
//! No filesystem I/O: the fuzzer's bytes are read entirely from memory (`Cursor<Vec<u8>>`), per
//! SPEC §6.2 item 13 / netnew-worker-prompt.md §3.

use std::io::{Cursor, Read};

use fatfs::{Dir, FileSystem, FsOptions, StdIoWrapper};
use libfuzzer_sys::fuzz_target;

// Bound total work per input so a maliciously-crafted "declares a huge file" image can't turn one
// exec into an unbounded read loop (the crate itself stops at real end-of-chain, but a corrupt FAT
// can in principle produce a very long, still-legal chain).
const MAX_ENTRIES_VISITED: usize = 4_000;
const MAX_BYTES_READ: usize = 4 * 1024 * 1024;
const MAX_DEPTH: u32 = 16;

// `FileSystem`/`Dir` require storage that implements the CRATE's own Read+Write+Seek traits, not
// std's -- only `StdIoWrapper<T>` bridges an arbitrary `std::io` type (here `Cursor<Vec<u8>>`)
// into those. `FileSystem::new` auto-wraps its `T: IntoStorage<IO>` argument, so passing a bare
// `Cursor` in works, but the RESULT is `FileSystem<StdIoWrapper<Cursor<Vec<u8>>>>` -- name that
// type explicitly here (a bare `FileSystem<Cursor<Vec<u8>>>` alias does not typecheck).
type Io = StdIoWrapper<Cursor<Vec<u8>>>;
type Fs = FileSystem<Io>;
type FsDir<'a> = Dir<'a, Io, fatfs::DefaultTimeProvider, fatfs::LossyOemCpConverter>;

fn walk(dir: &FsDir<'_>, depth: u32, visited: &mut usize, read_budget: &mut usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for entry in dir.iter() {
        if *visited >= MAX_ENTRIES_VISITED || *read_budget == 0 {
            return;
        }
        *visited += 1;

        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };

        if entry.is_dir() {
            let name = entry.file_name();
            if name == "." || name == ".." {
                continue;
            }
            walk(&entry.to_dir(), depth + 1, visited, read_budget);
        } else {
            let mut file = entry.to_file();
            let mut buf = [0u8; 4096];
            loop {
                if *read_budget == 0 {
                    break;
                }
                let want = buf.len().min(*read_budget);
                match file.read(&mut buf[..want]) {
                    Ok(0) => break,
                    Ok(n) => *read_budget -= n,
                    Err(_) => break,
                }
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 40 * 1024 * 1024 {
        return;
    }

    let cursor = Cursor::new(data.to_vec());
    let fs: Fs = match FileSystem::new(cursor, FsOptions::new()) {
        Ok(fs) => fs,
        Err(_) => return,
    };

    let root = fs.root_dir();
    let mut visited = 0usize;
    let mut read_budget = MAX_BYTES_READ;
    walk(&root, 0, &mut visited, &mut read_budget);

    // Touch the remaining public read-only surface too.
    let _ = fs.stats();
    let _ = fs.volume_label();
    let _ = fs.volume_id();
    let _ = fs.read_status_flags();
    let _ = fs.fat_type();
});
