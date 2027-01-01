//! Cross-kingdom Covert Ops: local scenario model + read-only recognition.
//! No target coordinates, device calls, Telegram credentials or game input.
use std::num::NonZeroU32;
mod correlation;
pub use correlation::{COMPARE_USAGE, RANK_USAGE, GOODS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner { Other, SelfPlayer, Ally, Unknown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Availability { Ready, Running, Unknown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Key { server: NonZeroU32, operation: NonZeroU32 }
#[derive(Clone, Copy, Debug)]
struct Card {
    home: Option<NonZeroU32>, map: Option<NonZeroU32>, key: Option<Key>,
    owner: Owner, availability: Availability, remaining: Option<u16>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop { Home, Identity, NotOther, NoAttempts, Eligibility }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Scan, Blocked(Stop), WaitForTimer, Eligible, Pending,
    Confirmed, Rejected, Unresolved, Cancelled,
}
#[derive(Clone, Copy, Debug)]
enum Outcome { Receipt, Refused, StillInProgress, Disappeared }
struct Run { phase: Phase, pending: Option<Key>, home: Option<NonZeroU32>, inputs: u8, credits: u8 }

fn gate(card: Card) -> Result<(Key, Availability), Stop> {
    let home=card.home.ok_or(Stop::Identity)?;
    let map=card.map.ok_or(Stop::Identity)?;
    let key=card.key.ok_or(Stop::Identity)?;
    if home==key.server || home==map { return Err(Stop::Home); }
    if map!=key.server { return Err(Stop::Identity); }
    if card.owner!=Owner::Other { return Err(Stop::NotOther); }
    match card.remaining {
        Some(0)=>return Err(Stop::NoAttempts),
        None=>return Err(Stop::Eligibility),
        _=>{}
    }
    if card.availability==Availability::Unknown {return Err(Stop::Eligibility);}
    Ok((key,card.availability))
}

impl Run {
    fn new() -> Self { Self { phase: Phase::Scan, pending: None, home: None, inputs: 0, credits: 0 } }
    fn observe_card(&mut self, card: Card) {
        if !matches!(self.phase, Phase::Scan | Phase::WaitForTimer | Phase::Eligible) { return; }
        self.phase=match gate(card) {
            Err(why)=>{self.pending=None; Phase::Blocked(why)}
            Ok((key,Availability::Ready))=>{self.pending=Some(key);self.home=card.home;Phase::Eligible}
            Ok(_)=>{self.pending=None;Phase::WaitForTimer}
        };
    }
    // A second observation of this same operation is required immediately before a
    // simulated input. A card from a previous map cannot authorize a different box.
    fn attempt(&mut self, fresh: Card) {
        if self.phase!=Phase::Eligible {return;}
        self.phase=match gate(fresh) {
            Err(why)=>Phase::Blocked(why),
            Ok((key,_)) if self.pending!=Some(key) || fresh.home!=self.home=>Phase::Blocked(Stop::Identity),
            Ok((_,Availability::Ready))=>{self.inputs+=1;Phase::Pending}
            Ok(_)=>Phase::WaitForTimer
        };
        if self.phase!=Phase::Pending { self.pending=None; }
    }
    fn observe_result(&mut self, key: Option<Key>, outcome: Outcome) {
        if self.phase!=Phase::Pending || key!=self.pending || key.is_none() {return;}
        self.phase=match outcome {
            Outcome::Receipt=>{self.credits+=1;Phase::Confirmed},
            Outcome::Refused=>Phase::Rejected,
            Outcome::StillInProgress=>Phase::Pending,
            Outcome::Disappeared=>Phase::Unresolved
        };
    }
    fn cancel(&mut self) {
        if matches!(self.phase,Phase::Scan|Phase::WaitForTimer|Phase::Eligible|Phase::Pending) {
            self.phase=Phase::Cancelled;self.pending=None;
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DemoCase { Ready, Timer, Pending, Success, Defeat, Missing, Cancelled, Limit, Ally, Mine, UnknownOwner, UnknownState }
impl DemoCase {
    fn parse(s:&str)->Option<Self>{Some(match s {
        "ready"=>Self::Ready, "timer"=>Self::Timer, "pending"=>Self::Pending, "success"=>Self::Success,
        "lost"=>Self::Defeat,"missing"=>Self::Missing,"cancel"=>Self::Cancelled,"limit"=>Self::Limit,
        "ally"=>Self::Ally,"mine"=>Self::Mine,"unknown-owner"=>Self::UnknownOwner,"unknown-state"=>Self::UnknownState,
        _=>return None,
    })}
}
fn text(p:Phase)->&'static str {match p {
    Phase::Scan=>"Идёт проверка.",
    Phase::Blocked(Stop::Home)=>"Отказ: основной сервер. Налёт исключён.",
    Phase::Blocked(Stop::Identity)=>"Отказ: номера серверов или идентификатор операции не подтверждены.",
    Phase::Blocked(Stop::NotOther)=>"Отказ: это не подтверждённая операция другого, несоюзного игрока.",
    Phase::Blocked(Stop::NoAttempts)=>"Остановлено: доступных попыток нет.",
    Phase::Blocked(Stop::Eligibility)=>"Отказ: доступность или остаток попыток неизвестны.",
    Phase::WaitForTimer=>"Таймер ещё идёт. Операция не готова; новой попытки нет.",
    Phase::Eligible=>"Карточка готова; попытка ещё не начата.",
    Phase::Pending=>"Попытка начата; подтверждения нет. Повтор не выполняется.",
    Phase::Confirmed=>"Завершено: получена модельная квитанция именно этой операции.",
    Phase::Rejected=>"Завершено без награды: попытка явно отклонена.",
    Phase::Unresolved=>"Карточка пропала. Результат неизвестен; повтора и начисления нет.",
    Phase::Cancelled=>"Остановлено пользователем. Поздние результаты игнорируются.",
}}
pub fn demo(home:Option<u32>,target:Option<u32>,case:DemoCase)->String {
    let server=target.and_then(NonZeroU32::new);
    let key=server.map(|server|Key{server,operation:NonZeroU32::MIN});
    // Counter and operation ID belong solely to this original example.
    let card=Card { home:home.and_then(NonZeroU32::new), map:server,key,
        owner:match case {DemoCase::Ally=>Owner::Ally,DemoCase::Mine=>Owner::SelfPlayer,DemoCase::UnknownOwner=>Owner::Unknown,_=>Owner::Other},
        availability:match case {DemoCase::Timer=>Availability::Running,DemoCase::UnknownState=>Availability::Unknown,_=>Availability::Ready},
        remaining:Some(if case==DemoCase::Limit{0}else{1}),
    };
    let mut run=Run::new();
    run.observe_card(card);
    if case!=DemoCase::Ready {run.attempt(card);}
    match case {
        DemoCase::Pending=>run.observe_result(key,Outcome::StillInProgress),
        DemoCase::Success=>run.observe_result(key,Outcome::Receipt),
        DemoCase::Defeat=>run.observe_result(key,Outcome::Refused),
        DemoCase::Cancelled=>run.cancel(),
        DemoCase::Missing=>run.observe_result(key,Outcome::Disappeared),
        _=>{}
    }
    let id=|s:Option<NonZeroU32>|s.map(|n|format!("#{n}")).unwrap_or_else(||"?".into());
    format!("Стенд: чужая тайная операция. Основной сервер {}, сервер цели {}. {} Модельных попыток: {}; подтверждений добычи: {}. В игре действий нет.",id(card.home),id(server),text(run.phase),run.inputs,run.credits)
}
pub const USAGE:&str="Стенд: covert <свой сервер или ?> <сервер операции или ?> <ready|timer|pending|success|lost|missing|cancel|limit|ally|mine|unknown-owner|unknown-state>";
pub const CHECK_USAGE:&str="covert check <дом|?> <карта|?> <сервер владельца|?> <other|self|ally|?> <ready|timer|?> <остаток попыток|?>";
pub fn command(args:&[&str])->Result<String,&'static str>{
    if let Some((kind,tail))=args.split_first(){match *kind {
        "compare"=>return correlation::compare(tail),
        "rank"=>return correlation::rank(tail),
        _=>{}
    }}
    
    fn parse(s:&str)->Result<Option<u32>,&'static str> {
        if s=="?" {return Ok(None);}
        let s=s.strip_prefix('#').unwrap_or(s);
        if s.is_empty() || s.len()>10 || !s.bytes().all(|b|b.is_ascii_digit()) {return Err(USAGE);}
        s.parse::<NonZeroU32>().ok().map(|n|Some(n.get())).ok_or(USAGE)
    }
    if let ["check",home,map,owner_server,relation,state,attempts]=args {
        let home=parse(home)?.and_then(NonZeroU32::new);
        let map=parse(map)?.and_then(NonZeroU32::new);
        let owner_server=parse(owner_server)?.and_then(NonZeroU32::new);
        let owner=match *relation {"other"=>Owner::Other,"self"=>Owner::SelfPlayer,"ally"=>Owner::Ally,"?"=>Owner::Unknown,_=>return Err(CHECK_USAGE)};
        let availability=match *state {"ready"=>Availability::Ready,"timer"=>Availability::Running,"?"=>Availability::Unknown,_=>return Err(CHECK_USAGE)};
        let remaining=if *attempts=="?" {None} else {
            if attempts.is_empty() || attempts.len()>5 || !attempts.bytes().all(|b|b.is_ascii_digit()) {return Err(CHECK_USAGE);}
            Some(attempts.parse::<u16>().map_err(|_|CHECK_USAGE)?)
        };
        // This is a one-shot advisory check of supplied data, not a trusted observation
        // or a target key issued to the game. It creates no session and cannot dispatch.
        let card=Card {home,map,key:owner_server.map(|server|Key{server,operation:NonZeroU32::MIN}),owner,availability,remaining};
        let verdict=match gate(card) {
            Err(why)=>text(Phase::Blocked(why)), Ok((_,Availability::Ready))=>"По введённым данным: базовые условия совпали; допуск не доказан.",
            Ok(_)=>text(Phase::WaitForTimer),
        };
        return Ok(format!("Проверка условий без Android. {verdict} Ничего не отправлено. Проверьте текущую разрешённую группу, свежесть, общий лимит коробки и историю её взятия. Для сверки результата используйте compare."));
    }
    if args.first()==Some(&"check") {return Err(CHECK_USAGE);}
    let [a,b,c]=args else{return Err(USAGE)};
    Ok(demo(parse(a)?,parse(b)?,DemoCase::parse(c).ok_or(USAGE)?))
}

/// RU map view only. Header kingdom and map legend are independent from loot-card
/// OCR and geometry. No inferred home kingdom, enemy ownership or ready status.
pub(crate) fn inspect(f:&crate::Frame<'_>)->Option<crate::Finding>{
    if f.width>f.height { return inspect_gold_crop(f); }
    if f.width < 220 || f.height < 270 || !f.valid(){return None;}
    let zone=|w:&crate::Word,left:u32,top:u32,right:u32,bottom:u32|{
        let x=(w.x+w.w/2)*1000/f.width;let y=(w.y+w.h/2)*1000/f.height;
        (left..=right).contains(&x)&&(top..=bottom).contains(&y)&&w.confidence>=76.
    };
    let mut labels=f.words.iter().filter(|w|zone(w,300,0,700,110)&&w.text.strip_prefix('#').is_some_and(|s| 
        !s.is_empty() && s.len()<=10 && s.bytes().all(|b|b.is_ascii_digit()) && s.parse::<NonZeroU32>().is_ok()));
    let kingdom=labels.next()?;if labels.next().is_some(){return None;}
    let measurement=if kingdom.confidence>=90. {kingdom.text.strip_prefix('#')?.parse::<NonZeroU32>().ok().map(|n|crate::Measurement::CovertMapKingdom(n.get()))}else{None};
    let member=f.words.iter().find(|w|zone(w,620,170,999,410)&&w.text.to_lowercase()=="члены")?;
    let alliance=f.words.iter().find(|w|zone(w,620,170,999,425)&&w.text.to_lowercase()=="альянса")?;
    if member.x.abs_diff(alliance.x)>f.width/20 || alliance.y<=member.y || alliance.y-member.y>f.height/18 {return None;}
    let loot=f.words.iter().find(|w|zone(w,110,320,760,810)&&w.text.to_lowercase()=="добыча")?;
    let light_blue=|[r,g,b]:[u8;3]| r>=158&&r<=208 && g>r && b>g && b-r>=18 && b-r<=54;
    // Unoccluded interior of the observed pale-blue loot panel + violet header.
    let y=loot.y+loot.h/2;
    for offset in [2,3] {
        let x=loot.x+loot.w*offset;
        if !f.pixel(x,y).is_some_and(light_blue){return None;}
    }
    let header=f.pixel(loot.x+2*loot.w, loot.y.checked_sub(loot.h*3)?)?;
    if !(header[2]>header[0]&&header[0]>header[1]&&header[2]-header[1]>=28){return None;}
    Some(crate::Finding{scene:"Карта королевства: добыча тайной операции",
        detail:"Видна карточка добычи на карте. Номер карты не подтверждает сервер владельца, готовность или получение награды.",
        target:None,measurement})
}

/// Cropped original guide frame shows a five-star tan-header loot panel over a
/// map, one purple and three green item tiles. It lacks a reliable map header.
/// Do not infer the contents from icons, quest readiness, ownership or receipt.
fn inspect_gold_crop(f: &crate::Frame<'_>)->Option<crate::Finding> {
    if !f.valid() || f.width*100 < f.height*162 || f.width*100 > f.height*172 {return None;}
    if !f.words.iter().any(|w| {
        let x=(w.x+w.w/2)*1000/f.width;let y=(w.y+w.h/2)*1000/f.height;
        (45..=220).contains(&x) && (240..=330).contains(&y) && w.confidence>=86. && w.text.to_lowercase()=="добыча"
    }) {return None;}
    // Payment/receipt/dialog text vetoes a match, even if part of the old card
    // remains visible. In particular no generic loot label proves a result.
    if f.words.iter().any(|w|w.confidence>=65. && matches!(w.text.to_lowercase().as_str(),
        "купить"|"магазин"|"оплата"|"подтвердить"|"получено"|"отчёт"|"отчет"|"победа"|"reward"|"victory"|"report"|"purchase"|"confirm")) {
        return None;
    }
    let p=|x:u32,y:u32|f.pixel(f.width*x/1000,f.height*y/1000);
    let tan=|[r,g,b]:[u8;3]|r>=210&&g>=185&&b>=145&&r>g&&g>=b&&r-b>=18;
    let blue=|[r,g,b]:[u8;3]|r>=159&&r<=208&&g>r&&b>g&&b-r>=18&&b-r<=54;
    let purple=|[r,g,b]:[u8;3]|r>=105&&g<=115&&b>r&&b-r>=20&&r-g>=45;
    let green=|[r,g,b]:[u8;3]|g>=120&&g>r&&g>b&&g-r>=35&&r.abs_diff(b)<=55;
    for xy in [(447,159),(666,171)] {if !p(xy.0,xy.1).is_some_and(tan){return None;}}
    for xy in [(812,259),(860,416),(180,600)] {if !p(xy.0,xy.1).is_some_and(blue){return None;}}
    if !p(210,405).is_some_and(purple) {return None;}
    for xy in [(252,412),(421,412),(584,412)] {if !p(xy.0,xy.1).is_some_and(green){return None;}}
    Some(crate::Finding{scene:"Тайная операция: фрагмент карточки добычи",
        detail:"Видна панель предлагаемой добычи. Номер карты, владелец, доступность и получение награды не подтверждены.",
        target:None,measurement:None})
}

#[cfg(test)]
mod tests{
    use super::*;
    fn card()->Card{
        let id=|n|NonZeroU32::new(n);
        Card{home:id(3),map:id(8),key:Some(Key{server:id(8).unwrap(),operation:id(11).unwrap()}),owner:Owner::Other,availability:Availability::Ready,remaining:Some(2)}
    }
    #[test]fn same_unknown_mismatch_owner_purse_gate(){
        let c=card();
        for bad in [Card{map:c.home,..c},Card{home:None,..c},Card{key:None,..c},Card{map:NonZeroU32::new(9),..c},
            Card{map:None,..c},Card{owner:Owner::Ally,..c},Card{owner:Owner::SelfPlayer,..c},Card{owner:Owner::Unknown,..c},
            Card{remaining:None,..c},Card{remaining:Some(0),..c},Card{availability:Availability::Unknown,..c}]{
            assert!(gate(bad).is_err());let mut r=Run::new();r.observe_card(bad);r.attempt(c);assert_eq!(r.inputs,0);
        }
    }
    #[test]fn stale_changed_or_home_card_not_reused(){
        let c=card();let changed=Key{operation:NonZeroU32::new(12).unwrap(),..c.key.unwrap()};
        for stale in [Card{key:Some(changed),..c},Card{home:NonZeroU32::new(4),..c},Card{home:c.map,..c},Card{remaining:Some(0),..c}]{
            let mut r=Run::new();r.observe_card(c);r.attempt(stale);assert_eq!(r.inputs,0);
        }
    }
    #[test]fn timer_needs_new_ready_evidence(){
        let mut r=Run::new();let c=card();r.observe_card(Card{availability:Availability::Running,..c});
        r.attempt(c);assert_eq!(r.phase,Phase::WaitForTimer);assert_eq!(r.inputs,0);
        r.observe_card(c);r.attempt(c);assert_eq!(r.phase,Phase::Pending);assert_eq!(r.inputs,1);
    }
    #[test]fn outcome_is_target_bound_idempotent_and_never_credits_disappearance(){
        let c=card();
        for (out,phase,credits) in [(Outcome::Receipt,Phase::Confirmed,1),(Outcome::Disappeared,Phase::Unresolved,0),(Outcome::Refused,Phase::Rejected,0)]{
            let mut r=Run::new();r.observe_card(c);r.attempt(c);r.observe_result(c.key,Outcome::StillInProgress);
            r.attempt(c);r.observe_result(None,Outcome::Receipt);
            r.observe_result(Some(Key{operation:NonZeroU32::new(15).unwrap(),..c.key.unwrap()}),Outcome::Receipt);
            assert_eq!(r.phase,Phase::Pending);assert_eq!(r.credits,0);
            r.observe_result(c.key,out);r.observe_result(c.key,Outcome::Receipt);
            assert_eq!((r.phase,r.inputs,r.credits),(phase,1,credits));
        }
    }
    #[test]fn cancelled_run_is_not_credited(){
        let c=card();let mut r=Run::new();r.observe_card(c);r.attempt(c);r.cancel();
        r.observe_result(c.key,Outcome::Receipt);assert_eq!((r.phase,r.inputs,r.credits),(Phase::Cancelled,1,0));
    }
    #[test]fn command_reports_blocked_pending_and_credited_separately(){
        assert!(command(&["#24","024","success"]).unwrap().contains("Отказ: основной сервер"));
        assert!(command(&["?","28","success"]).unwrap().contains("Отказ: номера"));
        assert!(command(&["24","28","pending"]).unwrap().contains("подтверждений добычи: 0"));
        assert!(command(&["24","28","success"]).unwrap().contains("подтверждений добычи: 1"));
        assert!(command(&["0","28","success"]).is_err());
        assert!(command(&["24","28",""]).is_err());
    }
    #[test]fn no_map_without_legend_and_real_loot_panel(){
        let rgba=vec![200;320*480*4];
        let f=crate::Frame{width:320,height:480,rgba:&rgba,words:&[]};
        assert_eq!(inspect(&f),None);
    }

    #[test]fn map_kingdom_is_read_only_not_an_owner_or_receipt(){
        let word=|s:&str,x,y,w,h|crate::Word{text:s.into(),x,y,w,h,confidence:97.};
        let mut words=vec![word("#889",176,10,48,13),word("Члены",315,125,44,12),word("альянса",315,141,49,12),word("Добыча",90,250,46,12)];
        let mut pixels=[40,80,40,255].repeat(400*500);
        for (x,y,color) in [(182,256,[185,201,219,255]),(228,256,[185,201,219,255]),(182,214,[176,145,212,255])]{
            let i=(400*y+x)*4;pixels[i..i+4].copy_from_slice(&color);
        }
        let classify=|w:&[crate::Word]|inspect(&crate::Frame{width:400,height:500,rgba:&pixels,words:w});
        let f=classify(&words).unwrap();assert_eq!(f.target,None);
        assert_eq!(f.measurement,Some(crate::Measurement::CovertMapKingdom(889)));
        words[0].confidence=84.;assert_eq!(classify(&words).unwrap().measurement,None);
        words[0].text="O889".into();assert_eq!(classify(&words),None);
        words[0].text="#889".into();words.push(word("#998",130,11,45,13));assert_eq!(classify(&words),None);
    }

    #[test]fn check_home_map_and_owner_separately(){
        assert!(command(&["check","112","137","137","other","ready","1"]).unwrap().contains("базовые условия совпали"));
        for (map,owner,rel,state,n) in [("137","112","other","ready","1"),("112","137","other","ready","1"),("137","342","other","ready","1"),("137","?","other","ready","1"),("137","137","?","ready","1"),("137","137","other","?","1"),("137","137","other","ready","0"),("137","137","other","ready","?")] {
            assert!(!command(&["check","112",map,owner,rel,state,n]).unwrap().contains("базовые условия совпали"));
        }
        assert!(command(&["check","112","137","137","other","timer","1"]).unwrap().contains("Таймер"));
        assert!(command(&["check","112","137","137","other","ready","-3"]).is_err());
    }
}
