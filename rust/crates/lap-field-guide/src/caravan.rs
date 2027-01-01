//! Player-caravan scouting and an entirely local rehearsal. This module has no
//! emulator, transport, coordinates or input capability. The displayed manifest
//! is a ranking signal; winning does not guarantee any particular cargo.
use crate::{Finding, Frame};
mod history;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Good { Shard, Antitoxin, Grain, Timber, Herb, Resources, Coin, Order, Gear }
impl Good {
    pub const ALL: [Self; 9] = [Self::Shard, Self::Antitoxin, Self::Grain, Self::Timber,
        Self::Herb, Self::Resources, Self::Coin, Self::Order, Self::Gear];
    pub fn id(self) -> &'static str { match self {
        Self::Shard=>"shard", Self::Antitoxin=>"antitoxin", Self::Grain=>"grain",
        Self::Timber=>"timber", Self::Herb=>"herb", Self::Resources=>"resources",
        Self::Coin=>"coin", Self::Order=>"order", Self::Gear=>"gear",
    }}
    pub fn label(self) -> &'static str { match self {
        Self::Shard=>"UR-осколок", Self::Antitoxin=>"ящик противоядия", Self::Grain=>"зерно",
        Self::Timber=>"древесина", Self::Herb=>"травы", Self::Resources=>"набор ресурсов",
        Self::Coin=>"монета альянса", Self::Order=>"тайный приказ", Self::Gear=>"ящик снаряжения",
    }}
    fn parse(s: &str) -> Option<Self> { Self::ALL.into_iter().find(|g| g.id()==s) }
}

pub const KEYS: &str = "shard, antitoxin, grain, timber, herb, resources, coin, order, gear";
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Owner { Foreign, Own, Ally, Unknown }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Availability { Open, Protected, Arrived, Unknown }
#[derive(Clone, Debug)]
pub struct Candidate {
    pub id: u32,
    pub owner: Owner,
    pub state: Availability,
    /// False for stale OCR, a hidden slot or uncertain item/quantity.
    pub complete_fresh_manifest: bool,
    /// Amounts are comparable only *within* a good; do not sum mixed currencies.
    pub cargo: [u32;9],
}
fn prefs(raw: &str) -> Result<Vec<Good>, &'static str> {
    if raw.len()>100 { return Err("Список предпочтений слишком длинный."); }
    let mut res=Vec::new();
    for word in raw.split(',') {
        let good=Good::parse(word).ok_or("Неизвестный вид груза.")?;
        if res.contains(&good) {return Err("Ресурс повторяется в приоритетах.");}
        res.push(good);
    }
    Ok(res)
}
/// Stable lexicographic ranking. Ties use the smaller scenario ID. Ambiguous
/// duplicate IDs reject both versions, including when one version is protected.
pub fn rank<'a>(cards: &'a [Candidate], priorities: &[Good]) -> Option<&'a Candidate> {
    if cards.len()>32 || priorities.is_empty() || priorities.len()>Good::ALL.len()
        || priorities.iter().enumerate().any(|(i,g)| priorities[..i].contains(g)) {return None;}
    cards.iter().filter(|c| c.id!=0 && c.owner==Owner::Foreign && c.state==Availability::Open
        && c.complete_fresh_manifest && cards.iter().filter(|b| b.id==c.id).count()==1
        && priorities.iter().any(|g|c.cargo[*g as usize]>0)).max_by(|a,b|{
        priorities.iter().map(|g|a.cargo[*g as usize]).cmp(priorities.iter().map(|g|b.cargo[*g as usize]))
            .then_with(||b.id.cmp(&a.id))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End { Waiting, Won(Good,u32), Lost, Unknown, Cancelled }
#[derive(Clone, Copy)]
enum Signal { Marching, Victory(Good,u32), Defeat, Missing }
/// One already-issued model order. Receipts must match its target and a newer
/// observation. Unrelated receipts, including stale victories, cannot settle it.
struct Flight { target:u32, sequence:u32, polls:u8, status:End, shown:[u32;9] }
impl Flight {
    fn open(c:&Candidate)->Self {
        Self{target:c.id,sequence:0,polls:0,status:End::Waiting,shown:c.cargo}
    }
    fn observe(&mut self, id:u32, seq:u32, sig:Signal) {
        if self.status!=End::Waiting || seq<=self.sequence || id!=self.target {return}
        self.sequence=seq;
        self.polls+=1;
        self.status=match sig {
            Signal::Victory(g,q) if q>0 && q<=self.shown[g as usize] => End::Won(g,q),
            Signal::Victory(..) => End::Unknown,
            Signal::Defeat=>End::Lost, Signal::Missing=>End::Unknown,
            Signal::Marching if self.polls>=8=>End::Unknown,
            Signal::Marching=>End::Waiting,
        };
    }
    fn cancel(&mut self) { if self.status==End::Waiting {self.status=End::Cancelled;} }
}

fn model_candidates()->Vec<Candidate> {
    let candidate=|id,cargo| Candidate {id,owner:Owner::Foreign,state:Availability::Open,complete_fresh_manifest:true,cargo};
    vec![candidate(11,[3,0,50,5,0,1,1,0,0]),candidate(12,[0,3,7,90,5,0,1,2,1]),
        candidate(13,[1,1,12,8,90,3,7,1,4]),
        Candidate{owner:Owner::Own,..candidate(14,[999;9])},
        Candidate{state:Availability::Protected,..candidate(15,[999;9])}]
}
fn scout(args:&[&str])->Result<String,&'static str>{
    if args.len()<2 || args.len()>33 {return Err("rank ПРИОРИТЕТЫ ID/отношение/статус/груз (до 32 карточек)");}
    let priorities=prefs(args[0])?;
    let mut cards=Vec::new();
    for raw in &args[1..] {
        if raw.len()>200 {return Err("Слишком длинная карточка.");}
        let mut f=raw.split('/');
        let id=f.next().and_then(|v|v.parse::<u32>().ok()).filter(|v|*v>0).ok_or("ID: положительное число.")?;
        let owner=match f.next(){Some("foreign")=>Owner::Foreign,Some("own")=>Owner::Own,Some("ally")=>Owner::Ally,Some("unknown")=>Owner::Unknown,_=>return Err("Отношение: foreign/own/ally/unknown.")};
        let state=match f.next(){Some("open")=>Availability::Open,Some("protected")=>Availability::Protected,Some("arrived")=>Availability::Arrived,Some("unknown")=>Availability::Unknown,_=>return Err("Статус: open/protected/arrived/unknown.")};
        let items=f.next().ok_or("Нет груза.")?;
        if f.next().is_some(){return Err("Лишнее поле карточки.");}
        let mut cargo=[0;9];
        if items!="?" {
            for pair in items.split('+') {
                let (key,q)=pair.split_once(':').ok_or("Груз: тип:число+тип:число.")?;
                let g=Good::parse(key).ok_or("Неизвестный вид груза.")?;
                if cargo[g as usize]!=0{return Err("Повтор вида груза.");}
                cargo[g as usize]=q.parse::<u32>().ok().filter(|v|*v>0).ok_or("Неизвестное количество груза.")?;
            }
        }
        cards.push(Candidate{id,owner,state,complete_fresh_manifest:items!="?",cargo});
    }
    Ok(match rank(&cards,&priorities){
        None=>"Разбор карточек: подходящих подтверждённых чужих караванов нет. Ничего не отправлено.".into(),
        Some(c)=>format!("Разбор введённых карточек: караван #{}. Приоритетный груз: {}. Это состав груза, а не гарантированная добыча; отряд не отправлен.",c.id,show(c,&priorities)),
    })
}
fn show(c:&Candidate, priorities:&[Good])->String {
    priorities.iter().filter(|g|c.cargo[**g as usize]>0).map(|g|format!("{} ×{}",g.label(),c.cargo[*g as usize])).collect::<Vec<_>>().join(", ")
}
/// ["shard,antitoxin", "win"|"loss"|"pending"|"unknown"|"cancel"|"empty"] or
/// ["rank","grain,timber","7/foreign/open/grain:3+timber:2", ...].
pub fn command(args: &[&str])->Result<String,&'static str>{
    if let Some((&"rank",tail))=args.split_first(){return scout(tail)}
    if args.len()>2{return Err("Караваны: список приоритетов через запятую и исход стенда.");}
    let priorities=prefs(args.first().copied().unwrap_or("shard,antitoxin"))?;
    let mode=args.get(1).copied().unwrap_or("win");
    if !matches!(mode,"win"|"loss"|"pending"|"unknown"|"cancel"|"empty"){return Err("Исход: win, loss, pending, unknown, cancel, empty.");}
    let mut cards=model_candidates();
    if mode=="empty" { for c in &mut cards {c.complete_fresh_manifest=false;} }
    let Some(c)=rank(&cards,&priorities) else{return Ok("Стенд караванов: подходящей карточки нет. Модельных отправок: 0.".into());};
    let mut flight=Flight::open(c);
    flight.observe(c.id,1,Signal::Marching);
    match mode {
        // The modeled receipt deliberately need not be the highest-priority good.
        // Coins exist in every eligible demo manifest; only the receipt is reported.
        "win"=>flight.observe(c.id,2,Signal::Victory(Good::Coin,1)),
        "loss"=>flight.observe(c.id,2,Signal::Defeat),
        "unknown"=>flight.observe(c.id,2,Signal::Missing),
        "cancel"=>flight.cancel(),_=>{}
    }
    let end=match flight.status {
        End::Won(g,q)=>format!("Победа подтверждена модельным отчётом: {} ×{q}.",g.label()),
        End::Lost=>"Поражение подтверждено модельным отчётом. Награда не начислена.".into(),
        End::Waiting=>"Не закончено: отряд в пути, отчёта нет. Повторная отправка запрещена.".into(),
        End::Unknown=>"Исход неизвестен: отчёт не подтверждён. Пауза без повторной отправки.".into(),
        End::Cancelled=>"Остановлено пользователем. Исход похода не подтверждён.".into(),
    };
    Ok(format!("Стенд караванов · #{} · груз по приоритету: {}. Модельных отправок: 1. {} В игре ничего не нажато.",c.id,show(c,&priorities),end))
}

fn term(w:&crate::Word,s:&str)->bool {
    w.confidence>=70.0 && w.text.trim_matches(|c:char|!c.is_alphanumeric()).eq_ignore_ascii_case(s)
}
fn band(f:&Frame<'_>, s:&str,x0:u32,x1:u32,y0:u32,y1:u32)->bool{
    f.words.iter().any(|w|{let x=(w.x+w.w/2)*1000/f.width;let y=(w.y+w.h/2)*1000/f.height;
        (x0..=x1).contains(&x)&&(y0..=y1).contains(&y)&&term(w,s)})
}

fn occluded(f:&Frame<'_>)->bool {
    f.words.iter().any(|w| w.confidence>=65.0 && {
        let v = w.text.to_lowercase();
        let token=v.trim_matches(|c:char|!c.is_alphanumeric());
        ["shop","buy","purchase","confirm","payment","cancel","upgrade","checkout","price","store",
            "магазин","купить","покупка","оплата","отмена","подтвердить"].contains(&token)
            || w.text.contains(['$','€','₽','£','¥'])
    })
}
fn panel(f:&Frame<'_>) -> bool {
    if !f.valid() || f.width*100 < f.height*139 || f.width*100 > f.height*157 || occluded(f) {return false;}
    let sample=|x:u32,y:u32|f.pixel(f.width*x/1000,f.height*y/1000);
    for (x,y) in [(400,830),(600,880)] {
        let Some([r,g,b])=sample(x,y) else{return false;};
        if r<145||i16::from(r)-i16::from(g)<70||i16::from(g)-i16::from(b)<10 {return false;}
    }
    for (x,y) in [(160,850),(800,920),(900,280),(850,320)] {
        let Some([r,g,b])=sample(x,y) else{return false;};
        if r<145||g<155||b<160||r.abs_diff(b)>45||g.abs_diff(b)>25 {return false;}
    }
    let position=|w:&crate::Word,x0,x1,y0,y1|{
        let x=(w.x+w.w/2)*1000/f.width;let y=(w.y+w.h/2)*1000/f.height;
        (x0..=x1).contains(&x)&&(y0..=y1).contains(&y)
    };
    f.words.iter().any(|w|w.confidence>=84.0 && position(w,225,440,148,275)
        && w.text.strip_prefix('#').is_some_and(|s|!s.is_empty()&&s.len()<=5&&s.bytes().all(|c|c.is_ascii_digit())&&s.parse::<u32>().is_ok_and(|n|n>0)))
        && f.words.iter().any(|w|w.confidence>=75.0&&position(w,580,830,148,275)
            && w.text.trim_end_matches('.').to_lowercase()=="ур")
}
/// Confirm only the printed button on the observed, cropped Russian manifest.
/// The black-on-white crop comes from the current pixels, not injected text.
/// No names, quantities or server claims are extracted from a guessed card.
pub(crate) fn supplement(f:&Frame<'_>, provider:&lap_screen_text::TesseractProvider)->Vec<crate::Word> {
    if !panel(f){return vec![];}
    let x=f.width*390/1000;let y=f.height*815/1000;
    let cw=f.width*616/1000-x;let ch=f.height*924/1000-y;
    let ow=cw.saturating_mul(4).min(1000);
    if cw==0||ch==0||ow==0{return vec![];}
    let oh=(u64::from(ch)*u64::from(ow)/u64::from(cw)).max(1) as u32;
    if u64::from(ow)*u64::from(oh)>lap_screen_text::MAX_CROP_PIXELS{return vec![];}
    let roi=image::RgbaImage::from_fn(ow,oh,|u,v|{
        let [r,g,b]=f.pixel(x+u*cw/ow,y+v*ch/oh).unwrap_or([0,0,0]);
        let lum=u32::from(r)*299 + u32::from(g)*587 + u32::from(b)*114;
        let z=if lum>190_000 {0} else {255};image::Rgba([z,z,z,255])
    });
    let Ok(s)=lap_screen_text::Frame::new(1,ow,oh,lap_screen_text::PixelFormat::Rgba8,roi.as_raw())else{return vec![];};
    let Ok(r)=lap_screen_text::recognize(&s,lap_screen_text::Rect{x:0,y:0,width:ow,height:oh},Some(provider),lap_screen_text::Approval::ReadOneCrop)else{return vec![];};
    r.lines.into_iter().flat_map(|l|l.words).filter(|w|w.confidence>=80.0&&matches!(w.text.to_lowercase().as_str(),"грабеж"|"грабёж")).map(|w|{
        let a=w.bounds;let left=a.x*cw/ow;let top=a.y*ch/oh;
        crate::Word{text:w.text,confidence:w.confidence,x:x+left,y:y+top,
            w:((a.x+a.width)*cw).div_ceil(ow)-left,h:((a.y+a.height)*ch).div_ceil(oh)-top}
    }).collect()
}
/// English Other's Caravan directory. This is NOT a cargo card or combat result.
/// Deliberately never concludes ownership/server from the checkbox or wagon color.
pub(crate) fn inspect(f:&Frame<'_>)->Option<Finding>{
    if f.valid() && f.width>f.height {
        let button=f.words.iter().any(|w|w.confidence>=80.0&&matches!(w.text.to_lowercase().as_str(),"грабеж"|"грабёж")&&{
            let x=(w.x+w.w/2)*1000/f.width;let y=(w.y+w.h/2)*1000/f.height;
            (390..=616).contains(&x)&&(815..=924).contains(&y)
        });
        return (button && panel(f)).then_some(Finding{measurement:None,scene:"Караван: карточка груза",detail:"Виден префикс сервера и кнопка грабежа. Это предложение груза, не боевой отчёт. Количество и доступность не подтверждены.",target:None});
    }
    if !f.valid() || f.height<=f.width || occluded(f){return None;}
    if let Some(history)=history::inspect(f){return Some(history);}
    let anchors=band(f,"trade",630,820,20,90)&&band(f,"caravan",790,995,20,90)
        &&band(f,"plunder",25,300,96,178)&&band(f,"attempts",210,470,96,178)
        &&band(f,"exclude",40,250,161,235)&&band(f,"caravans",195,470,161,235)
        &&band(f,"server",470,760,161,235);
    if !anchors {return None;}
    // Selected first tab is a light slate panel; the other two are unselected blue/grey.
    let px=|x:u32,y:u32|f.pixel(f.width*x/1000,f.height*y/1000);
    for y in [70,78] {
        let a=px(120,y)?; let b=px(500,y)?;let c=px(820,y)?;
        if a.iter().any(|&v|v<150) || b.iter().chain(c.iter()).any(|&v|v>150)
            || i16::from(a[1])-i16::from(b[1])<65 || i16::from(a[1])-i16::from(c[1])<65 {return None;}
    }
    Some(Finding{measurement:None,scene:"Чужие караваны: список",detail:"Видны счётчик попыток и фильтр сервера. Груз, владелец, номер сервера и исход боя не установлены.",target:None})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn preferences_change_winner_without_summing_currencies() {
        let c=model_candidates();
        assert_eq!(rank(&c,&prefs("grain,timber").unwrap()).unwrap().id,11);
        assert_eq!(rank(&c,&prefs("timber,grain").unwrap()).unwrap().id,12);
        assert_eq!(rank(&c,&prefs("herb").unwrap()).unwrap().id,13);
    }
    #[test] fn ties_are_stable_across_order() {
        let mut c=model_candidates(); let p=prefs("coin").unwrap();
        c[2].cargo[Good::Coin as usize]=1;
        assert_eq!(rank(&c,&p).unwrap().id,11);
        c.reverse();assert_eq!(rank(&c,&p).unwrap().id,11);
    }
    #[test] fn exclusions_and_duplicates() {
        let c=model_candidates()[0].clone();
        for owner in [Owner::Own,Owner::Ally,Owner::Unknown] {
            assert!(rank(&[Candidate{owner,..c.clone()}], &[Good::Shard]).is_none());
        }
        for state in [Availability::Protected,Availability::Arrived,Availability::Unknown] {
            assert!(rank(&[Candidate{state,..c.clone()}], &[Good::Shard]).is_none());
        }
        assert!(rank(&[Candidate{complete_fresh_manifest:false,..c.clone()}], &[Good::Shard]).is_none());
        assert!(rank(&[c.clone(),Candidate{state:Availability::Protected,..c}], &[Good::Shard]).is_none());
        assert!(rank(&model_candidates(), &[]).is_none());
    }
    #[test] fn receipts_must_correlate_and_confirm() {
        let c=model_candidates();let mut flight=Flight::open(&c[0]);
        flight.observe(11,1,Signal::Marching);flight.observe(12,2,Signal::Defeat);
        flight.observe(11,1,Signal::Victory(Good::Coin,1));assert_eq!(flight.status,End::Waiting);
        flight.observe(11,2,Signal::Victory(Good::Coin,1));
        flight.observe(11,3,Signal::Defeat);flight.cancel();assert_eq!(flight.status,End::Won(Good::Coin,1));
        let mut no=Flight::open(&c[0]);no.observe(11,1,Signal::Victory(Good::Herb,3));assert_eq!(no.status,End::Unknown);
    }
    #[test] fn finite_pending_is_not_victory_or_defeat() {
        let c=model_candidates();let mut f=Flight::open(&c[0]);
        for seq in 1..8 { f.observe(11,seq,Signal::Marching);assert_eq!(f.status,End::Waiting); }
        f.observe(11,8,Signal::Marching);assert_eq!(f.status,End::Unknown);
        f.observe(11,9,Signal::Victory(Good::Coin,1));assert_eq!(f.status,End::Unknown);
    }
    #[test] fn command_exercises_real_responses_and_strict_inputs() {
        assert!(command(&["grain","win"]).unwrap().contains("#11"));
        assert!(command(&["grain","win"]).unwrap().contains("монета альянса ×1"));
        for (mode,word) in [("loss","Поражение"),("pending","Не закончено"),("unknown","неизвестен"),("cancel","Остановлено"),("empty","отправок: 0")]{
            assert!(command(&["antitoxin",mode]).unwrap().contains(word));
        }
        for bad in ["grain,grain","grain,","not-cargo",""] {assert!(command(&[bad]).is_err());}
        assert!(command(&["grain","extra","args"]).is_err());
    }
    #[test] fn custom_rank_queries_score_only_complete_eligible_manifests() {
        let cc=["1/foreign/open/?","2/foreign/open/shard:2+grain:5","3/own/open/shard:9","4/foreign/open/grain:99"];
        assert!(command(&["rank","shard,grain",cc[0],cc[1],cc[2],cc[3]]).unwrap().contains("#2"));
        assert!(command(&["rank","grain,shard",cc[0],cc[1],cc[2],cc[3]]).unwrap().contains("#4"));
        assert!(command(&["rank","grain","3/foreign/open/shard:9"]).unwrap().contains("нет"));
        assert!(command(&["rank","grain","3/foreign/open/grain:9+grain:8"]).is_err());
        assert!(command(&["rank","grain","3/foreign/open/grain:9/stray"]).is_err());
        assert!(command(&["rank","grain","3/foreign/open/grain:4294967296"]).is_err());
    }
    fn word(text:&str,x:u32,y:u32,w:u32,h:u32)->crate::Word{
        crate::Word{text:text.into(),x,y,w,h,confidence:95.0}
    }
    #[test] fn directory_recognition_no_identity_reward_or_target() {
        let (w,h)=(314_u32,512_u32);
        let mut pixels=vec![80; (w*h*4) as usize];
        for p in pixels.chunks_exact_mut(4){p[3]=255;}
        for y in [70,78] { let i=4*((h*y/1000)*w+w*120/1000)as usize;pixels[i..i+3].fill(200); }
        let mut words=vec![word("Trade",215,21,32,10),word("Caravan",250,22,44,9),
            word("Plunder",28,67,45,10),word("Attempts:",77,68,53,11),
            word("Exclude",33,92,39,9),word("caravans",76,94,47,7),word("server",176,94,32,7)];
        let detect=|words:&[crate::Word],pixels:&[u8]|inspect(&Frame{width:w,height:h,rgba:pixels,words});
        let found=detect(&words,&pixels).unwrap();assert_eq!(found.target,None);
        words.push(word("Buy",125,290,38,12));assert!(detect(&words,&pixels).is_none());
        words.pop();let mut wrong_tab=pixels.clone();
        let k=4*((h*70/1000)*w+w*120/1000)as usize;wrong_tab[k..k+3].fill(70);
        assert!(detect(&words,&wrong_tab).is_none());
        words.pop();assert!(detect(&words,&pixels).is_none());
    }
    #[test] fn manifest_is_not_a_battle_report_or_a_safe_target() {
        let (w,h)=(801_u32,540_u32);
        let mut pixels=vec![200; (w*h*4) as usize];
        for p in pixels.chunks_exact_mut(4){p[3]=255;}
        for (x,y) in [(400,830),(600,880)] {
            let k=4*((h*y/1000)*w+w*x/1000)as usize;pixels[k..k+3].copy_from_slice(&[221,85,57]);
        }
        let mut words=vec![word("#243",224,104,69,22),word("Ур.",554,104,35,28),word("Грабеж",340,455,120,31)];
        let detect=|words:&[crate::Word]|inspect(&Frame{width:w,height:h,rgba:&pixels,words});
        let found=detect(&words).unwrap();assert_eq!(found.scene,"Караван: карточка груза");assert_eq!(found.target,None);
        words[0].text="25".into();assert!(detect(&words).is_none());
        words[0].text="#243".into();words.push(word("Купить",305,250,70,25));assert!(detect(&words).is_none());
        words.pop();words.pop();assert!(detect(&words).is_none());
    }

}
