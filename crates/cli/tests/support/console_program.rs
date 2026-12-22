//! A console program written byte by byte, for the endings no compiled program has.
//!
//! A program with a C runtime ends through `ExitProcess`, whatever its source says. The ones here end by
//! returning from their entry point, with or without a thread left behind, and one has its PE header where a
//! linker does not put it. They are of this test's own bitness.

use std::path::Path;

/// The code the program's main thread ends with, whichever way it ends.
pub const MAIN_THREAD_EXIT: u8 = 7;

/// The code the thread left behind ends with (`Ending::ReturnLeaving`).
pub const LEFT_THREAD_EXIT: u8 = 9;

/// How the program ends.
#[derive(Clone, Copy)]
pub enum Ending {
    /// Through `ExitProcess`, as the C runtime of any program ends it.
    ExitProcess,
    /// By returning from its entry point, which ends its only thread, and Windows ends a process when its
    /// last thread ends. A program without a C runtime can end so.
    Return,
    /// By returning from its entry point while another thread sleeps for `ms`. With `loaders` Windows marks
    /// that thread as one its loader started for its own work, which is how the loader starts them.
    ReturnLeaving { ms: u32, loaders: bool },
}

const FILE_ALIGN: usize = 0x200;
/// The one section holds the code, the imports and the strings, and takes this much of the file.
const SECTION_LEN: usize = 0x400;
/// Where each part sits in the section, which starts at the relative address `section_align`.
const LEFT_THREAD: usize = 0x80;
const IMPORTS: usize = 0xC0;
const PARTS: usize = 0x200;
const PART_LEN: usize = 0x50;
const THREAD_HANDLE: usize = 0x3F0;
const IMAGE_BASE_32: usize = 0x40_0000;
const IMAGE_BASE_64: u64 = 0x1_4000_0000;

/// The functions the program imports, each with its library, in the order `address_slot` counts them.
const FUNCTIONS: [(&str, &str); 3] =
    [("KERNEL32.dll", "ExitProcess"), ("KERNEL32.dll", "Sleep"), ("ntdll.dll", "NtCreateThreadEx")];
const EXIT_PROCESS: usize = 0;
const SLEEP: usize = 1;
const CREATE_THREAD: usize = 2;

/// Where in the section the loader writes the address of function `index` of `FUNCTIONS`.
fn address_slot(index: usize) -> usize {
    PARTS + PART_LEN * index + 0x10
}

fn u32le(v: usize) -> [u8; 4] {
    (v as u32).to_le_bytes()
}

/// Machine code under construction, at a known place in the section.
struct Code {
    at: usize,
    /// The address the section is loaded at, which 32-bit code names and 64-bit code does not need.
    section: usize,
    bytes: Vec<u8>,
}

impl Code {
    fn new(at: usize, section: usize) -> Self {
        Code { at, section, bytes: Vec::new() }
    }

    fn put(&mut self, bytes: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// An instruction that ends with the four bytes naming `target` in the section: the distance from the
    /// next instruction in 64-bit code, the address in 32-bit code.
    fn naming(&mut self, opcode: &[u8], target: usize) -> &mut Self {
        self.put(opcode);
        let next = self.at + self.bytes.len() + 4;
        let named = if cfg!(target_pointer_width = "64") { target.wrapping_sub(next) } else { self.section + target };
        self.put(&u32le(named))
    }

    /// `call` through the address slot of function `index`.
    fn call(&mut self, index: usize) -> &mut Self {
        self.naming(&[0xFF, 0x15], address_slot(index))
    }

    /// `mov eax, code`.
    fn answer(&mut self, code: u8) -> &mut Self {
        self.put(&[0xB8, code, 0, 0, 0])
    }

    /// `code` when the call before made what it was asked to, and otherwise the status it gave, which no test
    /// expects: `test eax, eax / js` over the `mov`.
    fn answer_unless_refused(&mut self, code: u8) -> &mut Self {
        self.put(&[0x85, 0xC0, 0x78, 0x05]).answer(code)
    }

    /// `ret`, on 32-bit past the one stack argument a thread starts with.
    fn done(&mut self) -> &mut Self {
        if cfg!(target_pointer_width = "64") { self.put(&[0xC3]) } else { self.put(&[0xC2, 0x04, 0x00]) }
    }
}

/// The program's entry point.
fn entry_code(section: usize, ending: Ending) -> Vec<u8> {
    let wide = cfg!(target_pointer_width = "64");
    let mut code = Code::new(0, section);
    match ending {
        // sub rsp, 0x28 / mov ecx, code / call / int3
        Ending::ExitProcess if wide => {
            code.put(&[0x48, 0x83, 0xEC, 0x28, 0xB9, MAIN_THREAD_EXIT, 0, 0, 0]).call(EXIT_PROCESS).put(&[0xCC]);
        }
        // push code / call / int3
        Ending::ExitProcess => {
            code.put(&[0x6A, MAIN_THREAD_EXIT]).call(EXIT_PROCESS).put(&[0xCC]);
        }
        Ending::Return => {
            code.answer(MAIN_THREAD_EXIT).done();
        }
        Ending::ReturnLeaving { loaders, .. } => {
            // NtCreateThreadEx(&handle, THREAD_ALL_ACCESS, NULL, this process, thread, NULL, flags, 0, 0, 0,
            // NULL), where the flag 0x10 is THREAD_CREATE_FLAGS_LOADER_WORKER (phnt ntpsapi.h).
            let flags = if loaders { 0x10 } else { 0 };
            if wide {
                code.put(&[0x48, 0x83, 0xEC, 0x68]) // sub rsp, 0x68
                    .naming(&[0x48, 0x8D, 0x0D], THREAD_HANDLE) // lea rcx, [handle]
                    .put(&[0xBA, 0xFF, 0xFF, 0x1F, 0x00]) // mov edx, THREAD_ALL_ACCESS
                    .put(&[0x45, 0x31, 0xC0, 0x49, 0x83, 0xC9, 0xFF]) // xor r8d, r8d / or r9, -1
                    .naming(&[0x48, 0x8D, 0x05], LEFT_THREAD) // lea rax, [thread]
                    .put(&[0x48, 0x89, 0x44, 0x24, 0x20, 0x31, 0xC0]) // mov [rsp+0x20], rax / xor eax, eax
                    .put(&[0x48, 0x89, 0x44, 0x24, 0x28]) // mov [rsp+0x28], rax
                    .put(&[0xC7, 0x44, 0x24, 0x30, flags, 0, 0, 0]); // mov dword [rsp+0x30], flags
                for slot in [0x38, 0x40, 0x48, 0x50] {
                    code.put(&[0x48, 0x89, 0x44, 0x24, slot]); // mov [rsp+slot], rax
                }
                code.call(CREATE_THREAD)
                    .answer_unless_refused(MAIN_THREAD_EXIT)
                    .put(&[0x48, 0x83, 0xC4, 0x68]) // add rsp, 0x68
                    .done();
            } else {
                code.put(&[0x6A, 0, 0x6A, 0, 0x6A, 0, 0x6A, 0, 0x6A, flags, 0x6A, 0]) // the last six
                    .naming(&[0x68], LEFT_THREAD) // push thread
                    .put(&[0x6A, 0xFF, 0x6A, 0, 0x68, 0xFF, 0xFF, 0x1F, 0x00]) // this process, NULL, access
                    .naming(&[0x68], THREAD_HANDLE) // push &handle
                    .call(CREATE_THREAD)
                    .answer_unless_refused(MAIN_THREAD_EXIT)
                    .done();
            }
        }
    }
    code.bytes
}

/// The thread left behind: it sleeps for `ms` and returns its code.
fn left_thread_code(section: usize, ms: u32) -> Vec<u8> {
    let mut code = Code::new(LEFT_THREAD, section);
    if cfg!(target_pointer_width = "64") {
        // sub rsp, 0x28 / mov ecx, ms / call / mov eax, code / add rsp, 0x28 / ret
        code.put(&[0x48, 0x83, 0xEC, 0x28, 0xB9]).put(&ms.to_le_bytes()).call(SLEEP);
        code.answer(LEFT_THREAD_EXIT).put(&[0x48, 0x83, 0xC4, 0x28]).done();
    } else {
        // push ms / call / mov eax, code / ret
        code.put(&[0x68]).put(&ms.to_le_bytes()).call(SLEEP).answer(LEFT_THREAD_EXIT).done();
    }
    code.bytes
}

/// Writes a console program of this test's bitness to `path`, with its PE header at `pe` and its sections
/// aligned to `section_align`, that ends as `ending` says. One section holds the code and the imports, at a
/// fixed base without relocations, laid out the way a linker lays a program out (the PE format, MS Learn).
pub fn write_console_program(path: &Path, pe: usize, section_align: usize, ending: Ending) {
    let wide = cfg!(target_pointer_width = "64");
    let optional_len = if wide { 240 } else { 224 };
    let headers_end = pe + 4 + 20 + optional_len + 40;
    let size_of_headers = headers_end.div_ceil(FILE_ALIGN) * FILE_ALIGN;
    assert!(size_of_headers <= section_align, "the headers must fit under the first section");
    let rva = |offset: usize| section_align + offset;
    let mut b = vec![0u8; size_of_headers + SECTION_LEN];
    let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
    let u16le = |v: u16| v.to_le_bytes();
    put(0, b"MZ");
    put(0x3C, &u32le(pe));
    put(pe, b"PE\0\0");
    let file = pe + 4;
    put(file, &u16le(if wide { 0x8664 } else { 0x14C }));
    put(file + 2, &u16le(1));
    put(file + 16, &u16le(optional_len as u16));
    // An executable without relocations, large-address-aware (64-bit) or 32-bit-machine (32-bit).
    put(file + 18, &u16le(if wide { 0x0023 } else { 0x0103 }));
    let o = file + 20;
    put(o, &u16le(if wide { 0x20B } else { 0x10B }));
    put(o + 4, &u32le(SECTION_LEN));
    put(o + 16, &u32le(section_align));
    put(o + 20, &u32le(section_align));
    if wide {
        put(o + 24, &IMAGE_BASE_64.to_le_bytes());
    } else {
        put(o + 24, &u32le(section_align));
        put(o + 28, &u32le(IMAGE_BASE_32));
    }
    put(o + 32, &u32le(section_align));
    put(o + 36, &u32le(FILE_ALIGN));
    put(o + 40, &u16le(6));
    put(o + 48, &u16le(6));
    put(o + 56, &u32le(2 * section_align));
    put(o + 60, &u32le(size_of_headers));
    put(o + 68, &u16le(3));
    put(o + 70, &u16le(0x8100));
    // The stack's and the heap's reserve and commit.
    let word = if wide { 8 } else { 4 };
    for (i, size) in [0x10_0000u64, 0x1000, 0x10_0000, 0x1000].into_iter().enumerate() {
        put(o + 72 + i * word, &size.to_le_bytes()[..word]);
    }
    let directories = o + if wide { 112 } else { 96 };
    put(directories - 4, &u32le(16));
    // The import directory: one entry per function, and the empty one that ends the list.
    put(directories + 8, &u32le(rva(IMPORTS)));
    put(directories + 12, &u32le(20 * (FUNCTIONS.len() + 1)));
    let section = o + optional_len;
    put(section, b".text");
    put(section + 8, &u32le(SECTION_LEN));
    put(section + 12, &u32le(section_align));
    put(section + 16, &u32le(SECTION_LEN));
    put(section + 20, &u32le(size_of_headers));
    // Code, read, write and execute: the loader writes the functions' addresses into the section.
    put(section + 36, &0xE000_0060u32.to_le_bytes());

    let raw = size_of_headers;
    let loaded_at = IMAGE_BASE_32 + section_align;
    let entry = entry_code(loaded_at, ending);
    assert!(entry.len() <= LEFT_THREAD, "the entry point runs into the thread's code");
    put(raw, &entry);
    if let Ending::ReturnLeaving { ms, .. } = ending {
        put(raw + LEFT_THREAD, &left_thread_code(loaded_at, ms));
    }
    for (i, (library, function)) in FUNCTIONS.iter().enumerate() {
        // The lookup and address tables each name the function by its hint and name, then end.
        let (descriptor, part) = (raw + IMPORTS + 20 * i, PARTS + PART_LEN * i);
        put(descriptor, &u32le(rva(part)));
        put(descriptor + 12, &u32le(rva(part + 0x38)));
        put(descriptor + 16, &u32le(rva(address_slot(i))));
        put(raw + part, &u32le(rva(part + 0x20)));
        put(raw + address_slot(i), &u32le(rva(part + 0x20)));
        put(raw + part + 0x22, function.as_bytes());
        put(raw + part + 0x38, library.as_bytes());
    }
    std::fs::write(path, b).expect("the scratch folder takes the program");
}
