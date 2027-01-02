//! Local, ephemeral, explicit delegation to individual owned AVDs. The
//! production runner is behind the separate multi-telegram-preview gate.
use crate::design::{self, Icon};
use eframe::egui;
use lap_core::{BotConfig, ControlError, ScopedDeviceControl, TelegramReceiverIssue, validate_token};
use lap_session_registry::{InstanceId, InstanceStatus, OwnerId, Readiness, SessionRegistry, TelegramRoutes};
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, atomic::{AtomicBool, Ordering}}, thread::{self, JoinHandle}};

pub(super) type Runner = Arc<dyn Fn(BotConfig, Arc<dyn ScopedDeviceControl>, Arc<AtomicBool>) -> Result<(), ControlError> + Send + Sync>;

#[cfg(feature="multi-telegram-preview")]
pub(super) fn production_runner() -> Option<Runner> { Some(Arc::new(lap_core::run_scoped_bot)) }
#[cfg(not(feature="multi-telegram-preview"))]
pub(super) fn production_runner() -> Option<Runner> { None }

pub(super) struct GrantRequest { pub token: String, pub grants: Vec<(i64, InstanceId)>, pub stop: Arc<AtomicBool> }
pub(super) enum Intent { Start(GrantRequest), Revoke(InstanceId), Stop }
#[derive(Clone, Default)]
pub(super) struct State { pub running: bool, pub grants: BTreeMap<InstanceId, i64>, pub message: String }
struct Active {
    routes: Arc<TelegramRoutes>,
    stop: Arc<AtomicBool>,
    join: JoinHandle<Result<(), ControlError>>,
    grants: BTreeMap<InstanceId, i64>,
}
#[derive(Default)]
pub(super) struct Group { active: Option<Active> }
impl Group {
    fn error(error: ControlError) -> String {
        error.telegram_receiver_issue().unwrap_or(TelegramReceiverIssue::Other).hint_ru().into()
    }
    pub fn state(&self, message: impl Into<String>) -> State {
        State { running: self.active.is_some(), grants: self.active.as_ref().map(|a| a.grants.clone()).unwrap_or_default(), message: message.into() }
    }
    pub fn start(&mut self, runner: Option<&Runner>, registry: Arc<SessionRegistry>, owner: OwnerId, request: GrantRequest, preview_closed: bool) -> State {
        if self.active.is_some() || !preview_closed { return self.state("Сначала завершите старый Telegram-сеанс и закройте приватный экран."); }
        let Some(runner) = runner.cloned() else { return self.state("Групповой Telegram пока не включён в эту сборку."); };
        let GrantRequest { token, grants, stop } = request;
        if stop.load(Ordering::Acquire) { return self.state("Запуск Telegram отменён."); }
        if validate_token(&token).is_err() || grants.is_empty() || grants.iter().any(|(user, id)| *user <= 0 || registry.status(owner, Some(id.as_str())) != Ok(InstanceStatus::Running(Readiness::Ready))) {
            return self.state("Подтвердите готовые AVD и положительные Telegram ID; проверьте токен.");
        }
        let allowed_user_ids: BTreeSet<i64> = grants.iter().map(|(user, _)| *user).collect();
        let Ok(routes) = TelegramRoutes::new(registry, owner, grants.clone()) else { return self.state("Разрешения не подтверждены. Telegram не запущен."); };
        let routes = Arc::new(routes);
        let dispatch: Arc<dyn ScopedDeviceControl> = routes.clone();
        let worker_stop = stop.clone();
        let join = thread::spawn(move || runner(BotConfig { token, allowed_user_ids }, dispatch, worker_stop));
        self.active = Some(Active { routes, stop, join, grants: grants.into_iter().map(|(u, d)| (d, u)).collect() });
        self.state("Поток запущен; подключение Telegram ещё не подтверждено.")
    }
    /// A target is private only after the registry's synchronous dispatch and
    /// photo-delivery lease is drained. On uncertainty, retire the entire group.
    pub fn private(&mut self, id: &InstanceId) -> bool {
        let Some(active) = self.active.as_mut() else { return true; };
        if active.routes.make_private(id).is_err() { let _ = self.stop(); return false; }
        active.grants.remove(id);
        true
    }
    pub fn revoke(&mut self, id: &InstanceId) -> State {
        let ok = self.private(id);
        self.state(if ok { "Доступ к этому AVD отозван. Уже отправленные сообщения нельзя вернуть." } else { "Отзыв не подтверждён; групповой Telegram остановлен." })
    }
    pub fn stop(&mut self) -> State {
        let Some(active) = self.active.take() else { return self.state("Групповой Telegram остановлен."); };
        active.stop.store(true, Ordering::Release);
        let closed = active.routes.close().is_ok();
        let joined = active.join.join().is_ok();
        self.state(if closed && joined { "Групповой Telegram остановлен. Все разрешения отозваны." } else { "Поток завершён; разрешения сброшены после ошибки." })
    }
    pub fn has_receiver(&self) -> bool { self.active.is_some() }
    pub fn reap(&mut self) -> Option<State> {
        if !self.active.as_ref().is_some_and(|a| a.join.is_finished()) { return None; }
        let active = self.active.take()?;
        active.stop.store(true, Ordering::Release);
        let closed = active.routes.close().is_ok();
        let message = match active.join.join() {
            Ok(Ok(())) if closed => "Групповой Telegram завершён. Разрешения сброшены.".into(),
            Ok(Err(error)) => Self::error(error),
            _ => "Поток завершён с ошибкой. Разрешения сброшены.".into(),
        };
        Some(self.state(message))
    }
}
impl Drop for Group { fn drop(&mut self) { let _ = self.stop(); } }

#[derive(Default)]
struct Draft { user: String, confirmed: bool }
pub(super) struct Panel { available: bool, token: String, drafts: BTreeMap<InstanceId, Draft>, state: State }
impl Panel {
    pub fn new(available: bool) -> Self { Self { available, token: String::new(), drafts: BTreeMap::new(), state: State::default() } }
    pub fn apply(&mut self, state: State) { self.state = state; for draft in self.drafts.values_mut() { draft.confirmed = false; } }
    pub fn running(&self) -> bool { self.state.running }
    pub fn reset(&mut self) { self.token.clear(); self.drafts.clear(); self.state = State::default(); }
    fn prepared(&self, rows: &[(InstanceId, bool)]) -> Option<GrantRequest> {
        if validate_token(self.token.trim()).is_err() { return None; }
        let mut grants = Vec::new();
        for (id, ready) in rows {
            if let Some(draft) = self.drafts.get(id).filter(|row| row.confirmed) {
                let raw = draft.user.trim();
                if !ready || raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) { return None; }
                let user = raw.parse::<i64>().ok().filter(|&v| v > 0)?;
                grants.push((user, id.clone()));
            }
        }
        if grants.is_empty() { return None; }
        Some(GrantRequest { token: self.token.trim().into(), grants, stop: Arc::new(AtomicBool::new(false)) })
    }
    pub fn draw(&mut self, ui: &mut egui::Ui, rows: &[(InstanceId, bool)], can_change: bool) -> Option<Intent> {
        let mut intent = None;
        design::card(ui, |ui| {
            design::title(ui, Icon::Bot, "Telegram · отдельные AVD");
            if !self.available { design::muted(ui, "Групповой Telegram пока выключен: нужен проверенный сценарий на независимых Android-сеансах. Одиночный режим не изменён."); return; }
            design::muted(ui, "Доступ только по точному ID из личного чата. Разрешения и токен не сохраняются. Открытие локального экрана отзывает доступ к этому AVD; экран в Telegram уже отправленный ранее нельзя удалить автоматически.");
            if self.state.running {
                for (id, _) in rows {
                    ui.separator(); ui.label(egui::RichText::new(id.as_str()).strong());
                    if let Some(user) = self.state.grants.get(id) {
                        design::muted(ui, format!("Разрешён ID {user}"));
                        ui.push_id(id.as_str(), |ui| { if design::action(ui, "Отозвать доступ", Icon::Shield, false, can_change).clicked() { intent = Some(Intent::Revoke(id.clone())); } });
                    } else { design::muted(ui, "Приватный: доступ не выдан."); }
                }
                if design::action(ui,"Остановить групповой Telegram",Icon::Stop,true,can_change).clicked() { intent=Some(Intent::Stop); }
            } else {
                design::muted(ui,"Токен отдельного бота");
                if ui.add_enabled(can_change, egui::TextEdit::singleline(&mut self.token).password(true).char_limit(256).desired_width(ui.available_width())).changed() { for draft in self.drafts.values_mut() { draft.confirmed=false; } }
                // No preselected/implicit grants, even for the first device or
                // previously approved registry or matching Telegram ID.
                self.drafts.retain(|id, _| rows.iter().any(|(row, _)| id == row));
                for (id, ready) in rows {
                    let draft = self.drafts.entry(id.clone()).or_default();
                    ui.separator(); ui.label(egui::RichText::new(id.as_str()).strong());
                    if !ready { draft.confirmed=false; design::muted(ui,"Сначала подтвердите готовность скрытого AVD."); continue; }
                    ui.push_id(id.as_str(), |ui| {
                        if ui.add_enabled(can_change, egui::TextEdit::singleline(&mut draft.user).hint_text("Telegram user ID").char_limit(19).desired_width(ui.available_width())).changed() { draft.confirmed=false; }
                        ui.add_enabled(can_change, egui::Checkbox::new(&mut draft.confirmed,"Разрешаю ручное управление и снимки этого AVD"));
                    });
                }
                let request = self.prepared(rows);
                if design::action(ui,"Запустить групповой Telegram",Icon::Play,true,can_change&&request.is_some()).clicked() { intent=request.map(Intent::Start); }
            }
            if !self.state.message.is_empty() { design::muted(ui,&self.state.message); }
        });
        intent
    }
}

#[cfg(test)]
impl Panel {
    pub fn test_enter(&mut self, token:&str, ids:&[(InstanceId,i64)]) {
        self.token=token.into();
        self.drafts=ids.iter().map(|(id,user)|(id.clone(),Draft{user:user.to_string(),confirmed:false})).collect();
    }
    pub fn test_grants(&self)->Vec<(InstanceId,i64)>{self.state.grants.iter().map(|(id,user)|(id.clone(),*user)).collect()}
    pub fn test_message(&self)->&str{&self.state.message}
}
