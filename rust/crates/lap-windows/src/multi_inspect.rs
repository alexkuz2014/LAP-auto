//! One local read of the specifically selected, authenticated AVD. This job
//! owns pixels, not a registry, controls, a sender for Telegram or file paths.
//! Its only output is closed-vocabulary guidance, tagged with the originating
//! viewport ticket. At most one bounded OCR job (including cancellation) lives.
use super::{permit, Event, PreviewPixels, ViewportTicket};
use lap_field_guide::{reader::{self, Language}, Finding};
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Hint {
    pub scene: &'static str,
    pub detail: &'static str,
}
impl From<Finding> for Hint {
    fn from(f: Finding) -> Self { Self { scene: f.scene, detail: f.detail } }
}
pub(super) type ResultHint = Result<Option<Hint>, &'static str>;
pub(super) type Reader = Arc<dyn Fn(&PreviewPixels, Language, &dyn Fn()->bool) -> ResultHint + Send + Sync>;

pub(super) fn game_reader() -> Reader {
    Arc::new(|px, lang, allowed| {
        if !allowed(){return Err("Приватный просмотр закрыт.");}
        let provider=reader::default_provider(lang)?;
        reader::read_while(px.width,px.height,&px.rgba,&provider,allowed)
            .map(|found|found.map(Hint::from))
    })
}

#[derive(Default)]
pub(super) struct Slot(Option<JoinHandle<()>>);
impl Slot {
    /// Check BEFORE even taking a screenshot for another selection.
    pub fn available(&mut self) -> bool {
        if self.0.as_ref().is_some_and(|job|!job.is_finished()) { return false; }
        if let Some(done)=self.0.take() { let _=done.join(); }
        true
    }
    pub fn start(&mut self, ticket: ViewportTicket, lang: Language, px: PreviewPixels,
        gate: Arc<Mutex<Option<ViewportTicket>>>, tx: Sender<Event>, reader: Reader) {
        let on_failure=tx.clone();
        let fallback=ticket.clone();
        match thread::Builder::new().name("lap-private-game-inspection".into()).spawn(move||{
            let allowed=||permit(&gate,&ticket);
            // Even a result from a provider that completed just after closing
            // the screen cannot be attached to a reopened or different view.
            if !allowed(){return;}
            let out=reader(&px,lang,&allowed);
            drop(px);
            if allowed(){let _=tx.send(Event::Hint(ticket,out));}
        }) {
            Ok(job)=>self.0=Some(job),
            Err(_)=>{let _=on_failure.send(Event::Hint(fallback,Err("Не удалось начать локальный разбор.")));}
        }
    }
}
impl Drop for Slot {
    fn drop(&mut self){if let Some(job)=self.0.take(){let _=job.join();}}
}
