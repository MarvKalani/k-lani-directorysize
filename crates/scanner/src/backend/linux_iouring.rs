use crate::backend::linux_posix::{
    is_root_pseudo_child, open_dir_fd, push_statx_entry, statx_root, DIRENT_BUF_SIZE, STATX_FLAGS,
    STATX_MASK,
};
use crate::backend::{is_linux_pseudo_fs, DirBatch, FsBackend, RootMeta, WorkerScanner};
use std::mem::{size_of, MaybeUninit};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

// Linux UAPI Konstanten (verifiziert gegen /usr/include/linux/io_uring.h)
const IORING_OP_STATX: u8 = 21;
const IORING_OFF_SQ_RING: libc::off_t = 0;
const IORING_OFF_CQ_RING: libc::off_t = 0x800_0000;
const IORING_OFF_SQES: libc::off_t = 0x1000_0000;
const IORING_ENTER_GETEVENTS: u32 = 1 << 0;
const IORING_FEAT_SINGLE_MMAP: u32 = 1 << 0;

const RING_ENTRIES: u32 = 128;
const BATCH_MAX: usize = 64;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct IoSqringOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    flags: u32,
    dropped: u32,
    array: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct IoCqringOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    overflow: u32,
    cqes: u32,
    flags: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct IoUringParams {
    sq_entries: u32,
    cq_entries: u32,
    flags: u32,
    sq_thread_cpu: u32,
    sq_thread_idle: u32,
    features: u32,
    wq_fd: u32,
    resv: [u32; 3],
    sq_off: IoSqringOffsets,
    cq_off: IoCqringOffsets,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct IoUringSqe {
    opcode: u8,
    flags: u8,
    ioprio: u16,
    fd: i32,
    off: u64,
    addr: u64,
    len: u32,
    op_flags: u32,
    user_data: u64,
    buf_index: u16,
    personality: u16,
    splice_fd_in: i32,
    addr3: u64,
    pad2: u64,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct IoUringCqe {
    user_data: u64,
    res: i32,
    flags: u32,
}

const _: () = assert!(size_of::<IoUringSqe>() == 64);
const _: () = assert!(size_of::<IoUringCqe>() == 16);
const _: () = assert!(size_of::<IoUringParams>() == 120);

/// Prüft zur Laufzeit, ob `io_uring_setup` auf diesem Kernel & in dieser Sandbox erlaubt ist.
pub fn probe_io_uring() -> bool {
    let mut params = IoUringParams::default();
    let fd = unsafe {
        libc::syscall(
            libc::SYS_io_uring_setup,
            8u32 as libc::c_uint,
            &mut params as *mut IoUringParams,
        )
    };
    if fd >= 0 {
        unsafe {
            libc::close(fd as libc::c_int);
        }
        true
    } else {
        false
    }
}

/// Minimaler, Zero-Crate Linux `io_uring`-Ring ausschließlich für gebatchtes `IORING_OP_STATX`.
struct RawStatxRing {
    fd: libc::c_int,
    sq_ptr: *mut u8,
    sq_mmap_len: usize,
    cq_ptr: *mut u8,
    cq_mmap_len: usize,
    single_mmap: bool,
    sqes_ptr: *mut IoUringSqe,
    sqes_mmap_len: usize,
    sq_tail_ptr: *const AtomicU32,
    sq_mask: u32,
    sq_array: *mut u32,
    cq_head_ptr: *const AtomicU32,
    cq_tail_ptr: *const AtomicU32,
    cq_mask: u32,
    cqes: *const IoUringCqe,
}

// Sicherheit: Jeder Worker-Thread besitzt seinen eigenen Ring exklusiv; RawStatxRing wird nie geteilt.
unsafe impl Send for RawStatxRing {}

impl RawStatxRing {
    fn new(entries: u32) -> Result<Self, i32> {
        let mut params = IoUringParams::default();
        let fd = unsafe {
            libc::syscall(
                libc::SYS_io_uring_setup,
                entries as libc::c_uint,
                &mut params as *mut IoUringParams,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(1));
        }
        let fd = fd as libc::c_int;

        let mut sring_sz =
            params.sq_off.array as usize + (params.sq_entries as usize) * size_of::<u32>();
        let mut cring_sz =
            params.cq_off.cqes as usize + (params.cq_entries as usize) * size_of::<IoUringCqe>();
        let single_mmap = (params.features & IORING_FEAT_SINGLE_MMAP) != 0;
        if single_mmap {
            if cring_sz > sring_sz {
                sring_sz = cring_sz;
            }
            cring_sz = sring_sz;
        }

        let sq_ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                sring_sz,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                IORING_OFF_SQ_RING,
            )
        };
        if sq_ptr == libc::MAP_FAILED {
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(1);
            unsafe { libc::close(fd) };
            return Err(err);
        }

        let cq_ptr = if single_mmap {
            sq_ptr
        } else {
            let p = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    cring_sz,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED | libc::MAP_POPULATE,
                    fd,
                    IORING_OFF_CQ_RING,
                )
            };
            if p == libc::MAP_FAILED {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(1);
                unsafe {
                    libc::munmap(sq_ptr, sring_sz);
                    libc::close(fd);
                }
                return Err(err);
            }
            p
        };

        let sqes_mmap_len = (params.sq_entries as usize) * size_of::<IoUringSqe>();
        let sqes_ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                sqes_mmap_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                IORING_OFF_SQES,
            )
        };
        if sqes_ptr == libc::MAP_FAILED {
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(1);
            unsafe {
                if !single_mmap {
                    libc::munmap(cq_ptr, cring_sz);
                }
                libc::munmap(sq_ptr, sring_sz);
                libc::close(fd);
            }
            return Err(err);
        }

        let sq_base = sq_ptr as *mut u8;
        let cq_base = cq_ptr as *mut u8;

        let sq_tail_ptr = unsafe { sq_base.add(params.sq_off.tail as usize) as *const AtomicU32 };
        let sq_mask = unsafe { *(sq_base.add(params.sq_off.ring_mask as usize) as *const u32) };
        let sq_array = unsafe { sq_base.add(params.sq_off.array as usize) as *mut u32 };

        let cq_head_ptr = unsafe { cq_base.add(params.cq_off.head as usize) as *const AtomicU32 };
        let cq_tail_ptr = unsafe { cq_base.add(params.cq_off.tail as usize) as *const AtomicU32 };
        let cq_mask = unsafe { *(cq_base.add(params.cq_off.ring_mask as usize) as *const u32) };
        let cqes = unsafe { cq_base.add(params.cq_off.cqes as usize) as *const IoUringCqe };

        Ok(Self {
            fd,
            sq_ptr: sq_base,
            sq_mmap_len: sring_sz,
            cq_ptr: cq_base,
            cq_mmap_len: cring_sz,
            single_mmap,
            sqes_ptr: sqes_ptr as *mut IoUringSqe,
            sqes_mmap_len,
            sq_tail_ptr,
            sq_mask,
            sq_array,
            cq_head_ptr,
            cq_tail_ptr,
            cq_mask,
            cqes,
        })
    }

    /// Führt bis zu `BATCH_MAX` `IORING_OP_STATX`-Aufrufe in einem einzigen `io_uring_enter`-Syscall aus.
    unsafe fn statx_batch(
        &mut self,
        dirfd: libc::c_int,
        name_ptrs: &[*const libc::c_char],
        statx_out: &mut [MaybeUninit<libc::statx>],
        results: &mut [i32],
    ) -> Result<(), i32> {
        let count = name_ptrs.len();
        if count == 0 {
            return Ok(());
        }
        debug_assert!(count <= BATCH_MAX);
        debug_assert!(statx_out.len() >= count);
        debug_assert!(results.len() >= count);

        let mut tail = (*self.sq_tail_ptr).load(Ordering::Relaxed);
        for i in 0..count {
            let slot = (tail & self.sq_mask) as usize;
            let sqe = self.sqes_ptr.add(slot);
            ptr::write(
                sqe,
                IoUringSqe {
                    opcode: IORING_OP_STATX,
                    flags: 0,
                    ioprio: 0,
                    fd: dirfd,
                    off: statx_out[i].as_mut_ptr() as u64,
                    addr: name_ptrs[i] as u64,
                    len: STATX_MASK,
                    op_flags: STATX_FLAGS as u32,
                    user_data: i as u64,
                    buf_index: 0,
                    personality: 0,
                    splice_fd_in: 0,
                    addr3: 0,
                    pad2: 0,
                },
            );
            *self.sq_array.add(slot) = slot as u32;
            tail = tail.wrapping_add(1);
        }
        (*self.sq_tail_ptr).store(tail, Ordering::Release);

        // Ein einziger Kernel-Eintritt submittiert alle `count` STATX-Ops und wartet auf alle `count` CQEs
        let mut to_submit = count as u32;
        let mut reaped = 0usize;

        while reaped < count {
            let need = (count - reaped) as u32;
            let rc = libc::syscall(
                libc::SYS_io_uring_enter,
                self.fd,
                to_submit,
                need,
                IORING_ENTER_GETEVENTS,
                ptr::null::<libc::sigset_t>(),
                0usize,
            );
            if rc < 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(1);
                if err == libc::EINTR {
                    continue;
                }
                return Err(err);
            }
            to_submit = to_submit.saturating_sub(rc as u32);

            let mut cq_head = (*self.cq_head_ptr).load(Ordering::Relaxed);
            let cq_tail = (*self.cq_tail_ptr).load(Ordering::Acquire);
            while cq_head != cq_tail {
                let cqe = &*self.cqes.add((cq_head & self.cq_mask) as usize);
                let idx = cqe.user_data as usize;
                if idx < count {
                    results[idx] = cqe.res;
                }
                cq_head = cq_head.wrapping_add(1);
                reaped += 1;
            }
            (*self.cq_head_ptr).store(cq_head, Ordering::Release);
        }

        Ok(())
    }
}

impl Drop for RawStatxRing {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.sqes_ptr as *mut libc::c_void, self.sqes_mmap_len);
            if !self.single_mmap {
                libc::munmap(self.cq_ptr as *mut libc::c_void, self.cq_mmap_len);
            }
            libc::munmap(self.sq_ptr as *mut libc::c_void, self.sq_mmap_len);
            libc::close(self.fd);
        }
    }
}

/// Linux `io_uring`-Backend: `getdents64` (128 KiB) + gebatchtes `IORING_OP_STATX` über direkte Syscalls.
/// Fällt pro Worker sauber auf synchrones `statx` zurück, falls ein Ring nicht angelegt werden kann.
pub struct LinuxIoUringBackend;

impl FsBackend for LinuxIoUringBackend {
    fn name(&self) -> &'static str {
        "linux-io-uring-statx"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        statx_root(path)
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(LinuxIoUringWorker {
            ring: RawStatxRing::new(RING_ENTRIES).ok(),
            dirent_buf: vec![0u8; DIRENT_BUF_SIZE],
            batch_spans: Vec::with_capacity(BATCH_MAX),
            batch_ptrs: Vec::with_capacity(BATCH_MAX),
            statx_out: vec![MaybeUninit::<libc::statx>::zeroed(); BATCH_MAX],
            results: vec![0i32; BATCH_MAX],
        })
    }
}

struct LinuxIoUringWorker {
    ring: Option<RawStatxRing>,
    dirent_buf: Vec<u8>,
    batch_spans: Vec<(usize, usize)>,
    batch_ptrs: Vec<*const libc::c_char>,
    statx_out: Vec<MaybeUninit<libc::statx>>,
    results: Vec<i32>,
}

// Sicherheit: `batch_ptrs` wird nach jedem `flush_batch` geleert und zeigt niemals über einen Call hinaus.
unsafe impl Send for LinuxIoUringWorker {}

impl LinuxIoUringWorker {
    fn flush_batch(
        &mut self,
        dir_path: &Path,
        dirfd: libc::c_int,
        root_dev: Option<u64>,
        out: &mut DirBatch,
    ) {
        use std::os::unix::ffi::OsStrExt;
        let count = self.batch_spans.len();
        if count == 0 {
            return;
        }

        let used_ring = if let Some(ring) = self.ring.as_mut() {
            unsafe {
                ring.statx_batch(
                    dirfd,
                    &self.batch_ptrs[..count],
                    &mut self.statx_out[..count],
                    &mut self.results[..count],
                )
                .is_ok()
            }
        } else {
            false
        };

        if used_ring {
            for i in 0..count {
                let (start, end) = self.batch_spans[i];
                let name = &self.dirent_buf[start..end];
                if self.results[i] == 0 {
                    let stx_ref = unsafe { self.statx_out[i].assume_init_ref() };
                    push_statx_entry(name, stx_ref, root_dev, out);
                } else {
                    let err = std::io::Error::from_raw_os_error(-self.results[i]);
                    out.record_error(
                        dir_path.join(std::ffi::OsStr::from_bytes(name)),
                        err.to_string(),
                    );
                }
            }
        } else {
            for i in 0..count {
                let (start, end) = self.batch_spans[i];
                let name = &self.dirent_buf[start..end];
                let rc = unsafe {
                    libc::statx(
                        dirfd,
                        self.batch_ptrs[i],
                        STATX_FLAGS,
                        STATX_MASK,
                        self.statx_out[i].as_mut_ptr(),
                    )
                };
                if rc == 0 {
                    let stx_ref = unsafe { self.statx_out[i].assume_init_ref() };
                    push_statx_entry(name, stx_ref, root_dev, out);
                } else {
                    let err = std::io::Error::last_os_error();
                    out.record_error(
                        dir_path.join(std::ffi::OsStr::from_bytes(name)),
                        err.to_string(),
                    );
                }
            }
        }

        self.batch_spans.clear();
        self.batch_ptrs.clear();
    }
}

impl WorkerScanner for LinuxIoUringWorker {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    ) {
        out.clear();
        if skip_pseudo_fs && is_linux_pseudo_fs(dir_path) {
            return;
        }
        let dirfd = match open_dir_fd(dir_path) {
            Ok(fd) => fd,
            Err(e) => {
                out.record_error(dir_path.to_path_buf(), e.to_string());
                return;
            }
        };

        loop {
            let nread = unsafe {
                libc::syscall(
                    libc::SYS_getdents64,
                    dirfd,
                    self.dirent_buf.as_mut_ptr(),
                    self.dirent_buf.len(),
                )
            };
            if nread < 0 {
                let err = std::io::Error::last_os_error();
                out.record_error(dir_path.to_path_buf(), err.to_string());
                break;
            }
            if nread == 0 {
                break;
            }

            let limit = nread as usize;
            let mut pos = 0usize;
            while pos + 19 <= limit {
                let reclen =
                    u16::from_ne_bytes([self.dirent_buf[pos + 16], self.dirent_buf[pos + 17]])
                        as usize;
                if reclen < 19 || pos + reclen > limit {
                    break;
                }
                let name_start = pos + 19;
                let max_end = pos + reclen;
                let mut name_end = name_start;
                while name_end < max_end && self.dirent_buf[name_end] != 0 {
                    name_end += 1;
                }
                let name = &self.dirent_buf[name_start..name_end];
                pos += reclen;

                if name.is_empty() || name == b"." || name == b".." {
                    continue;
                }
                if skip_pseudo_fs && is_root_pseudo_child(dir_path, name) {
                    continue;
                }

                let name_ptr =
                    unsafe { self.dirent_buf.as_ptr().add(name_start) as *const libc::c_char };
                self.batch_spans.push((name_start, name_end));
                self.batch_ptrs.push(name_ptr);

                if self.batch_spans.len() >= BATCH_MAX {
                    self.flush_batch(dir_path, dirfd, root_dev, out);
                }
            }

            // Alle verbleibenden Einträge dieses getdents64-Chunks flushen, bevor dirent_buf überschrieben wird!
            self.flush_batch(dir_path, dirfd, root_dev, out);
        }

        unsafe {
            libc::close(dirfd);
        }
    }
}
