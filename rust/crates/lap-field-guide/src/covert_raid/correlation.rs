//! User-entered observations only. No account data, persistence or game calls.
//! The identifiers are local aliases for operations manually distinguished by
//! the player; a server in the map banner is not the owner's home kingdom.
use super::{Availability, Card, Key, Owner, gate};
use std::num::NonZeroU32;

pub const COMPARE_USAGE: &str = "covert compare ДОМ КАРТА/СЕРВЕР_ВЛАДЕЛЬЦА/ID/allowed/other/ОСТАТОК_ЛИЧНЫХ/ОГРАБЛЕНО_ИЗ_3/fresh/new/ready КАРТА/СЕРВЕР_ВЛАДЕЛЬЦА/ID/ОСТАТОК_ЛИЧНЫХ/fresh/ИСХОД";
pub const RANK_USAGE: &str = "covert rank ДОМ ПРИОРИТЕТЫ КАРТА/СЕРВЕР_ВЛАДЕЛЬЦА/ID/allowed/other/ОСТАТОК_ЛИЧНЫХ/ОГРАБЛЕНО_ИЗ_3/fresh/new/ready/ГРУЗ";
pub const GOODS: [&str; 11] = ["gearstone","skill","shard","antitoxin","diamond","grain","timber","herb","secret","coin","speedup"];
const LABELS: [&str; 11] = ["камни снаряжения","значки навыка","UR-осколки","противоядие","алмазы","зерно","древесина","травы","тайная награда","монеты альянса","ускорения"];
const UNKNOWN: &str = "Не подтверждено; не считать добычей.";
type Loot = [u32; GOODS.len()];

fn positive(v:&str) -> Option<NonZeroU32> {
    if v.is_empty() || v.len()>10 || !v.bytes().all(|b|b.is_ascii_digit()) { return None; }
    v.parse().ok()
}
fn id(v:&str) -> Result<Option<NonZeroU32>, &'static str> {
    if v=="?" { return Ok(None); }
    positive(v.strip_prefix('#').unwrap_or(v)).map(Some).ok_or("ID: положительное число или ?.")
}
fn count(v:&str, max:u16) -> Result<Option<u16>, &'static str> {
    if v=="?" { return Ok(None); }
    if v.is_empty() || v.len()>3 || !v.bytes().all(|b|b.is_ascii_digit()) { return Err("Счётчик: целое число или ?."); }
    v.parse::<u16>().ok().filter(|n|*n<=max).map(Some).ok_or("Счётчик вне допустимого диапазона.")
}
fn flag(v:&str, yes:&str, no:&str)->Result<Option<bool>,&'static str>{
    if v==yes { Ok(Some(true)) } else if v==no {Ok(Some(false))} else if v=="?" {Ok(None)} else {Err("Неизвестный статус наблюдения.")}
}
fn loot(raw:&str)->Result<Option<Loot>,&'static str>{
    if raw=="?" {return Ok(None);}
    if raw.len()>170 {return Err("Слишком длинный список наград.");}
    let mut res=[0;GOODS.len()];
    for entry in raw.split('+') {
        let (g,q)=entry.split_once(':').ok_or("Награда: ресурс:число+ресурс:число.")?;
        let i=GOODS.iter().position(|v|*v==g).ok_or("Неизвестный тип награды.")?;
        if res[i]!=0 {return Err("Повтор вида ресурса.");}
        res[i]=positive(q).ok_or("Нужно известное положительное количество.")?.get();
    }
    Ok(Some(res))
}
fn priorities(raw:&str)->Result<Vec<usize>,&'static str>{
    if raw.len()>100 {return Err("Слишком длинные приоритеты.");}
    let mut res=vec![];
    for g in raw.split(',') {
        let i=GOODS.iter().position(|v|*v==g).ok_or("Неизвестный тип награды.")?;
        if res.contains(&i){return Err("Повтор приоритета.");}
        res.push(i);
    }
    Ok(res)
}
fn format_loot(values: &Loot, order: impl IntoIterator<Item=usize>) -> String {
    order.into_iter().filter(|i|values[*i]>0).map(|i|format!("{} ×{}",LABELS[i],values[i])).collect::<Vec<_>>().join(", ")
}

#[derive(Clone, Copy, Debug)]
struct Before {
    card: Card,
    allowed: Option<bool>,
    occupied: Option<u16>,
    fresh: Option<bool>,
    already_clear: Option<bool>,
}
fn parse_before(home:Option<NonZeroU32>, fields:&[&str])->Result<Before,&'static str>{
    let [map,owner_server,op,allowed,relation,attempts,occupied,fresh,already,state]=fields else {return Err(COMPARE_USAGE);};
    let owner=match *relation {
        "other"=>Owner::Other,"self"=>Owner::SelfPlayer,"ally"=>Owner::Ally,"?"=>Owner::Unknown,_=>return Err("Отношение: other/self/ally/?."),};
    let availability=match *state{
        "ready"=>Availability::Ready,"timer"=>Availability::Running,"?"=>Availability::Unknown,_=>return Err("Готовность: ready/timer/?."),};
    let map=id(map)?;let server=id(owner_server)?;let op=id(op)?;
    let key=server.zip(op).map(|(server,operation)|Key{server,operation});
    Ok(Before{card:Card{home,map,key,owner,availability,remaining:count(attempts,100)?},
        allowed:flag(allowed,"allowed","blocked")?,occupied:count(occupied,3)?,
        fresh:flag(fresh,"fresh","stale")?,already_clear:flag(already,"new","used")?})
}
impl Before{
    /// The public community FAQ says a completed box allows three total
    /// claims and a given player can claim that quest once per day. Personal
    /// plunder attempts and the box occupancy are distinct observations.
    fn validate(self)->Result<Key,&'static str>{
        let (k,a)=gate(self.card).map_err(|why|super::text(super::Phase::Blocked(why)))?;
        if self.allowed!=Some(true) {return Err("Королевство не подтверждено в текущей разрешённой группе.");}
        if self.fresh!=Some(true) {return Err("Нужны свежие данные того же профиля и серверного дня.");}
        if self.already_clear!=Some(true) {return Err("Не подтверждено, что эта операция ещё не взята вами сегодня.");}
        match self.occupied {Some(0..=2)=>{}, Some(3)=>return Err("Лимит этой коробки исчерпан (3/3)."), _=>return Err("Неизвестно, сколько раз ограблена именно эта коробка.")}
        if a!=Availability::Ready {return Err("Виден таймер, задание ещё не готово.");}
        Ok(k)
    }
}
enum ResultKind { Receipt(Option<Loot>), Pending, Missing, Refused, OwnReceipt, Timer, Unknown }
struct After {
    map:Option<NonZeroU32>, key:Option<Key>, remaining:Option<u16>, fresh:Option<bool>,kind:ResultKind,
}
fn parse_after(v:&str)->Result<After,&'static str>{
    let parts:Vec<_>=v.split('/').collect();
    let [map,server,op,remaining,fresh,result]=parts.as_slice() else{return Err(COMPARE_USAGE);};
    let key=id(server)?.zip(id(op)?).map(|(server,operation)|Key{server,operation});
    let kind=if let Some(receipt)=result.strip_prefix("receipt:") {ResultKind::Receipt(loot(receipt)?)}else{match *result {
        "pending"=>ResultKind::Pending,"missing"=>ResultKind::Missing,"refused"=>ResultKind::Refused,
        "ownreceipt"=>ResultKind::OwnReceipt,"timer"=>ResultKind::Timer,"?"=>ResultKind::Unknown,
        _=>return Err("Исход: pending/missing/refused/ownreceipt/timer/receipt:ресурс:число/?."),
    }};
    Ok(After{map:id(map)?,key,remaining:count(remaining,100)?,fresh:flag(fresh,"fresh","stale")?,kind})
}
pub(super) fn compare(args:&[&str])->Result<String,&'static str>{
    let [home,before,after]=args else{return Err(COMPARE_USAGE);};
    if before.len()>200 || after.len()>200{return Err(COMPARE_USAGE);}
    let b=parse_before(id(home)?,&before.split('/').collect::<Vec<_>>())?;
    let a=parse_after(after)?;
    let intro="Сверка записей пользователя · без команд игре.";
    let report=|s:&str| Ok(format!("{intro}\n{s}"));
    let k=match b.validate(){Ok(k)=>k,Err(reason)=>return report(&format!("Исход не установили: {reason} {UNKNOWN}"))};
    // A counter changing alone, a new map, the same coordinate, or an own
    // quest receipt cannot bind evidence to this completed foreign quest.
    if a.fresh!=Some(true) || a.key!=Some(k) || a.map!=Some(k.server) {
        return report(&format!("После: нет свежей привязки к той же чужой операции. {UNKNOWN}"));
    }
    let before_remaining=b.card.remaining.expect("validate requires a known positive count");
    let spent_once=a.remaining==before_remaining.checked_sub(1);
    let unchanged=a.remaining==Some(before_remaining);
    match a.kind {
        ResultKind::Receipt(Some(values)) if spent_once => report(&format!("По введённым наблюдениям: получена квитанция чужой операции #{} на сервере #{}. Личный остаток уменьшился на 1. Указанная добыча: {}. Проверьте квитанцию вручную; в LAP игровые запасы не изменились.",k.operation,k.server,format_loot(&values,0..GOODS.len()))),
        ResultKind::Receipt(_)=>report(&format!("Квитанция не согласуется с личным остатком или перечень добычи неизвестен. {UNKNOWN}")),
        ResultKind::Refused if unchanged=>report("По введённым данным: явный отказ, попытка не засчитана; добыча не подтверждена."),
        ResultKind::Pending if spent_once || unchanged =>report("По введённым данным: ожидается результат, квитанции нет. Не считать операцию законченной."),
        ResultKind::Missing =>report(&format!("Карточка пропала; это не подтверждает ограбление. {UNKNOWN}")),
        ResultKind::OwnReceipt=>report(&format!("Отчёт по своей операции не является квитанцией чужой. {UNKNOWN}")),
        ResultKind::Timer=>report(&format!("После виден таймер; готовность или результат не доказаны. {UNKNOWN}")),
        _=>report(UNKNOWN),
    }
}
pub(super) fn rank(args:&[&str])->Result<String,&'static str>{
    let [home,preferred,rest @ ..]=args else{return Err(RANK_USAGE);};
    if rest.is_empty()||rest.len()>16 {return Err(RANK_USAGE);}
    let home=id(home)?;let prefs=priorities(preferred)?;
    let mut entries=vec![];
    for raw in rest {
        if raw.len()>200{return Err(RANK_USAGE);}
        let parts:Vec<_>=raw.split('/').collect();
        let Some((rewards,fields))=parts.split_last() else{return Err(RANK_USAGE);};
        let b=parse_before(home,fields)?;
        entries.push((b,loot(rewards)?));
    }
    // All cards belong to one comparison of the same profile/day. Conflicting
    // personal quotas invalidate the list rather than silently ranking a stale one.
    let mut counters=entries.iter().filter(|(b,_)|b.fresh==Some(true)).filter_map(|(b,_)|b.card.remaining);
    if let Some(first)=counters.next(){if !counters.all(|n|n==first){return Ok("Сверка карточек: личные остатки расходятся; нужны свежие данные одного профиля и дня. Ничего не отправлено.".into());}}
    let mut valid=entries.iter().filter_map(|(b,reward)| {
        let key=b.validate().ok()?;let reward=reward.as_ref()?;
        if entries.iter().filter(|(c,_)|c.card.key==Some(key)).count()!=1{return None;}
        if !prefs.iter().any(|i|reward[*i]>0){return None;}
        Some((key,reward))
    }).collect::<Vec<_>>();
    valid.sort_by(|(ka,a),(kb,b)|prefs.iter().map(|i|b[*i]).cmp(prefs.iter().map(|i|a[*i]))
        .then_with(||ka.server.cmp(&kb.server)).then_with(||ka.operation.cmp(&kb.operation)));
    let Some((best,values))=valid.first() else{return Ok("Сверка карточек: нет подтверждённых подходящих вариантов с выбранными ресурсами. Ничего не отправлено.".into());};
    Ok(format!("Сверка карточек: подходящих {} из {}. Первый по приоритету — операция #{} на сервере #{}; указанные приоритетные награды: {}. Это предложение на карточке, не гарантированная добыча; в игре ничего не отправлено.",valid.len(),entries.len(),best.operation,best.server,format_loot(values,prefs)))
}

#[cfg(test)]
mod tests{
    use super::*;
    const BEFORE:&str="243/243/17/allowed/other/5/1/fresh/new/ready";
    fn report(b:&str,a:&str)->String{compare(&["244",b,a]).unwrap()}
    #[test]fn compare_correlates_explicit_manual_receipt(){
        let a="243/243/17/4/fresh/receipt:gearstone:20";
        assert!(report(BEFORE,a).contains("получена квитанция чужой операции"));
        for bad in ["244/243/17/allowed/other/5/1/fresh/new/ready","243/244/17/allowed/other/5/1/fresh/new/ready",
            "243/243/17/?/other/5/1/fresh/new/ready","243/243/17/blocked/other/5/1/fresh/new/ready",
            "243/243/17/allowed/other/5/3/fresh/new/ready","243/243/17/allowed/other/5/?/fresh/new/ready",
            "243/243/17/allowed/other/5/1/stale/new/ready","243/243/17/allowed/other/5/1/fresh/used/ready",
            "243/243/17/allowed/other/5/1/fresh/?/ready","243/243/17/allowed/other/0/1/fresh/new/ready",
            "243/243/17/allowed/other/5/1/fresh/new/timer","243/243/17/allowed/ally/5/1/fresh/new/ready"]{
            assert!(!report(bad,a).contains("получена квитанция"),"{bad}");
        }
        for bad in ["243/243/99/4/fresh/receipt:gearstone:20","244/243/17/4/fresh/receipt:gearstone:20",
            "243/243/17/4/stale/receipt:gearstone:20","243/243/17/5/fresh/receipt:gearstone:20",
            "243/243/17/3/fresh/receipt:gearstone:20","243/243/17/?/fresh/receipt:gearstone:20",
            "243/243/17/4/fresh/receipt:?","243/243/17/4/fresh/ownreceipt","243/243/17/4/fresh/missing",
            "243/243/17/4/fresh/timer","243/243/17/4/fresh/pending"]{
            assert!(!report(BEFORE,bad).contains("получена квитанция"),"{bad}");
        }
        assert!(report(BEFORE,"243/243/17/4/fresh/pending").contains("ожидается результат"));
        assert!(report(BEFORE,"243/243/17/5/fresh/refused").contains("явный отказ"));
        assert!(compare(&["244",BEFORE,"243/243/17/4/fresh/receipt:gearstone:0"]).is_err());
    }
    #[test]fn source_card_quantity_and_priorities_are_dependent_on_explicit_readings(){
        let a=format!("{BEFORE}/gearstone:20+grain:10");
        let b="243/243/19/allowed/other/5/0/fresh/new/ready/gearstone:10+grain:90";
        let c="244/244/20/allowed/other/5/0/fresh/new/ready/gearstone:999";
        let d="256/256/21/allowed/other/5/3/fresh/new/ready/gearstone:999";
        assert!(rank(&["244","gearstone,grain",&a,b,c,d]).unwrap().contains("операция #17"));
        assert!(rank(&["244","grain,gearstone",&a,b,c,d]).unwrap().contains("операция #19"));
        let dup=format!("{BEFORE}/gearstone:1");
        assert!(rank(&["244","gearstone",&a,&dup]).unwrap().contains("нет подтверждённых"));
        assert!(rank(&["244","gearstone",&a,"243/243/18/allowed/other/4/0/fresh/new/ready/gearstone:100"]).unwrap().contains("остатки расходятся"));
        assert!(rank(&["244","grain","243/243/20/?/other/5/0/fresh/new/ready/grain:99"]).unwrap().contains("нет подтверждённых"));
        assert!(rank(&["244","grain,grain",&a]).is_err());
    }
}
