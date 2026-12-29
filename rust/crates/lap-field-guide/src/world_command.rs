//! Shared, bounded parser for the offline world-plan CLI/Telegram. It never
//! reflects untrusted command strings and cannot send an emulator input.
use crate::gathering_plan::{plan_site, Resource, SiteStatus};

pub const USAGE: &str = "Формат: grain|timber|herb STOCK GOAL SITE_REMAINING SQUAD_LOAD unknown|free|occupied busy|idle. Четыре количества — целые числа от 0 до 999999999999.";

pub fn run(args: &[&str]) -> Result<String, &'static str> {
    let [kind, stock, goal, site, load, status, squad] = args else {
        return Err(USAGE);
    };
    let resource = match *kind {
        "grain" => Resource::Grain,
        "timber" => Resource::Timber,
        "herb" => Resource::Herb,
        _ => return Err(USAGE),
    };
    let amount = |arg: &str| {
        if arg.is_empty() || arg.len() > 12 || !arg.bytes().all(|b| b.is_ascii_digit()) {
            return Err(USAGE);
        }
        arg.parse::<u64>().map_err(|_| USAGE)
    };
    let site_status = match *status {
        "unknown" => SiteStatus::Unknown,
        "free" => SiteStatus::Free,
        "occupied" => SiteStatus::Occupied,
        _ => return Err(USAGE),
    };
    let idle = match *squad {
        "busy" => false,
        "idle" => true,
        _ => return Err(USAGE),
    };
    Ok(plan_site(
        resource,
        amount(stock)?,
        amount(goal)?,
        amount(site)?,
        amount(load)?,
        site_status,
        idle,
    )
    .describe_ru())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_bounded_and_no_reflection() {
        for v in [
            "",
            "-2",
            "+3",
            "0xff",
            "9999999999999",
            "١٠",
            "10.0",
            "999 000",
            "secret/token",
        ] {
            assert_eq!(
                run(&["timber", v, "1", "2", "3", "free", "idle"]),
                Err(USAGE)
            );
        }
        assert!(!USAGE.contains("secret"));
        assert!(run(&["herb", "0", "999999999999", "100", "90", "free", "idle"]).is_ok());
    }
    #[test]
    fn requires_known_vocabulary_and_exact_arity() {
        for args in [
            vec![],
            vec!["grain"],
            vec!["gold", "0", "50", "80", "70", "free", "idle"],
            vec!["grain", "0", "50", "80", "70", "yes", "idle"],
            vec!["grain", "0", "50", "80", "70", "free", "true"],
            vec!["grain", "0", "50", "80", "70", "free", "idle", "extra"],
        ] {
            assert_eq!(run(&args), Err(USAGE));
        }
    }
    #[test]
    fn useful_readout_and_holds() {
        let ok = run(&["grain", "850", "1000", "325", "700", "free", "idle"]).unwrap();
        assert!(ok.contains("325") && ok.contains("150") && ok.contains("не отправка"));
        assert!(run(&["herb", "0", "300", "600", "1000", "unknown", "idle"])
            .unwrap()
            .contains("неизвестна"));
        assert!(run(&["timber", "0", "300", "600", "1000", "free", "busy"])
            .unwrap()
            .contains("Нет подтверждённого"));
    }
}
