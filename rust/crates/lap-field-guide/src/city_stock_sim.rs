//! Original miniature city-production sandbox. Its cards, glyphs and hit boxes
//! are deliberately NOT samples/templates of the game. This module has no
//! capture, emulator or input backend; a tap can only reach its private Town.
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resource {
    Grain,
    Timber,
    Herb,
    Antitoxin,
    Cloth,
    Gearstone,
}

/// Six ordinary city products in the model. The first three are the basic
/// gathering stockpiles; the last three are workshop products, not equivalent
/// to world-map nodes, paid currency or raw materials of a seasonal event.
impl Resource {
    /// Preserved API: only the three basic stocks.
    pub const ALL: [Resource; 3] = [Self::Grain, Self::Timber, Self::Herb];
    pub const WORKSHOPS: [Resource; 3] = [Self::Antitoxin, Self::Cloth, Self::Gearstone];
    pub const ALL_PRODUCED: [Resource; 6] = [
        Self::Grain,
        Self::Timber,
        Self::Herb,
        Self::Antitoxin,
        Self::Cloth,
        Self::Gearstone,
    ];
    const fn index(self) -> usize {
        match self {
            Self::Grain => 0,
            Self::Timber => 1,
            Self::Herb => 2,
            Self::Antitoxin => 3,
            Self::Cloth => 4,
            Self::Gearstone => 5,
        }
    }
    pub const fn id(self) -> &'static str {
        match self {
            Self::Grain => "grain",
            Self::Timber => "timber",
            Self::Herb => "herb",
            Self::Antitoxin => "antitoxin",
            Self::Cloth => "cloth",
            Self::Gearstone => "gearstone",
        }
    }
    pub const fn name_ru(self) -> &'static str {
        match self {
            Self::Grain => "Зерно",
            Self::Timber => "Древесина",
            Self::Herb => "Травы",
            Self::Antitoxin => "Противоядие",
            Self::Cloth => "Ткань",
            Self::Gearstone => "Камни снаряжения",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL_PRODUCED.into_iter().find(|r| r.id() == id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Balance {
    pub stored: u16,
    pub ready: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Verified,
    NothingReady,
    Unrecognized,
    Cancelled,
    UnsafeTotal,
    Rejected,
    Unconfirmed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CollectionReport {
    pub resource: Resource,
    pub outcome: Outcome,
    pub before: Option<Balance>,
    pub after: Option<Balance>,
    /// Always 0 or 1. This counts touches of the private simulator only.
    pub model_taps: u8,
}

impl CollectionReport {
    pub fn verified(&self) -> bool {
        self.outcome == Outcome::Verified
    }
    pub fn summary_ru(&self) -> String {
        let mut s = format!("{} · локальный стенд. ", self.resource.name_ru());
        match (self.outcome, self.before, self.after) {
            (Outcome::Verified, Some(b), Some(a)) => {
                let _ = write!(
                    s,
                    "Получено {}: склад {} → {}, готово {} → {}. Остальные ресурсы не изменились.",
                    b.ready, b.stored, a.stored, b.ready, a.ready
                );
            }
            (Outcome::NothingReady, _, _) => s.push_str("Нечего собирать, касания не было."),
            (Outcome::Cancelled, _, _) => s.push_str("Остановлено до касания."),
            (Outcome::Unconfirmed, _, _) => {
                s.push_str("Результат не подтверждён; повтор заблокирован.")
            }
            _ => s.push_str("Экран, цель или счётчики не прошли проверку; сбор не засчитан."),
        }
        s
    }
}

// A fixed-size, original grayscale grid: named resource glyph, stock and
// warehouse decimal displays, and an independent ready button on each row.
// Card order may vary. Every digit is 3x5 pixels and every resource marker is
// a distinct 3x3 glyph. Unknown pixels are not rounded to the closest match.
const WIDTH: usize = 45;
const PRODUCTS: usize = Resource::ALL_PRODUCED.len();
const ROW_Y: [usize; PRODUCTS] = [2, 9, 16, 23, 30, 37];
const HEIGHT: usize = 43;
const HEADER: [u8; 5] = [1, 0, 1, 1, 1];
const SYMBOLS: [[u8; 3]; PRODUCTS] = [
    [0b010, 0b111, 0b010], // cross
    [0b111, 0b101, 0b111], // square
    [0b100, 0b010, 0b001], // diagonal
    [0b001, 0b010, 0b100], // reverse diagonal
    [0b111, 0b010, 0b111], // bars
    [0b100, 0b100, 0b111], // bent
];
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];
const STORED_X: usize = 6;
const READY_X: usize = 23;
const BUTTON_X: usize = 41;
const LIMIT: u16 = 9999;

struct Surface {
    pixels: [[u8; WIDTH]; HEIGHT],
    revision: u32,
}
impl Surface {
    fn stamp(&mut self, x: usize, y: usize, rows: &[u8]) {
        for (dy, bits) in rows.iter().enumerate() {
            for dx in 0..3 {
                self.pixels[y + dy][x + dx] = (bits >> (2 - dx)) & 1;
            }
        }
    }
    fn matches(&self, x: usize, y: usize, rows: &[u8]) -> bool {
        rows.iter().enumerate().all(|(dy, bits)| {
            (0..3).all(|dx| self.pixels[y + dy][x + dx] == (bits >> (2 - dx)) & 1)
        })
    }
    fn paint_value(&mut self, x: usize, y: usize, n: u16) {
        if n > LIMIT {
            return;
        } // Leave unreadable, not truncated.
        for (k, divisor) in [1000, 100, 10, 1].into_iter().enumerate() {
            self.stamp(x + k * 4, y, &DIGITS[usize::from((n / divisor) % 10)]);
        }
    }
    fn value(&self, x: usize, y: usize) -> Option<u16> {
        (0..4).try_fold(0_u16, |n, k| {
            let digit = DIGITS.iter().position(|g| self.matches(x + k * 4, y, g))?;
            Some(10 * n + u16::try_from(digit).ok()?)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Row {
    balance: Balance,
    button: Option<(usize, usize)>,
}
#[derive(Clone, PartialEq, Eq, Debug)]
struct Reading {
    revision: u32,
    rows: [Row; PRODUCTS],
}
fn read(s: &Surface) -> Option<Reading> {
    if s.pixels[0][..5] != HEADER {
        return None;
    }
    let mut rows = [None; PRODUCTS];
    for y in ROW_Y {
        let r = Resource::ALL_PRODUCED
            .into_iter()
            .find(|r| s.matches(1, y, &SYMBOLS[r.index()]))?;
        let balance = Balance {
            stored: s.value(STORED_X, y)?,
            ready: s.value(READY_X, y)?,
        };
        let button = match s.pixels[y + 2][BUTTON_X] {
            1 if balance.ready > 0 => Some((BUTTON_X, y + 2)),
            0 if balance.ready == 0 => None,
            _ => return None,
        };
        if rows[r.index()].replace(Row { balance, button }).is_some() {
            return None;
        }
    }
    Some(Reading {
        revision: s.revision,
        rows: [rows[0]?, rows[1]?, rows[2]?, rows[3]?, rows[4]?, rows[5]?],
    })
}

struct Town {
    balances: [Balance; PRODUCTS],
    order: [Resource; PRODUCTS],
    revision: u32,
    modal: bool,
}
impl Town {
    fn new() -> Self {
        Self {
            // Fixed exercise inputs, not production rates, unlocks or yields.
            balances: [
                Balance {
                    stored: 620,
                    ready: 180,
                },
                Balance {
                    stored: 1200,
                    ready: 375,
                },
                Balance {
                    stored: 90,
                    ready: 48,
                },
                Balance {
                    stored: 710,
                    ready: 96,
                },
                Balance {
                    stored: 55,
                    ready: 22,
                },
                Balance {
                    stored: 36,
                    ready: 17,
                },
            ],
            order: [
                Resource::Herb,
                Resource::Cloth,
                Resource::Grain,
                Resource::Gearstone,
                Resource::Timber,
                Resource::Antitoxin,
            ],
            revision: 1,
            modal: false,
        }
    }
    fn capture(&self) -> Surface {
        let mut s = Surface {
            pixels: [[0; WIDTH]; HEIGHT],
            revision: self.revision,
        };
        if self.modal {
            return s;
        }
        s.pixels[0][..5].copy_from_slice(&HEADER);
        for (r, y) in self.order.into_iter().zip(ROW_Y) {
            let b = self.balances[r.index()];
            s.stamp(1, y, &SYMBOLS[r.index()]);
            s.paint_value(STORED_X, y, b.stored);
            s.paint_value(READY_X, y, b.ready);
            s.pixels[y + 2][BUTTON_X] = u8::from(b.ready > 0);
        }
        s
    }
    fn tap(&mut self, r: Resource, revision: u32, pos: (usize, usize)) -> bool {
        if self.modal || revision != self.revision || pos.0 != BUTTON_X {
            return false;
        }
        let Some(slot) = ROW_Y.into_iter().position(|y| y + 2 == pos.1) else {
            return false;
        };
        if self.order[slot] != r {
            return false;
        }
        let b = self.balances[r.index()];
        let (Some(next), Some(next_revision)) = (
            b.stored.checked_add(b.ready).filter(|v| *v <= LIMIT),
            self.revision.checked_add(1),
        ) else {
            return false;
        };
        if b.ready == 0 {
            return false;
        }
        self.balances[r.index()] = Balance {
            stored: next,
            ready: 0,
        };
        self.revision = next_revision;
        true
    }
}

fn proof(kind: Resource, before: &Reading, after: &Reading) -> bool {
    if before.revision.checked_add(1) != Some(after.revision) {
        return false;
    }
    Resource::ALL_PRODUCED.into_iter().all(|r| {
        let b = before.rows[r.index()];
        let a = after.rows[r.index()];
        if r != kind {
            return a == b;
        }
        b.balance.ready != 0
            && b.button.is_some()
            && a.button.is_none()
            && a.balance.ready == 0
            && b.balance.stored.checked_add(b.balance.ready) == Some(a.balance.stored)
    })
}

fn collect(t: &mut Town, r: Resource, mut cancelled: impl FnMut() -> bool) -> CollectionReport {
    let mut report = CollectionReport {
        resource: r,
        outcome: Outcome::Unrecognized,
        before: None,
        after: None,
        model_taps: 0,
    };
    if cancelled() {
        report.outcome = Outcome::Cancelled;
        return report;
    }
    let Some(b) = read(&t.capture()) else {
        return report;
    };
    let slot = b.rows[r.index()];
    report.before = Some(slot.balance);
    let Some(pos) = slot.button else {
        report.outcome = Outcome::NothingReady;
        return report;
    };
    if !matches!(slot.balance.stored.checked_add(slot.balance.ready), Some(n) if n <= LIMIT) {
        report.outcome = Outcome::UnsafeTotal;
        return report;
    }
    if cancelled() {
        report.outcome = Outcome::Cancelled;
        return report;
    }
    if !t.tap(r, b.revision, pos) {
        report.outcome = Outcome::Rejected;
        return report;
    }
    report.model_taps = 1;
    report.outcome = Outcome::Unconfirmed;
    let Some(a) = read(&t.capture()) else {
        return report;
    };
    report.after = Some(a.rows[r.index()].balance);
    if proof(r, &b, &a) {
        report.outcome = Outcome::Verified;
    }
    report
}

pub fn run_demo(resource: Resource) -> CollectionReport {
    collect(&mut Town::new(), resource, || false)
}
/// Run only the three basic resource collections in the same model town.
pub fn run_all() -> Vec<CollectionReport> {
    run_group(Resource::ALL)
}
/// A separate model exercise for ordinary workshop products (hero experience
/// consumable and equipment materials). It does not open or craft equipment.
pub fn run_workshops() -> Vec<CollectionReport> {
    run_group(Resource::WORKSHOPS)
}
fn run_group(group: [Resource; 3]) -> Vec<CollectionReport> {
    let mut town = Town::new();
    group
        .into_iter()
        .map(|r| collect(&mut town, r, || false))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_excludes_items_and_travel_activities() {
        for r in Resource::ALL_PRODUCED {
            assert_eq!(Resource::from_id(r.id()), Some(r));
        }
        for id in [
            "diamond",
            "raven_chest",
            "iron_ore",
            "charcoal",
            "map",
            "mini_game",
            "",
            "food",
        ] {
            assert_eq!(Resource::from_id(id), None);
        }
    }
    #[test]
    fn public_presets_and_collection_order() {
        let reports = run_all();
        assert_eq!(reports.len(), Resource::ALL.len());
        for (i, r) in Resource::ALL.into_iter().enumerate() {
            assert_eq!(reports[i], run_demo(r));
            assert!(reports[i].verified());
            assert_eq!(reports[i].model_taps, 1);
            let before = reports[i].before.unwrap();
            let after = reports[i].after.unwrap();
            assert_eq!(after.ready, 0);
            assert_eq!(after.stored, before.ready + before.stored);
            assert!(reports[i].summary_ru().contains(r.name_ru()));
        }
    }
    #[test]
    fn relocated_cards_and_independent_balances_no_second_claim() {
        let mut t = Town::new();
        t.order = [
            Resource::Grain,
            Resource::Antitoxin,
            Resource::Herb,
            Resource::Cloth,
            Resource::Timber,
            Resource::Gearstone,
        ];
        for r in [
            Resource::Herb,
            Resource::Gearstone,
            Resource::Timber,
            Resource::Cloth,
            Resource::Grain,
            Resource::Antitoxin,
        ] {
            let original = t.balances;
            let done = collect(&mut t, r, || false);
            assert!(done.verified());
            for other in Resource::ALL_PRODUCED {
                if other != r {
                    assert_eq!(original[other.index()], t.balances[other.index()]);
                }
            }
            let rev = t.revision;
            let second = collect(&mut t, r, || false);
            assert_eq!(second.outcome, Outcome::NothingReady);
            assert_eq!(second.model_taps, 0);
            assert_eq!(t.revision, rev);
        }
    }
    #[test]
    fn workshops_are_separate_and_exact() {
        let reports = run_workshops();
        assert_eq!(reports.len(), 3);
        for (i, (r, old, ready)) in [
            (Resource::Antitoxin, 710, 96),
            (Resource::Cloth, 55, 22),
            (Resource::Gearstone, 36, 17),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(reports[i], run_demo(r));
            assert_eq!((reports[i].resource, reports[i].model_taps), (r, 1));
            assert!(reports[i].verified());
            assert_eq!(reports[i].before, Some(Balance { stored: old, ready }));
            assert_eq!(
                reports[i].after,
                Some(Balance {
                    stored: old + ready,
                    ready: 0
                })
            );
        }
        let mut t = Town::new();
        let original = t.balances;
        // A workshop marker is not a basic marker: cross-resource taps fail.
        let reading = read(&t.capture()).unwrap();
        let pos = reading.rows[Resource::Cloth.index()].button.unwrap();
        assert!(!t.tap(Resource::Timber, reading.revision, pos));
        assert_eq!(t.balances, original);
        assert!(collect(&mut t, Resource::Cloth, || false).verified());
        let mut mismatched = read(&t.capture()).unwrap();
        mismatched.rows[Resource::Antitoxin.index()].balance.ready += 1;
        assert!(!proof(Resource::Cloth, &reading, &mismatched));
    }
    #[test]
    fn mismatched_target_or_old_action_or_unknown_layout_never_mutate() {
        let mut t = Town::new();
        let original = t.balances;
        assert!(!t.tap(Resource::Timber, t.revision, (BUTTON_X, 4)));
        assert!(!t.tap(Resource::Herb, t.revision - 1, (BUTTON_X, 4)));
        assert!(!t.tap(Resource::Herb, t.revision, (usize::MAX, 4)));
        t.modal = true;
        assert_eq!(
            collect(&mut t, Resource::Herb, || false).outcome,
            Outcome::Unrecognized
        );
        t.modal = false;
        t.order[2] = t.order[0];
        assert_eq!(
            collect(&mut t, Resource::Timber, || false).outcome,
            Outcome::Unrecognized
        );
        assert_eq!(t.balances, original);
    }
    #[test]
    fn empty_and_overflow_and_cancel_make_no_touches() {
        let mut t = Town::new();
        let k = Resource::Grain;
        t.balances[k.index()].ready = 0;
        assert_eq!(collect(&mut t, k, || false).outcome, Outcome::NothingReady);
        t.balances[k.index()] = Balance {
            stored: 9950,
            ready: 51,
        };
        assert_eq!(collect(&mut t, k, || false).outcome, Outcome::UnsafeTotal);
        t.balances[k.index()] = Balance {
            stored: 0,
            ready: 2,
        };
        let mut count = 0;
        let rep = collect(&mut t, k, || {
            count += 1;
            count == 2
        });
        assert_eq!(rep.outcome, Outcome::Cancelled);
        assert_eq!(rep.model_taps, 0);
        assert_eq!(t.revision, 1);
    }
    #[test]
    fn corrupted_screens_and_false_receipts_are_not_evidence() {
        let mut t = Town::new();
        let k = Resource::Herb;
        let mut s = t.capture();
        s.pixels[2][STORED_X] = 3;
        assert!(read(&s).is_none());
        let mut s = t.capture();
        s.pixels[4][BUTTON_X] = 0;
        assert!(read(&s).is_none());
        let mut s = t.capture();
        s.pixels[0][0] = 0;
        assert!(read(&s).is_none());
        let b = read(&t.capture()).unwrap();
        let rev = t.revision;
        assert!(t.tap(k, rev, b.rows[k.index()].button.unwrap()));
        let mut a = read(&t.capture()).unwrap();
        assert!(proof(k, &b, &a));
        assert!(!proof(Resource::Grain, &b, &a));
        a.rows[Resource::Grain.index()].balance.stored += 1;
        assert!(!proof(k, &b, &a));
        a.rows[Resource::Grain.index()].balance.stored -= 1;
        a.rows[k.index()].balance.stored -= 1;
        assert!(!proof(k, &b, &a));
        a.rows[k.index()].balance.stored += 1;
        a.revision = rev;
        assert!(!proof(k, &b, &a));
    }
}
