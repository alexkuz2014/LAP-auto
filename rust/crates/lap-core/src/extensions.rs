//! Explicit extension dispatch for independently permission-bounded SaaS modules.
use crate::BotExtension;
use std::sync::Arc;

/// Routes only to a single extension that explicitly recognizes a command.
/// The Telegram layer still authenticates the private sender and rejects
/// credential or reserved commands before invoking this hub.
pub struct ExtensionHub {
    modules: Vec<Arc<dyn BotExtension>>,
    help: String,
}
impl ExtensionHub {
    pub fn new(modules: Vec<Arc<dyn BotExtension>>) -> Self {
        let help = modules.iter().filter_map(|module|module.help()).collect::<Vec<_>>().join("\n\n");
        Self { modules, help }
    }
}
impl BotExtension for ExtensionHub {
    fn accepts(&self, command_name: &str) -> bool {
        self.modules.iter().any(|module|module.accepts(command_name))
    }
    fn handle(&self, owner_id:i64, command:&str)->Option<String> {
        if owner_id<=0 || command.len()>512 { return None; }
        let head=command.split_whitespace().next()?;
        let mut candidates=self.modules.iter().filter(|module|module.accepts(head));
        let chosen=candidates.next()?;
        if candidates.next().is_some() {
            return Some("Команда конфликтует между модулями и не выполнена.".into());
        }
        chosen.handle(owner_id,command)
    }
    fn with_reply(&self, owner:i64, command:&str, deliver:&mut dyn FnMut(&str))->bool {
        if owner<=0 || command.len()>512 { return false; }
        let Some(head)=command.split_ascii_whitespace().next() else { return false; };
        let mut candidates=self.modules.iter().filter(|module|module.accepts(head));
        let Some(chosen)=candidates.next() else { return false; };
        if candidates.next().is_some() { deliver("Команда конфликтует между модулями и не выполнена."); return true; }
        chosen.with_reply(owner,command,deliver)
    }
    fn help(&self)->Option<&str> { (!self.help.is_empty()).then_some(self.help.as_str()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize,Ordering};
    struct Module { key:&'static str, calls:AtomicUsize }
    impl BotExtension for Module {
        fn accepts(&self,name:&str)->bool{name==self.key}
        fn handle(&self,owner_id:i64,_:&str)->Option<String>{self.calls.fetch_add(1,Ordering::SeqCst);Some(format!("owner {owner_id}"))}
        fn help(&self)->Option<&str>{Some(self.key)}
    }
    #[test]
    fn routes_only_to_one_module_and_keeps_owner() {
        let a=Arc::new(Module{key:"/plan",calls:0.into()});
        let b=Arc::new(Module{key:"/tracker",calls:0.into()});
        let hub=ExtensionHub::new(vec![a.clone(),b.clone()]);
        assert_eq!(hub.handle(42,"/tracker 7").as_deref(),Some("owner 42"));
        assert!(hub.help().unwrap().contains("/plan"));
        assert!(hub.handle(42,"/unknown").is_none());
        assert_eq!(a.calls.load(Ordering::SeqCst),0);
        assert_eq!(b.calls.load(Ordering::SeqCst),1);
    }
    #[test]
    fn ambiguous_commands_fail_without_execution() {
        let a=Arc::new(Module{key:"/plan",calls:0.into()});
        let b=Arc::new(Module{key:"/plan",calls:0.into()});
        let hub=ExtensionHub::new(vec![a.clone(),b.clone()]);
        assert!(hub.handle(42,"/plan").unwrap().contains("не выполнена"));
        assert!(hub.handle(-1,"/plan").is_none());
        assert_eq!(a.calls.load(Ordering::SeqCst),0);
        assert_eq!(b.calls.load(Ordering::SeqCst),0);
    }
}
