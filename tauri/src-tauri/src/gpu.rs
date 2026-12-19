use std::sync::{Arc, Mutex};

/// Cached GPU facts. `get_snapshot` only reads this, so a slow probe such as
/// `nvidia-smi` can never block the process list.
#[derive(Clone, Debug)]
pub struct GpuSample {
    pub name: String,
    pub memory_bytes: u64,
    pub usage: f32,
    pub available: bool,
}

impl Default for GpuSample {
    fn default() -> Self {
        GpuSample {
            name: "Unknown GPU".to_string(),
            memory_bytes: 0,
            usage: 0.0,
            available: false,
        }
    }
}

pub fn initial_sample() -> GpuSample {
    let mut sample = GpuSample::default();

    #[cfg(windows)]
    if let Some((name, memory)) = dxgi_adapter() {
        sample.name = name;
        sample.memory_bytes = memory;
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(name) = linux_gpu_name() {
            sample.name = name;
        }
        sample.memory_bytes = linux_vram_bytes();
        if let Some(value) = linux_usage() {
            sample.usage = value;
            sample.available = true;
        }
    }

    sample
}

/// Refreshes the shared sample once a second on a dedicated thread.
pub fn spawn_sampler(shared: Arc<Mutex<GpuSample>>) {
    std::thread::spawn(move || {
        #[cfg(windows)]
        let mut counter: Option<PdhGpuCounter> = PdhGpuCounter::open();

        loop {
            std::thread::sleep(std::time::Duration::from_millis(1000));

            #[cfg(windows)]
            let value = counter.as_mut().and_then(PdhGpuCounter::next_value);
            #[cfg(target_os = "linux")]
            let value = linux_usage();
            #[cfg(not(any(windows, target_os = "linux")))]
            let value: Option<f32> = None;

            let mut sample = shared.lock().expect("gpu sample lock");
            match value {
                Some(value) => {
                    sample.usage = value;
                    sample.available = true;
                }
                None => sample.available = false,
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

/// A persistent PDH query over the wildcard `GPU Engine` counter. The first
/// collection seeds the interval, so `next_value` returns `None` once.
#[cfg(windows)]
struct PdhGpuCounter {
    query: windows::Win32::System::Performance::PDH_HQUERY,
    counter: windows::Win32::System::Performance::PDH_HCOUNTER,
    seeded: bool,
}

#[cfg(windows)]
impl PdhGpuCounter {
    fn open() -> Option<Self> {
        use windows::core::PCWSTR;
        use windows::Win32::System::Performance::{
            PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW, PDH_HCOUNTER,
            PDH_HQUERY,
        };

        let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }

            let mut counter = PDH_HCOUNTER::default();
            if PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut counter) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }

            if PdhCollectQueryData(query) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }

            Some(PdhGpuCounter {
                query,
                counter,
                seeded: false,
            })
        }
    }

    fn next_value(&mut self) -> Option<f32> {
        use windows::Win32::System::Performance::{
            PdhCollectQueryData, PdhGetFormattedCounterArrayW, PDH_FMT_COUNTERVALUE_ITEM_W,
            PDH_FMT_DOUBLE, PDH_MORE_DATA,
        };

        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            if !self.seeded {
                self.seeded = true;
                return None;
            }

            let mut buffer_size = 0u32;
            let mut item_count = 0u32;
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                None,
            );
            if status != PDH_MORE_DATA || buffer_size == 0 || item_count == 0 {
                return None;
            }

            let mut buffer = vec![0u64; (buffer_size as usize / 8) + 8];
            let status = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                Some(buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
            );
            if status != 0 || item_count == 0 {
                return None;
            }

            let items =
                std::slice::from_raw_parts(buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W, item_count as usize);

            // The busiest engine is the honest single-number summary.
            let mut busiest = 0.0f32;
            for item in items {
                // PDH_CSTATUS_VALID_DATA / PDH_CSTATUS_NEW_DATA
                if item.FmtValue.CStatus > 1 {
                    continue;
                }
                let value = item.FmtValue.Anonymous.doubleValue as f32;
                if value > busiest {
                    busiest = value;
                }
            }

            Some(busiest.clamp(0.0, 100.0))
        }
    }
}

#[cfg(windows)]
impl Drop for PdhGpuCounter {
    fn drop(&mut self) {
        unsafe {
            use windows::Win32::System::Performance::PdhCloseQuery;
            let _ = PdhCloseQuery(self.query);
        }
    }
}

#[cfg(windows)]
fn dxgi_adapter() -> Option<(String, u64)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;

        for index in 0..8u32 {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };

            // Skip the Microsoft software rasteriser (DXGI_ADAPTER_FLAG_SOFTWARE).
            if (desc.Flags & 0x0000_0002) != 0 || desc.VendorId == 0x1414 {
                continue;
            }

            let name: String = desc
                .Description
                .iter()
                .take_while(|unit| **unit != 0)
                .map(|&unit| char::from_u32(unit as u32).unwrap_or_default())
                .collect();
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some((name, desc.DedicatedVideoMemory as u64));
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Linux
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn read_number(path: &str) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
}

#[cfg(target_os = "linux")]
fn drm_devices() -> Vec<String> {
    let mut devices = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("card") && !name.contains('-') {
                devices.push(format!("/sys/class/drm/{name}/device"));
            }
        }
    }
    devices
}

#[cfg(target_os = "linux")]
fn linux_usage() -> Option<f32> {
    for device in drm_devices() {
        if let Some(value) = read_number(&format!("{device}/gpu_busy_percent")) {
            return Some(value.min(100) as f32);
        }
    }

    if !std::path::Path::new("/dev/nvidiactl").exists() {
        return None;
    }
    run(
        "nvidia-smi",
        &[
            "--query-gpu=utilization.gpu",
            "--format=csv,noheader,nounits",
        ],
    )
    .and_then(|text| text.lines().next().unwrap_or_default().trim().parse::<f32>().ok())
    .map(|value| value.clamp(0.0, 100.0))
}

#[cfg(target_os = "linux")]
fn linux_vram_bytes() -> u64 {
    drm_devices()
        .iter()
        .filter_map(|device| read_number(&format!("{device}/mem_info_vram_total")))
        .max()
        .unwrap_or(0)
}

/// There is no GL context to ask in a Tauri build, so the device name comes from
/// `nvidia-smi` or the PCI vendor of the DRM card.
#[cfg(target_os = "linux")]
fn linux_gpu_name() -> Option<String> {
    if std::path::Path::new("/dev/nvidiactl").exists() {
        if let Some(name) = run("nvidia-smi", &["--query-gpu=name", "--format=csv,noheader"]) {
            if let Some(first) = name.lines().next() {
                let first = first.trim();
                if !first.is_empty() {
                    return Some(first.to_string());
                }
            }
        }
    }

    for device in drm_devices() {
        let Ok(vendor) = std::fs::read_to_string(format!("{device}/vendor")) else {
            continue;
        };
        let name = match vendor.trim().to_ascii_lowercase().as_str() {
            "0x1002" => "AMD Graphics",
            "0x10de" => "NVIDIA Graphics",
            "0x8086" => "Intel Graphics",
            "0x15ad" => "VMware Graphics",
            "0x1af4" => "Virtual GPU",
            _ => continue,
        };
        return Some(name.to_string());
    }

    None
}

#[cfg(target_os = "linux")]
fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}
