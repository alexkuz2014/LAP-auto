//! Offline replay. All IDs, reports and energy observations in the stand are
//! fixtures. There is deliberately no emulator adapter, timer-driven attack,
//! account control, purchase or action attached to the screen recognizer.
mod rally;
pub(crate) const RALLY_CARD_SCENE: &str = "Главарь воров: карточка штурма";
pub(crate) const RALLY_MAIL_SCENE: &str = "Почта: отчёт о бое с главарём воров";
use crate::{Finding, Frame};

/// Identify distinct event and rally screens. No screen yields an encounter key.
pub(crate) fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !f.valid() { return None; }
    let hunt = inspect_event(f);
    let rally = rally::inspect(f);
    match (hunt, rally) {
        (Some(_), Some(_)) => None,
        (a, b) => a.or(b),
    }
}
fn inspect_event(f: &Frame<'_>) -> Option<Finding> {
    // Require two correctly ordered rows, not stray Gold/Thief words on a map.
    fn row(f: &Frame<'_>, names: &[&str], top: u32, bottom: u32) -> Option<u32> {
        for first in f.words.iter().filter(|w| w.text.eq_ignore_ascii_case(names[0])
            && w.confidence >= 82.0 && w.y * 100 >= top * f.height
            && w.y * 100 <= bottom * f.height) {
            let mut last = first;
            let mut ok = true;
            for expected in &names[1..] {
                let w = f.words.iter().filter(|w| w.confidence >= 82.0
                    && w.text.eq_ignore_ascii_case(expected)
                    && w.x >= last.x + last.w.saturating_sub(2)
                    && w.x.saturating_sub(last.x + last.w) <= f.width / 40
                    && (w.y + w.h/2).abs_diff(first.y + first.h/2) <= f.height/55)
                    .min_by_key(|w| w.x);
                if let Some(w) = w { last = w } else { ok = false; break; }
            }
            if ok { return Some(first.y) }
        }
        None
    }
    // Separate RU portrait overview: event header and two rows of story, not
    // the EN wave screen. Do not infer the meaning of its two visible timers.
    if f.height > f.width && row(f, &["Поиск", "вора"], 6, 20).is_some()
        && row(f, &["Королевская","казна"], 60, 82).is_some()
        && row(f, &["драгоценные","львиные"], 64, 86).is_some() {
        return Some(Finding { scene: "Поиск вора: обзор события", detail:
            "Открыта карточка события, а не отчёт боя. Доступность отряда и завершение похода неизвестны.",
            measurement: None, target: None });
    }
    let tab = row(f, &["Alliance","Discovery"], 53,82)?;
    let next = row(f, &["Next","wave","of","Gold","Thief","arrives","in"], 64,91)?;
    if next <= tab || next - tab > f.height / 4 { return None; }
    Some(Finding { scene: "Охота на воров: экран поиска", detail:
        "Показан анонс следующей волны. Он не подтверждает окончание боя, получение добычи или гибель отряда.",
        measurement: None, target: None })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target { Ordinary(u32), Leader, Unknown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome { Win, Defeat }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Observation {
    Marching, Fighting, Returning, Receipt(Outcome), AliveAvailable,
    /// Explicit attestation for the *entire selected squad*; not merely a loss report.
    ConfirmedSquadLost, Unreadable, Deadline,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pause { NoEnergy, Uncertain, NotSolo, Deadline, NoTarget }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End { SquadLost, Limit, Cancelled, EventClosed }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Ready, Pending, Returning, AwaitAvailable, Paused(Pause), Ended(End),
}
/// Encounter identity is created by the model, not recovered from an OCR guess.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encounter { run: u64, squad: u32, serial: u8, target: u32 }
pub struct Hunt {
    run: u64, squad: u32, cap: u8, state: State, active: Option<Encounter>,
    targets: Vec<u32>, resolved: u8, lost_fights: u8, receipt: Option<Outcome>,
}
impl Hunt {
    pub fn new(run: u64, squad: u32, cap: u8) -> Option<Self> {
        if run == 0 || squad == 0 || !(1..=64).contains(&cap) { return None; }
        Some(Self { run, squad, cap, state:State::Ready, active:None,
            targets:Vec::new(), resolved:0, lost_fights:0, receipt:None })
    }
    pub fn state(&self) -> State { self.state }
    pub fn attempts(&self) -> usize { self.targets.len() }
    pub fn resolved(&self) -> u8 { self.resolved }
    pub fn losses(&self) -> u8 { self.lost_fights }
    /// Run one synthetic dispatch only if no earlier one remains unresolved.
    /// No fixed stamina cost or fabricated game coordinates.
    pub fn simulate_dispatch(&mut self, target: Target, energy_ok: Option<bool>,
                             squad_available: Option<bool>) -> Option<Encounter> {
        if self.state != State::Ready { return None }
        let target = match target {
            Target::Ordinary(id) if id != 0 && !self.targets.contains(&id) => id,
            Target::Leader => { self.state=State::Paused(Pause::NotSolo); return None }
            _ => { self.state=State::Paused(Pause::NoTarget); return None }
        };
        if energy_ok == Some(false) { self.state=State::Paused(Pause::NoEnergy); return None }
        if energy_ok != Some(true) || squad_available != Some(true) {
            self.state=State::Paused(Pause::Uncertain); return None
        }
        self.targets.push(target);
        let key = Encounter { run:self.run, squad:self.squad, serial:self.targets.len() as u8, target };
        self.active=Some(key); self.receipt=None; self.state=State::Pending; Some(key)
    }
    /// Apply a fact about exactly one encounter. Late results, replayed receipts
    /// and facts from a different target/squad cannot schedule the next encounter.
    pub fn observe(&mut self, key: Encounter, fact: Observation) {
        use Observation::*;
        if self.active != Some(key) || matches!(self.state, State::Ended(_)) { return }
        // A late explicit loss may clarify a paused encounter, but a delayed
        // victory, an idle icon or a timer must never silently resume it.
        if matches!(self.state, State::Paused(_)) && fact != ConfirmedSquadLost { return }
        match fact {
            ConfirmedSquadLost => self.stop(End::SquadLost),
            Deadline => self.state=State::Paused(Pause::Deadline),
            Unreadable => self.state=State::Paused(Pause::Uncertain),
            Marching | Fighting => {} // no confirmation of an outcome
            Returning if self.receipt.is_none() => self.state=State::Returning,
            Returning => {}
            Receipt(r) => {
                if let Some(previous)=self.receipt {
                    if r != previous { self.state=State::Paused(Pause::Uncertain); }
                    return
                }
                self.receipt=Some(r); self.resolved+=1;
                self.lost_fights+=u8::from(r == Outcome::Defeat);
                self.state=State::AwaitAvailable;
            }
            AliveAvailable if self.receipt.is_some() => {
                self.active=None; self.receipt=None;
                self.state=if self.attempts()>=usize::from(self.cap) {
                    State::Ended(End::Limit)
                } else { State::Ready };
            }
            AliveAvailable => {} // an idle squad without the battle result is insufficient
        }
    }
    pub fn cancel(&mut self) { self.stop(End::Cancelled) }
    pub fn event_closed(&mut self) { self.stop(End::EventClosed) }
    fn stop(&mut self, end: End) {
        if !matches!(self.state,State::Ended(_)) {
            self.active=None; self.state=State::Ended(end)
        }
    }
}

fn describe(state: State) -> &'static str {
    match state {
        State::Ready=>"отряд жив и доступен; можно выбрать следующую цель",
        State::Pending=>"поход или бой ещё не подтверждён как законченный",
        State::Returning=>"отряд возвращается; результата боя ещё нет",
        State::AwaitAvailable=>"результат боя подтверждён; ждём доступности отряда",
        State::Paused(Pause::NoEnergy)=>"пауза: недостаточно энергии, отряд не объявлен погибшим",
        State::Paused(Pause::NoTarget)=>"пауза: нет новой подтверждённой цели",
        State::Paused(Pause::NotSolo)=>"пауза: главарь требует сбора альянса",
        State::Paused(Pause::Uncertain)=>"пауза: сведения неясны или противоречат друг другу",
        State::Paused(Pause::Deadline)=>"пауза: истекло ожидание отчёта, исход неизвестен",
        State::Ended(End::SquadLost)=>"стоп: в модели подтверждена потеря всего отряда",
        State::Ended(End::Limit)=>"стоп: достигнут защитный предел попыток",
        State::Ended(End::Cancelled)=>"стоп по отмене",
        State::Ended(End::EventClosed)=>"стоп: событие закончилось",
    }
}
const USAGE: &str = "Воры: [lost|pending|return|receipt|stamina|unknown|timeout|leader|cap|cancel|closed] [лимит 1–64].";
pub fn command(args: &[&str]) -> Result<String, &'static str> {
    let (case, cap)=match args {
        []=>("lost",8), [case]=>(*case,8), [case,cap]=>(*case,cap.parse::<u8>().map_err(|_|USAGE)?),
        _=>return Err(USAGE)
    };
    demo(case,cap)
}
pub fn demo(case:&str, cap:u8)->Result<String,&'static str>{
    use Observation::*;
    let mut h=Hunt::new(1,1,cap).ok_or(USAGE)?;
    if !matches!(case,"lost"|"pending"|"return"|"receipt"|"stamina"|"unknown"|"timeout"|"leader"|"cap"|"cancel"|"closed") {return Err(USAGE)}
    for seq in 1..=cap {
        let target=if case=="leader"{Target::Leader}else{Target::Ordinary(u32::from(seq))};
        let Some(k)=h.simulate_dispatch(target,Some(case!="stamina"),Some(true)) else{break};
        h.observe(k,Marching); h.observe(k,Fighting);
        match case{
            "lost" if seq==3=>{h.observe(k,Receipt(Outcome::Defeat)); h.observe(k,ConfirmedSquadLost);}
            "lost"|"cap"=>{h.observe(k,Receipt(Outcome::Win));h.observe(k,AliveAvailable);}
            "pending"=>{}, "return"=>h.observe(k,Returning), "receipt"=>h.observe(k,Receipt(Outcome::Win)),
            "cancel"=>h.cancel(), "closed"=>h.event_closed(), "unknown"=>h.observe(k,Unreadable),
            "timeout"=>h.observe(k,Deadline), _=>unreachable!()
        }
        if h.state()!=State::Ready {break}
    }
    Ok(format!("Стенд: золотые воры. Походов: {}; подтверждённых исходов: {} (побед: {}, поражений: {}). {}. Действий на аккаунте нет.",
       h.attempts(),h.resolved(),h.resolved()-h.losses(),h.losses(),describe(h.state())))
}

#[cfg(test)]
mod tests{
    use super::*;
    fn new()->Hunt{Hunt::new(1,1,4).unwrap()}
    fn go(h:&mut Hunt,n:u32)->Encounter{h.simulate_dispatch(Target::Ordinary(n),Some(true),Some(true)).unwrap()}
    #[test]fn missing_or_delayed_report_never_dispatches_again(){
        let mut h=new();let a=go(&mut h,1);
        for o in [Observation::Marching,Observation::Fighting,Observation::Returning,Observation::AliveAvailable]{
            h.observe(a,o); assert!(h.simulate_dispatch(Target::Ordinary(2),Some(true),Some(true)).is_none());
        }
        assert_eq!(h.state(),State::Returning);assert_eq!(h.resolved(),0);
        h.observe(a,Observation::Deadline);assert_eq!(h.state(),State::Paused(Pause::Deadline));
        h.observe(a,Observation::Receipt(Outcome::Win));h.observe(a,Observation::AliveAvailable);
        assert_eq!(h.state(),State::Paused(Pause::Deadline));
        h.observe(a,Observation::ConfirmedSquadLost);assert_eq!(h.state(),State::Ended(End::SquadLost));
    }
    #[test]fn duplicate_report_counts_once_and_availability_is_separate(){
        let mut h=new(); let a=go(&mut h,1);
        for _ in 0..3{h.observe(a,Observation::Receipt(Outcome::Defeat))}
        assert_eq!(h.resolved(),1);assert_eq!(h.state(),State::AwaitAvailable);
        h.observe(a,Observation::AliveAvailable);let b=go(&mut h,2);
        h.observe(a,Observation::ConfirmedSquadLost);assert_eq!(h.state(),State::Pending);
        h.observe(b,Observation::ConfirmedSquadLost);assert_eq!(h.state(),State::Ended(End::SquadLost));
        h.cancel();h.observe(b,Observation::AliveAvailable);assert_eq!(h.state(),State::Ended(End::SquadLost));
    }
    #[test]fn foreign_and_conflicting_evidence_does_not_authorize_next(){
        let mut h=new();let a=go(&mut h,1);
        for other in [Encounter{run:2,..a},Encounter{squad:3,..a},Encounter{target:40,..a}] {
            h.observe(other,Observation::ConfirmedSquadLost);assert_eq!(h.state(),State::Pending);
        }
        h.observe(a,Observation::Receipt(Outcome::Win));h.observe(a,Observation::Receipt(Outcome::Defeat));
        h.observe(a,Observation::AliveAvailable);assert_eq!(h.state(),State::Paused(Pause::Uncertain));
    }
    #[test]fn no_unknown_or_rally_target_no_missing_ready_evidence(){
        for (t,e,s,why) in [
            (Target::Unknown,Some(true),Some(true),Pause::NoTarget),
            (Target::Ordinary(0),Some(true),Some(true),Pause::NoTarget),
            (Target::Leader,Some(true),Some(true),Pause::NotSolo),
            (Target::Ordinary(1),None,Some(true),Pause::Uncertain),
            (Target::Ordinary(1),Some(true),None,Pause::Uncertain),
            (Target::Ordinary(1),Some(false),Some(true),Pause::NoEnergy)
        ] {
            let mut h=new();assert!(h.simulate_dispatch(t,e,s).is_none());
            assert_eq!(h.attempts(),0);assert_eq!(h.state(),State::Paused(why));
        }
    }
    #[test]fn no_second_dispatch_to_same_target(){
        let mut h=new();let a=go(&mut h,1);h.observe(a,Observation::Receipt(Outcome::Win));h.observe(a,Observation::AliveAvailable);
        assert!(h.simulate_dispatch(Target::Ordinary(1),Some(true),Some(true)).is_none());
        assert_eq!(h.attempts(),1);
    }
    #[test]fn command_reports_models_not_live_outcomes(){
        assert!(command(&[]).unwrap().contains("Походов: 3; подтверждённых исходов: 3 (побед: 2, поражений: 1)"));
        for (c,result) in [("cancel","отмене"),("closed","событие закончилось"),("unknown","неясны"),
            ("stamina","недостаточно энергии"),("receipt","ждём доступности"),("return","возвращается"),
            ("timeout","исход неизвестен"),("leader","сбора альянса"),("pending","не подтверждён")]{
            assert!(command(&[c]).unwrap().contains(result));
        }
        assert!(command(&["lost","2"]).unwrap().contains("защитный предел"));
        assert!(command(&["cap","64"]).unwrap().contains("Походов: 64"));
        for args in [vec!["x"],vec!["cap","0"],vec!["cap","65"],vec!["lost","4","5"]]{
            assert!(command(&args).is_err());
        }
    }
    #[test]fn wave_timer_is_never_an_outcome_or_an_action(){
        fn w(t:&str,x:u32,y:u32)->crate::Word{crate::Word{text:t.into(),x,y,w:20,h:10,confidence:95.0}}
        let mut words=vec![w("Alliance",600,490),w("Discovery",628,490)];
        words.extend(["Next","wave","of","Gold","Thief","arrives","in"].iter().enumerate().map(|(i,t)|w(t,380+25*i as u32,560)));
        let pixels=vec![255;1200*675*4];
        let f=|ws:&[crate::Word]|inspect(&Frame{width:1200,height:675,rgba:&pixels,words:ws});
        let panel=f(&words).unwrap();assert_eq!(panel.target,None);assert_eq!(panel.measurement,None);
        words[5].confidence=40.0;assert!(f(&words).is_none());
    }
}
