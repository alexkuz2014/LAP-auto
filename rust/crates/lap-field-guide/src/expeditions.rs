//! Offline scenario router. It has no controller or network access.
pub const HELP:&str="/expedition caravan|covert|gather|thieves; ручной анализ: covert check|compare|rank. Примеры: /expedition caravan shard,grain win; /expedition covert 244 243 pending; /expedition gather grain:250,timber:150 complete 8; /expedition thieves lost 8. Живые игровые действия выключены.";
pub fn run(args:&[&str])->Result<String,&'static str>{
    if args.len()>35 || args.iter().any(|a|a.len()>200){return Err(HELP);}
    let (kind,tail)=args.split_first().ok_or(HELP)?;
    let result=match *kind{
        "caravan"=>crate::caravan::command(tail),
        "covert"=>crate::covert_raid::command(tail),
        "gather"=>crate::auto_gather::command(tail),
        "thieves"=>crate::gold_thieves::command(tail),
        _=>return Err(HELP)
    }?;
    if args.starts_with(&["caravan","rank"]) || args.starts_with(&["covert","check"]) || args.starts_with(&["covert","compare"]) || args.starts_with(&["covert","rank"]) {return Ok(result);}
    Ok(format!("Локальный стенд · без команд игровому аккаунту\n{result}"))
}
pub fn smoke()->bool{
    [["caravan","shard,grain","win"].as_slice(), &["covert","244","243","success"], &["gather","grain:60,timber:35","complete","8"], &["thieves","lost","8"]]
       .into_iter().all(|args|run(args).is_ok_and(|s|s.lines().count()>1))
    &&run(&["not-a-scenario"]).is_err()
}
#[cfg(test)]mod tests{
    #[test]fn all_offline_commands_and_rejections(){assert!(super::smoke());assert!(super::run(&["covert","PRIVATE"]).is_err());}
}

