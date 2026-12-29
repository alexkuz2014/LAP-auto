//! Local world-map planning controls. Never sends a squad or modifies stock.
use eframe::egui;
use lap_field_guide::gathering_plan::{plan_site, Resource, SitePlan, SiteStatus};

pub struct WorldPlanUi {
    resource: Resource,
    stock: String,
    goal: String,
    site_remaining: String,
    squad_load: String,
    status: SiteStatus,
    idle_squad: bool,
}

impl Default for WorldPlanUi {
    fn default() -> Self {
        Self {
            resource: Resource::Grain,
            stock: String::new(),
            goal: String::new(),
            site_remaining: String::new(),
            squad_load: String::new(),
            status: SiteStatus::Unknown,
            idle_squad: false,
        }
    }
}

fn amount(text: &str) -> Option<u64> {
    let n = text.trim();
    if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

fn site_name(status: SiteStatus) -> &'static str {
    match status {
        SiteStatus::Unknown => "Неизвестна",
        SiteStatus::Free => "Свободна",
        SiteStatus::Occupied => "Занята",
    }
}

fn amount_field(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.label(label);
    // Decimal strings avoid the floating-point precision/rounding of a
    // slider or DragValue for very large resource quantities.
    ui.add(
        egui::TextEdit::singleline(value)
            .char_limit(20)
            .desired_width(ui.available_width())
            .hint_text("ед., целое число"),
    );
}

impl WorldPlanUi {
    fn plan(&self) -> Result<SitePlan, &'static str> {
        let stock = amount(&self.stock).ok_or("Укажите текущий запас числом.")?;
        let goal = amount(&self.goal).ok_or("Укажите цель числом.")?;
        let site = amount(&self.site_remaining).ok_or("Укажите остаток точки числом.")?;
        let load = amount(&self.squad_load).ok_or("Укажите вместимость отряда числом.")?;

        Ok(plan_site(
            self.resource,
            stock,
            goal,
            site,
            load,
            self.status,
            self.idle_squad,
        ))
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.panel(ui);
    }

    fn panel(&mut self, ui: &mut egui::Ui) -> egui::Response {
        ui.collapsing(
            "Мировая карта · расчёт похода",
            |ui| {
                self.body(ui);
            },
        )
        .header_response
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        ui.label("Введите данные одной точки. Это расчёт без отправки отряда.");
        let previous = self.resource;
        egui::ComboBox::from_id_salt("world-plan-resource")
            .selected_text(self.resource.name_ru())
            .show_ui(ui, |ui| {
                for kind in [Resource::Grain, Resource::Timber, Resource::Herb] {
                    ui.selectable_value(&mut self.resource, kind, kind.name_ru());
                }
            });
        if self.resource != previous {
            // A new resource requires fresh quantities and confirmations.
            // Reusing a herb site's occupancy or unit load for grain would
            // make the estimate misleading.
            let resource = self.resource;
            *self = Self {
                resource,
                ..Self::default()
            };
        }

        amount_field(ui, "Текущий запас", &mut self.stock);
        amount_field(ui, "Цель", &mut self.goal);
        amount_field(ui, "Остаток точки", &mut self.site_remaining);
        amount_field(
            ui,
            "Вместимость отряда для этого ресурса",
            &mut self.squad_load,
        );
        ui.label("Занятость точки");
        egui::ComboBox::from_id_salt("world-plan-occupancy")
            .selected_text(site_name(self.status))
            .show_ui(ui, |ui| {
                for status in [SiteStatus::Unknown, SiteStatus::Free, SiteStatus::Occupied] {
                    ui.selectable_value(&mut self.status, status, site_name(status));
                }
            });
        ui.checkbox(&mut self.idle_squad, "Есть свободный отряд");
        ui.separator();
        match self.plan() {
            Ok(plan) => {
                ui.label(plan.describe_ru());
            }
            Err(msg) => {
                ui.label(msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lap_field_guide::gathering_plan::Decision;

    fn numbers() -> WorldPlanUi {
        WorldPlanUi {
            stock: "250".into(),
            goal: "1000".into(),
            site_remaining: "600".into(),
            squad_load: "500".into(),
            ..WorldPlanUi::default()
        }
    }

    #[test]
    fn exact_decimal_inputs_and_fail_closed_defaults() {
        let mut panel = WorldPlanUi::default();
        assert_eq!(panel.status, SiteStatus::Unknown);
        assert!(!panel.idle_squad);
        assert!(panel.plan().is_err());
        panel = numbers();
        assert_eq!(panel.plan().unwrap().decision, Decision::VerifySite);
        panel.status = SiteStatus::Occupied;
        assert_eq!(panel.plan().unwrap().decision, Decision::SiteOccupied);
        panel.status = SiteStatus::Free;
        assert_eq!(panel.plan().unwrap().decision, Decision::SquadBusy);
        panel.idle_squad = true;
        panel.resource = Resource::Herb;
        let plan = panel.plan().unwrap();
        assert_eq!(plan.resource, Resource::Herb);
        assert_eq!(plan.decision, Decision::Estimate);
        assert_eq!(
            (plan.shortfall, plan.pickup_cap, plan.remaining),
            (750, 500, 250)
        );
        assert_eq!(amount("18446744073709551615"), Some(u64::MAX));
        for n in [
            "",
            "+1",
            "-0",
            "1.5",
            "1e9",
            "2 000",
            "18446744073709551616",
        ] {
            assert_eq!(amount(n), None);
        }
        panel.squad_load = "1.5".into();
        assert!(panel.plan().is_err());
    }

    #[test]
    fn actual_collapsible_entry_renders_and_opens_in_small_window() {
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.animation_time = 0.0);
        let mut data = numbers();
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360., 720.));
        let input = |time, events| egui::RawInput {
            screen_rect: Some(bounds),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut at = egui::Pos2::ZERO;
        // First pass measures the actual header. The next frame delivers a
        // physical pointer click rather than setting internal collapse state.
        let _ = ctx.run(input(0., vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                at = data.panel(ui).rect.center();
            });
        });
        let event = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run(
            input(
                0.1,
                vec![egui::Event::PointerMoved(at), event(true), event(false)],
            ),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| data.show(ui));
            },
        );
        let out = ctx.run(input(0.2, vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| data.show(ui));
        });
        fn contains(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text().contains(text),
                egui::Shape::Vec(children) => children.iter().any(|s| contains(s, text)),
                _ => false,
            }
        }
        assert!(out
            .shapes
            .iter()
            .any(|s| contains(&s.shape, "Остаток точки")));
        assert!(out
            .shapes
            .iter()
            .any(|s| contains(&s.shape, "Занятость неизвестна")));
    }
}
