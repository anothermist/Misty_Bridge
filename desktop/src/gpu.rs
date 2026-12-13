use libloading::Library;
use std::{ffi::c_void, fs, path::PathBuf, ptr};

#[repr(C)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

type Init = unsafe extern "C" fn() -> i32;
type Shutdown = unsafe extern "C" fn() -> i32;
type Handle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type Usage = unsafe extern "C" fn(*mut c_void, *mut Utilization) -> i32;

pub struct Nvml {
    _library: Library,
    shutdown: Shutdown,
    handle: Handle,
    usage: Usage,
}

impl Nvml {
    fn open() -> Option<Self> {
        unsafe {
            let library = Library::new("libnvidia-ml.so.1").ok()?;

            let init = *library.get::<Init>(b"nvmlInit_v2\0").ok()?;
            let shutdown = *library.get::<Shutdown>(b"nvmlShutdown\0").ok()?;
            let handle = *library
                .get::<Handle>(b"nvmlDeviceGetHandleByIndex_v2\0")
                .ok()?;
            let usage = *library
                .get::<Usage>(b"nvmlDeviceGetUtilizationRates\0")
                .ok()?;

            if init() != 0 {
                return None;
            }

            Some(Self {
                _library: library,
                shutdown,
                handle,
                usage,
            })
        }
    }

    fn sample(&self) -> Option<u32> {
        let mut device = ptr::null_mut();
        let mut value = Utilization { gpu: 0, memory: 0 };

        unsafe {
            if (self.handle)(0, &mut device) != 0
                || device.is_null()
                || (self.usage)(device, &mut value) != 0
            {
                return None;
            }
        }

        Some(value.gpu.min(100))
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}

pub enum Gpu {
    Nvidia(Nvml),
    Sysfs(PathBuf),
    Unavailable,
}

impl Gpu {
    pub fn detect() -> Self {
        if let Some(nvml) = Nvml::open() {
            if nvml.sample().is_some() {
                return Self::Nvidia(nvml);
            }
        }

        if let Ok(entries) = fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let path = entry.path().join("device/gpu_busy_percent");

                if path.is_file() {
                    return Self::Sysfs(path);
                }
            }
        }

        Self::Unavailable
    }

    pub fn sample(&self) -> Option<u32> {
        match self {
            Self::Nvidia(nvml) => nvml.sample(),
            Self::Sysfs(path) => fs::read_to_string(path)
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|value| *value <= 100),
            Self::Unavailable => None,
        }
    }
}
