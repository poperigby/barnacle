use std::{
    ffi::{CString, c_void},
    io::{self, Read, Seek, SeekFrom},
};

use libc::{SEEK_CUR, SEEK_END, SEEK_SET};

use crate::{
    State,
    libarchive::{self, ARCHIVE_FATAL, archive_set_error},
};

/// The read callback is invoked whenever the library requires raw bytes from
/// the archive. It should read data into a buffer, set the `const void **buffer` argument
/// to point to the available data, and return a count of the number of bytes available.
///
/// The library will invoke the read callback again only after it has consumed this data.
/// The library imposes no constraints on the size of the data blocks returned.
///
/// On end-of-file, the read callback should return zero. On error, the read callback should
/// invoke `archive_set_error()` to register an error code and message and return -1.
///
/// # Invariants
///
/// * Only called by libarchive, synchronously, from within an `archive_read_*` call on the
///   handle this callback was registered with, i.e. while `&mut Archive` (or `Archive::open`/`Drop`) is on the stack.
/// * `state` points to the `State<R>` boxed in `Archive::open`, which is freed only after
///   `archive_read_free` returns, so it's valid and not otherwise borrowed for the duration of the call.
/// * `error` strings are copied by value into the internal `archive` struct, so they can be
///   referred to after this callback exits.
pub extern "C" fn read<R: Read + Seek>(
    archive: *mut libarchive::archive,
    state: *mut c_void,
    buffer: *mut *const c_void,
) -> isize {
    // SAFETY: `state` will be a valid `State` struct per the callback invariants
    let state = unsafe { &mut *state.cast::<State<R>>() };

    loop {
        match state.source.read(&mut state.buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                continue;
            }
            Err(e) => {
                let error_code = e.raw_os_error().unwrap_or(-1);
                let error =
                    CString::new(e.to_string()).expect("an error string will not have NUL bytes");

                // SAFETY: `archive` and `error` are valid per the callback invariants
                unsafe {
                    archive_set_error(archive, error_code, c"%s".as_ptr(), error.as_ptr());
                };

                return -1;
            }
            Ok(n) if n > state.buffer.len() => {
                // We hit an incorrect `Read` implementation >:(
                // https://doc.rust-lang.org/src/alloc/io/read.rs.html#115

                let error = CString::new(
                    "The amount of bytes read was greater than the size of the buffer.\n
                    This indicates an incorrect implementation of Read.",
                )
                .expect("the string contains no NUL bytes");

                // SAFETY: `archive` and `error` are valid per the callback invariants
                unsafe {
                    archive_set_error(archive, -1, error.as_ptr());
                };

                return -1;
            }
            Ok(0) => return 0,
            Ok(n) => {
                unsafe { *buffer = state.buffer.as_mut_ptr().cast() };

                return n
                    .try_into()
                    // https://doc.rust-lang.org/std/slice/fn.from_raw_parts.html#safety
                    .expect("Rust guarantees slices can be no larger than isize::MAX");
            }
        };
    }
}

/// # Invariants
///
/// * Only called by libarchive, synchronously, from within an `archive_read_*` call on the
///   handle this callback was registered with, i.e. while `&mut Archive` (or `Archive::open`/`Drop`) is on the stack.
/// * `state` points to the `State<R>` boxed in `Archive::open`, which is freed only after
///   `archive_read_free` returns, so it's valid and not otherwise borrowed for the duration of the call.
/// * `error` strings are copied by value into the internal `archive` struct, so they can be
///   referred to after this callback exits.
pub extern "C" fn seek<R: Read + Seek>(
    archive: *mut libarchive::archive,
    state: *mut c_void,
    offset: i64,
    whence: i32,
) -> i64 {
    // SAFETY: `state` will be a valid `State` struct per the callback invariants
    let state = unsafe { &mut *state.cast::<State<R>>() };

    let whence = match whence {
        SEEK_SET => {
            let Ok(start) = offset.try_into() else {
                let error = CString::new(
                    "A negative offset was passed. We can't seek to before the archive starts.",
                )
                .expect("the string contains no NUL bytes");

                // SAFETY: `archive` and `error` are valid per the callback invariants
                unsafe {
                    archive_set_error(archive, -1, error.as_ptr());
                };

                return ARCHIVE_FATAL.into();
            };

            SeekFrom::Start(start)
        }
        SEEK_CUR => SeekFrom::Current(offset),
        SEEK_END => SeekFrom::End(offset),
        invalid => {
            let error = CString::new(format!("An invalid whence value of {invalid} was passed."))
                .expect("the string contains no NUL bytes");

            // SAFETY: `archive` and `error` are valid per the callback invariants
            unsafe {
                archive_set_error(archive, -1, error.as_ptr());
            };

            return ARCHIVE_FATAL.into();
        }
    };

    match state.source.seek(whence) {
        Ok(new_position) => {
            let Ok(n) = new_position.try_into() else {
                let error = CString::new(
                    "Congratulations, you produced a source that's over 9.2 exabytes.\n
                    You must be from the future, or you did something dumb.",
                )
                .expect("the string contains no NUL bytes");

                // SAFETY: `archive` and `error` are valid per the callback invariants
                unsafe {
                    archive_set_error(archive, -1, error.as_ptr());
                };

                return ARCHIVE_FATAL.into();
            };

            n
        }
        Err(e) => {
            let error =
                CString::new(e.to_string()).expect("an error string won't contain NUL bytes");

            // SAFETY: `archive` and `error` are valid per the callback invariants
            unsafe {
                archive_set_error(archive, -1, c"%s".as_ptr(), error.as_ptr());
            };

            ARCHIVE_FATAL.into()
        }
    }
}
