use std::ffi::{CStr, CString};
use std::fmt::Display;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

pub fn context(error: io::Error, what: impl Display) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

pub fn cstring(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "contains a NUL byte"))
}

pub fn path(path: &Path) -> io::Result<CString> {
    cstring(path.as_os_str().as_bytes())
}

pub fn mount(source: Option<&Path>, target: &Path, file_system: Option<&str>, flags: libc::c_ulong, data: Option<&str>) -> io::Result<()> {
    let source = source.map(path).transpose()?;
    let target_c = path(target)?;
    let file_system = file_system.map(|name| cstring(name.as_bytes())).transpose()?;
    let data = data.map(|data| cstring(data.as_bytes())).transpose()?;
    let pointer = |value: &Option<CString>| value.as_ref().map_or(std::ptr::null(), |value| value.as_ptr());
    let result = unsafe {
        libc::mount(pointer(&source), target_c.as_ptr(), pointer(&file_system), flags, pointer(&data).cast())
    };
    check(result).map(drop).map_err(|error| context(error, format!("mount on {}", target.display())))
}

pub fn openat(directory: RawFd, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<OwnedFd> {
    let fd = check(unsafe { libc::openat(directory, name.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub fn open_directory(directory: RawFd, name: &CStr) -> io::Result<OwnedFd> {
    openat(directory, name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW, 0)
}

pub fn lstatat(directory: RawFd, name: &CStr) -> io::Result<libc::stat> {
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe { libc::fstatat(directory, name.as_ptr(), &mut status, libc::AT_SYMLINK_NOFOLLOW) })?;
    Ok(status)
}

pub fn fstat(fd: &OwnedFd) -> io::Result<libc::stat> {
    let mut status: libc::stat = unsafe { std::mem::zeroed() };
    check(unsafe { libc::fstat(fd.as_raw_fd(), &mut status) })?;
    Ok(status)
}

pub fn is_directory(status: &libc::stat) -> bool {
    status.st_mode & libc::S_IFMT == libc::S_IFDIR
}

pub fn is_regular(status: &libc::stat) -> bool {
    status.st_mode & libc::S_IFMT == libc::S_IFREG
}

pub fn unlinkat(directory: RawFd, name: &CStr, flags: libc::c_int) -> io::Result<()> {
    check(unsafe { libc::unlinkat(directory, name.as_ptr(), flags) }).map(drop)
}

pub fn entries(directory: &OwnedFd) -> io::Result<Vec<CString>> {
    let copy = check(unsafe { libc::fcntl(directory.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) })?;
    let stream = unsafe { libc::fdopendir(copy) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        unsafe { libc::close(copy) };
        return Err(error);
    }
    unsafe { libc::rewinddir(stream) };
    let mut names = Vec::new();
    let result = loop {
        unsafe { *libc::__errno_location() = 0 };
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            let error = io::Error::last_os_error();
            break if error.raw_os_error() == Some(0) { Ok(()) } else { Err(error) };
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            names.push(name.to_owned());
        }
    };
    unsafe { libc::closedir(stream) };
    result.map(|()| names)
}

pub fn write_all(fd: &OwnedFd, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let written = unsafe { libc::write(fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
        if written < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
            continue;
        }
        bytes = &bytes[written as usize..];
    }
    Ok(())
}

pub fn read_to_end(fd: &OwnedFd, limit: usize) -> io::Result<Vec<u8>> {
    let mut contents = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
        if read < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
            continue;
        }
        if read == 0 {
            return Ok(contents);
        }
        contents.extend_from_slice(&buffer[..read as usize]);
        if contents.len() > limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("larger than {limit} bytes")));
        }
    }
}

pub fn fsync(fd: &OwnedFd) -> io::Result<()> {
    check(unsafe { libc::fsync(fd.as_raw_fd()) }).map(drop)
}

pub fn exit(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}
