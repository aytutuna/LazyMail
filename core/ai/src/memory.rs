//! What this computer can run: the memory the built-in engine may use, the model tier that
//! suits it and a context size that fits. Reading the memory never runs work on a GPU.

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// A card with less than this is an integrated chip sharing main memory; it is not used.
const MIN_DISCRETE_VRAM: u64 = 2 * GIB;
/// Unified memory and CPU-only runs take at most this share of what is free.
const SHARE_PERCENT: u64 = 50;
const MEDIUM_FROM: u64 = 12 * GIB;
const LARGE_FROM: u64 = 24 * GIB;
/// The smallest context worth loading a model for.
pub const MIN_CONTEXT: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gpu {
    /// No usable GPU: the model runs on the CPU in main memory.
    None,
    /// A separate card with its own memory.
    Discrete { total: u64, free: u64 },
    /// The GPU shares main memory (Apple silicon).
    Unified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hardware {
    pub gpu: Gpu,
    pub ram_total: u64,
    pub ram_free: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    Battery,
    Mains,
    Unknown,
}

/// The size classes of the built-in models, in the order they are offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    Small,
    Medium,
    Large,
    Phone,
    Embedding,
    Vision,
}

impl Hardware {
    pub fn probe() -> Hardware {
        probe::hardware()
    }

    /// The model size to recommend. A GPU with 8 to 12 GB gets the small model, since the
    /// medium one leaves no room for a context there.
    pub fn recommended_tier(&self) -> Tier {
        let memory = match self.gpu {
            Gpu::Discrete { total, .. } => total,
            Gpu::Unified => self.ram_total * SHARE_PERCENT / 100,
            Gpu::None => 0,
        };
        if memory >= LARGE_FROM {
            Tier::Large
        } else if memory >= MEDIUM_FROM {
            Tier::Medium
        } else {
            Tier::Small
        }
    }
}

/// Where the model runs and how much context it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadPlan {
    /// Every layer on the GPU. Never some of them: a model that does not fit runs on the CPU.
    pub on_gpu: bool,
    pub context: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortfall {
    /// Even the CPU's share of main memory cannot hold the model with a small context.
    NotEnoughMemory,
}

/// The size of one token's keys and values in the cache, at 16 bits.
pub fn kv_bytes_per_token(layers: u64, kv_heads: u64, head_dim: u64) -> u64 {
    2 * layers * kv_heads * head_dim * 2
}

/// Room the compute buffers need next to the weights and the cache.
fn overhead(model_bytes: u64) -> u64 {
    model_bytes / 10 + 256 * MIB
}

/// The largest context that fits `free` bytes next to the model, up to `wanted`; None when the
/// minimum does not fit.
pub fn context_that_fits(
    free: u64,
    model_bytes: u64,
    kv_per_token: u64,
    wanted: u32,
) -> Option<u32> {
    let left = free
        .checked_sub(model_bytes)?
        .checked_sub(overhead(model_bytes))?;
    let fits = left.checked_div(kv_per_token.max(1))?;
    let context = u32::try_from(fits).unwrap_or(u32::MAX).min(wanted);
    (context >= MIN_CONTEXT.min(wanted)).then_some(context)
}

/// Decides where a model runs. On a separate card it must fit free card memory with a useful
/// context, or the CPU takes it; the card is never left to spill into main memory.
pub fn plan_load(
    hw: &Hardware,
    model_bytes: u64,
    kv_per_token: u64,
    wanted: u32,
) -> Result<LoadPlan, Shortfall> {
    let share = hw.ram_free * SHARE_PERCENT / 100;
    match hw.gpu {
        Gpu::Discrete { free, .. } => {
            if let Some(context) = context_that_fits(free, model_bytes, kv_per_token, wanted) {
                return Ok(LoadPlan {
                    on_gpu: true,
                    context,
                });
            }
        }
        Gpu::Unified => {
            return context_that_fits(share, model_bytes, kv_per_token, wanted)
                .map(|context| LoadPlan {
                    on_gpu: true,
                    context,
                })
                .ok_or(Shortfall::NotEnoughMemory);
        }
        Gpu::None => {}
    }
    context_that_fits(share, model_bytes, kv_per_token, wanted)
        .map(|context| LoadPlan {
            on_gpu: false,
            context,
        })
        .ok_or(Shortfall::NotEnoughMemory)
}

/// Whether model work may run in the background. The caller enforces it.
pub fn background_allowed(source: PowerSource) -> bool {
    source != PowerSource::Battery
}

pub fn power_source() -> PowerSource {
    probe::power()
}

#[cfg(target_os = "linux")]
mod probe {
    use std::fs;

    use super::{Gpu, Hardware, PowerSource, MIN_DISCRETE_VRAM};

    pub fn hardware() -> Hardware {
        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let (ram_total, ram_free) = parse_meminfo(&meminfo);
        Hardware {
            gpu: gpu().unwrap_or(Gpu::None),
            ram_total,
            ram_free,
        }
    }

    pub(super) fn parse_meminfo(text: &str) -> (u64, u64) {
        let field = |name: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
                .and_then(|v| v.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
                .map(|kb| kb * 1024)
                .unwrap_or(0)
        };
        (field("MemTotal"), field("MemAvailable"))
    }

    /// AMD cards say their memory in sysfs. NVIDIA's driver does not, so nvidia-smi answers
    /// for it, except under WSL where asking would wake the Windows GPU.
    fn gpu() -> Option<Gpu> {
        let mut best: Option<(u64, u64)> = None;
        for entry in fs::read_dir("/sys/class/drm").ok()?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("card") || name.contains('-') {
                continue;
            }
            let dir = entry.path().join("device");
            let read = |f: &str| {
                fs::read_to_string(dir.join(f))
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            };
            let (Some(total), Some(used)) =
                (read("mem_info_vram_total"), read("mem_info_vram_used"))
            else {
                continue;
            };
            if total >= MIN_DISCRETE_VRAM && best.is_none_or(|(t, _)| total > t) {
                best = Some((total, total.saturating_sub(used)));
            }
        }
        if best.is_none() && !under_wsl() {
            best = nvidia_smi();
        }
        best.map(|(total, free)| Gpu::Discrete { total, free })
    }

    fn under_wsl() -> bool {
        fs::read_to_string("/proc/version")
            .map(|v| v.to_lowercase().contains("microsoft"))
            .unwrap_or(false)
    }

    fn nvidia_smi() -> Option<(u64, u64)> {
        let out = std::process::Command::new("nvidia-smi")
            .args([
                "--query-gpu=memory.total,memory.free",
                "--format=csv,noheader,nounits",
            ])
            .output()
            .ok()?;
        parse_nvidia(&String::from_utf8_lossy(&out.stdout))
    }

    pub(super) fn parse_nvidia(text: &str) -> Option<(u64, u64)> {
        text.lines()
            .filter_map(|l| {
                let (total, free) = l.split_once(',')?;
                Some((
                    total.trim().parse::<u64>().ok()? << 20,
                    free.trim().parse::<u64>().ok()? << 20,
                ))
            })
            .filter(|(total, _)| *total >= MIN_DISCRETE_VRAM)
            .max_by_key(|(total, _)| *total)
    }

    pub fn power() -> PowerSource {
        let Ok(dir) = fs::read_dir("/sys/class/power_supply") else {
            return PowerSource::Unknown;
        };
        let mut battery = false;
        for entry in dir.flatten() {
            let read = |f: &str| fs::read_to_string(entry.path().join(f)).unwrap_or_default();
            match read("type").trim() {
                "Mains" if read("online").trim() == "1" => return PowerSource::Mains,
                "Battery" if read("status").trim() == "Discharging" => battery = true,
                _ => {}
            }
        }
        if battery {
            PowerSource::Battery
        } else {
            PowerSource::Unknown
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_meminfo() {
            let text =
                "MemTotal:       16384000 kB\nMemFree:  100 kB\nMemAvailable:    8192000 kB\n";
            assert_eq!(parse_meminfo(text), (16384000 * 1024, 8192000 * 1024));
        }

        #[test]
        fn picks_the_biggest_nvidia_card_and_skips_small_ones() {
            let text = "1024, 900\n24576, 20000\n8192, 100\n";
            assert_eq!(parse_nvidia(text), Some((24576 << 20, 20000 << 20)));
            assert_eq!(parse_nvidia("1024, 900\n"), None);
            assert_eq!(parse_nvidia("N/A\n"), None);
        }

        #[test]
        fn this_machine_has_memory() {
            let hw = hardware();
            assert!(hw.ram_total > 0 && hw.ram_free > 0 && hw.ram_free <= hw.ram_total);
        }
    }
}

#[cfg(windows)]
mod probe {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    use super::{Gpu, Hardware, PowerSource, MIN_DISCRETE_VRAM};

    pub fn hardware() -> Hardware {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let (ram_total, ram_free) = match unsafe { GlobalMemoryStatusEx(&mut status) } {
            Ok(()) => (status.ullTotalPhys, status.ullAvailPhys),
            Err(_) => (0, 0),
        };
        Hardware {
            gpu: gpu().unwrap_or(Gpu::None),
            ram_total,
            ram_free,
        }
    }

    /// The adapter list and its memory budget come from DXGI, which only reads counters.
    fn gpu() -> Option<Gpu> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
        let mut best: Option<(u64, u64)> = None;
        for i in 0.. {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
                break;
            };
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            let total = desc.DedicatedVideoMemory as u64;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || total < MIN_DISCRETE_VRAM {
                continue;
            }
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            let free = adapter
                .cast::<IDXGIAdapter3>()
                .ok()
                .and_then(|a| {
                    unsafe { a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
                        .ok()
                })
                .map(|()| info.Budget.saturating_sub(info.CurrentUsage).min(total))
                .unwrap_or(total);
            if best.is_none_or(|(t, _)| total > t) {
                best = Some((total, free));
            }
        }
        best.map(|(total, free)| Gpu::Discrete { total, free })
    }

    pub fn power() -> PowerSource {
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
            return PowerSource::Unknown;
        }
        match status.ACLineStatus {
            0 => PowerSource::Battery,
            1 => PowerSource::Mains,
            _ => PowerSource::Unknown,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn this_machine_has_memory() {
            let hw = hardware();
            assert!(hw.ram_total > 0 && hw.ram_free > 0 && hw.ram_free <= hw.ram_total);
        }
    }
}

#[cfg(target_os = "macos")]
mod probe {
    use std::ffi::CString;
    use std::process::Command;

    use super::{Gpu, Hardware, PowerSource};

    fn sysctl_u64(name: &str) -> Option<u64> {
        let name = CString::new(name).ok()?;
        let mut value = 0u64;
        let mut size = size_of::<u64>();
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                (&raw mut value).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        // Some of these are 32-bit counters; the kernel fills only what they hold.
        match (rc, size) {
            (0, 8) => Some(value),
            (0, 4) => Some(value & 0xffff_ffff),
            _ => None,
        }
    }

    /// Free, speculative, purgeable and file-backed pages can all be given back on demand.
    pub fn hardware() -> Hardware {
        let ram_total = sysctl_u64("hw.memsize").unwrap_or(0);
        let page = sysctl_u64("hw.pagesize").unwrap_or(16384);
        let pages: u64 = [
            "vm.page_free_count",
            "vm.page_speculative_count",
            "vm.page_purgeable_count",
            "vm.page_pageable_external_count",
        ]
        .iter()
        .filter_map(|n| sysctl_u64(n))
        .sum();
        Hardware {
            gpu: Gpu::Unified,
            ram_total,
            ram_free: (pages * page).min(ram_total),
        }
    }

    pub fn power() -> PowerSource {
        let Ok(out) = Command::new("pmset").args(["-g", "batt"]).output() else {
            return PowerSource::Unknown;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        if text.contains("'Battery Power'") {
            PowerSource::Battery
        } else if text.contains("'AC Power'") {
            PowerSource::Mains
        } else {
            PowerSource::Unknown
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn this_machine_has_memory() {
            let hw = hardware();
            assert!(hw.ram_total > 0 && hw.ram_free > 0 && hw.ram_free <= hw.ram_total);
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod probe {
    use super::{Gpu, Hardware, PowerSource};

    pub fn hardware() -> Hardware {
        Hardware {
            gpu: Gpu::None,
            ram_total: 0,
            ram_free: 0,
        }
    }

    pub fn power() -> PowerSource {
        PowerSource::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discrete(total_gib: u64, free_gib: u64) -> Hardware {
        Hardware {
            gpu: Gpu::Discrete {
                total: total_gib * GIB,
                free: free_gib * GIB,
            },
            ram_total: 32 * GIB,
            ram_free: 20 * GIB,
        }
    }

    #[test]
    fn tiers_follow_gpu_memory() {
        assert_eq!(discrete(4, 4).recommended_tier(), Tier::Small);
        assert_eq!(discrete(8, 8).recommended_tier(), Tier::Small);
        assert_eq!(discrete(11, 11).recommended_tier(), Tier::Small);
        assert_eq!(discrete(12, 12).recommended_tier(), Tier::Medium);
        assert_eq!(discrete(16, 16).recommended_tier(), Tier::Medium);
        assert_eq!(discrete(23, 23).recommended_tier(), Tier::Medium);
        assert_eq!(discrete(24, 24).recommended_tier(), Tier::Large);
        assert_eq!(discrete(48, 48).recommended_tier(), Tier::Large);
    }

    #[test]
    fn no_gpu_gets_the_small_model() {
        let hw = Hardware {
            gpu: Gpu::None,
            ram_total: 128 * GIB,
            ram_free: 100 * GIB,
        };
        assert_eq!(hw.recommended_tier(), Tier::Small);
    }

    #[test]
    fn unified_memory_counts_half_the_ram() {
        let mac = |total_gib| Hardware {
            gpu: Gpu::Unified,
            ram_total: total_gib * GIB,
            ram_free: total_gib * GIB,
        };
        assert_eq!(mac(16).recommended_tier(), Tier::Small);
        assert_eq!(mac(24).recommended_tier(), Tier::Medium);
        assert_eq!(mac(64).recommended_tier(), Tier::Large);
    }

    // Qwen3-4B: 36 layers, 8 kv heads, head size 128.
    fn kv_4b() -> u64 {
        kv_bytes_per_token(36, 8, 128)
    }

    #[test]
    fn kv_size_per_token() {
        assert_eq!(kv_4b(), 147_456);
    }

    #[test]
    fn context_is_what_fits_and_not_more_than_wanted() {
        let model = 2_500 * MIB;
        let free = model + overhead(model) + 4096 * kv_4b();
        assert_eq!(context_that_fits(free, model, kv_4b(), 32768), Some(4096));
        assert_eq!(context_that_fits(free, model, kv_4b(), 3000), Some(3000));
        assert_eq!(
            context_that_fits(free - 4000 * kv_4b(), model, kv_4b(), 32768),
            None
        );
        assert_eq!(context_that_fits(model, model, kv_4b(), 32768), None);
        assert_eq!(context_that_fits(0, model, kv_4b(), 32768), None);
    }

    #[test]
    fn a_model_that_fits_the_card_runs_on_it() {
        let plan = plan_load(&discrete(8, 7), 2_500 * MIB, kv_4b(), 8192).unwrap();
        assert_eq!(
            plan,
            LoadPlan {
                on_gpu: true,
                context: 8192
            }
        );
    }

    #[test]
    fn a_card_another_program_has_filled_is_not_spilled_into() {
        // The card has 8 GB but only 1 GB is free: the CPU takes the model whole.
        let plan = plan_load(&discrete(8, 1), 2_500 * MIB, kv_4b(), 8192).unwrap();
        assert!(!plan.on_gpu);
        assert_eq!(plan.context, 8192);
    }

    #[test]
    fn unified_memory_is_capped_at_half_of_what_is_free() {
        let hw = Hardware {
            gpu: Gpu::Unified,
            ram_total: 16 * GIB,
            ram_free: 6 * GIB,
        };
        // 3 GiB share: a 2.5 GB model fits with a small context, a 9 GB one does not.
        let plan = plan_load(&hw, 2_000 * MIB, kv_4b(), 32768).unwrap();
        assert!(plan.on_gpu && plan.context >= MIN_CONTEXT && plan.context < 32768);
        assert_eq!(
            plan_load(&hw, 9 * GIB, kv_4b(), 8192),
            Err(Shortfall::NotEnoughMemory)
        );
    }

    #[test]
    fn cpu_only_uses_half_of_free_ram_and_says_when_it_is_short() {
        let hw = Hardware {
            gpu: Gpu::None,
            ram_total: 8 * GIB,
            ram_free: 3 * GIB,
        };
        assert_eq!(
            plan_load(&hw, 2_500 * MIB, kv_4b(), 8192),
            Err(Shortfall::NotEnoughMemory)
        );
        let roomy = Hardware {
            ram_free: 16 * GIB,
            ..hw
        };
        assert!(
            !plan_load(&roomy, 2_500 * MIB, kv_4b(), 8192)
                .unwrap()
                .on_gpu
        );
    }

    #[test]
    fn nothing_runs_in_the_background_on_battery() {
        assert!(!background_allowed(PowerSource::Battery));
        assert!(background_allowed(PowerSource::Mains));
        assert!(background_allowed(PowerSource::Unknown));
    }
}
