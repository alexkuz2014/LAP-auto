//! Explicit background lifecycle. Closing exits by default; only the owner's
//! in-session opt-in changes close to tray/minimize. No OS autostart changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction { HideToTray, Minimize, Restore, Exit }
#[derive(Default)]
pub struct BackgroundPolicy { pub keep_running: bool, pub hidden_to_tray: bool, pub exiting: bool }
impl BackgroundPolicy {
    pub fn close_requested(&mut self, tray_available: bool)->WindowAction {
        if self.exiting || !self.keep_running { return self.exit(); }
        self.minimize(tray_available)
    }
    pub fn minimize(&mut self,tray_available:bool)->WindowAction {
        if self.exiting{return WindowAction::Exit;}
        self.hidden_to_tray=self.keep_running&&tray_available;
        if self.hidden_to_tray {WindowAction::HideToTray}else{WindowAction::Minimize}
    }
    pub fn restore(&mut self)->WindowAction {if self.exiting{return WindowAction::Exit;}self.hidden_to_tray=false;WindowAction::Restore}
    pub fn exit(&mut self)->WindowAction {self.exiting=true;self.hidden_to_tray=false;WindowAction::Exit}
}
#[derive(Clone,Copy,Debug)]
pub enum TrayAction { Open, Stop, Exit }

/// The official tray-icon crate is Windows-only in the manifest. The tray
/// menu is created on the eframe event-loop thread only on explicit opt-in.
#[cfg(windows)]
pub struct NativeTray {
    icon: tray_icon::TrayIcon,
    status: tray_icon::menu::MenuItem,
    events: std::sync::mpsc::Receiver<TrayAction>,
    previous_status:String,
    open_id:tray_icon::menu::MenuId,
}
#[cfg(windows)]
struct TrayBinding {
    open_id:tray_icon::menu::MenuId,
    stop_id:tray_icon::menu::MenuId,
    exit_id:tray_icon::menu::MenuId,
    tx:std::sync::mpsc::Sender<TrayAction>,
    ctx:eframe::egui::Context,
}
// Muda's process-global event handler is a OnceCell. Install exactly once,
// before creating a tray, and replace only our active binding on opt-in/out.
#[cfg(windows)]
static ACTIVE_TRAY:std::sync::Mutex<Option<TrayBinding>>=std::sync::Mutex::new(None);
#[cfg(windows)]
static TRAY_HANDLER:std::sync::Once=std::sync::Once::new();
#[cfg(windows)]
impl NativeTray {
    pub fn new(ctx:&eframe::egui::Context)->Option<Self> {
        use tray_icon::{TrayIconBuilder, menu::{Menu,MenuEvent,MenuItem}};
        TRAY_HANDLER.call_once(|| {
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(|event:MenuEvent| {
                let routed=ACTIVE_TRAY.lock().ok().and_then(|active| {
                    let binding=active.as_ref()?;
                    let action=if event.id==binding.open_id{TrayAction::Open}else if event.id==binding.stop_id{TrayAction::Stop}else if event.id==binding.exit_id{TrayAction::Exit}else{return None;};
                    Some((binding.tx.clone(),binding.ctx.clone(),action))
                });
                if let Some((tx,ctx,action))=routed{let _=tx.send(action);ctx.request_repaint();}
            })));
        });
        let menu=Menu::new();
        let status=MenuItem::new("LAP-auto · локальный режим",false,None);
        let open=MenuItem::new("Открыть LAP-auto",true,None);
        let stop=MenuItem::new("Остановить Android и Telegram",true,None);
        let exit=MenuItem::new("Выход из приложения",true,None);
        for item in [&status,&open,&stop,&exit] {menu.append(item).ok()?;}
        let (open_id,stop_id,exit_id)=(open.id().clone(),stop.id().clone(),exit.id().clone());
        let pixels=crate::design::app_icon();
        let icon=tray_icon::Icon::from_rgba(pixels.rgba,pixels.width,pixels.height).ok()?;
        let icon=TrayIconBuilder::new().with_menu(Box::new(menu)).with_icon(icon).with_tooltip("LAP-auto").build().ok()?;
        let (tx,events)=std::sync::mpsc::channel();
        *ACTIVE_TRAY.lock().ok()?=Some(TrayBinding {open_id:open_id.clone(),stop_id,exit_id,tx,ctx:ctx.clone()});
        Some(Self {icon,status,events,previous_status:String::new(),open_id})
    }
    pub fn poll(&self)->Option<TrayAction>{self.events.try_recv().ok()}
    pub fn update_status(&mut self,text:&str){
        if text!=self.previous_status {self.status.set_text(text);let _=self.icon.set_tooltip(Some(text));self.previous_status=text.into();}
    }
}
#[cfg(windows)]
impl Drop for NativeTray {
    fn drop(&mut self){
        if let Ok(mut active)=ACTIVE_TRAY.lock(){
            if active.as_ref().is_some_and(|binding|binding.open_id==self.open_id){*active=None;}
        }
    }
}
#[cfg(not(windows))]
pub struct NativeTray;
#[cfg(not(windows))]
impl NativeTray {
    pub fn new(_: &eframe::egui::Context)->Option<Self>{None}
    pub fn poll(&self)->Option<TrayAction>{None}
    pub fn update_status(&mut self,_:&str){}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn default_close_never_hides_or_autostarts(){let mut p=BackgroundPolicy::default();assert_eq!(p.close_requested(true),WindowAction::Exit);assert!(p.exiting);assert!(!p.hidden_to_tray);}
    #[test] fn optin_tray_restore_and_explicit_exit(){let mut p=BackgroundPolicy{keep_running:true,..Default::default()};assert_eq!(p.close_requested(true),WindowAction::HideToTray);assert!(p.hidden_to_tray&&!p.exiting);assert_eq!(p.restore(),WindowAction::Restore);assert!(!p.hidden_to_tray);assert_eq!(p.exit(),WindowAction::Exit);assert_eq!(p.restore(),WindowAction::Exit);assert_eq!(p.close_requested(true),WindowAction::Exit);}
    #[test] fn missing_tray_uses_reopenable_taskbar_never_hides(){let mut p=BackgroundPolicy{keep_running:true,..Default::default()};assert_eq!(p.close_requested(false),WindowAction::Minimize);assert!(!p.hidden_to_tray&&!p.exiting);p.keep_running=false;assert_eq!(p.close_requested(false),WindowAction::Exit);}
    #[test] fn normal_minimize_is_not_close_to_tray_optin(){let mut p=BackgroundPolicy::default();assert_eq!(p.minimize(true),WindowAction::Minimize);assert!(!p.hidden_to_tray&&!p.exiting);assert_eq!(p.close_requested(true),WindowAction::Exit);}
}
