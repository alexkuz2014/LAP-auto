//! One-shot, local group-planning measurements. The per-guest resource
//! request is not the measured usage of an emulator. These numbers never go
//! into Telegram, diagnostics logs or a profile. No continuous sampling.
use lap_multi_config::HostCapacity;
use lap_provision::ManagedAvdResourceEstimate;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Measured {
    /// Total and presently available physical MiB for the whole PC.
    pub ram: Option<(u32, u32)>,
    /// Parallelism available to the process, *not* idle cores or CPU load.
    pub logical_cpu: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Manual {
    ram: Option<u32>,
    cpu: Option<u32>,
}

#[cfg(windows)]
pub(super) fn probe() -> Measured {
    Measured {
        ram: crate::host_budget::capacity_memory_mib(),
        logical_cpu: std::thread::available_parallelism()
            .ok().and_then(|n| u32::try_from(n.get()).ok()),
    }
}

#[cfg(not(windows))]
pub(super) fn probe() -> Measured { Measured::default() }

impl Measured {
    // Measured values are never sent back to the worker as owner-entered
    // values. If an API was available but fails at provisioning we fail
    // closed and require another plan instead of using an old reading.
    pub fn fallback(self, ram: &str, cpu: &str) -> Option<Manual> {
        let positive = |s: &str| s.trim().parse::<u32>().ok().filter(|n| *n > 0);
        Some(Manual {
            ram: if self.ram.is_none() { Some(positive(ram)?) } else { None },
            cpu: if self.logical_cpu.is_none() { Some(positive(cpu)?) } else { None },
        })
    }

    pub fn capacity(self, manual: Manual, disk: Option<u64>) -> Option<HostCapacity> {
        Some(HostCapacity {
            ram_mib: Some(self.ram.map(|(total, _)| total).or(manual.ram)?),
            logical_cpu_cores: Some(self.logical_cpu.or(manual.cpu)?),
            free_disk_gib: disk,
        })
    }
}

pub(super) fn fits(host: &HostCapacity, estimate: ManagedAvdResourceEstimate) -> bool {
    host.ram_mib.is_some_and(|r| r >= estimate.guest_ram_mb)
        && host.logical_cpu_cores.is_some_and(|c| c >= estimate.guest_cpu_cores)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_missing_fields_can_supply_fallback_and_a_recheck_uses_fresh_values() {
        let original = Measured { ram: Some((16384, 2048)), logical_cpu: None };
        let fallback = original.fallback("99999","8").unwrap();
        assert_eq!(fallback, Manual {ram: None, cpu: Some(8)});
        assert!(original.fallback("99999","0").is_none());
        let next = Measured { ram: Some((4096, 2048)), logical_cpu: Some(2) };
        let host = next.capacity(fallback,Some(34)).unwrap();
        assert_eq!((host.ram_mib,host.logical_cpu_cores),(Some(4096),Some(2)));
        // A stored measurement is never a substitute for revalidation.
        assert!(Measured::default().capacity(fallback, Some(999)).is_none());
        let manual=Measured::default().fallback("20480","8").unwrap();
        assert_eq!(Measured::default().capacity(manual,None).unwrap().ram_mib,Some(20480));
    }

    #[cfg(windows)]
    #[test]
    fn native_one_shot_reports_physical_memory_and_cpu_without_any_guest() {
        let observed = probe();
        let (total,available) = observed.ram.unwrap();
        assert!(total > 0 && available <= total);
        assert!(observed.logical_cpu.is_some_and(|cpu| cpu > 0));
        assert_eq!(observed.fallback("","").unwrap(), Manual::default());
    }
}
