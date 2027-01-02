//! Optional, explicit read of host memory and CPU headroom. It never writes
//! settings, inspects a device/process list, touches a guest or reads a log.
//! The CPU measurement is sampled, not an instantaneous load estimate.
use super::{design, egui, Icon};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HostSample {
    cpu_percent: Option<u8>,
    physical_memory: Option<PhysicalMemory>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PhysicalMemory {
    total: u64,
    available: u64,
}

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

fn valid_memory(total: u64, available: u64) -> Option<PhysicalMemory> {
    (total >= MIB && available <= total).then_some(PhysicalMemory { total, available })
}

#[derive(Clone, Copy, Debug)]
struct CpuTimes { idle: u64, kernel: u64, user: u64 }

fn load_percent(before: CpuTimes, after: CpuTimes) -> Option<u8> {
    let idle = after.idle.checked_sub(before.idle)?;
    let kernel = after.kernel.checked_sub(before.kernel)?;
    let user = after.user.checked_sub(before.user)?;
    // GetSystemTimes includes idle in kernel time: subtract idle ONCE,
    // from the sum of kernel and user. Overflow, rollback, zero elapsed and
    // impossible deltas are unknown rather than incorrectly reporting zero.
    if idle > kernel { return None; }
    let elapsed = kernel.checked_add(user)?;
    if elapsed == 0 { return None; }
    let busy = elapsed.checked_sub(idle)?;
    Some(((u128::from(busy) * 100 + u128::from(elapsed) / 2) / u128::from(elapsed)) as u8)
}

#[cfg(windows)]
fn physical_memory() -> Option<PhysicalMemory> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: documented MEMORYSTATUSEX length; no pointer escapes and fields
    // are used only after GlobalMemoryStatusEx success.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 { return None; }
    valid_memory(m.ullTotalPhys, m.ullAvailPhys)
}

/// Reuse the same validated Win32 probe when planning several AVDs. These
/// are physical MiB of the whole computer, not memory allocated by LAP.
#[cfg(windows)]
pub(super) fn capacity_memory_mib() -> Option<(u32,u32)> {
    let m = physical_memory()?;
    Some((u32::try_from(m.total / MIB).ok()?, u32::try_from(m.available / MIB).ok()?))
}

#[cfg(windows)]
fn cpu_times() -> Option<CpuTimes> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetActiveProcessorGroupCount, GetSystemTimes};
    // GetSystemTimes is group-local on systems with multiple processor groups.
    // Do not display a partial value as machine-wide usage.
    if unsafe { GetActiveProcessorGroupCount() } != 1 { return None; }
    let mut times = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 3];
    let [idle, kernel, user] = &mut times;
    if unsafe { GetSystemTimes(idle, kernel, user) } == 0 { return None; }
    let ticks = |f: &FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Some(CpuTimes { idle: ticks(idle), kernel: ticks(kernel), user: ticks(user) })
}

#[cfg(windows)]
fn sample_host() -> HostSample {
    let cpu_percent = cpu_times().and_then(|before| {
        std::thread::sleep(Duration::from_millis(500));
        load_percent(before, cpu_times()?)
    });
    HostSample { cpu_percent, physical_memory: physical_memory() }
}

#[cfg(not(windows))]
fn sample_host() -> HostSample { HostSample::default() }

impl HostSample {
    fn has_measurement(self) -> bool { self.cpu_percent.is_some() || self.physical_memory.is_some() }
    fn summary(self) -> String {
        let cpu = self.cpu_percent.map_or_else(|| "unavailable".into(), |v| v.to_string());
        let (total,available) = self.physical_memory.map_or_else(
            || ("unavailable".to_owned(), "unavailable".to_owned()),
            |m| ((m.total / MIB).to_string(), (m.available / MIB).to_string()));
        format!("LAP host snapshot v1\nCPU_TOTAL_PERCENT={cpu}\nPHYSICAL_RAM_TOTAL_MIB={total}\nPHYSICAL_RAM_AVAILABLE_MIB={available}")
    }
}

#[derive(Default)]
pub(super) struct HostBudgetUi {
    pending: Option<Receiver<HostSample>>,
    accept_pending: bool,
    last: Option<HostSample>,
    copied: bool,
}
impl HostBudgetUi {
    fn begin(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() { return; }
        self.copied = false;
        self.last = None;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new().name("lap-host-snapshot".into()).spawn(move || {
            // Publish the snapshot before requesting one paint. This worker
            // reads two OS counters once; it is not a continuous monitor.
            let _ = tx.send(sample_host());
            ctx.request_repaint();
        }).is_ok();
        if started { self.accept_pending = true; self.pending = Some(rx); } else { self.last = Some(HostSample::default()); }
    }
    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return; };
        match pending.try_recv() {
            Ok(sample) => {
                if self.accept_pending { self.last = Some(sample); }
                self.pending = None;
                self.accept_pending = false;
            }
            Err(TryRecvError::Disconnected) => {
                if self.accept_pending { self.last = Some(HostSample::default()); }
                self.pending = None;
                self.accept_pending = false;
            }
            Err(TryRecvError::Empty) => (),
        }
    }
    pub(super) fn hide(&mut self) {
        // A quick reopen must not revive the old view's result. Keep the
        // receiver until the one bounded worker actually finishes: this
        // also prevents starting a fresh thread on every show/hide.
        self.accept_pending = false;
        self.last = None;
        self.copied = false;
        self.poll();
    }
    pub(super) fn draw(&mut self, ui: &mut egui::Ui) {
        self.poll();
        if design::action(ui,"Замер нагрузки ПК",Icon::Search,false,self.pending.is_none()).clicked(){
            self.begin(ui.ctx());
        }
        if self.pending.is_some() {
            ui.horizontal(|ui| { ui.spinner(); design::muted(ui, "Измеряем…"); });
            return;
        }
        if let Some(sample) = self.last {
            design::muted(ui, "Последний замер всего ПК. Не нагрузка Android. GPU и FPS здесь не измеряются.");
            match sample.physical_memory {
                Some(m) => {
                    design::muted(ui,format!("Доступно ОЗУ: {:.1} из {:.1} ГиБ",m.available as f64 / GIB as f64, m.total as f64 / GIB as f64));
                    if m.available < GIB {
                        ui.label(egui::RichText::new("Свободной ОЗУ мало. Попробуйте закрыть другие тяжёлые программы.").color(design::WARN));
                    }
                }
                None => design::muted(ui,"ОЗУ: не измерено"),
            }
            match sample.cpu_percent {
                Some(cpu) => {
                    design::muted(ui,format!("Процессор: {cpu}% (замер около 0,5 с)"));
                    if cpu >= 90 { ui.label(egui::RichText::new("Во время замера процессор был почти полностью занят.").color(design::WARN)); }
                }
                None => design::muted(ui,"CPU: не измерено"),
            }
            if sample.has_measurement() {
                if ui.button("Копировать замер").clicked() { ui.ctx().copy_text(sample.summary()); self.copied=true; }
                if self.copied { design::muted(ui,"Замер скопирован. Здесь только числа, без личных данных."); }
            } else {
                design::muted(ui,"Не удалось получить нагрузку. Повторите замер или проверьте Диспетчер задач Windows.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn times(idle: u64, kernel: u64, user: u64) -> CpuTimes { CpuTimes { idle, kernel, user } }
    #[test]
    fn cpu_denominator_includes_idle_once_and_invalid_counters_are_unknown() {
        let a = times(400,600,200);
        assert_eq!(load_percent(a,times(440,650,250)), Some(60));
        assert_eq!(load_percent(a,times(500,700,200)), Some(0));
        assert_eq!(load_percent(a,times(400,650,250)), Some(100));
        assert_eq!(load_percent(a,times(500,650,250)), None);
        assert_eq!(load_percent(a,times(399,650,250)), None);
        assert_eq!(load_percent(a,a), None);
        assert_eq!(load_percent(times(0,0,0),times(0,u64::MAX,u64::MAX)), None);
        assert_eq!(valid_memory(0,0),None);
        assert_eq!(valid_memory(GIB,GIB+1),None);
        assert_eq!(valid_memory(GIB,0).unwrap().available,0);
    }
    #[test]
    fn copy_is_bounded_numeric_only_and_unknown_never_masquerades_as_zero() {
        let sample = HostSample { cpu_percent: Some(0), physical_memory: valid_memory(16*GIB,3*GIB) };
        assert_eq!(sample.summary(),"LAP host snapshot v1\nCPU_TOTAL_PERCENT=0\nPHYSICAL_RAM_TOTAL_MIB=16384\nPHYSICAL_RAM_AVAILABLE_MIB=3072");
        assert!(!HostSample::default().has_measurement());
        assert_eq!(HostSample::default().summary(),"LAP host snapshot v1\nCPU_TOTAL_PERCENT=unavailable\nPHYSICAL_RAM_TOTAL_MIB=unavailable\nPHYSICAL_RAM_AVAILABLE_MIB=unavailable");
    }
    #[test]
    fn only_a_requested_worker_produces_a_result_and_a_missing_sender_is_unknown() {
        let mut ui=HostBudgetUi::default();
        ui.poll();
        assert!(ui.last.is_none() && ui.pending.is_none());
        let ctx=egui::Context::default();
        let (tx,rx)=mpsc::channel();
        ui.pending=Some(rx);ui.accept_pending=true;
        ui.begin(&ctx); // cannot duplicate an in-flight sample
        let sample=HostSample { cpu_percent:Some(27), physical_memory:None };
        tx.send(sample).unwrap();
        ui.poll();
        assert_eq!(ui.last,Some(sample));assert!(ui.pending.is_none());
        let (tx,rx)=mpsc::channel();ui.pending=Some(rx);ui.accept_pending=true;drop(tx);
        ui.poll();assert_eq!(ui.last,Some(HostSample::default()));
    }
    #[test]
    fn closing_drops_the_old_result_without_allowing_concurrent_sample_workers() {
        let mut budget=HostBudgetUi::default();
        let sample=HostSample { cpu_percent:Some(95), physical_memory:None };
        let (tx,rx)=mpsc::channel();
        budget.pending=Some(rx);
        budget.accept_pending=true;
        budget.last=Some(sample);
        budget.copied=true;
        budget.hide();
        assert!(!budget.copied && budget.last.is_none() && budget.pending.is_some());
        // The panel is immediately reopened; its old worker may still be
        // running. Do not start a parallel read or reattach its old result.
        budget.begin(&egui::Context::default());
        tx.send(sample).unwrap();
        budget.poll();
        assert!(budget.last.is_none() && budget.pending.is_none());
    }
    #[test]
    fn shown_controls_wait_for_a_click_and_copy_the_measured_snapshot() {
        let ctx=egui::Context::default();
        design::configure(&ctx);
        ctx.style_mut(|s|s.animation_time=0.);
        let mut budget=HostBudgetUi::default();
        fn frame(budget:&mut HostBudgetUi,ctx:&egui::Context,events:Vec<egui::Event>)->egui::FullOutput{
            ctx.run(egui::RawInput{
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(360.,720.))),
                events,..Default::default()
            },|ctx| {egui::CentralPanel::default().show(ctx,|ui|budget.draw(ui));})
        }
        fn position(out:&egui::FullOutput,label:&str)->egui::Pos2 {
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text()==label => Some(t.visual_bounding_rect().center()),
                _=>None,
            }).expect("visible host snapshot action")
        }
        fn click(budget:&mut HostBudgetUi,ctx:&egui::Context,label:&str)->egui::FullOutput {
            let at=position(&frame(budget,ctx,vec![]),label);
            let mut up=None;
            for pressed in [true,false] {
                up=Some(frame(budget,ctx,vec![egui::Event::PointerMoved(at),
                    egui::Event::PointerButton{pos:at,button:egui::PointerButton::Primary,pressed,modifiers:Default::default()}]));
            }
            up.unwrap()
        }
        for _ in 0..3{let _=frame(&mut budget,&ctx,vec![]);}
        assert!(budget.pending.is_none()&&budget.last.is_none(),"rendering alone reads no host metrics");
        let _=click(&mut budget,&ctx,"Замер нагрузки ПК");
        for _ in 0..200 {
            let _=frame(&mut budget,&ctx,vec![]);
            if budget.last.is_some(){break}
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(budget.pending.is_none()&&budget.last.is_some());
        // Deterministic copy result independent of actual runner resources.
        let sample=HostSample{cpu_percent:Some(21),physical_memory:valid_memory(8*GIB,2*GIB)};
        budget.last=Some(sample);
        let out=click(&mut budget,&ctx,"Копировать замер");
        assert!(out.platform_output.commands.iter().any(|cmd|matches!(cmd,egui::OutputCommand::CopyText(s) if *s==sample.summary())));
    }
    #[cfg(windows)]
    #[test]
    fn ordinary_windows_host_read_returns_valid_physical_memory() {
        // Genuine native readback on the hosted Windows CI, no fake values,
        // no printing or retention of the runner's host measurements.
        let sample=sample_host();
        let m=sample.physical_memory.expect("Win32 physical memory must be measurable");
        assert!(m.total >= MIB && m.available <= m.total);
        if unsafe { windows_sys::Win32::System::Threading::GetActiveProcessorGroupCount() } == 1 {
            assert!(sample.cpu_percent.is_some_and(|p| p<=100));
        }
    }
}
