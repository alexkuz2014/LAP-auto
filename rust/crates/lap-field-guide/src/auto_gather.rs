//! Offline, deterministic model of ordinary world-map gathering. No timers,
//! device handles, account data or network. A timer ending is not a receipt.
use crate::gathering_plan::{plan_site, Decision, Resource, SiteStatus};

pub const USAGE: &str = "Стенд сбора: [grain:250,timber:150,herb:50] [complete|pending|unknown|cancel|lost] [1..32]. Порядок задаёт приоритет; числа — целевые модельные остатки.";
const MAX_TRIPS: u8 = 32;
const MAX_GOAL: u64 = 1_000_000;
const DEFAULT: &str = "grain:250,timber:150,herb:50";

fn slot(r: Resource) -> usize {
    match r { Resource::Grain => 0, Resource::Timber => 1, Resource::Herb => 2 }
}
fn goals(raw: &str) -> Result<Vec<(Resource, u64)>, &'static str> {
    if raw.is_empty() || raw.len() > 96 { return Err(USAGE); }
    let mut result = Vec::new();
    for pair in raw.split(',') {
        let (key, units) = pair.split_once(':').ok_or(USAGE)?;
        let r = match key { "grain" => Resource::Grain, "timber" => Resource::Timber, "herb" => Resource::Herb, _ => return Err(USAGE) };
        let n = units.parse::<u64>().map_err(|_| USAGE)?;
        if !units.bytes().all(|b| b.is_ascii_digit()) || !(1..=MAX_GOAL).contains(&n) || result.iter().any(|(x, _)| *x == r) { return Err(USAGE); }
        result.push((r, n));
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase { Idle, Outbound, Gathering, Returning, Complete, Limit, NoSite, Cancelled, Unknown, Lost }
impl Phase {
    fn ru(self) -> &'static str {
        match self {
            Self::Idle => "отряд свободен",
            Self::Outbound => "в пути к точке; не окончено",
            Self::Gathering => "собирает; не окончено",
            Self::Returning => "возвращается; не окончено",
            Self::Complete => "все выбранные цели достигнуты",
            Self::Limit => "лимит походов; цели ещё не достигнуты",
            Self::NoSite => "нет подтверждённой свободной точки; ожидание без отправки",
            Self::Cancelled => "остановлено пользователем; незавершённое не начислено",
            Self::Unknown => "пауза: результат не подтверждён",
            Self::Lost => "отряд потерян; цикл остановлен",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket { id: u8, resource: Resource, cap: u64, before: u64 }

#[derive(Clone, Copy)]
enum Signal {
    Arrived, GoingHome, // Explicit transitions; not time estimates.
    Receipt { resource: Resource, delivered: u64, city_after: u64 },
    Inconclusive, SquadLost,
}
struct Model {
    goals: Vec<(Resource, u64)>, stock: [u64; 3], sites: [(SiteStatus, u64); 3],
    limit: u8, sent: u8, verified: u8, active: Option<Ticket>, phase: Phase,
}
impl Model {
    fn new(goals: Vec<(Resource, u64)>, limit: u8) -> Self {
        Self { goals, stock: [0; 3], sites: [(SiteStatus::Free, 1_000_000); 3],
               limit, sent: 0, verified: 0, active: None, phase: Phase::Idle }
    }
    fn settled(&mut self) {
        self.phase = if self.goals.iter().all(|(r,n)| self.stock[slot(*r)] >= *n) { Phase::Complete }
        else if self.sent >= self.limit { Phase::Limit } else { Phase::Idle };
    }
    // A selected site capacity and available load of 100 units are fixture data,
    // not game defaults. The real map planner allows a full load past the goal.
    fn begin(&mut self) -> Option<Ticket> {
        if self.phase != Phase::Idle || self.active.is_some() { return None; }
        self.settled();
        if self.phase != Phase::Idle { return None; }
        for &(r, goal) in &self.goals {
            let i = slot(r);
            let (status, remaining) = self.sites[i];
            let plan = plan_site(r, self.stock[i], goal, remaining, 100, status, true);
            if plan.decision != Decision::Estimate { continue; }
            self.sent += 1;
            let ticket = Ticket { id: self.sent, resource: r, cap: plan.pickup_cap, before: self.stock[i] };
            self.active = Some(ticket); self.phase = Phase::Outbound; return Some(ticket);
        }
        self.phase = Phase::NoSite; None
    }
    fn cancel(&mut self) {
        if matches!(self.phase, Phase::Idle|Phase::Outbound|Phase::Gathering|Phase::Returning|Phase::Unknown|Phase::NoSite) {
            self.phase = Phase::Cancelled;
        }
    }
    fn observe(&mut self, id: u8, observation: Signal) {
        let Some(t) = self.active else { return };
        if id != t.id || !matches!(self.phase, Phase::Outbound|Phase::Gathering|Phase::Returning) { return; }
        match observation {
            Signal::SquadLost => self.phase = Phase::Lost,
            Signal::Inconclusive => self.phase = Phase::Unknown,
            Signal::Arrived if self.phase == Phase::Outbound => self.phase = Phase::Gathering,
            Signal::GoingHome if self.phase == Phase::Gathering => self.phase = Phase::Returning,
            Signal::Receipt { resource, delivered, city_after } if self.phase == Phase::Returning => {
                let i = slot(t.resource);
                if resource != t.resource || delivered == 0 || delivered > t.cap ||
                    t.before != self.stock[i] || t.before.checked_add(delivered) != Some(city_after) {
                    self.phase = Phase::Unknown; return;
                }
                // A receipt is consumed exactly once, and only for this trip.
                self.stock[i] = city_after; self.sites[i].1 -= delivered;
                self.active = None; self.verified += 1; self.settled();
            }
            // Repeated stage samples do not send another squad or credit stock.
            Signal::Arrived if self.phase == Phase::Gathering => (),
            Signal::GoingHome if self.phase == Phase::Returning => (),
            _ => self.phase = Phase::Unknown,
        }
    }
}

/// Same pure entry point for the Windows, Telegram and CLI demo routes.
/// Runs at most 32 synthetic trips. All output explicitly identifies the model.
pub fn command(args: &[&str]) -> Result<String, &'static str> {
    if args.len() > 3 { return Err(USAGE); }
    let goals = goals(args.first().copied().unwrap_or(DEFAULT))?;
    let scenario = args.get(1).copied().unwrap_or("complete");
    if !matches!(scenario, "complete"|"pending"|"unknown"|"cancel"|"lost") { return Err(USAGE); }
    let raw_limit = args.get(2).copied().unwrap_or("32");
    let limit = raw_limit.parse::<u8>().map_err(|_| USAGE)?;
    if !raw_limit.bytes().all(|b| b.is_ascii_digit()) || !(1..=MAX_TRIPS).contains(&limit) { return Err(USAGE); }
    let mut model = Model::new(goals, limit);
    let mut last = None;
    while let Some(t) = model.begin() {
        last = Some(t.resource);
        model.observe(t.id, Signal::Arrived);
        match scenario {
            "pending" => break,
            "unknown" => model.observe(t.id, Signal::Inconclusive),
            "cancel" => model.cancel(),
            "lost" => model.observe(t.id, Signal::SquadLost),
            _ => {
                model.observe(t.id, Signal::GoingHome);
                model.observe(t.id, Signal::Receipt { resource: t.resource, delivered: t.cap, city_after: t.before + t.cap });
            }
        }
    }
    let summary = model.goals.iter().map(|(r, goal)| format!("{}: {} / {}", r.name_ru(), model.stock[slot(*r)], goal)).collect::<Vec<_>>().join("; ");
    Ok(format!("Стенд · мировой автосбор (не игра). {}. Походов: {}; возвратов с проверкой остатка: {}. Последняя цель: {}. Запас / цель: {}. В игре отряд не отправлен.",
        model.phase.ru(), model.sent, model.verified, last.map(Resource::name_ru).unwrap_or("нет"), summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn active() -> (Model, Ticket) {
        let mut m = Model::new(goals("herb:150,grain:60").unwrap(), 10);
        let t = m.begin().unwrap(); (m,t)
    }
    fn home(m:&mut Model, t:Ticket) {
        m.observe(t.id,Signal::Arrived); m.observe(t.id,Signal::GoingHome);
    }
    fn receipt(t:Ticket) -> Signal {
        Signal::Receipt { resource:t.resource, delivered:t.cap, city_after:t.before+t.cap }
    }
    #[test] fn only_a_verified_matched_return_credits_and_priority_is_stable() {
        let (mut m,t) = active();
        assert_eq!(t.resource, Resource::Herb);
        assert!(m.begin().is_none()); home(&mut m,t); assert_eq!(m.stock,[0;3]);
        m.observe(99,receipt(t)); assert_eq!(m.phase,Phase::Returning);
        m.observe(t.id,receipt(t)); m.observe(t.id,receipt(t));
        assert_eq!(m.stock,[0,0,100]); assert_eq!(m.verified,1);
        let t2=m.begin().unwrap(); assert_eq!(t2.resource,Resource::Herb);
        m.observe(t.id,Signal::SquadLost); home(&mut m,t2); m.observe(t2.id,receipt(t2));
        let t3=m.begin().unwrap(); assert_eq!(t3.resource,Resource::Grain);
    }
    #[test] fn terminal_and_ambiguous_evidence_never_dispatches_again() {
        for (signal,phase) in [(Signal::SquadLost,Phase::Lost),(Signal::Inconclusive,Phase::Unknown)] {
            let (mut m,t)=active(); m.observe(t.id,signal); home(&mut m,t); m.observe(t.id,receipt(t));
            assert_eq!(m.phase,phase); assert!(m.begin().is_none()); assert_eq!(m.stock,[0;3]);
        }
        let (mut m,t)=active(); home(&mut m,t); m.cancel(); m.observe(t.id,receipt(t));
        assert_eq!(m.phase,Phase::Cancelled); assert_eq!(m.stock,[0;3]);
    }
    #[test] fn pending_or_invalid_receipts_do_not_credit() {
        for s in [Signal::Receipt{resource:Resource::Grain,delivered:100,city_after:100},
                  Signal::Receipt{resource:Resource::Herb,delivered:101,city_after:101},
                  Signal::Receipt{resource:Resource::Herb,delivered:50,city_after:100}] {
            let (mut m,t)=active(); home(&mut m,t); m.observe(t.id,s);
            assert_eq!(m.phase,Phase::Unknown); assert_eq!(m.verified,0); assert_eq!(m.stock,[0;3]);
        }
        let (mut m,t)=active(); m.observe(t.id,receipt(t)); assert_eq!(m.phase,Phase::Unknown);
    }
    #[test] fn no_marches_to_occupied_unknown_or_empty_sites() {
        let mut m=Model::new(goals(DEFAULT).unwrap(),5);
        m.sites=[(SiteStatus::Occupied,500),(SiteStatus::Unknown,400),(SiteStatus::Free,0)];
        assert!(m.begin().is_none()); assert_eq!(m.phase,Phase::NoSite); assert_eq!(m.sent,0);
    }
    #[test] fn usable_lower_priority_site_and_partial_receipt() {
        let mut m=Model::new(goals("herb:600,grain:99").unwrap(), 3); m.sites[2].0=SiteStatus::Unknown;
        let t=m.begin().unwrap(); assert_eq!(t.resource,Resource::Grain); home(&mut m,t);
        m.observe(t.id,Signal::Receipt{resource:t.resource,delivered:43,city_after:43});
        assert_eq!(m.stock,[43,0,0]); assert_eq!(m.phase,Phase::Idle);
    }
    #[test] fn entry_point_supports_default_target_or_limits_and_stopping_conditions() {
        assert!(command(&[]).unwrap().contains("все выбранные цели достигнуты"));
        assert!(command(&["grain:1000","complete","2"]).unwrap().contains("лимит походов"));
        assert!(command(&["grain:1000","pending"]).unwrap().contains("не окончено"));
        assert!(command(&["grain:1000","lost"]).unwrap().contains("потерян"));
        assert!(command(&["grain:1000","cancel"]).unwrap().contains("остановлено пользователем"));
        assert!(command(&["grain:1000","unknown"]).unwrap().contains("не подтверждён"));
    }
    #[test] fn reject_bad_input() {
        for args in [vec!["grain:0"],vec!["grain:1,grain:2"],vec!["diamond:5"],vec!["herb:1000001"],
                     vec!["grain:1","x"],vec!["grain:1","complete","33"],vec!["grain:8","complete","0"]] {
            assert!(command(&args).is_err());
        }
    }
}

/// Recognizes the measured layout of a *world node detail card*, not a march.
/// The original player screenshot is documented in docs/gameplay/auto-gather.md.
/// A ratio, level, or timer in another panel is insufficient. No OCR free text
/// is echoed, no resource balance is inferred and no action target is returned.
pub fn inspect(f: &crate::Frame<'_>) -> Option<crate::Finding> {
    if !f.valid() || f.width < 225 || f.height < f.width || f.height > 3*f.width ||
        f.words.iter().any(|w| w.confidence >= 60. && matches!(w.text.to_ascii_lowercase().as_str(),
            "purchase"|"checkout"|"login"|"buy"|"password"|"confirm"|"depart")) { return None; }
    let fraction = |s: &str| {
        let Some((a,b))=s.split_once('/') else {return false;};
        let num=|n:&str| n.len()>=3 && n.len()<=10 && n.bytes().all(|c| c.is_ascii_digit());
        num(a) && num(b) && a.parse::<u64>().unwrap_or(u64::MAX)<=b.parse::<u64>().unwrap_or(0)
            && b.parse::<u64>().unwrap_or(0)>0
    };
    let mut hits=0;
    for lv in f.words.iter().filter(|w| w.confidence >= 68. && w.text.to_ascii_lowercase().strip_prefix("lv.").is_some_and(|s| {
        !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) && s.parse::<u16>().is_ok_and(|n|(1..=10).contains(&n))
    })) {
        let (lx,ly)=(lv.x+lv.w/2, lv.y+lv.h/2);
        for bar in f.words.iter().filter(|w| w.confidence >= 59. && fraction(&w.text)) {
            let (qx,qy)=(bar.x+bar.w/2,bar.y+bar.h/2);
            let d=qy.saturating_sub(ly);
            if !(f.width*65/1000..=f.width*16/100).contains(&d) ||
                !(d..=4*d).contains(&qx.saturating_sub(lx)) {continue;}
            let col=|x,y| f.pixel(x,y).unwrap_or([0;3]);
            let (bx,by)=(lx+3*d/4,qy+32*d/10);
            if bx>=f.width || by>=f.height {continue;}
            let mut green=0; let mut pale=0; let mut blue=0; let mut white=0;
            for k in 0..10 {
                // Pixel samples on the filled portion left of the printed ratio.
                let [r,g,b]=col(bar.x.saturating_sub((k+1)*d/8),qy);
                if g>110 && g>r.saturating_add(38) && g>b.saturating_add(35){green+=1;}
                // Blank margin below the reserve strip, inside the node card.
                let [r,g,b]=col(lx+(k+1)*d/8,qy+d*3/4);
                if r>130 && g>=r && b>=g && b-r<80 {pale+=1;}
            }
            // Blue circular hammer glyph below the card, with pale internal strokes.
            for iy in -5..=5 {for ix in -5..=5 {
                let x=(bx as i32+ix*d as i32/12).max(0) as u32;
                let y=(by as i32+iy*d as i32/12).max(0) as u32;
                let [r,g,b]=col(x,y);
                if b>120 && g>r.saturating_add(35) && b>g.saturating_add(35) {blue+=1;}
                if r>168 && g>=r && b>=g && b-r<75 {white+=1;}
            }}
            if green>=5 && pale>=4 && blue>=16 && white>=3 {hits+=1;}
        }
    }
    (hits==1).then_some(crate::Finding{scene:"Мировой сбор · карточка точки",
        detail:"Видна карточка точки с уровнем и полосой остатка. Это не доказательство отправки, окончания сбора, возвращения отряда или начисления ресурсов.", target:None,measurement:None})
}

#[cfg(test)]
mod card_tests {
    use super::*;
    use crate::{Frame, Word};
    #[test]
    fn level_and_capacity_are_not_sufficient_evidence() {
        let w = 400;
        let h = 620;
        let px = vec![255; w*h*4];
        let words = [
            Word {text: "Lv.10".into(), x:155, y:200, w:42, h:12,confidence:95.},
            Word {text: "2160000/2160000".into(), x:220, y:249, w:105, h:12,confidence:96.},
        ];
        let f=Frame {width:w as u32,height:h as u32,rgba:&px,words:&words};
        assert!(inspect(&f).is_none());
    }
}
