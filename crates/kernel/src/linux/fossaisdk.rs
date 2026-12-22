//! The FossAi SDK gateway for Linux programs (21.12.2026): `/dev/fossai-sdk`.
//!
//! A program of the Linux layer (CoreCLR `dotnet`, Java, Node.js) enters the
//! kernel through the Linux system call table and cannot make a native FossAi
//! call (`user_abi::SYS_*`). The SDKs need a few of them: `FossAi.Sdk` for C#
//! on the real .NET calls `libfossai.so` (`libc/linux/libfossai.c`) through
//! P/Invoke, and the library asks this node.
//!
//! | request                         | argument                     | answer      |
//! |---------------------------------|------------------------------|-------------|
//! | `FOSSAI_SDK_CALL` (`S`, 1)      | `SdkCall` in/out (`result`)  | 0 / `EPERM` |
//! | `FOSSAI_SDK_VERSION` (`S`, 2)   | —                            | the version |
//!
//! The gate is narrow on purpose: only the calls of
//! `user::syscall::sdk_gateway` pass (a desktop card, a line about the
//! system, the clipboard; since version 2 the program's own windows -
//! `Avalonia.FossAi`) - the ones `FossAi.Sdk` makes. Their pointers are
//! addresses of the calling program, checked against its tables by the very
//! code of the native call. Every other number is `EPERM`, the answer of
//! `FossAi.Native.Syscall` for a call the gate does not let through.

use alloc::sync::Arc;
use core::any::Any;

use super::e;
use super::ipc::{get, put};
use crate::user::files::Object;

/// The node.
pub const PATH: &str = "/dev/fossai-sdk";

/// Version of the gate (`FOSSAI_SDK_VERSION`): grows with new calls.
const VERSION: i64 = 2;

const CALL: usize = 1;
const QUERY_VERSION: usize = 2;

/// `FOSSAI_SDK_CALL`: the native call and its answer.
#[repr(C)]
#[derive(Clone, Copy)]
struct SdkCall {
    number: u64,
    args: [u64; 3],
    result: i64,
}

struct Device;

impl Object for Device {
    fn read(&self, _buf: &mut [u8]) -> Result<usize, i64> {
        Ok(0)
    }

    fn write(&self, _data: &[u8]) -> Result<usize, i64> {
        Err(-e::EINVAL)
    }

    fn readiness(&self) -> (bool, bool, bool) {
        (true, false, false)
    }

    fn mode(&self) -> u32 {
        0o020_000 // S_IFCHR
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Is `linux` the node (for `stat`/`access`).
#[must_use]
pub fn exists(linux: &str) -> bool {
    linux == PATH
}

/// Open the node; `None` — not this path.
pub fn open(linux: &str, flags: usize) -> Option<i64> {
    const O_CLOEXEC: usize = 0o2_000_000;
    if linux != PATH {
        return None;
    }
    let object: Arc<dyn Object> = Arc::new(Device);
    Some(match crate::user::with_current(|program| {
        let fd = program.files.install_object(object, false)?;
        program.files.set_cloexec(fd, flags & O_CLOEXEC != 0);
        Ok(fd)
    }) {
        Some(Ok(fd)) => fd as i64,
        Some(Err(err)) => super::file_errno(err),
        None => -e::ESRCH,
    })
}

/// ioctl on a descriptor; `None` — not ours.
pub fn ioctl(fd: usize, request: usize, arg: usize) -> Option<i64> {
    let (object, _) = crate::user::with_current(|program| program.files.object(fd)).flatten()?;
    object.as_any().downcast_ref::<Device>()?;
    if (request >> 8) & 0xff != usize::from(b'S') {
        return Some(-e::ENOTTY);
    }
    Some(match request & 0xff {
        CALL => {
            let Ok(mut call) = get::<SdkCall>(arg) else { return Some(-e::EFAULT) };
            let [a0, a1, a2] = call.args.map(|value| value as usize);
            match crate::user::syscall::sdk_gateway(call.number as usize, a0, a1, a2) {
                Some(result) => {
                    call.result = result;
                    if put(arg, call).is_err() { -e::EFAULT } else { 0 }
                }
                None => -e::EPERM,
            }
        }
        QUERY_VERSION => VERSION,
        _ => -e::ENOTTY,
    })
}
