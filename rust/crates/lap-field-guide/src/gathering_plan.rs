//! Offline planning for an ordinary world-map resource site. This module has
//! no OCR, device, timer, stock write or network capability. Inputs are
//! quantities visible in a player's own game, not guesses from map icons.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    Grain,
    Timber,
    Herb,
}

impl Resource {
    pub const fn name_ru(self) -> &'static str {
        match self {
            Self::Grain => "Зерно",
            Self::Timber => "Древесина",
            Self::Herb => "Травы",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SiteStatus {
    #[default]
    Unknown,
    Free,
    Occupied,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    GoalMet,
    VerifySite,
    SiteOccupied,
    SquadBusy,
    EmptySite,
    NoLoad,
    Estimate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SitePlan {
    pub resource: Resource,
    pub decision: Decision,
    /// Difference between the requested and current city balances.
    pub shortfall: u64,
    /// Upper bound on one squad's pickup if the supplied conditions hold
    /// until arrival. Not credited and not artificially capped by the goal.
    pub pickup_cap: u64,
    /// Part of the stated shortfall covered by the pickup.
    pub toward_goal: u64,
    pub remaining: u64,
}

impl SitePlan {
    pub fn describe_ru(&self) -> String {
        let detail = match self.decision {
            Decision::GoalMet => "Цель уже достигнута.".to_owned(),
            Decision::VerifySite => {
                "Занятость неизвестна. Проверьте карточку точки; по значку это не определить."
                    .to_owned()
            }
            Decision::SiteOccupied => {
                "Точка занята. Для обычного сбора нужна свободная точка.".to_owned()
            }
            Decision::SquadBusy => "Нет подтверждённого свободного отряда.".to_owned(),
            Decision::EmptySite => "На этой точке нет запаса.".to_owned(),
            Decision::NoLoad => "У отряда нет свободной грузоподъёмности.".to_owned(),
            Decision::Estimate => format!(
                "За один поход не более {} ед.; в счёт цели {} ед. Ещё останется {} ед. до цели.",
                self.pickup_cap, self.toward_goal, self.remaining
            ),
        };
        format!(
            "{} · мировая карта. Дефицит: {}. {} Это расчёт, не отправка отряда и не начисление.",
            self.resource.name_ru(),
            self.shortfall,
            detail
        )
    }
}

/// Stock/goal/site_remaining are amounts of this resource; squad_load is
/// capacity expressed in units of this same basic resource. No game-specific
/// timing, level bonus, ideal full-node capacity or stale stock is assumed.
pub fn plan_site(
    resource: Resource,
    stock: u64,
    goal: u64,
    site_remaining: u64,
    squad_load: u64,
    status: SiteStatus,
    idle_squad: bool,
) -> SitePlan {
    let shortfall = goal.saturating_sub(stock);
    let decision = if shortfall == 0 {
        Decision::GoalMet
    } else if status == SiteStatus::Unknown {
        Decision::VerifySite
    } else if status == SiteStatus::Occupied {
        Decision::SiteOccupied
    } else if !idle_squad {
        Decision::SquadBusy
    } else if site_remaining == 0 {
        Decision::EmptySite
    } else if squad_load == 0 {
        Decision::NoLoad
    } else {
        Decision::Estimate
    };
    let pickup_cap = if decision == Decision::Estimate {
        site_remaining.min(squad_load)
    } else {
        0
    };
    let toward_goal = pickup_cap.min(shortfall);
    SitePlan {
        resource,
        decision,
        shortfall,
        pickup_cap,
        toward_goal,
        remaining: shortfall - toward_goal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_resources_keep_their_own_identity() {
        for resource in [Resource::Grain, Resource::Timber, Resource::Herb] {
            let p = plan_site(resource, 500, 1400, 1000, 700, SiteStatus::Free, true);
            assert_eq!(p.resource, resource);
            assert_eq!(
                (p.shortfall, p.pickup_cap, p.toward_goal, p.remaining),
                (900, 700, 700, 200)
            );
            assert!(p.describe_ru().contains(resource.name_ru()));
        }
    }
    #[test]
    fn accounts_only_for_requested_shortfall_and_current_node_reserve() {
        let p = plan_site(Resource::Grain, 850, 1000, 325, 700, SiteStatus::Free, true);
        assert_eq!((p.pickup_cap, p.toward_goal, p.remaining), (325, 150, 0));
        assert_eq!(p.decision, Decision::Estimate);
    }
    #[test]
    fn empty_unknown_occupied_or_unavailable_are_not_gatherable() {
        for (site, idle, reserve, load, reason) in [
            (SiteStatus::Unknown, true, 100, 100, Decision::VerifySite),
            (SiteStatus::Occupied, true, 100, 100, Decision::SiteOccupied),
            (SiteStatus::Free, false, 100, 100, Decision::SquadBusy),
            (SiteStatus::Free, true, 0, 100, Decision::EmptySite),
            (SiteStatus::Free, true, 100, 0, Decision::NoLoad),
        ] {
            let p = plan_site(Resource::Herb, 230, 900, reserve, load, site, idle);
            assert_eq!(
                (p.decision, p.pickup_cap, p.toward_goal, p.remaining),
                (reason, 0, 0, 670)
            );
        }
    }
    #[test]
    fn huge_or_already_fulfilled_goals_do_not_overflow() {
        let p = plan_site(
            Resource::Grain,
            u64::MAX,
            1,
            200,
            200,
            SiteStatus::Free,
            true,
        );
        assert_eq!(
            (p.decision, p.pickup_cap, p.remaining),
            (Decision::GoalMet, 0, 0)
        );
        let p = plan_site(
            Resource::Timber,
            1,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            SiteStatus::Free,
            true,
        );
        assert_eq!(
            (p.pickup_cap, p.toward_goal, p.remaining),
            (u64::MAX, u64::MAX - 1, 0)
        );
    }
}
