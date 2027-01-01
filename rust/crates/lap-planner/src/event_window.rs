//! Stateless comparison of two manually observed intervals. No clock, network,
//! account, fixed game schedule, or resource-spending capability.
pub const HELP:&str="Окна событий: начало и конец Дуэли, затем начало и конец Битвы — в минутах от одного замера. 0 — событие уже идёт. Пятый аргумент: both, если одно и то же действие явно засчитывается в обоих, иначе ?. Пример: 0 90 60 120 ?.";

pub fn compare(args:&[&str])->Result<String,&'static str>{
    let [da,db,sa,sb,scoring]=args else{return Err(HELP)};
    let minutes=|s:&str| {
        if s.is_empty() || s.len()>5 || !s.bytes().all(|b|b.is_ascii_digit()){return None;}
        s.parse::<u32>().ok().filter(|n|*n<=10_080)
    };
    let (Some(da),Some(db),Some(sa),Some(sb))=(minutes(da),minutes(db),minutes(sa),minutes(sb))
        else{return Err("Нужны все четыре показания: от 0 до 10 080 мин (одна неделя) от одного замера. Неизвестное время не равно 0.")};
    if db<=da{return Err("Проверьте Дуэль: конец должен быть позже начала.");}
    if sb<=sa{return Err("Проверьте Битву: конец должен быть позже начала.");}
    if !matches!(*scoring,"both"|"?"){return Err(HELP);}
    // Half-open intervals: at precisely the ending minute the phase has ended.
    let start=da.max(sa); let end=db.min(sb);
    if start>=end{return Ok("Общего времени нет: введённые этапы не пересекаются.".into());}
    let score=if *scoring=="both"{"По вашей отметке одно действие подходит обоим этапам. Начисление не проверено."}else{"Условия очков не сверены: совпадение времени не означает двойной зачёт."};
    Ok(format!("Общее окно: с +{start} до +{end} мин от замера ({} мин). {score}",end-start))
}

#[cfg(test)] mod tests{
    use super::*;
    #[test]fn boundaries_and_unconfirmed_scoring(){
        for (v,want) in [
            (["0","90","60","120","?"],"с +60 до +90 мин от замера (30 мин). Условия очков не сверены"),
            (["60","120","0","90","both"],"с +60 до +90 мин от замера (30 мин). По вашей отметке"),
            (["15","30","0","30","?"],"с +15 до +30"),
            (["0","90","90","120","both"],"Общего времени нет"),
            (["100","120","10","40","?"],"Общего времени нет"),
            (["1440","1600","1530","10080","?"],"с +1530 до +1600 мин от замера (70 мин)"),
        ]{assert!(compare(&v).unwrap().contains(want));}
        for v in [
            ["?","90","60","120","?"],["","50","0","20","?"],["0","10081","1","2","?"],["0","9","8","7","both"],
            ["0","0","0","10","?"],["-1","9","0","6","?"],["1","2","0","3","yes"],["00:30","90","0","80","?"]
        ]{assert!(compare(&v).is_err());}
        assert!(compare(&["0","100","10","20"]).is_err());
    }
    #[test]fn telegram_planner_route_is_stateless_and_not_an_alias_grant(){
        use lap_core::BotExtension;
        let p=super::super::LocalPlanner::default();
        assert!(p.accepts("/calc_overlap"));
        assert!(p.handle(1,"/calc_overlap 0 90 60 120 ?").unwrap().contains("30 мин"));
        assert!(p.handle(1,"/calc_overlap 0 90 60 120 both").unwrap().contains("По вашей отметке"));
        assert!(p.handle_at(-1,"/calc_overlap 0 90 60 120 both",0).unwrap().contains("Некорректная"));
        assert!(p.handle_profile_at(1,"default","/calc_overlap 0 90 60 120 both",0).is_none());
        assert!(p.state.lock().unwrap().owners.is_empty());
    }
}
