//! Every `unsafe` block of the Windows platform code: one small function
//! per native call, each with a safe signature, and the constants and
//! plain-data structs they take. Nothing here decides anything; the rules
//! (one name, no link followed, what an error means) are in `windows.rs`.
//!
//! Handles come in as `BorrowedHandle` and go out as `OwnedHandle`; no raw
//! handle leaves this file. Variable-length results (a directory listing,
//! a reparse buffer) leave as plain bytes, parsed in safe code in `windows.rs`.
//!
//! How a native status becomes an `io::Error`: [`status_error`] turns it
//! into a Win32 error code (`RtlNtStatusToDosError`, with two exceptions
//! that code would lose), so one table in `cause` reads native errors and
//! the standard library's alike.

use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileAttributeTagInformation, FileBasicInformation, FileDispositionInformation,
    FileDispositionInformationEx, FileIdInformation, FileInternalInformation, FileLinkInformation,
    FileNamesInformation, FileRenameInformation, FileRenameInformationEx, FileStandardInformation,
    NtCreateFile, NtFsControlFile, NtQueryDirectoryFile, NtQueryInformationFile,
    NtSetInformationFile, FILE_BASIC_INFORMATION, FILE_DISPOSITION_INFORMATION_EX,
    FILE_ID_INFORMATION, FILE_INFORMATION_CLASS, FILE_INTERNAL_INFORMATION,
    FILE_RENAME_INFORMATION,
};
use windows_sys::Wdk::System::SystemServices::FILE_ATTRIBUTE_TAG_INFORMATION;
use windows_sys::Win32::Foundation::{
    RtlNtStatusToDosError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_DELETE_PENDING,
    ERROR_DIRECTORY_NOT_SUPPORTED, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, NTSTATUS,
    OBJ_DONT_REPARSE, STATUS_DELETE_PENDING, STATUS_FILE_IS_A_DIRECTORY, STATUS_NO_MORE_FILES,
    STATUS_NO_SUCH_FILE, STATUS_PENDING, UNICODE_STRING,
};
use windows_sys::Win32::Media::{timeBeginPeriod, TIMERR_NOERROR};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetFinalPathNameByHandleW, GetLongPathNameW, GetVolumeInformationByHandleW,
    LockFileEx, ReOpenFile, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
};
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows_sys::Win32::System::IO::{
    GetOverlappedResult, IO_STATUS_BLOCK, IO_STATUS_BLOCK_0, OVERLAPPED, OVERLAPPED_0,
    OVERLAPPED_0_0,
};

/// The most UTF-16 units a `UNICODE_STRING` holds: its lengths are `u16`
/// counts of bytes.
pub(super) const MAX_NAME_UNITS: usize = (u16::MAX / 2) as usize;

/// `FILE_STANDARD_INFORMATION` (wdm.h, ntifs.h), with its two `BOOLEAN`s
/// as `u8`: the windows-sys struct has them as `bool`, and a kernel byte
/// other than 0 or 1 in a `bool` would be undefined behaviour. Same layout
/// (a test compares it with windows-sys').
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct StandardInfo {
    pub allocation_size: i64,
    pub end_of_file: i64,
    pub number_of_links: u32,
    pub delete_pending: u8,
    pub directory: u8,
}

mod sealed {
    pub trait Sealed {}
}

/// A fixed-size file information class: a plain-data struct, every bit
/// pattern of which is a valid value, and the class number the kernel
/// fills or reads it as. Sealed: implemented only here.
pub(super) trait Info: sealed::Sealed + Copy + Default {
    const CLASS: FILE_INFORMATION_CLASS;
}

macro_rules! info {
    ($t:ty, $class:expr) => {
        impl sealed::Sealed for $t {}
        impl Info for $t {
            const CLASS: FILE_INFORMATION_CLASS = $class;
        }
    };
}
// Each: integers (and a byte array) only.
info!(FILE_BASIC_INFORMATION, FileBasicInformation);
info!(StandardInfo, FileStandardInformation);
info!(FILE_INTERNAL_INFORMATION, FileInternalInformation);
info!(FILE_ATTRIBUTE_TAG_INFORMATION, FileAttributeTagInformation);
info!(FILE_ID_INFORMATION, FileIdInformation);
info!(
    FILE_DISPOSITION_INFORMATION_EX,
    FileDispositionInformationEx
);
info!(DispositionInfo, FileDispositionInformation);

/// `FILE_DISPOSITION_INFORMATION` (ntddk.h), with its `BOOLEAN` as `u8`,
/// as [`StandardInfo`] has them: the older delete class, for the file
/// systems that lack `FileDispositionInformationEx` (FAT32, exFAT).
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct DispositionInfo {
    pub delete_file: u8,
}

/// The `io::Error` of a failed native status, as a Win32 error code.
/// `RtlNtStatusToDosError` gives `ERROR_ACCESS_DENIED` for both "delete
/// pending" and "is a directory", which would lose their meaning; those
/// two get their own codes, as the standard library does for the first.
pub(super) fn status_error(status: NTSTATUS) -> io::Error {
    let code = match status {
        STATUS_DELETE_PENDING => ERROR_DELETE_PENDING,
        STATUS_FILE_IS_A_DIRECTORY => ERROR_DIRECTORY_NOT_SUPPORTED,
        // SAFETY: RtlNtStatusToDosError takes an integer and returns one;
        // it touches no memory of ours (it sets the thread's last error).
        _ => unsafe { RtlNtStatusToDosError(status) },
    };
    io::Error::from_raw_os_error(code as i32)
}

/// A status block that says "pending" until the kernel writes it.
fn pending_status_block() -> IO_STATUS_BLOCK {
    IO_STATUS_BLOCK {
        Anonymous: IO_STATUS_BLOCK_0 {
            Status: STATUS_PENDING,
        },
        Information: 0,
    }
}

/// The final status of a call that was given `iosb`, and the number its
/// `Information` holds. A call on a handle opened for asynchronous I/O may
/// return before the kernel is done (`STATUS_PENDING`); then this waits
/// for the handle. A file handle is signalled when an I/O on it ends, so
/// the wait ends with this call's I/O only if no other I/O runs on the
/// handle at the same time, and only if the handle has `SYNCHRONIZE`
/// access (without it the wait fails at once). In every other case the
/// status block may still say pending after the wait, and then the
/// process aborts: the buffers the kernel would write are about to go
/// away. (The standard library does the same for its reads.) Every handle
/// irsync opens is synchronous, so the wait never happens for them.
///
/// # Safety
///
/// `iosb` points to the status block, initialised by
/// [`pending_status_block`], that the native call just made on `h` was
/// given, and that block and every buffer of that call stay alive until
/// this returns.
unsafe fn finish(
    h: BorrowedHandle<'_>,
    status: NTSTATUS,
    iosb: *mut IO_STATUS_BLOCK,
) -> (NTSTATUS, usize) {
    let mut status = status;
    if status == STATUS_PENDING {
        // SAFETY: WaitForSingleObject only waits on the handle, which the
        // borrow keeps open for the call; it touches no memory of ours.
        unsafe { WaitForSingleObject(h.as_raw_handle(), INFINITE) };
        // SAFETY: by the contract `iosb` points to a live, initialised
        // status block; `Status` is an integer, valid for any bits.
        // Volatile: the kernel writes it outside Rust's view.
        status = unsafe { ptr::read_volatile(ptr::addr_of!((*iosb).Anonymous.Status)) };
        if status == STATUS_PENDING {
            std::process::abort();
        }
    }
    // SAFETY: as above; the I/O has ended, and `Information` is a `usize`.
    let information = unsafe { ptr::read_volatile(ptr::addr_of!((*iosb).Information)) };
    (status, information)
}

/// `name` as a `UNICODE_STRING` that borrows it; refuses one that is
/// empty, longer than a `UNICODE_STRING` holds, or holds a `\` (the
/// separator of native paths), so that [`open_relative`] only ever opens
/// one component, whatever its caller checked.
fn component(name: &[u16]) -> io::Result<UNICODE_STRING> {
    if name.is_empty() || name.len() > MAX_NAME_UNITS || name.contains(&u16::from(b'\\')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a single file name",
        ));
    }
    let bytes = (name.len() * 2) as u16;
    Ok(UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        // The kernel only reads the name (`ObjectName` is a const pointer).
        Buffer: name.as_ptr().cast_mut(),
    })
}

/// `NtCreateFile` of the one component `name` relative to the directory
/// `dir`, with `OBJ_DONT_REPARSE`: `access`, `share`, `disposition`,
/// `options` and `attributes` as `NtCreateFile` takes them. The caller
/// passes `FILE_OPEN_REPARSE_POINT` in `options` so a link at `name` is
/// opened itself.
pub(super) fn open_relative(
    dir: BorrowedHandle<'_>,
    name: &[u16],
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    attributes: u32,
) -> io::Result<OwnedHandle> {
    let object_name = component(name)?;
    let object = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: dir.as_raw_handle(),
        ObjectName: &object_name,
        Attributes: OBJ_DONT_REPARSE,
        SecurityDescriptor: ptr::null(),
        SecurityQualityOfService: ptr::null(),
    };
    let mut handle: HANDLE = ptr::null_mut();
    let mut iosb = pending_status_block();
    // SAFETY: every pointer is to a local that outlives the call:
    // `handle` and `iosb` are written, `object` and the name it points to
    // (borrowed from `name`, its length in bytes checked by `component`)
    // are read. `dir` is a handle the borrow keeps open. No allocation
    // size and no extended attributes (null, 0). NtCreateFile completes
    // before it returns, also on an asynchronous handle.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &object,
            &mut iosb,
            ptr::null(),
            attributes,
            share,
            disposition,
            options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(status_error(status));
    }
    if handle.is_null() {
        return Err(io::Error::other("NtCreateFile succeeded without a handle"));
    }
    // SAFETY: on success NtCreateFile stored a new handle in `handle`,
    // owned by nothing else; it is closed once, by the OwnedHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// `NtQueryInformationFile` of the class `T` names, on `h`.
pub(super) fn query<T: Info>(h: BorrowedHandle<'_>) -> io::Result<T> {
    let mut info = T::default();
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: `info` is a local `T`, aligned for it and writable for
    // `size_of::<T>()` bytes, the length passed; the kernel writes at
    // most that many, as the class `T::CLASS`. `T` is one of the
    // plain-data structs sealed above, for which every bit pattern is a
    // valid value. `iosb` is a local; `finish` waits if the call has not
    // ended, so nothing is written after this function returns.
    let status = unsafe {
        NtQueryInformationFile(
            h.as_raw_handle(),
            iosb_ptr,
            (&mut info as *mut T).cast::<c_void>(),
            size_of::<T>() as u32,
            T::CLASS,
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and the call's buffers are
    // locals or borrows alive until this function returns.
    let (status, _) = unsafe { finish(h, status, iosb_ptr) };
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(info)
}

/// `NtSetInformationFile` of `info`, as the class `T` names, on `h`.
pub(super) fn set<T: Info>(h: BorrowedHandle<'_>, info: &T) -> io::Result<()> {
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: the kernel reads `size_of::<T>()` bytes of `info`, a
    // borrowed, aligned `T` of the class `T::CLASS`; it writes only
    // `iosb`, a local, and `finish` waits if the call has not ended.
    let status = unsafe {
        NtSetInformationFile(
            h.as_raw_handle(),
            iosb_ptr,
            (info as *const T).cast::<c_void>(),
            size_of::<T>() as u32,
            T::CLASS,
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and the call's buffers are
    // locals or borrows alive until this function returns.
    let (status, _) = unsafe { finish(h, status, iosb_ptr) };
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(())
}

/// A `FILE_RENAME_INFORMATION` (or `FILE_LINK_INFORMATION`, the same
/// layout) for `name` in the directory `root`, with `flags` as its first
/// field, as 8-byte words: aligned for the struct, sized to hold the
/// struct and the name. Returns the words and the length in bytes.
fn name_info(flags: u32, root: BorrowedHandle<'_>, name: &[u16]) -> io::Result<(Vec<u64>, usize)> {
    component(name)?;
    let root_at = std::mem::offset_of!(FILE_RENAME_INFORMATION, RootDirectory);
    let length_at = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileNameLength);
    let name_at = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
    let name_bytes = name.len() * 2;
    let len = (name_at + name_bytes).max(size_of::<FILE_RENAME_INFORMATION>());
    let mut bytes = vec![0u8; len.next_multiple_of(8)];
    bytes[..4].copy_from_slice(&flags.to_ne_bytes());
    let root = root.as_raw_handle() as usize;
    bytes[root_at..root_at + size_of::<usize>()].copy_from_slice(&root.to_ne_bytes());
    bytes[length_at..length_at + 4].copy_from_slice(&(name_bytes as u32).to_ne_bytes());
    for (i, u) in name.iter().enumerate() {
        bytes[name_at + 2 * i..name_at + 2 * i + 2].copy_from_slice(&u.to_ne_bytes());
    }
    // `bytes` is a whole number of words long.
    let words = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| u64::from_ne_bytes(*c))
        .collect();
    Ok((words, len))
}

/// `NtSetInformationFile` with a name-carrying class: `FileRenameInformationEx`,
/// `FileRenameInformation` or `FileLinkInformation`, the only callers.
fn set_name_info(
    h: BorrowedHandle<'_>,
    class: FILE_INFORMATION_CLASS,
    flags: u32,
    root: BorrowedHandle<'_>,
    name: &[u16],
) -> io::Result<()> {
    let (words, len) = name_info(flags, root, name)?;
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: `words` holds a FILE_RENAME_INFORMATION / FILE_LINK_INFORMATION
    // (same layout) and its name, 8-byte aligned, `len` bytes long, which
    // is at least the struct's size and covers the name; the kernel only
    // reads it. Its RootDirectory is `root`, which the borrow keeps open
    // for the call. `iosb` is a local and `finish` waits if the call has
    // not ended.
    let status = unsafe {
        NtSetInformationFile(
            h.as_raw_handle(),
            iosb_ptr,
            words.as_ptr().cast::<c_void>(),
            len as u32,
            class,
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and the call's buffers are
    // locals or borrows alive until this function returns.
    let (status, _) = unsafe { finish(h, status, iosb_ptr) };
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(())
}

/// Renames the file `h` is open on to `name` in the directory `to`
/// (`FileRenameInformationEx`, with `flags`, the `FILE_RENAME_*` flags).
pub(super) fn rename_to(
    h: BorrowedHandle<'_>,
    to: BorrowedHandle<'_>,
    name: &[u16],
    flags: u32,
) -> io::Result<()> {
    set_name_info(h, FileRenameInformationEx, flags, to, name)
}

/// [`rename_to`] with the older class (`FileRenameInformation`), for the
/// file systems that lack `FileRenameInformationEx` (FAT32, exFAT): an
/// existing `name` is replaced when `replace`, and only that.
pub(super) fn rename_to_plain(
    h: BorrowedHandle<'_>,
    to: BorrowedHandle<'_>,
    name: &[u16],
    replace: bool,
) -> io::Result<()> {
    // The first field is `ReplaceIfExists`, a BOOLEAN: 1 or 0.
    set_name_info(h, FileRenameInformation, u32::from(replace), to, name)
}

/// Makes `name` in the directory `to` a second name of the file `h` is
/// open on (`FileLinkInformation`); an existing `name` is not replaced.
pub(super) fn link_to(
    h: BorrowedHandle<'_>,
    to: BorrowedHandle<'_>,
    name: &[u16],
) -> io::Result<()> {
    // The first field is `ReplaceIfExists`, a BOOLEAN: 0, never replace.
    set_name_info(h, FileLinkInformation, 0, to, name)
}

/// How many bytes one [`list_some`] asks for.
const LIST_BUFFER_WORDS: usize = 64 * 1024 / 8;

/// One `NtQueryDirectoryFile` of `FileNamesInformation` entries on the
/// directory `h`, from the first entry when `restart`: the bytes the
/// kernel wrote, or `None` when no entries are left.
pub(super) fn list_some(h: BorrowedHandle<'_>, restart: bool) -> io::Result<Option<Vec<u8>>> {
    // u64 words: aligned for the entries, whose fields are at most 4 bytes.
    let mut buf = vec![0u64; LIST_BUFFER_WORDS];
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: `buf` is writable, 8-byte aligned and `LIST_BUFFER_WORDS * 8`
    // bytes long, the length passed; the kernel writes at most that many.
    // No event, no APC, no file name filter (null). `iosb` and `buf` are
    // locals and `finish` waits if the call has not ended.
    let status = unsafe {
        NtQueryDirectoryFile(
            h.as_raw_handle(),
            ptr::null_mut(),
            None,
            ptr::null(),
            iosb_ptr,
            buf.as_mut_ptr().cast::<c_void>(),
            (LIST_BUFFER_WORDS * 8) as u32,
            FileNamesInformation,
            0,
            ptr::null(),
            u8::from(restart),
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and `buf` are locals alive
    // until this function returns.
    let (status, written) = unsafe { finish(h, status, iosb_ptr) };
    if status == STATUS_NO_MORE_FILES || status == STATUS_NO_SUCH_FILE {
        return Ok(None);
    }
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(Some(bytes_of(&buf, written)))
}

/// The first `n` bytes of `words` (all of them if fewer).
fn bytes_of(words: &[u64], n: usize) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_ne_bytes()).take(n).collect()
}

/// `FSCTL_GET_REPARSE_POINT` on `h`: the raw reparse buffer.
pub(super) fn get_reparse(h: BorrowedHandle<'_>) -> io::Result<Vec<u8>> {
    const WORDS: usize = MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize / 8;
    let mut buf = vec![0u64; WORDS];
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: no input buffer (null, 0); the output buffer `buf` is
    // writable, 8-byte aligned and `WORDS * 8` bytes long, the length
    // passed; the kernel writes at most that many. No event, no APC.
    // `iosb` and `buf` are locals and `finish` waits if the call has not
    // ended.
    let status = unsafe {
        NtFsControlFile(
            h.as_raw_handle(),
            ptr::null_mut(),
            None,
            ptr::null(),
            iosb_ptr,
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            buf.as_mut_ptr().cast::<c_void>(),
            (WORDS * 8) as u32,
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and `buf` are locals alive
    // until this function returns.
    let (status, written) = unsafe { finish(h, status, iosb_ptr) };
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(bytes_of(&buf, written))
}

/// `FSCTL_SET_REPARSE_POINT` on `h` with the reparse buffer `data`.
pub(super) fn set_reparse(h: BorrowedHandle<'_>, data: &[u8]) -> io::Result<()> {
    if data.len() > MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "reparse data too long",
        ));
    }
    let mut iosb = pending_status_block();
    let iosb_ptr: *mut IO_STATUS_BLOCK = &mut iosb;
    // SAFETY: the kernel reads `data.len()` bytes of `data`, borrowed for
    // the call (the code is METHOD_BUFFERED: it copies them, so their
    // alignment does not matter); no output buffer (null, 0). No event,
    // no APC. `iosb` is a local and `finish` waits if the call has not
    // ended.
    let status = unsafe {
        NtFsControlFile(
            h.as_raw_handle(),
            ptr::null_mut(),
            None,
            ptr::null(),
            iosb_ptr,
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast::<c_void>(),
            data.len() as u32,
            ptr::null_mut(),
            0,
        )
    };
    // SAFETY: `iosb_ptr` is the status block, from `pending_status_block`,
    // that the call above was given; it and the call's buffers are
    // locals or borrows alive until this function returns.
    let (status, _) = unsafe { finish(h, status, iosb_ptr) };
    if status < 0 {
        return Err(status_error(status));
    }
    Ok(())
}

/// An `OVERLAPPED` that names the byte range starting at `offset`, with no
/// event: what `LockFileEx` and `UnlockFileEx` take the offset in.
fn at_offset(offset: u64) -> OVERLAPPED {
    OVERLAPPED {
        Anonymous: OVERLAPPED_0 {
            Anonymous: OVERLAPPED_0_0 {
                Offset: offset as u32,
                OffsetHigh: (offset >> 32) as u32,
            },
        },
        ..Default::default()
    }
}

/// Waits for an overlapped call on `h` that answered `ERROR_IO_PENDING`
/// (only an asynchronous handle does; irsync opens none), so `ov` is no
/// longer in use when the caller returns. Returns the call's result.
fn wait_overlapped(h: BorrowedHandle<'_>, ov: &mut OVERLAPPED) -> io::Result<()> {
    let mut transferred = 0u32;
    // SAFETY: `ov` is the OVERLAPPED the pending call was given, borrowed
    // mutably and alive until this returns; `transferred` is a local. With
    // `bWait` TRUE the call returns only once the operation has ended, so
    // the kernel no longer writes `ov` afterwards.
    let ok = unsafe { GetOverlappedResult(h.as_raw_handle(), ov, &mut transferred, 1) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `LockFileEx` of the `len` bytes at `offset` of `h`: exclusive, and
/// failing at once (`ERROR_LOCK_VIOLATION`) when another handle holds an
/// overlapping range, instead of waiting.
pub(super) fn try_lock_range(h: BorrowedHandle<'_>, offset: u64, len: u64) -> io::Result<()> {
    let mut ov = at_offset(offset);
    // SAFETY: `h` is a handle the borrow keeps open; `ov` is a local that
    // outlives the call, and if the call answers ERROR_IO_PENDING (an
    // asynchronous handle) `wait_overlapped` waits for it to end before
    // `ov` goes out of scope. The reserved argument is 0, as required.
    let ok = unsafe {
        LockFileEx(
            h.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            len as u32,
            (len >> 32) as u32,
            &mut ov,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
            return wait_overlapped(h, &mut ov);
        }
        return Err(e);
    }
    Ok(())
}

/// `UnlockFileEx` of the `len` bytes at `offset` of `h`, a range
/// [`try_lock_range`] locked through this handle.
pub(super) fn unlock_range(h: BorrowedHandle<'_>, offset: u64, len: u64) -> io::Result<()> {
    let mut ov = at_offset(offset);
    // SAFETY: as in `try_lock_range`: `h` is open for the borrow, `ov` is
    // a local that outlives the call (or the wait for it), the reserved
    // argument is 0.
    let ok = unsafe {
        UnlockFileEx(
            h.as_raw_handle(),
            0,
            len as u32,
            (len >> 32) as u32,
            &mut ov,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_IO_PENDING as i32) {
            return wait_overlapped(h, &mut ov);
        }
        return Err(e);
    }
    Ok(())
}

/// `ReOpenFile`: a new handle to the very file `h` has open, with `access`,
/// `share` and `flags`. No name is looked up, so nothing can have been
/// put in the file's place.
pub(super) fn reopen(
    h: BorrowedHandle<'_>,
    access: u32,
    share: u32,
    flags: u32,
) -> io::Result<OwnedHandle> {
    // SAFETY: `h` is a handle the borrow keeps open; the other arguments
    // are plain integers. ReOpenFile returns a new handle or
    // INVALID_HANDLE_VALUE.
    let handle = unsafe { ReOpenFile(h.as_raw_handle(), access, share, flags) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ReOpenFile succeeded, so `handle` is a new handle owned by
    // nothing else; it is closed once, by the OwnedHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// `GetVolumeInformationByHandleW`: the name of the file system (`NTFS`,
/// `ReFS`, `FAT32`, ...) of the volume that holds what `h` has open.
pub(super) fn file_system_name(h: BorrowedHandle<'_>) -> io::Result<Vec<u16>> {
    // MAX_PATH + 1, the size the documentation asks for.
    let mut name = [0u16; 261];
    // SAFETY: `h` is open for the borrow; `name` is a local buffer of the
    // length passed; every other out pointer is null with size 0, which
    // the call allows (it then leaves that value out).
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            h.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Ok(name[..n].to_vec())
}

/// `GetVolumeInformationByHandleW`: the serial number of the volume that
/// holds what `h` has open, for the file systems that lack
/// `FileIdInformation` (FAT32, exFAT), which carries it otherwise.
pub(super) fn volume_serial(h: BorrowedHandle<'_>) -> io::Result<u32> {
    let mut serial = 0u32;
    // SAFETY: `h` is open for the borrow; `serial` is a local the call
    // writes one u32 to; every other out pointer is null with size 0,
    // which the call allows (it then leaves that value out).
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            h.as_raw_handle(),
            ptr::null_mut(),
            0,
            &mut serial,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(serial)
}

/// `GetFinalPathNameByHandleW` with `flags`: the path of what `h` has
/// open, as the system resolved it (a `subst` drive or a mapped drive
/// shows as what it stands for: `\\?\C:\...` or `\\?\UNC\...`).
pub(super) fn final_path(h: BorrowedHandle<'_>, flags: u32) -> io::Result<Vec<u16>> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: `h` is open for the borrow; `buf` is a live buffer of
        // the length passed, and the call writes at most that many units.
        let n = unsafe {
            GetFinalPathNameByHandleW(h.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, flags)
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(buf);
        }
        // Too small: `n` is the size needed, the final NUL included.
        buf.resize(n + 1, 0);
    }
}

/// `GetDriveTypeW` of `root`, a volume's root directory with a final
/// separator (`C:\`), given without its NUL: `DRIVE_FIXED`,
/// `DRIVE_REMOTE` and the rest.
pub(super) fn drive_type(root: &[u16]) -> u32 {
    let mut z = root.to_vec();
    z.push(0);
    // SAFETY: `z` is a NUL-terminated UTF-16 string that lives across the
    // call, which only reads it.
    unsafe { GetDriveTypeW(z.as_ptr()) }
}

/// `GetLongPathNameW` of `path`, given without its NUL: the path with
/// each 8.3 short name in it replaced by its long name, without its NUL.
pub(super) fn long_path_name(path: &[u16]) -> io::Result<Vec<u16>> {
    let mut z = path.to_vec();
    z.push(0);
    let mut buf = vec![0u16; z.len().max(260)];
    loop {
        let len = u32::try_from(buf.len()).map_err(io::Error::other)?;
        // SAFETY: `z` is a NUL-terminated UTF-16 string and `buf` a buffer
        // of `len` UTF-16 units; both live across the call, which reads the
        // one and writes at most `len` units into the other.
        let n = unsafe { GetLongPathNameW(z.as_ptr(), buf.as_mut_ptr(), len) } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        // Success gives the length without the NUL; a buffer too small,
        // the size it needs, NUL included.
        if n < buf.len() {
            buf.truncate(n);
            return Ok(buf);
        }
        buf.resize(n, 0);
    }
}

/// `CreateEventW`: the named auto-reset event `name` (NUL-terminated),
/// not set, with the default security of this process's token. With
/// whether it existed already, in which case the handle is to that one.
pub(super) fn create_event(name: &[u16]) -> io::Result<(OwnedHandle, bool)> {
    assert_eq!(name.last(), Some(&0), "the name must end in a NUL");
    // So that a new event is not taken for an old one: the call sets the
    // error only when the event existed.
    // SAFETY: takes a plain integer and touches no memory of ours.
    unsafe { SetLastError(0) };
    // SAFETY: `name` ends in a NUL and outlives the call; null security
    // attributes ask for the default ones. The call reads nothing else.
    let h = unsafe { CreateEventW(ptr::null(), 0, 0, name.as_ptr()) };
    // Read at once: the next call may change it.
    let existed = io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32);
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `h` is a new handle, owned by nothing else.
    Ok((unsafe { OwnedHandle::from_raw_handle(h) }, existed))
}

/// `OpenEventW`: the named event `name` (NUL-terminated), opened only to
/// set it. `NotFound` when there is none.
pub(super) fn open_event_to_set(name: &[u16]) -> io::Result<OwnedHandle> {
    assert_eq!(name.last(), Some(&0), "the name must end in a NUL");
    // SAFETY: `name` ends in a NUL and outlives the call.
    let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `h` is a new handle, owned by nothing else.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}

/// `SetEvent`: sets the event `h`.
pub(super) fn set_event(h: BorrowedHandle<'_>) -> io::Result<()> {
    // SAFETY: the borrow keeps the handle open for the call; it touches no
    // memory of ours.
    if unsafe { SetEvent(h.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// One entry of `PROCESS_HANDLE_SNAPSHOT_INFORMATION` (ntpsapi.h), which
/// windows-sys leaves out.
#[repr(C)]
#[derive(Clone, Copy)]
struct HandleEntry {
    handle: HANDLE,
    handle_count: usize,
    pointer_count: usize,
    granted_access: u32,
    object_type_index: u32,
    attributes: u32,
    reserved: u32,
}

/// What `PROCESS_HANDLE_SNAPSHOT_INFORMATION` starts with; its entries
/// follow.
#[repr(C)]
struct HandleSnapshotHeader {
    count: usize,
    reserved: usize,
}

/// Makes every handle of this process not inheritable, so a child started
/// after this holds none of them: Windows gives a child every inheritable
/// handle of its parent, not only the ones it is told to. Those include
/// handles this process itself inherited without knowing, such as the pipe
/// of an ssh session that a shell passed on. The standard input, output and
/// error are done first, on their own, in case the list cannot be had.
pub(super) fn handles_not_inherited() {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessHandleInformation,
    };
    use windows_sys::Win32::Foundation::{
        SetHandleInformation, HANDLE_FLAG_INHERIT, OBJ_INHERIT, STATUS_INFO_LENGTH_MISMATCH,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let clear = |h: HANDLE| {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return;
        }
        // SAFETY: `h` is a handle of this process; the call changes only
        // its flag, and fails harmlessly for one closed meanwhile.
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) };
    };
    for h in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        clear(h);
    }
    // u64s, so the buffer is aligned for the header and the entries.
    let mut buf = vec![0u64; 8192];
    loop {
        let bytes = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
        let mut needed = 0u32;
        // SAFETY: the buffer is `bytes` long and outlives the call, which
        // writes at most that much; `needed` is a valid u32 to write.
        let status = unsafe {
            NtQueryInformationProcess(
                GetCurrentProcess(),
                ProcessHandleInformation,
                buf.as_mut_ptr().cast(),
                bytes,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && (needed as usize) > buf.len() * 8 {
            buf.resize((needed as usize).div_ceil(8) + 512, 0);
            continue;
        }
        if status < 0 {
            return;
        }
        break;
    }
    let header_size = size_of::<HandleSnapshotHeader>();
    // SAFETY: the call succeeded, so the buffer starts with the header,
    // plain integers; the buffer is aligned for it.
    let count = unsafe { (*buf.as_ptr().cast::<HandleSnapshotHeader>()).count };
    let room = (buf.len() * 8 - header_size) / size_of::<HandleEntry>();
    for i in 0..count.min(room) {
        // SAFETY: entry `i` lies inside the buffer (`room`), after the
        // header, as the call wrote it; all its fields are plain data.
        let entry = unsafe {
            buf.as_ptr()
                .cast::<u8>()
                .add(header_size + i * size_of::<HandleEntry>())
                .cast::<HandleEntry>()
                .read_unaligned()
        };
        if entry.attributes & OBJ_INHERIT != 0 {
            clear(entry.handle);
        }
    }
}

/// A new job that ends every process in it when its last handle closes;
/// with `breakaway`, a process in it may start a child outside it
/// (`CREATE_BREAKAWAY_FROM_JOB`), as the job of an OpenSSH session
/// allows.
#[cfg(test)]
pub(super) fn kill_on_close_job(breakaway: bool) -> io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // SAFETY: no security attributes and no name: both may be null.
    let h = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `h` is a new handle, owned by nothing else.
    let job = unsafe { OwnedHandle::from_raw_handle(h) };
    // SAFETY: the structure is plain data, valid when all zero.
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | if breakaway {
            JOB_OBJECT_LIMIT_BREAKAWAY_OK
        } else {
            0
        };
    // SAFETY: `info` is the structure this class takes, and the length
    // passed is its size; the call only reads it. The job is open.
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Puts the process `process` in the job `job`.
#[cfg(test)]
pub(super) fn assign_to_job(
    job: BorrowedHandle<'_>,
    process: BorrowedHandle<'_>,
) -> io::Result<()> {
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    // SAFETY: both borrows keep their handles open for the call.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Makes `h` inheritable.
#[cfg(test)]
pub(super) fn make_inheritable(h: BorrowedHandle<'_>) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    // SAFETY: the borrow keeps the handle open for the call; it changes
    // only its flag.
    if unsafe { SetHandleInformation(h.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the process `pid` is still running.
#[cfg(test)]
pub(super) fn process_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
    // SAFETY: takes integers and returns a new handle, or null.
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return false;
    }
    // SAFETY: `h` is the process handle opened above.
    let still = unsafe { WaitForSingleObject(h, 0) } == WAIT_TIMEOUT;
    // SAFETY: `h` was opened above and is closed once.
    unsafe { CloseHandle(h) };
    still
}

/// Waits, for as long as it takes, until `h` is signalled.
pub(super) fn wait_for(h: BorrowedHandle<'_>) {
    // SAFETY: the borrow keeps the handle open for the call; it touches no
    // memory of ours.
    unsafe { WaitForSingleObject(h.as_raw_handle(), INFINITE) };
}

/// `timeBeginPeriod(ms)`: asks for a system timer resolution of `ms`
/// milliseconds for this process, until it exits. Whether it was granted.
pub(super) fn time_begin_period(ms: u32) -> bool {
    // SAFETY: takes a plain integer and touches no memory of ours.
    unsafe { timeBeginPeriod(ms) == TIMERR_NOERROR }
}

/// A value under `HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows NT\CurrentVersion`,
/// as text: a string value as it is, a number in decimal. `None` when it is
/// not there.
pub(super) fn current_version_value(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };
    let key: Vec<u16> = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // A string value or a number: 4 KiB is plenty for either.
    let mut buf = [0u16; 2048];
    let mut kind = 0u32;
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `key` and `name` are NUL-terminated and outlive the call;
    // `buf` is `size` bytes long and `size` says so; `kind` and `size` are
    // valid for writes. The call writes at most `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let text = if kind == REG_DWORD {
        let [a, b] = [buf[0].to_ne_bytes(), buf[1].to_ne_bytes()];
        u32::from_ne_bytes([a[0], a[1], b[0], b[1]]).to_string()
    } else {
        let units = (size as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..units])
            .trim_end_matches('\0')
            .to_string()
    };
    (!text.is_empty()).then_some(text)
}

/// Gives `account` (a name such as `MACHINE\\user` or `NT SERVICE\\name`) the
/// account right `right` (such as `SeServiceLogonRight`), through the local
/// security policy: `LookupAccountNameW` for its SID, then
/// `LsaAddAccountRights`. Needs an admin. A right it has already is kept.
pub(super) fn add_account_right(account: &str, right: &str) -> io::Result<()> {
    use windows_sys::Win32::Security::Authentication::Identity::{
        LsaAddAccountRights, LsaClose, LsaNtStatusToWinError, LsaOpenPolicy, LSA_HANDLE,
        LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, POLICY_CREATE_ACCOUNT, POLICY_LOOKUP_NAMES,
    };

    let mut sid = lookup_sid(account)?;

    let lsa_error = |status: NTSTATUS| {
        // SAFETY: takes a plain integer and touches no memory of ours.
        io::Error::from_raw_os_error(unsafe { LsaNtStatusToWinError(status) } as i32)
    };
    // SAFETY: an all-zero LSA_OBJECT_ATTRIBUTES is what LsaOpenPolicy asks
    // for (its fields are reserved); the length is set below.
    let mut attrs: LSA_OBJECT_ATTRIBUTES = unsafe { std::mem::zeroed() };
    attrs.Length = size_of::<LSA_OBJECT_ATTRIBUTES>() as u32;
    let mut policy: LSA_HANDLE = 0;
    // SAFETY: a null system name means this machine; `attrs` and `policy`
    // are valid for the call, which writes the handle only.
    let status = unsafe {
        LsaOpenPolicy(
            ptr::null(),
            &attrs,
            (POLICY_CREATE_ACCOUNT | POLICY_LOOKUP_NAMES) as u32,
            &mut policy,
        )
    };
    if status != 0 {
        return Err(lsa_error(status));
    }
    let mut units: Vec<u16> = right.encode_utf16().collect();
    let bytes =
        u16::try_from(units.len() * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let right = LSA_UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_mut_ptr(),
    };
    // SAFETY: `policy` is open; `sid` holds the SID LookupAccountNameW wrote;
    // `right` points into `units`, which outlives the call, with its length
    // in bytes. One right.
    let status = unsafe { LsaAddAccountRights(policy, sid.as_mut_ptr().cast(), &right, 1) };
    // SAFETY: `policy` is the handle LsaOpenPolicy gave, closed once.
    unsafe { LsaClose(policy) };
    if status != 0 {
        return Err(lsa_error(status));
    }
    Ok(())
}

/// The SID of `account` (a name such as `MACHINE\\user`), as
/// `LookupAccountNameW` gives it.
fn lookup_sid(account: &str) -> io::Result<Vec<u8>> {
    use windows_sys::Win32::Security::{LookupAccountNameW, SID_NAME_USE};

    let name: Vec<u16> = account.encode_utf16().chain([0]).collect();
    // Two calls: the first says how large the SID and the domain name are.
    let (mut sid_len, mut domain_len, mut kind): (u32, u32, SID_NAME_USE) = (0, 0, 0);
    // SAFETY: `name` is NUL-terminated; the null buffers come with zero
    // lengths, so the call only writes the sizes it needs into our counters.
    unsafe {
        LookupAccountNameW(
            ptr::null(),
            name.as_ptr(),
            ptr::null_mut(),
            &mut sid_len,
            ptr::null_mut(),
            &mut domain_len,
            &mut kind,
        )
    };
    if sid_len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut sid = vec![0u8; sid_len as usize];
    let mut domain = vec![0u16; domain_len.max(1) as usize];
    // SAFETY: both buffers are as large as the counters say, which the call
    // reads and does not exceed.
    let ok = unsafe {
        LookupAccountNameW(
            ptr::null(),
            name.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sid_len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sid)
}

/// The text at `text`, up to its NUL.
///
/// # Safety
///
/// `text` must point to a NUL-terminated UTF-16 string.
unsafe fn wide_text(text: *const u16) -> String {
    let mut len = 0;
    // SAFETY: the caller's string ends with a NUL, which stops the count.
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` units, all inside the string.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

/// The SID at `sid` as text (`S-1-5-21-...`).
///
/// # Safety
///
/// `sid` must point to a valid SID.
unsafe fn sid_text(sid: *mut c_void) -> io::Result<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: the caller's SID is valid; `text` is written once, on success.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call wrote a NUL-terminated string.
    let out = unsafe { wide_text(text) };
    // SAFETY: the string is ours to free, with LocalFree, once.
    unsafe { LocalFree(text.cast()) };
    Ok(out)
}

/// The SID of `account` (a name such as `MACHINE\\user`) as text
/// (`S-1-5-21-...`).
pub(super) fn account_sid(account: &str) -> io::Result<String> {
    let mut sid = lookup_sid(account)?;
    // SAFETY: `sid` holds the SID LookupAccountNameW wrote.
    unsafe { sid_text(sid.as_mut_ptr().cast()) }
}

/// The SID of the user this process runs as, as text (`S-1-5-21-...`).
pub(super) fn current_user_sid() -> io::Result<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo-handle of this process needs no closing; `token`
    // is written once, on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // A TOKEN_USER and the SID it points to, which is at most 68 bytes;
    // 8-byte aligned, as its pointer needs.
    let mut buf = [0u64; 32];
    let mut len = 0u32;
    // SAFETY: `token` is open for query; `buf` is as large as the size
    // passed, which the call does not exceed.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            &mut len,
        )
    };
    let err = io::Error::last_os_error();
    // SAFETY: `token` is the handle OpenProcessToken gave, closed once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(err);
    }
    // SAFETY: the call wrote a TOKEN_USER at the start of `buf`, whose SID
    // lies in `buf` too.
    unsafe { sid_text((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// An open handle of the service manager, closed when dropped.
struct ScHandle(*mut c_void);

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: the handle the service manager gave, closed once.
        unsafe { windows_sys::Win32::System::Services::CloseServiceHandle(self.0) };
    }
}

/// What the user of a service may do with it: read its settings and its
/// state, start it and stop it. In SDDL: `CC` query config, `LC` query
/// status, `SW` list dependents (PowerShell's `Stop-Service` does), `RP`
/// start, `WP` stop, `LO` interrogate, `RC` read its security descriptor.
const SERVICE_USER_RIGHTS: &str = "CCLCSWRPWPLORC";

/// Adds to the security descriptor of the service `name` an entry that
/// lets the user with the SID `sid` (as text) start, stop and query it
/// ([`SERVICE_USER_RIGHTS`]). What Windows set there stays. Needs an admin.
pub(super) fn let_control_service(name: &str, sid: &str) -> io::Result<()> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows_sys::Win32::Storage::FileSystem::{READ_CONTROL, WRITE_DAC};
    use windows_sys::Win32::System::Services::{
        OpenSCManagerW, OpenServiceW, QueryServiceObjectSecurity, SetServiceObjectSecurity,
        SC_MANAGER_CONNECT,
    };
    /// `ERROR_INSUFFICIENT_BUFFER`: the call said how much it needs.
    const TOO_SMALL: i32 = 122;

    // The SID goes into a descriptor's text: nothing but a SID may.
    let is_sid = sid.strip_prefix("S-1-").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-')
    });
    if !is_sid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{sid:?} is not a SID"),
        ));
    }
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: null names mean this machine's active database.
    let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
    if scm.is_null() {
        return Err(io::Error::last_os_error());
    }
    let scm = ScHandle(scm);
    // SAFETY: `scm` is open; `wide` is NUL-terminated.
    let service = unsafe { OpenServiceW(scm.0, wide.as_ptr(), READ_CONTROL | WRITE_DAC) };
    if service.is_null() {
        return Err(io::Error::last_os_error());
    }
    let service = ScHandle(service);

    // Who may do what (the DACL), as Windows made it. 8-byte aligned.
    let mut buf = vec![0u64; 128];
    loop {
        let mut needed = 0u32;
        // SAFETY: `service` is open to read its descriptor; `buf` is as
        // large as the size passed.
        let ok = unsafe {
            QueryServiceObjectSecurity(
                service.0,
                DACL_SECURITY_INFORMATION,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };
        if ok != 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(TOO_SMALL) || needed as usize <= buf.len() * 8 {
            return Err(err);
        }
        buf.resize((needed as usize).div_ceil(8), 0);
    }
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `buf` holds the descriptor the call above wrote; `text` is
    // written once, on success.
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            buf.as_mut_ptr().cast(),
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call wrote a NUL-terminated string.
    let mut sddl = unsafe { wide_text(text) };
    // SAFETY: the string is ours to free, with LocalFree, once.
    unsafe { LocalFree(text.cast()) };
    if !sddl.starts_with("D:") {
        return Err(io::Error::other(format!(
            "the service's security descriptor is {sddl:?}, not a list of who may do what"
        )));
    }
    // Asked for the DACL alone, the text is nothing but its entries: one
    // more goes at the end.
    sddl.push_str(&format!("(A;;{SERVICE_USER_RIGHTS};;;{sid})"));
    let sddl: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor: *mut c_void = ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated; `descriptor` is written once, on
    // success.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `service` is open to write its DACL; `descriptor` is the one
    // the call above made.
    let ok = unsafe { SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, descriptor) };
    let err = io::Error::last_os_error();
    // SAFETY: the descriptor is ours to free, with LocalFree, once.
    unsafe { LocalFree(descriptor) };
    if ok == 0 {
        return Err(err);
    }
    Ok(())
}

/// Whether this process's token is elevated (`TokenElevation`).
pub(super) fn token_is_elevated() -> io::Result<bool> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the pseudo-handle of this process needs no closing; `token`
    // is written once, on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0u32;
    // SAFETY: `token` is open for query; `elevation` is a TOKEN_ELEVATION,
    // and its size is what the call may write.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    let err = io::Error::last_os_error();
    // SAFETY: `token` is the handle OpenProcessToken gave, closed once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(err);
    }
    Ok(elevation.TokenIsElevated != 0)
}

/// Runs `program` with the command line `params` through
/// `ShellExecuteExW` with the verb `runas`: Windows asks the user for an
/// admin's rights first. A console window only when `show`; waits for it and returns its exit
/// code. A refused prompt is `ERROR_CANCELLED`.
pub(super) fn run_as_admin(program: &std::path::Path, params: &str, show: bool) -> io::Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::GetExitCodeProcess;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    let verb: Vec<u16> = "runas".encode_utf16().chain([0]).collect();
    let file: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let params: Vec<u16> = params.encode_utf16().chain([0]).collect();
    // SAFETY: an all-zero SHELLEXECUTEINFOW is a valid empty request; the
    // fields that matter are set below.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    // SW_SHOWNORMAL when it has to ask something, else SW_HIDE: it writes
    // to a file, not to a window.
    info.nShow = if show { 1 } else { 0 };
    // SAFETY: `info` is filled in as the call expects, and the strings it
    // points to outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.hProcess.is_null() {
        return Err(io::Error::other("Windows started no process"));
    }
    // SAFETY: `hProcess` is the started process's handle, ours to wait on.
    unsafe { WaitForSingleObject(info.hProcess, INFINITE) };
    let mut code = 0u32;
    // SAFETY: the process has ended; `code` is written once.
    let ok = unsafe { GetExitCodeProcess(info.hProcess, &mut code) };
    let err = io::Error::last_os_error();
    // SAFETY: the handle ShellExecuteExW gave, closed once.
    unsafe { CloseHandle(info.hProcess) };
    if ok == 0 {
        return Err(err);
    }
    Ok(code)
}

/// The names of every Win32 service, through `EnumServicesStatusExW`.
pub(super) fn list_services() -> io::Result<Vec<String>> {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, ENUM_SERVICE_STATUS_PROCESSW,
        SC_ENUM_PROCESS_INFO, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_STATE_ALL,
        SERVICE_WIN32,
    };
    /// `ERROR_MORE_DATA`: another call gives the rest.
    const MORE_DATA: i32 = 234;
    // SAFETY: null names mean this machine's active database.
    let scm = unsafe {
        OpenSCManagerW(
            ptr::null(),
            ptr::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        )
    };
    if scm.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut names = Vec::new();
    let mut resume = 0u32;
    // 8-byte aligned, as the entries' pointers need.
    let mut buf = vec![0u64; 8192];
    let result = loop {
        let (mut needed, mut count) = (0u32, 0u32);
        // SAFETY: `buf` is as large as the size passed; the counters and
        // the resume handle are written by the call.
        let ok = unsafe {
            EnumServicesStatusExW(
                scm,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
                &mut count,
                &mut resume,
                ptr::null(),
            )
        };
        let err = io::Error::last_os_error();
        if ok == 0 && err.raw_os_error() != Some(MORE_DATA) {
            break Err(err);
        }
        let entries = buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>();
        for i in 0..count as usize {
            // SAFETY: the call wrote `count` entries at the start of `buf`,
            // and each name is a NUL-terminated string inside it.
            let name = unsafe { (*entries.add(i)).lpServiceName };
            let mut len = 0;
            // SAFETY: as above: NUL-terminated.
            while unsafe { *name.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: `len` units, all inside the string.
            names.push(String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(name, len)
            }));
        }
        if ok != 0 {
            break Ok(names);
        }
        if count == 0 {
            // Not even one fits: make room for what it asked.
            buf.resize((needed as usize).div_ceil(8) + 1, 0);
        }
    };
    // SAFETY: the handle OpenSCManagerW gave, closed once.
    unsafe { CloseServiceHandle(scm) };
    result
}

/// Whether `password` is the password of the local account `user`,
/// through `LogonUserW` with a network logon, which needs no right the
/// account may lack. The token it makes is closed at once.
pub(super) fn check_password(user: &str, password: &str) -> io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        LogonUserW, LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT,
    };
    let user: Vec<u16> = user.encode_utf16().chain([0]).collect();
    let dot: Vec<u16> = ".".encode_utf16().chain([0]).collect();
    let mut password: Vec<u16> = password.encode_utf16().chain([0]).collect();
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the strings are NUL-terminated; `token` is written once.
    let ok = unsafe {
        LogonUserW(
            user.as_ptr(),
            dot.as_ptr(),
            password.as_ptr(),
            LOGON32_LOGON_NETWORK,
            LOGON32_PROVIDER_DEFAULT,
            &mut token,
        )
    };
    let err = io::Error::last_os_error();
    password.fill(0);
    if ok == 0 {
        return Err(err);
    }
    // SAFETY: the token LogonUserW made, closed once.
    unsafe { CloseHandle(token) };
    Ok(())
}

/// Runs `f` on this thread as the local account `user`, signed in with
/// `password` as at the keyboard (`LogonUserW`, then
/// `ImpersonateLoggedOnUser`). For the tests.
pub(super) fn as_user<T>(user: &str, password: &str, f: impl FnOnce() -> T) -> io::Result<T> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        ImpersonateLoggedOnUser, LogonUserW, RevertToSelf, LOGON32_LOGON_INTERACTIVE,
        LOGON32_PROVIDER_DEFAULT,
    };
    /// Back to the test's own account when dropped, also on a panic.
    struct Revert(HANDLE);
    impl Drop for Revert {
        fn drop(&mut self) {
            // SAFETY: takes nothing; ends this thread's impersonation.
            let reverted = unsafe { RevertToSelf() };
            // SAFETY: the token LogonUserW made, closed once.
            unsafe { CloseHandle(self.0) };
            // Going on as the other account would make every later check lie.
            assert!(reverted != 0, "could not stop acting as another user");
        }
    }
    let user: Vec<u16> = user.encode_utf16().chain([0]).collect();
    let dot: Vec<u16> = ".".encode_utf16().chain([0]).collect();
    let password: Vec<u16> = password.encode_utf16().chain([0]).collect();
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the strings are NUL-terminated; `token` is written once.
    let ok = unsafe {
        LogonUserW(
            user.as_ptr(),
            dot.as_ptr(),
            password.as_ptr(),
            LOGON32_LOGON_INTERACTIVE,
            LOGON32_PROVIDER_DEFAULT,
            &mut token,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `token` is the open token LogonUserW made.
    if unsafe { ImpersonateLoggedOnUser(token) } == 0 {
        let err = io::Error::last_os_error();
        // SAFETY: the token LogonUserW made, closed once.
        unsafe { CloseHandle(token) };
        return Err(err);
    }
    let _revert = Revert(token);
    Ok(f())
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_LINK_INFORMATION, FILE_RENAME_INFORMATION, FILE_STANDARD_INFORMATION,
    };

    use super::*;

    #[test]
    fn standard_info_has_the_layout_of_the_sdk_struct() {
        assert_eq!(
            size_of::<StandardInfo>(),
            size_of::<FILE_STANDARD_INFORMATION>()
        );
        assert_eq!(
            offset_of!(StandardInfo, end_of_file),
            offset_of!(FILE_STANDARD_INFORMATION, EndOfFile)
        );
        assert_eq!(
            offset_of!(StandardInfo, number_of_links),
            offset_of!(FILE_STANDARD_INFORMATION, NumberOfLinks)
        );
        assert_eq!(
            offset_of!(StandardInfo, delete_pending),
            offset_of!(FILE_STANDARD_INFORMATION, DeletePending)
        );
        assert_eq!(
            offset_of!(StandardInfo, directory),
            offset_of!(FILE_STANDARD_INFORMATION, Directory)
        );
    }

    #[test]
    fn rename_and_link_information_have_one_layout() {
        assert_eq!(
            size_of::<FILE_RENAME_INFORMATION>(),
            size_of::<FILE_LINK_INFORMATION>()
        );
        assert_eq!(
            offset_of!(FILE_RENAME_INFORMATION, RootDirectory),
            offset_of!(FILE_LINK_INFORMATION, RootDirectory)
        );
        assert_eq!(
            offset_of!(FILE_RENAME_INFORMATION, FileNameLength),
            offset_of!(FILE_LINK_INFORMATION, FileNameLength)
        );
        assert_eq!(
            offset_of!(FILE_RENAME_INFORMATION, FileName),
            offset_of!(FILE_LINK_INFORMATION, FileName)
        );
        // 64-bit: flags, padding, the handle at 8, the length at 16, the
        // name at 20; 24 bytes in all.
        assert_eq!(offset_of!(FILE_RENAME_INFORMATION, RootDirectory), 8);
        assert_eq!(offset_of!(FILE_RENAME_INFORMATION, FileName), 20);
        assert_eq!(size_of::<FILE_RENAME_INFORMATION>(), 24);
    }

    #[test]
    fn a_name_info_buffer_holds_flags_root_length_and_name() {
        use std::os::windows::io::AsHandle;
        // Any open handle will do; the buffer only records its value.
        let h = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let name: Vec<u16> = "ab".encode_utf16().collect();
        let (words, len) = name_info(0x43, h.as_handle(), &name).unwrap();
        assert_eq!(len, 24);
        let bytes = bytes_of(&words, usize::MAX);
        assert_eq!(&bytes[0..4], &0x43u32.to_ne_bytes());
        assert_eq!(&bytes[8..16], &(h.as_raw_handle() as usize).to_ne_bytes());
        assert_eq!(&bytes[16..20], &4u32.to_ne_bytes());
        assert_eq!(&bytes[20..24], &[b'a', 0, b'b', 0]);
        // A longer name makes the buffer longer than the struct.
        let long = vec![u16::from(b'x'); 10];
        assert_eq!(name_info(0, h.as_handle(), &long).unwrap().1, 40);
    }

    #[test]
    fn a_component_is_one_name_a_unicode_string_holds() {
        let ok: Vec<u16> = "a".encode_utf16().collect();
        assert_eq!(component(&ok).unwrap().Length, 2);
        let longest = vec![u16::from(b'x'); MAX_NAME_UNITS];
        assert_eq!(component(&longest).unwrap().Length, 65534);
        for bad in [
            vec![],
            vec![u16::from(b'x'); MAX_NAME_UNITS + 1],
            "a\\b".encode_utf16().collect(),
        ] {
            assert_eq!(
                component(&bad).err().map(|e| e.kind()),
                Some(io::ErrorKind::InvalidInput)
            );
        }
    }

    #[test]
    fn statuses_become_win32_codes() {
        use windows_sys::Win32::Foundation::*;
        let cases = [
            (STATUS_DELETE_PENDING, ERROR_DELETE_PENDING),
            (STATUS_FILE_IS_A_DIRECTORY, ERROR_DIRECTORY_NOT_SUPPORTED),
            (STATUS_OBJECT_NAME_NOT_FOUND, ERROR_FILE_NOT_FOUND),
            (STATUS_OBJECT_PATH_NOT_FOUND, ERROR_PATH_NOT_FOUND),
            (STATUS_OBJECT_NAME_COLLISION, ERROR_ALREADY_EXISTS),
            (STATUS_SHARING_VIOLATION, ERROR_SHARING_VIOLATION),
            (STATUS_DIRECTORY_NOT_EMPTY, ERROR_DIR_NOT_EMPTY),
            (STATUS_NOT_A_DIRECTORY, ERROR_DIRECTORY),
            (STATUS_NOT_SAME_DEVICE, ERROR_NOT_SAME_DEVICE),
            (STATUS_STOPPED_ON_SYMLINK, ERROR_STOPPED_ON_SYMLINK),
            (STATUS_PRIVILEGE_NOT_HELD, ERROR_PRIVILEGE_NOT_HELD),
        ];
        for (status, code) in cases {
            assert_eq!(
                status_error(status).raw_os_error(),
                Some(code as i32),
                "{status:#x}"
            );
        }
    }
}
