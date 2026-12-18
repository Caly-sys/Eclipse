#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod audio;
pub mod config;
pub mod library;
pub mod lyrics;
pub mod plugins;
pub mod streams;
pub mod ui;
pub mod updater;

use eframe::egui::vec2;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;
use ui::EclipseApp;

const SINGLE_INSTANCE_ADDR: &str = "127.0.0.1:49281";
#[cfg(windows)]
const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\EclipseMusicPlayer_SingleInstance_v1";

#[cfg(windows)]
struct OsMutexGuard(isize);

#[cfg(windows)]
impl Drop for OsMutexGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(handle: isize) -> i32;
            }
            // SAFETY: `self.0` is a valid Win32 mutex handle returned by `CreateMutexW`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
enum MutexAcquire {
    Acquired(OsMutexGuard),
    AlreadyExists,
    Unavailable,
}

#[cfg(windows)]
fn acquire_os_mutex(name: &str) -> MutexAcquire {
    const ERROR_ALREADY_EXISTS: u32 = 183;
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const std::ffi::c_void, initial_owner: i32, name: *const u16) -> isize;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: isize) -> i32;
    }

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid null-terminated UTF-16 string and `attrs` is null.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle == 0 {
        return MutexAcquire::Unavailable;
    }
    // SAFETY: `GetLastError` reads the calling thread's last Win32 error code set by `CreateMutexW`.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: `handle` is an open Win32 mutex handle returned by `CreateMutexW`.
        unsafe {
            CloseHandle(handle);
        }
        MutexAcquire::AlreadyExists
    } else {
        MutexAcquire::Acquired(OsMutexGuard(handle))
    }
}

struct SingleInstanceGuard {
    #[cfg(windows)]
    _os_mutex: Option<OsMutexGuard>,
    listener: Option<TcpListener>,
}

fn try_acquire_single_instance(
    #[allow(unused_variables)] mutex_name: &str,
    bind_addr: &str,
) -> Result<SingleInstanceGuard, ()> {
    #[cfg(windows)]
    match acquire_os_mutex(mutex_name) {
        MutexAcquire::AlreadyExists => Err(()),
        MutexAcquire::Acquired(guard) => Ok(SingleInstanceGuard {
            _os_mutex: Some(guard),
            listener: TcpListener::bind(bind_addr).ok(),
        }),
        MutexAcquire::Unavailable => TcpListener::bind(bind_addr)
            .map(|l| SingleInstanceGuard {
                _os_mutex: None,
                listener: Some(l),
            })
            .map_err(|_| ()),
    }
    #[cfg(not(windows))]
    TcpListener::bind(bind_addr)
        .map(|l| SingleInstanceGuard { listener: Some(l) })
        .map_err(|_| ())
}

fn notify_existing_instance(addr: &str) -> bool {
    let Ok(sock_addr) = addr.parse::<SocketAddr>() else {
        return false;
    };
    for attempt in 0..8 {
        if let Ok(mut stream) =
            TcpStream::connect_timeout(&sock_addr, Duration::from_millis(200))
        {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            let _ = stream.write_all(b"SHOW\n");
            let _ = stream.flush();
            return true;
        }
        if attempt < 7 {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    false
}

fn acquire_or_notify_single_instance(
    mutex_name: &str,
    addr: &str,
    is_restarted: bool,
) -> Option<SingleInstanceGuard> {
    if is_restarted {
        for attempt in 0..60 {
            if let Ok(guard) = try_acquire_single_instance(mutex_name, addr) {
                return Some(guard);
            }
            if attempt < 59 {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        notify_existing_instance(addr);
        return None;
    }

    match try_acquire_single_instance(mutex_name, addr) {
        Ok(guard) => Some(guard),
        Err(()) => {
            notify_existing_instance(addr);
            None
        }
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    velopack::VelopackApp::build().run();

    // Atomic single-instance lock + pre-bound IPC socket BEFORE any window or audio engine starts.
    let is_restarted = std::env::args().any(|a| a == "--restarted");
    let Some(mut single_instance) = acquire_or_notify_single_instance(
        #[cfg(windows)]
        SINGLE_INSTANCE_MUTEX_NAME,
        #[cfg(not(windows))]
        "",
        SINGLE_INSTANCE_ADDR,
        is_restarted,
    ) else {
        return Ok(());
    };
    let ipc_listener = single_instance.listener.take();

    // Load window icon from assets/eclipse.png
    let icon = load_app_icon();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Eclipse — music, in the dark")
        .with_inner_size(vec2(1150.0, 720.0))
        .with_min_inner_size(vec2(760.0, 500.0))
        .with_resizable(true)
        .with_decorations(false) // Frameless dark glass window
        .with_transparent(true);

    if let Some(i) = icon {
        viewport = viewport.with_icon(Arc::new(i));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        vsync: true,
        ..Default::default()
    };

    let res = eframe::run_native(
        "Eclipse",
        native_options,
        Box::new(move |cc| Ok(Box::new(EclipseApp::new(cc, ipc_listener)))),
    );
    drop(single_instance);
    res
}

fn load_app_icon() -> Option<egui::IconData> {
    let icon_bytes = include_bytes!("../assets/eclipse.png");
    if let Ok(image) = image::load_from_memory(icon_bytes) {
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        return Some(egui::IconData {
            rgba: rgba.into_raw(),
            width,
            height,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn test_single_instance_lock_blocks_duplicate_and_queues_show_before_accept() {
        let mutex_name = format!(
            "Local\\EclipseTestSingle_{}_{:?}",
            std::process::id(),
            std::time::Instant::now()
        );
        let mut guard1 = try_acquire_single_instance(&mutex_name, "127.0.0.1:0")
            .expect("first instance must acquire lock");
        let listener = guard1.listener.take().expect("listener must be bound early");
        let bound_addr = listener.local_addr().expect("bound addr").to_string();

        // Duplicate launch while first instance holds the lock must be rejected immediately.
        assert!(try_acquire_single_instance(&mutex_name, &bound_addr).is_err());

        // Second launch sends SHOW before accept() loop starts; kernel queues it cleanly.
        assert!(notify_existing_instance(&bound_addr));

        listener.set_nonblocking(false).ok();
        let (stream, _) = listener.accept().expect("SHOW connection queued in backlog");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).expect("read SHOW line");
        assert_eq!(line.trim(), "SHOW");

        // After releasing first lock and listener, a subsequent instance acquires cleanly.
        drop(listener);
        drop(guard1);
        let guard2 = try_acquire_single_instance(&mutex_name, &bound_addr)
            .expect("lock must be acquirable after previous instance drops");
        drop(guard2);
    }

    #[test]
    fn test_restarted_waits_for_previous_instance_release_and_never_duplicates() {
        let mutex_name = format!(
            "Local\\EclipseTestRestart_{}_{:?}",
            std::process::id(),
            std::time::Instant::now()
        );
        let mut first = try_acquire_single_instance(&mutex_name, "127.0.0.1:0")
            .expect("initial lock");
        let bound_addr = first
            .listener
            .as_ref()
            .expect("bound listener")
            .local_addr()
            .expect("local addr")
            .to_string();
        let listener = first.listener.take();

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(listener);
            drop(first);
        });

        let restarted_guard = acquire_or_notify_single_instance(&mutex_name, &bound_addr, true)
            .expect("--restarted must wait for old instance release and acquire lock");

        let next_addr = restarted_guard
            .listener
            .as_ref()
            .expect("restarted listener")
            .local_addr()
            .expect("next addr")
            .to_string();

        // While restarted instance holds the lock, normal launch must notify and exit (None).
        assert!(acquire_or_notify_single_instance(&mutex_name, &next_addr, false).is_none());
        drop(restarted_guard);
    }
}

